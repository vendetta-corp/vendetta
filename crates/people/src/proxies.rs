//! What the admin's proxies (the Claude proxy and the git proxy) share: each
//! person's sandboxes they serve, as the person's link lists them and as the
//! person asks before a container exists.

use anyhow::Result;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

/// Which proxy a sandbox's target folder is for.
#[derive(Clone, Copy)]
pub enum Proxy {
    Claude,
    Git,
}

impl Proxy {
    /// An admin sandbox's target folder: `<state>/sandboxes/NAME/claude`, or `/git`.
    pub(crate) fn sandbox_dir(self, sandbox_directory: &Path) -> PathBuf {
        sandbox_directory.join(match self {
            Self::Claude => "claude",
            Self::Git => "git",
        })
    }

    /// A person's sandbox's target folder, in the admin's state directory.
    pub(crate) fn person_sandbox_dir(self, person: &str, sandbox: &str) -> PathBuf {
        let root = crate::people::person::root(&vendetta_protocol::state_directory(), person);
        match self {
            Self::Claude => vendetta_base::settings::person::sandbox_target(&root, sandbox),
            Self::Git => vendetta_base::settings::person::git_target(&root, sandbox),
        }
    }

    /// A sandbox's target folder on this side: the admin's under its sandbox
    /// folder; a person's in their folder, always, served what the admin's
    /// resolver gives it.
    pub(crate) fn sandbox_target_dir(
        self,
        sandbox_directory: &Path,
        sandbox: &str,
    ) -> Option<PathBuf> {
        Some(match (vendetta_base::settings::person::current(), self) {
            (Some(person), Self::Claude) => person.sandbox_target(sandbox),
            (Some(person), Self::Git) => person.git_target(sandbox),
            (None, _) => self.sandbox_dir(sandbox_directory),
        })
    }

    /// The sandboxes a proxy may serve: the admin's, and each person's
    /// reported one, before the resolver says what each is given.
    pub(crate) fn sandbox_targets(
        self,
        sandboxes: &[(String, PathBuf)],
        people: &[String],
        reported: &Reported,
    ) -> Vec<SandboxTarget> {
        let admin = sandboxes.iter().map(|(name, directory)| SandboxTarget {
            id: format!("sandbox:{name}"),
            instance: None,
            sandbox: name.clone(),
            dir: self.sandbox_dir(directory),
        });
        let people = people.iter().flat_map(|person| {
            reported
                .get(person)
                .into_iter()
                .flatten()
                .map(move |sandbox| SandboxTarget {
                    id: format!("instance:{person}/sandbox:{sandbox}"),
                    instance: Some(person.clone()),
                    sandbox: sandbox.clone(),
                    dir: self.person_sandbox_dir(person, sandbox),
                })
        });
        admin.chain(people).collect()
    }
}

/// A sandbox a proxy may serve: `sandbox`, the admin's or `instance`'s.
pub(crate) struct SandboxTarget {
    pub id: String,
    pub instance: Option<String>,
    pub sandbox: String,
    pub dir: PathBuf,
}

impl SandboxTarget {
    /// What the resolver shares with it: its project.
    pub(crate) fn project(&self) -> crate::people::sharing::To {
        crate::people::sharing::To::Project {
            owner: self.instance.clone(),
            name: self.sandbox.clone(),
        }
    }
}

/// An object of `fields` alone.
pub fn only(value: &Value, fields: &[&str]) -> bool {
    value
        .as_object()
        .is_some_and(|object| object.keys().all(|key| fields.contains(&key.as_str())))
}

/// A proxy's report has the shape its status shows: `source`, which
/// `source_ok` checks, and at most `max` `targets`, each of `target_fields`
/// alone, and nothing beside.
pub(crate) fn valid_report(
    report: &Value,
    source: &str,
    source_ok: impl Fn(&Value) -> bool,
    max: usize,
    target_fields: &[&str],
) -> bool {
    report.as_object().is_some_and(|object| object.len() == 2)
        && source_ok(&report[source])
        && report["targets"].as_array().is_some_and(|targets| {
            targets.len() <= max && targets.iter().all(|target| only(target, target_fields))
        })
}

