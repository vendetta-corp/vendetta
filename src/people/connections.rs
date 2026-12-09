//! Providers (docs/protocol.md, "Providers"): what plugins declare for the
//! worker (`set_providers`: a git host they serve, the settings people's
//! copies of them take), the git plumbing for those git hosts, and each
//! person's own providers' summaries for the admin. What the apps show of a
//! provider is the plugin's UI (docs/dev/plugin-ui.md, `connections`); the CLI
//! drives it through `ui_call`. What the admin gives a person is
//! `people_overview`'s, never a provider.

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::Duration,
};

/// The icons every app draws; any other is drawn as `box`.
pub(super) const SYMBOLS: [&str; 10] = [
    "code", "git", "cloud", "key", "mic", "sparkles", "server", "person", "crown", "box",
];
const MAX_PER_PLUGIN: usize = 8;
const MAX_IMAGE: usize = 22 * 1024;
/// How long the CLI waits for a call.
const CALL_TIME: Duration = Duration::from_secs(35);
/// How often the worker's own connections are built again.
const TICK: Duration = Duration::from_secs(2);
/// Where a sandbox sees its providers' folders: their `gitconfig`s.
pub(super) const MOUNT: &str = "/run/vendetta-providers";
/// Where a sandbox reaches each provider's sockets: its link serves them
/// there (`sandboxes::sockets`).
pub(crate) const LINK: &str = "/run/vendetta-link/providers";
const GITCONFIG: &str = "gitconfig";

fn text(value: &Value, field: &str, max: usize, required: bool) -> Result<Option<String>> {
    match value.get(field) {
        None | Some(Value::Null) if !required => Ok(None),
        Some(Value::String(text))
            if !text.is_empty()
                && text.chars().count() <= max
                && !text.chars().any(char::is_control) =>
        {
            Ok(Some(text.clone()))
        }
        _ => bail!("provider {field}: text of 1 to {max} characters, no control characters"),
    }
}

fn word(value: &Value, field: &str) -> Result<String> {
    let word = value[field].as_str().unwrap_or_default();
    ensure!(
        !word.is_empty()
            && word.len() <= 32
            && word
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_'),
        "provider {field}: a lowercase word"
    );
    Ok(word.to_owned())
}

pub(super) fn valid_id(id: &str) -> bool {
    let mut bytes = id.bytes();
    bytes.next().is_some_and(|byte| byte.is_ascii_lowercase())
        && id.len() <= 32
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn valid_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && host
            .split('.')
            .all(|label| !label.is_empty() && label.len() <= 63)
        && host
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"-.".contains(&byte))
}

/// A provider as declared: its `id` and `offers` (`git_host {hosts}` only),
/// rebuilt with those alone.
pub(super) fn validate(provider: &Value) -> Result<Value> {
    let id = provider["id"].as_str().unwrap_or_default();
    ensure!(valid_id(id), "provider id: a lowercase name of up to 32");
    let offers = provider["offers"].as_array().cloned().unwrap_or_default();
    ensure!(offers.len() <= 8, "provider offers: at most 8");
    let mut checked = Vec::new();
    for offer in &offers {
        ensure!(
            offer["kind"] == "git_host",
            "provider offers: only git_host is declared to the worker"
        );
        let hosts = offer["hosts"]
            .as_array()
            .context("git_host offers name hosts")?;
        ensure!(
            (1..=8).contains(&hosts.len())
                && hosts
                    .iter()
                    .all(|host| host.as_str().is_some_and(valid_host)),
            "git_host hosts: 1 to 8 lowercase host names"
        );
        checked.push(json!({"kind": "git_host", "hosts": hosts}));
    }
    Ok(json!({"id": id, "offers": checked}))
}

struct Registry {
    /// Each plugin connection's providers, with its plugin name.
    plugins: BTreeMap<u64, (String, Vec<Value>)>,
    /// Each plugin connection's settings people's copies of it take, by name.
    inherits: BTreeMap<u64, (String, Map<String, Value>)>,
}

fn registry() -> &'static Mutex<Registry> {
    static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        Mutex::new(Registry {
            plugins: BTreeMap::new(),
            inherits: BTreeMap::new(),
        })
    })
}