/// A plugin's latest report, kept until the next or until the plugin ends.
pub struct Report(Mutex<Option<serde_json::Value>>);

impl Default for Report {
    fn default() -> Self {
        Self::new()
    }
}

impl Report {
    pub const fn new() -> Self {
        Self(Mutex::new(None))
    }

    /// Keeps `report`; whether it differs from the last.
    pub fn keep(&self, report: serde_json::Value) -> bool {
        let mut kept = self.0.lock().unwrap();
        let changed = kept.as_ref() != Some(&report);
        *kept = Some(report);
        changed
    }

    /// The plugin ended: its report goes with it. Whether there was one.
    pub fn forget(&self) -> bool {
        self.0.lock().unwrap().take().is_some()
    }

    pub fn get(&self) -> Option<serde_json::Value> {
        self.0.lock().unwrap().clone()
    }
}

/// Each person's sandboxes, as their link last reported them.
pub type Reported = BTreeMap<String, Vec<String>>;

/// Each person's sandboxes: those their link last listed, and those they
/// asked for (`proxy_target`) before the container exists.
#[derive(Default)]
struct PersonSandboxes {
    listed: Reported,
    requested: Reported,
}

/// A person has at most this many sandbox targets, listed and requested
/// together.
const MAX_PERSON_SANDBOXES: usize = 16;

fn person_sandboxes() -> &'static Mutex<PersonSandboxes> {
    vendetta_instance::instance_local! {
        static SANDBOXES: OnceLock<Mutex<PersonSandboxes>> = OnceLock::new();
    }
    SANDBOXES.get_or_init(Mutex::default)
}

fn merged(known: &PersonSandboxes) -> Reported {
    let mut merged = known.listed.clone();
    for (person, sandboxes) in &known.requested {
        let entry = merged.entry(person.clone()).or_default();
        entry.extend(sandboxes.iter().cloned());
        entry.sort();
        entry.dedup();
    }
    merged
}

/// Each person's sandboxes the admin's proxies serve: listed and requested.
/// The git proxy's targets follow them too (`crate::git_proxy`).
pub(crate) fn reported_sandboxes() -> Reported {
    merged(&person_sandboxes().lock().unwrap())
}

/// The admin's link's listing of one person's sandboxes. A requested
/// sandbox that is listed is no longer only requested. Returns whether the
/// targets changed, so the caller publishes `proxy_targets`.
pub(crate) fn set_instance_sandboxes(person: &str, mut sandboxes: Vec<String>) -> bool {
    sandboxes.retain(|sandbox| vendetta_protocol::valid_sandbox_name(sandbox));
    sandboxes.sort();
    sandboxes.dedup();
    sandboxes.truncate(MAX_PERSON_SANDBOXES);
    let mut known = person_sandboxes().lock().unwrap();
    let before = merged(&known);
    if let Some(requested) = known.requested.get_mut(person) {
        requested.retain(|sandbox| !sandboxes.contains(sandbox));
    }
    known.listed.insert(person.to_owned(), sandboxes);
    merged(&known) != before
}

/// A person asks for their sandbox's targets before the container exists
/// (the peer method `proxy_target`, on their own socket): the Claude proxy's
/// and the git proxy's. Returns whether the targets changed.
pub(crate) fn request_instance_sandbox(person: &str, sandbox: &str) -> Result<bool> {
    anyhow::ensure!(
        vendetta_protocol::valid_sandbox_name(sandbox),
        "proxy_target: {sandbox:?} is not a sandbox name"
    );
    let mut known = person_sandboxes().lock().unwrap();
    let before = merged(&known);
    let total = before.get(person).map_or(0, Vec::len);
    let already = before
        .get(person)
        .is_some_and(|sandboxes| sandboxes.iter().any(|name| name == sandbox));
    if !already {
        anyhow::ensure!(
            total < MAX_PERSON_SANDBOXES,
            "proxy_target: a person has at most {MAX_PERSON_SANDBOXES} sandboxes"
        );
        known
            .requested
            .entry(person.to_owned())
            .or_default()
            .push(sandbox.to_owned());
    }
    Ok(merged(&known) != before)
}