/// The settings a provider says each person's copy of its plugin takes from
/// this one's (`inherit`): at most 8, each a lowercase word naming a string of
/// up to 256 characters, a number, or a boolean. Public values only: they are
/// written into people's configs.
fn inherit(provider: &Value) -> Result<Map<String, Value>> {
    let Some(inherit) = provider.get("inherit").filter(|value| !value.is_null()) else {
        return Ok(Map::new());
    };
    let table = inherit
        .as_object()
        .context("provider inherit: a table of settings")?;
    ensure!(table.len() <= 8, "provider inherit: at most 8 settings");
    for (key, value) in table {
        word(&json!({"key": key}), "key").context("provider inherit: a setting's name")?;
        ensure!(
            !["enabled", "command"].contains(&key.as_str()),
            "provider inherit: {key} is the admin's to set"
        );
        ensure!(
            match value {
                Value::String(text) =>
                    text.chars().count() <= 256 && !text.chars().any(char::is_control),
                Value::Number(_) | Value::Bool(_) => true,
                _ => false,
            },
            "provider inherit {key}: text of up to 256 characters, a number, or a boolean"
        );
    }
    Ok(table.clone())
}

/// `provider_inherits {}`: each plugin's settings its copy for a person
/// takes, `{plugins: {PLUGIN: {KEY: VALUE}}}`, which `people add` and
/// `update` write into their config.
pub(crate) fn inherits() -> vendetta_protocol::rpc::plugins::Inherits {
    let registry = registry().lock().unwrap();
    let mut plugins: BTreeMap<String, Map<String, Value>> = BTreeMap::new();
    for (plugin, table) in registry.inherits.values() {
        plugins
            .entry(plugin.clone())
            .or_default()
            .extend(table.clone());
    }
    vendetta_protocol::rpc::plugins::Inherits { plugins }
}

/// A plugin's providers, replacing what it declared before.
pub(crate) fn set(connection: u64, plugin: &str, providers: &Value) -> Result<()> {
    let listed = providers.as_array().context("providers is a list")?;
    let mut inherited = Map::new();
    for provider in listed {
        inherited.extend(inherit(provider)?);
    }
    let providers = listed.iter().map(validate).collect::<Result<Vec<_>>>()?;
    ensure!(
        providers.len() <= MAX_PER_PLUGIN,
        "A plugin declares at most {MAX_PER_PLUGIN} providers"
    );
    let ids: Vec<&str> = providers
        .iter()
        .filter_map(|provider| provider["id"].as_str())
        .collect();
    let mut sorted = ids.clone();
    sorted.sort_unstable();
    sorted.dedup();
    ensure!(sorted.len() == ids.len(), "Provider ids repeat");
    let mut registry = registry().lock().unwrap();
    for (other, (_, theirs)) in &registry.plugins {
        if *other == connection {
            continue;
        }
        for provider in theirs {
            let id = provider["id"].as_str().unwrap_or_default();
            ensure!(
                !ids.contains(&id),
                "provider_taken: another plugin declares {id}"
            );
        }
    }
    if inherited.is_empty() {
        registry.inherits.remove(&connection);
    } else {
        registry
            .inherits
            .insert(connection, (plugin.to_owned(), inherited));
    }
    if providers.is_empty() {
        registry.plugins.remove(&connection);
    } else {
        registry
            .plugins
            .insert(connection, (plugin.to_owned(), providers));
    }
    Ok(())
}

/// A plugin's connection ended: its providers go.
pub(crate) fn forget(connection: u64) -> bool {
    let mut registry = registry().lock().unwrap();
    registry.inherits.remove(&connection);
    registry.plugins.remove(&connection).is_some()
}

/// The plugins' providers that serve a git host, by id.
pub(crate) fn git_hosts() -> Vec<(String, Vec<String>)> {
    registry()
        .lock()
        .unwrap()
        .plugins
        .values()
        .flat_map(|(_, providers)| providers.iter())
        .filter_map(|provider| {
            let hosts: Vec<String> = provider["offers"]
                .as_array()?
                .iter()
                .filter(|offer| offer["kind"] == "git_host")
                .flat_map(|offer| offer["hosts"].as_array().cloned().unwrap_or_default())
                .filter_map(|host| host.as_str().map(str::to_owned))
                .collect();
            let id = provider["id"].as_str()?.to_owned();
            (!hosts.is_empty()).then_some((id, hosts))
        })
        .collect()
}

/// This user's sandboxes, by name, with their folders.
pub(crate) fn sandboxes() -> Vec<(String, PathBuf)> {
    let state = vendetta_protocol::state_directory();
    let settings = match crate::people::sandboxes::link::links() {
        Some(links) => links.settings(),
        None => crate::people::sandboxes::settings(None),
    };
    let Ok(settings) = settings else {
        return Vec::new();
    };
    settings
        .projects
        .keys()
        .filter_map(|name| {
            crate::people::sandboxes::Sandbox::new(&settings, name, &state)
                .ok()
                // An attached sandbox gets its box's proxies.
                .filter(|sandbox| !sandbox.attached)
                .map(|sandbox| (name.clone(), sandbox.directory))
        })
        .collect()
}

/// The folders a git-host provider serves: this person's host, and each of
/// their sandboxes, as `{dir, inside, uid}`.
pub(crate) fn targets(
    provider: &str,
    state: &Path,
    sandboxes: &[(String, PathBuf)],
) -> vendetta_protocol::rpc::plugins::Targets {
    use vendetta_protocol::rpc::plugins::{ProviderTarget, Targets};
    // SAFETY: getuid has no failure mode.
    let uid = unsafe { libc::getuid() };
    let host = state.join("providers").join(provider);
    let mut targets = vec![ProviderTarget {
        id: "host".into(),
        dir: host.clone(),
        inside: host,
        uid,
    }];
    for (name, directory) in sandboxes {
        targets.push(ProviderTarget {
            id: format!("sandbox:{name}"),
            dir: directory.join("providers").join(provider),
            inside: Path::new(LINK).join(provider),
            uid,
        });
    }
    Targets { targets }
}

/// The include a folder of providers gets: one `include.path` per git-host
/// provider, at `inside` (its path as git there sees it).
pub(super) fn includes(providers: &[String], inside: &Path) -> String {
    let mut out = String::from("# Vendetta: git through your connected providers.\n");
    for provider in providers {
        out.push_str(&format!(
            "[include]\n\tpath = \"{}\"\n",
            inside.join(provider).join(GITCONFIG).display()
        ));
    }
    out
}

/// The owner's git identity, as this host's git config has it: what a
/// sandbox's commits are made as unless its agent sets another. A person's
/// is not the admin's, so theirs is none.
fn identity() -> Option<(String, String)> {
    if crate::people::person::is_person() {
        return None;
    }
    let read = |key: &str| {
        let output = std::process::Command::new("git")
            .args(["config", "--global", "--get", key])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output()
            .ok()?;
        let value = String::from_utf8(output.stdout).ok()?.trim().to_owned();
        (output.status.success() && !value.is_empty() && !value.contains(['\n', '\0']))
            .then_some(value)
    };
    Some((read("user.name")?, read("user.email")?))
}

/// A sandbox's `[user]`: the owner's identity, quoted for git.
fn user_section(identity: Option<&(String, String)>) -> String {
    let Some((name, email)) = identity else {
        return String::new();
    };
    let quoted = |value: &str| value.replace('\\', "\\\\").replace('"', "\\\"");
    format!(
        "[user]\n\tname = \"{}\"\n\temail = \"{}\"\n",
        quoted(name),
        quoted(email)
    )
}

/// Writes the root gitconfig of a providers folder, private, replacing it;
/// a sandbox's also says who its commits are by.
pub(super) fn write_includes(
    folder: &Path,
    providers: &[String],
    inside: &Path,
    user: &str,
) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(folder)?;
    std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700))?;
    let text = includes(providers, inside) + user;
    let path = folder.join(GITCONFIG);
    if std::fs::read_to_string(&path).is_ok_and(|current| current == text) {
        return Ok(());
    }
    let temporary = folder.join(".gitconfig.tmp");
    std::fs::write(&temporary, text)?;
    std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600))?;
    std::fs::rename(temporary, path)?;
    Ok(())
}