// ---------------------------------------------- launches on this worker

use crate::claude_proxy::claude_login_environment;
use crate::login_bridge::{
    Bridge, agy_login_environment, codex_login_arguments, codex_login_environment,
};
use vendetta_base::proxies::{
    AGY_SOCKET, CLAUDE_SOCKET, CODEX_SOCKET, GITCONFIG, dir, git, granted,
};

/// What an agent this worker starts on its host runs with: each provider's
/// login `logins` takes from the coordinator's proxy (`agents::logins`): the
/// pick's and the rest its harness uses, all routed at once, so omp's
/// `/switch` reaches each; and git to its hosts through the coordinator's,
/// by an include of this worker's `gitconfig`. Sandboxes take theirs from
/// the image, but for omp's logins (`sandbox_login_environment`).
pub fn launch_environment(provider: &str, logins: &vendetta_base::logins::Logins) -> Vec<String> {
    use vendetta_protocol::LoginProvider;
    let mut environment: Vec<String> = vendetta_agents::agents::logins::marker(logins)
        .into_iter()
        .collect();
    if vendetta_base::settings::sandboxes::inside() {
        let proxy = vendetta_instance::var("VENDETTA_CLAUDE_PROXY").unwrap_or_default();
        environment.extend(sandbox_login_environment(provider, &proxy));
        return environment;
    }
    // The skills and tools the owner picked for this worker's own agents.
    let plugin = crate::claude_proxy::host_tools_dir().join("shared/plugin");
    if provider == "claude" && plugin.join(".claude-plugin/plugin.json").is_file() {
        environment.push(format!("CLAUDE_CODE_PLUGIN_DIRS={}", plugin.display()));
    }
    let dir = dir();
    let coordinator =
        |login| logins.get(&login) == Some(&vendetta_base::logins::Login::Coordinator);
    // The coordinator's login, when this agent takes it: a refusal naming
    // why while it cannot serve them.
    if coordinator(LoginProvider::Claude) {
        environment.extend(claude_login_environment(provider, &dir.join(CLAUDE_SOCKET)));
    }
    // omp's Codex models on the coordinator's Codex login, through the
    // socket its extension routes them to.
    if provider == "omp" && coordinator(LoginProvider::Codex) {
        environment.extend(omp_codex_environment(&dir.join(CODEX_SOCKET)));
    }
    // omp's Antigravity models on the coordinator's Google login, on the
    // socket agy's bridge reaches.
    if provider == "omp" && coordinator(LoginProvider::Google) {
        environment.extend(omp_google_environment(&dir.join(AGY_SOCKET)));
    }
    // Codex's and agy's own CLIs through the worker's loopback bridge
    // (#298, #299).
    if ((provider == "codex" && coordinator(LoginProvider::Codex))
        || (provider == "agy" && coordinator(LoginProvider::Google)))
        && let Some(bridge) = crate::login_bridge::ensure()
    {
        if provider == "codex" {
            environment.extend(codex_login_environment(&bridge));
        } else if crate::login_bridge::place_agy(&bridge.agy_key) {
            environment.extend(agy_login_environment(&bridge));
        }
    }
    // agy on its own login reads no placeholder an earlier launch left.
    if provider == "agy" && !coordinator(LoginProvider::Google) {
        crate::login_bridge::clear_agy();
    }
    if git() {
        environment.extend([
            "GIT_CONFIG_COUNT=1".into(),
            "GIT_CONFIG_KEY_0=include.path".into(),
            format!("GIT_CONFIG_VALUE_0={}", dir.join(GITCONFIG).display()),
        ]);
    }
    environment
}