/// Why git's global config is not this worker's to add to, or `None` when it
/// is: `GIT_CONFIG_GLOBAL` names one, or the state folder is `HOME`'s own. A
/// worker with a state folder elsewhere (a test's, an instance's) shares
/// `HOME` with the user's, whose `~/.gitconfig` it must leave alone.
fn not_own_global_config(
    state: &Path,
    home: Option<&std::ffi::OsStr>,
    named: Option<&std::ffi::OsStr>,
) -> Option<String> {
    let own = home.map(|home| Path::new(home).join(".local/state/vendetta"));
    if named.is_some_and(|named| !named.is_empty()) || own.as_deref() == Some(state) {
        return None;
    }
    Some(format!(
        "the state folder {} is not {}, and GIT_CONFIG_GLOBAL is unset",
        state.display(),
        own.map_or_else(|| "$HOME's".to_owned(), |own| own.display().to_string())
    ))
}

/// Whether `git config --show-scope --get-all include.path` lists `include`
/// in the global scope: `~/.gitconfig`, `$XDG_CONFIG_HOME/git/config`, or
/// `GIT_CONFIG_GLOBAL`'s file. `--global` reads only `~/.gitconfig` while it
/// exists.
fn included_globally(listed: &str, include: &str) -> bool {
    listed
        .lines()
        .any(|line| line.split_once('\t') == Some(("global", include)))
}

/// This user's git includes the providers' root gitconfig, once, while any
/// provider serves a git host; git skips an include whose file is missing.
pub(super) fn include_in_git(state: &Path) -> Result<()> {
    // A person has no git on the host: the global config is the admin's.
    if crate::people::person::is_person() {
        return Ok(());
    }
    let include = state.join("providers").join(GITCONFIG);
    let include = include.to_str().context("The state folder is not UTF-8")?;
    let listed = std::process::Command::new("git")
        .args(["config", "--show-scope", "--get-all", "include.path"])
        .current_dir("/")
        .stdin(std::process::Stdio::null())
        .output()
        .context("Run git config")?;
    if included_globally(&String::from_utf8_lossy(&listed.stdout), include) {
        return Ok(());
    }
    // git reads the process's own variables, never the isolated ones.
    if let Some(reason) = not_own_global_config(
        state,
        std::env::var_os("HOME").as_deref(),
        std::env::var_os("GIT_CONFIG_GLOBAL").as_deref(),
    ) {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            eprintln!(
                "Providers' git include: not added to your global git config: {reason}. \
                 Your git reaches connected providers once it includes {include}."
            )
        });
        return Ok(());
    }
    let added = std::process::Command::new("git")
        .args(["config", "--global", "--add", "include.path", include])
        .stdin(std::process::Stdio::null())
        .output()
        .context("Run git config")?;
    ensure!(
        added.status.success(),
        "git config failed: {}",
        String::from_utf8_lossy(&added.stderr).trim()
    );
    Ok(())
}

/// Keeps the git plumbing in step with the git-host providers: the host's
/// root gitconfig, and each sandbox's.
pub(crate) fn plumb(state: &Path, sandboxes: &[(String, PathBuf)]) {
    let ids: Vec<String> = git_hosts().into_iter().map(|(id, _)| id).collect();
    let host = state.join("providers");
    let mut result = Ok(());
    if !ids.is_empty() || host.exists() {
        result = write_includes(&host, &ids, &host, "");
        if result.is_ok() && !ids.is_empty() {
            result = include_in_git(state);
        }
    }
    // Every sandbox's, providers or none: it carries the owner's identity.
    let user = user_section(identity().as_ref());
    for (_, directory) in sandboxes {
        let folder = directory.join("providers");
        if directory.is_dir() {
            result = result.and(write_includes(&folder, &ids, Path::new(MOUNT), &user));
        }
    }
    if let Err(error) = result {
        eprintln!("Providers' git plumbing: {error:#}");
    }
}