/// The arguments an agent this worker starts on its host takes after its own:
/// Codex's base URLs on the bridge while it takes the coordinator's login;
/// omp, which reads no variable for it, loads the plugin of the skills and
/// tools the owner picked for this worker's agents with `--plugin-dir`, as
/// Claude does through `CLAUDE_CODE_PLUGIN_DIRS`.
pub fn launch_arguments(provider: &str, logins: &vendetta_base::logins::Logins) -> Vec<String> {
    if vendetta_base::settings::sandboxes::inside() {
        return match sandbox_bridge(provider) {
            Some(bridge) if provider == "codex" => codex_login_arguments(&bridge),
            _ => Vec::new(),
        };
    }
    if provider == "codex"
        && logins.get(&vendetta_protocol::LoginProvider::Codex)
            == Some(&vendetta_base::logins::Login::Coordinator)
        && let Some(bridge) = crate::login_bridge::ensure()
    {
        return codex_login_arguments(&bridge);
    }
    let plugin = crate::claude_proxy::host_tools_dir().join("shared/plugin");
    if provider == "omp" && plugin.join(".claude-plugin/plugin.json").is_file() {
        return vec!["--plugin-dir".into(), plugin.display().to_string()];
    }
    Vec::new()
}

/// The variable naming the socket omp's extension sends its Codex
/// (`openai-codex`) requests to (`plugins/harness-omp/integrations/omp.ts`).
pub(crate) const OMP_CODEX_SOCKET: &str = "VENDETTA_CODEX_UNIX_SOCKET";

/// The variables that give omp's Codex models the login behind `socket`:
/// the socket for its extension, and plain HTTP, which the proxy speaks,
/// in place of omp's WebSocket transport. None holds a credential.
pub(crate) fn omp_codex_environment(socket: &Path) -> Vec<String> {
    vec![
        format!("{OMP_CODEX_SOCKET}={}", socket.display()),
        "PI_CODEX_WEBSOCKET=0".into(),
    ]
}

/// The variable naming the socket omp's extension sends its Antigravity
/// (`google-antigravity`) requests to (`plugins/harness-omp/integrations/omp.ts`).
pub(crate) const OMP_GOOGLE_SOCKET: &str = "VENDETTA_GOOGLE_UNIX_SOCKET";

/// The variable that gives omp's Antigravity models the Google login behind
/// `socket`; it holds no credential.
pub(crate) fn omp_google_environment(socket: &Path) -> Vec<String> {
    vec![format!("{OMP_GOOGLE_SOCKET}={}", socket.display())]
}

/// What `provider` starts with in a sandbox: Claude takes the admin's login
/// from the image's variables, omp from these, the sandbox's own `claude.sock`
/// that its link serves (`/run/vendetta-link/claude`), in token mode as well.
/// A sandbox with a login of its own (`VENDETTA_CLAUDE_PROXY=own`) gives omp
/// none: omp keeps its own, as it does its Codex login unless the project is
/// granted the admin's. Codex and agy take the admin's logins through
/// the sandbox's own loopback bridge while its project is granted them, its
/// link serving `codex.sock` or `agy.sock` (#342, #350); else their own.
fn sandbox_login_environment(provider: &str, proxy: &str) -> Vec<String> {
    match provider {
        "omp" => {
            let link = Path::new(vendetta_base::proxies::LINK);
            let mut environment = if proxy == "own" {
                Vec::new()
            } else {
                claude_login_environment(provider, &link.join(CLAUDE_SOCKET))
            };
            // Its Codex models on the admin's Codex login while granted (#370).
            if granted(&link.join(CODEX_SOCKET)) {
                environment.extend(omp_codex_environment(&link.join(CODEX_SOCKET)));
            }
            // Its Antigravity models on the admin's Google login while granted.
            if granted(&link.join(AGY_SOCKET)) {
                environment.extend(omp_google_environment(&link.join(AGY_SOCKET)));
            }
            environment
        }
        "codex" => sandbox_bridge(provider)
            .map(|bridge| codex_login_environment(&bridge))
            .unwrap_or_default(),
        "agy" => match sandbox_bridge(provider) {
            Some(bridge) if crate::login_bridge::place_agy(&bridge.agy_key) => {
                agy_login_environment(&bridge)
            }
            Some(_) => Vec::new(),
            None => {
                // Not granted (any more): agy signs in on its own again.
                crate::login_bridge::clear_agy();
                Vec::new()
            }
        },
        _ => Vec::new(),
    }
}