/// Builds the worker's own UI again and publishes what changed: whether
/// anything did, for the `ui` event.
pub(crate) fn republish() -> Result<bool> {
    // One at a time: each publishes all of the worker's own UI, so a slower
    // one never puts back what a newer one replaced.
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap();
    let (mut contributions, mut pages) = (Vec::new(), Vec::new());
    if let Some((contribution, page)) = vendetta_secrets::page::published() {
        contributions.push(contribution);
        pages.push(page);
    }
    // Claude Login: where each target's login comes from.
    if let Some((contribution, page)) = crate::claude_login::published() {
        contributions.push(contribution);
        pages.push(page);
    }
    // Plugins installed from a Git repository, and the public index's.
    if let Some((contribution, page)) = crate::plugins::install::page::published() {
        contributions.push(contribution);
        pages.push(page);
    }
    // Workflows: installed, waiting for the owner, what applies, the index's.
    if let Some((contribution, page)) = crate::workflows::page::published() {
        contributions.push(contribution);
        pages.push(page);
    }
    // The MCP gateway's pages, while the tools plugin has reported.
    let tools = crate::tools::page::contributions();
    let on_demand = if tools.is_empty() {
        Value::Null
    } else {
        json!([crate::tools::page::PREFIX])
    };
    contributions.extend(tools);
    pages.extend(crate::tools::page::pages());
    vendetta_plugins::ui::publish_worker(&Value::Array(contributions), &on_demand, &pages)
}

/// Keeps the worker's own UI current: built again every couple of seconds,
/// and a `ui` event only when it changed.
pub(crate) fn start(publish: Box<dyn Fn(&vendetta_protocol::Event) + Send + Sync>) {
    let _ = std::thread::Builder::new()
        .name("connections".into())
        .spawn(move || {
            loop {
                match republish() {
                    Ok(true) => publish(&vendetta_protocol::Event::Ui {
                        plugin: vendetta_plugins::ui::WORKER.to_owned(),
                    }),
                    Ok(false) => {}
                    Err(error) => eprintln!("The worker's own UI: {error:#}"),
                }
                std::thread::sleep(TICK);
            }
        });
}

/// A person's own connections as the admin may see them: each plugin's
/// `provider` node's name, icon, and state only, never a flow or an action.
pub(super) fn summaries() -> Vec<Value> {
    vendetta_plugins::ui::connected_providers()
        .into_iter()
        .filter_map(|(id, node)| {
            checked_summary(&json!({
                "id": id, "name": node["name"], "icon": node["icon"],
                "state": {"status": node["state"]["status"], "account": node["state"]["account"]},
            }))
        })
        .collect()
}

/// A summary from another person's worker, checked as untrusted input:
/// `{id, name, icon, origin: "own", state: {status, account?}, actions: []}`.
pub(super) fn checked_summary(value: &Value) -> Option<Value> {
    let id = value["id"].as_str().filter(|id| valid_id(id))?;
    let name = text(value, "name", 40, true).ok()??;
    let icon = &value["icon"];
    let icon = if let Some(symbol) = icon["symbol"].as_str() {
        json!({"symbol": if SYMBOLS.contains(&symbol) { symbol } else { "box" }})
    } else if let Some(image) = icon["image"].as_str() {
        (image.len() <= MAX_IMAGE
            && (image.starts_with("data:image/png;base64,")
                || image.starts_with("data:image/svg+xml;base64,")))
        .then(|| json!({"image": image}))?
    } else {
        json!({"symbol": "box"})
    };
    let mut state = Map::new();
    state.insert(
        "status".into(),
        json!(word(&value["state"], "status").ok()?),
    );
    if let Some(account) = text(&value["state"], "account", 64, false).ok()? {
        state.insert("account".into(), json!(account));
    }
    Some(
        json!({"id": id, "name": name, "icon": icon, "origin": "own",
        "state": state, "actions": []}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_users_own_worker_adds_to_their_global_git_config() {
        let home = Some(std::ffi::OsStr::new("/home/me"));
        let own = Path::new("/home/me/.local/state/vendetta");
        let test = Path::new("/tmp/vt-x/state/vendetta");
        assert_eq!(not_own_global_config(own, home, None), None);
        assert_eq!(
            not_own_global_config(test, home, None).as_deref(),
            Some(
                "the state folder /tmp/vt-x/state/vendetta is not \
                 /home/me/.local/state/vendetta, and GIT_CONFIG_GLOBAL is unset"
            )
        );
        assert!(not_own_global_config(test, home, Some(std::ffi::OsStr::new(""))).is_some());
        let named = Some(std::ffi::OsStr::new("/tmp/vt-x/global.gitconfig"));
        assert_eq!(not_own_global_config(test, home, named), None);
        assert!(not_own_global_config(own, None, None).is_some());
    }

    #[test]
    fn the_include_counts_in_any_global_file_alone() {
        let include = "/home/me/.local/state/vendetta/providers/gitconfig";
        let listed = format!("command\t{include}\nlocal\t{include}\nglobal\t/other/gitconfig\n");
        assert!(!included_globally(&listed, include));
        assert!(included_globally(
            &format!("{listed}global\t{include}\n"),
            include
        ));
    }

    #[test]
    fn a_sandboxes_commits_are_the_owners_quoted_for_git() {
        assert_eq!(user_section(None), "");
        let owner = ("Ann \"A\" Lee".to_owned(), "ann@example.com".to_owned());
        assert_eq!(
            user_section(Some(&owner)),
            "[user]\n\tname = \"Ann \\\"A\\\" Lee\"\n\temail = \"ann@example.com\"\n"
        );
    }

    #[test]
    fn declarations_keep_git_hosts_and_settings_only() {
        let declared = json!({"id": "github", "name": "GitHub", "secret": "never kept",
            "offers": [{"kind": "git_host", "hosts": ["github.com"], "extra": 1}],
            "inherit": {"host": "github.com"}});
        assert_eq!(
            validate(&declared).unwrap(),
            json!({"id": "github", "offers": [{"kind": "git_host", "hosts": ["github.com"]}]})
        );
        for bad in [
            json!({"id": "GitHub"}),
            json!({"id": "github", "offers": [{"kind": "project_source"}]}),
            json!({"id": "github", "offers": [{"kind": "git_host", "hosts": ["Not A Host"]}]}),
        ] {
            assert!(validate(&bad).is_err(), "{bad}");
        }
        let (owner, other) = (9001, 9002);
        set(owner, "github", &json!([declared])).unwrap();
        let taken = set(other, "other", &json!([{"id": "github"}])).unwrap_err();
        assert!(taken.to_string().contains("provider_taken"), "{taken}");
        assert!(git_hosts().iter().any(|(id, _)| id == "github"));
        assert_eq!(inherits().plugins["github"]["host"], json!("github.com"));
        assert!(forget(owner));
        assert!(git_hosts().iter().all(|(id, _)| id != "github"));
    }

    #[test]
    fn includes_name_each_git_host_provider_where_git_sees_it() {
        let text = includes(&["github".into(), "gitlab".into()], Path::new(MOUNT));
        assert!(
            text.contains("[include]\n\tpath = \"/run/vendetta-providers/github/gitconfig\"\n")
        );
        assert!(text.contains("/run/vendetta-providers/gitlab/gitconfig"));
    }

    #[test]
    fn summaries_keep_name_icon_and_state_only() {
        let summary = checked_summary(&json!({"id": "github", "name": "GitHub",
            "icon": {"symbol": "rocket"},
            "state": {"status": "connecting", "account": "octo",
                "flow": {"kind": "device_code", "code": "ABCD"}, "detail": "x"},
            "actions": [{"id": "cancel"}]}))
        .unwrap();
        assert_eq!(
            summary,
            json!({"id": "github", "name": "GitHub", "icon": {"symbol": "box"}, "origin": "own",
                "state": {"status": "connecting", "account": "octo"}, "actions": []})
        );
        for bad in [
            json!({"id": "GitHub", "name": "x", "state": {"status": "ok"}}),
            json!({"id": "x", "name": "x", "state": {"status": "Connected!"}}),
            json!({"id": "x", "name": "x", "icon": {"image": "data:text/html;base64,AA"},
                "state": {"status": "ok"}}),
        ] {
            assert!(checked_summary(&bad).is_none(), "{bad}");
        }
    }
}

/// `vendetta providers`: what this person can connect or is given, and
/// connecting, from a terminal or an agent alike, through the plugins' UI.
#[derive(clap::Subcommand)]
pub(crate) enum Command {
    /// Every provider and its state.
    List {
        #[arg(long)]
        json: bool,
    },
    /// Connect a provider: prints its code and address, or reads its secret
    /// from standard input, then waits until it is connected.
    Connect {
        id: String,
        /// Print the code and address, and return without waiting.
        #[arg(long)]
        no_wait: bool,
    },
    /// Forget a provider's credential here.
    Disconnect { id: String },
    /// End a connect that is under way.
    Cancel { id: String },
    /// A project source's items, such as repositories, with an optional search.
    Items {
        id: String,
        #[arg(long)]
        query: Option<String>,
        #[arg(long)]
        json: bool,
    },
}

fn worker() -> Result<vendetta_protocol::Client> {
    vendetta_protocol::Client::connect(&vendetta_protocol::socket_path()?, "providers")
        .context("The worker is not running: vendetta notify start")
}

/// A `connections` contribution's provider node, where it lives.
struct Found {
    id: String,
    plugin: String,
    page: String,
    node: String,
    provider: Value,
}

fn contributions(client: &vendetta_protocol::Client, slot: &str) -> Result<Vec<Value>> {
    Ok(client.call("ui_contributions", json!({}))?["contributions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|contribution| contribution["slot"] == slot)
        .cloned()
        .collect())
}

/// Every provider node of the `connections` slot, by contribution.
fn providers(client: &vendetta_protocol::Client) -> Result<Vec<Found>> {
    let mut found = Vec::new();
    for contribution in contributions(client, "connections")? {
        let (Some(id), Some(plugin), Some(page)) = (
            contribution["id"].as_str(),
            contribution["plugin"].as_str(),
            contribution["on"]["page"].as_str(),
        ) else {
            continue;
        };
        let Ok(read) = client.call("ui_page", json!({"plugin": plugin, "page": page})) else {
            continue;
        };
        let nodes = read["nodes"].as_object().cloned().unwrap_or_default();
        let root = read["root"].as_str().unwrap_or_default();
        let key = if nodes
            .get(root)
            .is_some_and(|node| node["kind"] == "provider")
        {
            Some(root.to_owned())
        } else {
            nodes
                .iter()
                .find(|(_, node)| node["kind"] == "provider")
                .map(|(key, _)| key.clone())
        };
        if let Some(key) = key {
            found.push(Found {
                id: id.to_owned(),
                plugin: plugin.to_owned(),
                page: page.to_owned(),
                provider: nodes[&key].clone(),
                node: key,
            });
        }
    }
    Ok(found)
}

fn find(client: &vendetta_protocol::Client, id: &str) -> Result<Found> {
    providers(client)?
        .into_iter()
        .find(|found| found.id == id)
        .with_context(|| format!("No provider {id}: vendetta providers lists them"))
}

/// Runs one of a provider node's actions by its id.
fn call(
    client: &vendetta_protocol::Client,
    id: &str,
    action: &str,
    context: Value,
) -> Result<Value> {
    let found = find(client, id)?;
    let item = found.provider["actions"]
        .as_array()
        .into_iter()
        .flatten()
        .position(|candidate| candidate["id"] == action)
        .with_context(|| format!("{id} offers no {action} now"))?;
    client.call_timeout(
        "ui_call",
        json!({"plugin": found.plugin, "page": found.page, "node": found.node,
            "item": item, "context": context}),
        CALL_TIME,
    )
}

/// One line for a provider: name, id, status, and what it says.
pub(super) fn describe(id: &str, provider: &Value) -> String {
    let state = &provider["state"];
    let mut line = format!(
        "{} ({id})  {}",
        provider["name"].as_str().unwrap_or_default(),
        state["status"]
            .as_str()
            .unwrap_or_default()
            .replace('_', " ")
    );
    if let Some(account) = state["account"].as_str() {
        line.push_str(&format!(" as {account}"));
    }
    if let Some(detail) = state["detail"].as_str() {
        line.push_str(&format!(" — {detail}"));
    }
    let actions: Vec<&str> = provider["actions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|action| action["id"].as_str())
        .collect();
    if !actions.is_empty() {
        line.push_str(&format!("  [{}]", actions.join(", ")));
    }
    line
}

pub(crate) fn command(command: Command) -> Result<()> {
    let client = worker()?;
    match command {
        Command::List { json } => {
            let providers = providers(&client)?;
            if json {
                let listed: Vec<Value> = providers
                    .iter()
                    .map(|found| {
                        json!({"id": found.id, "plugin": found.plugin, "provider": found.provider})
                    })
                    .collect();
                println!("{}", serde_json::to_string_pretty(&listed)?);
                return Ok(());
            }
            if providers.is_empty() {
                println!("No providers: a plugin such as [plugins.github] declares one.");
            }
            for found in providers {
                println!("{}", describe(&found.id, &found.provider));
            }
            Ok(())
        }
        Command::Connect { id, no_wait } => connect(&client, &id, no_wait),
        Command::Disconnect { id } => {
            call(&client, &id, "disconnect", json!({}))?;
            println!("{}", describe(&id, &find(&client, &id)?.provider));
            Ok(())
        }
        Command::Cancel { id } => {
            call(&client, &id, "cancel", json!({}))?;
            println!("{}", describe(&id, &find(&client, &id)?.provider));
            Ok(())
        }
        Command::Items { id, query, json } => {
            // The source of that id, else the one its connection's plugin offers.
            let sources = contributions(&client, "new_project")?;
            let plugin = providers(&client)?
                .into_iter()
                .find(|found| found.id == id)
                .map(|found| found.plugin);
            let source = sources
                .iter()
                .find(|source| source["id"] == id.as_str())
                .or_else(|| {
                    sources.iter().find(|source| {
                        plugin
                            .as_deref()
                            .is_some_and(|plugin| source["plugin"] == plugin)
                    })
                })
                .with_context(|| format!("{id} offers no project source now"))?;
            let mut context = json!({});
            if let Some(query) = query {
                context["query"] = json!(query);
            }
            let items = client.call_timeout(
                "ui_call",
                json!({"plugin": source["plugin"], "node": source["id"], "context": context}),
                CALL_TIME,
            )?;
            if json {
                println!("{}", serde_json::to_string_pretty(&items)?);
                return Ok(());
            }
            for item in items["items"].as_array().into_iter().flatten() {
                println!(
                    "{}{}  {}",
                    item["title"].as_str().unwrap_or_default(),
                    if item["private"] == true {
                        " (private)"
                    } else {
                        ""
                    },
                    item["clone_url"].as_str().unwrap_or_default()
                );
            }
            Ok(())
        }
    }
}

fn connect(client: &vendetta_protocol::Client, id: &str, no_wait: bool) -> Result<()> {
    call(client, id, "connect", json!({}))?;
    let started = std::time::Instant::now();
    let mut shown = false;
    loop {
        let provider = find(client, id)?.provider;
        let state = &provider["state"];
        match state["status"].as_str() {
            Some("connected") => {
                println!("{}", describe(id, &provider));
                return Ok(());
            }
            Some("connecting") => {}
            _ if shown || started.elapsed() > Duration::from_secs(10) => {
                bail!("Not connected: {}", describe(id, &provider));
            }
            _ => {}
        }
        let flow = &state["flow"];
        if !shown && flow.is_object() {
            shown = true;
            match flow["kind"].as_str() {
                Some("device_code") => println!(
                    "Open {} and enter the code {}",
                    flow["url"].as_str().unwrap_or_default(),
                    flow["code"].as_str().unwrap_or_default()
                ),
                Some("open_url") => {
                    println!("Open {}", flow["url"].as_str().unwrap_or_default())
                }
                Some("secret") => {
                    eprintln!(
                        "{} (read from standard input, never shown):",
                        flow["label"].as_str().unwrap_or("Secret")
                    );
                    let mut secret = String::new();
                    std::io::stdin().read_line(&mut secret)?;
                    let secret = secret.trim_end_matches(['\r', '\n']).to_owned();
                    call(client, id, "submit", json!({"secret": secret}))?;
                }
                other => bail!("This vendetta cannot drive a {other:?} flow; use the apps"),
            }
            if no_wait {
                return Ok(());
            }
        }
        if flow["expires_ms"]
            .as_u64()
            .is_some_and(|expires| expires < now_ms())
        {
            bail!("The code expired: run vendetta providers connect {id} again");
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

use vendetta_protocol::now_ms;