/// In a sandbox, the bridge for `provider`'s login while the link serves its
/// socket, that is while the project is granted it.
fn sandbox_bridge(provider: &str) -> Option<Bridge> {
    let socket = match provider {
        "codex" => CODEX_SOCKET,
        "agy" => AGY_SOCKET,
        _ => return None,
    };
    granted(&Path::new(vendetta_base::proxies::LINK).join(socket))
        .then(crate::login_bridge::ensure)
        .flatten()
}

/// Where the agents this worker starts on its host take their Claude login.
pub fn host_login() -> vendetta_base::logins::Login {
    let store = crate::people::sharing::store::read(&vendetta_protocol::state_directory())
        .unwrap_or_default();
    let items =
        crate::people::sharing::resolve::resolve_in(&store, &crate::people::sharing::To::Host);
    crate::people::sharing::resolve::claude_source(&items)
        .unwrap_or_else(crate::claude_proxy::default_login)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn omp_in_a_sandbox_takes_its_claude_sock_unless_it_has_its_own_login() {
        for proxy in ["", "socket", "token"] {
            let omp = sandbox_login_environment("omp", proxy);
            assert!(
                omp.contains(
                    &"VENDETTA_ANTHROPIC_UNIX_SOCKET=/run/vendetta-link/claude/claude.sock"
                        .to_owned()
                ),
                "{omp:?}"
            );
            assert!(omp.contains(&format!(
                "ANTHROPIC_BASE_URL={}",
                crate::claude_proxy::OMP_CLAUDE_ORIGIN
            )));
            assert!(!omp.iter().any(|variable| variable.contains("sk-ant")));
        }
        assert!(sandbox_login_environment("omp", "own").is_empty());
        // Claude's come with the image.
        assert!(sandbox_login_environment("claude", "socket").is_empty());
        // Codex takes the admin's login only while the link serves codex.sock.
        if !granted(&Path::new(vendetta_base::proxies::LINK).join(CODEX_SOCKET)) {
            assert!(sandbox_login_environment("codex", "socket").is_empty());
            assert!(sandbox_bridge("codex").is_none());
        }
        assert!(sandbox_bridge("claude").is_none());
    }

    #[test]
    fn person_sandbox_reports_say_when_they_change() {
        assert!(set_instance_sandboxes(
            "test-ana",
            vec!["b".into(), "a".into()]
        ));
        assert!(!set_instance_sandboxes(
            "test-ana",
            vec!["a".into(), "b".into()]
        ));
        assert!(set_instance_sandboxes("test-ana", vec!["a".into()]));
    }

    #[test]
    fn a_person_gets_a_bounded_number_of_sandboxes() {
        let listed: Vec<String> = (0..10).map(|i| format!("l{i}")).collect();
        set_instance_sandboxes("test-many", listed);
        for i in 0..6 {
            request_instance_sandbox("test-many", &format!("r{i}")).unwrap();
        }
        // Listed and requested count together.
        let refused = request_instance_sandbox("test-many", "r6").unwrap_err();
        assert!(refused.to_string().contains("at most 16"), "{refused}");
        // One they already have is no new sandbox.
        assert!(request_instance_sandbox("test-many", "l3").is_ok());
        assert!(request_instance_sandbox("test-many", "r2").is_ok());
    }
}
