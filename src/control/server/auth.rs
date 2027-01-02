//! Caller identity, supervised plugin role checks, and secrets caller
//! and filler authorization.

use crate::control::methods::Control;

use anyhow::{Result, ensure};
use serde_json::{Value, json};
use vendetta_agents::agents::owner::Refusal;
use vendetta_plugins::Supervision;
use vendetta_protocol::{Caller, CallerKind};
/// Who calls on a connection: the kernel's peer, checked against the
/// worker's registrations on every privileged call, or on a coordinator's
/// relayed channel its plugin, served here with that plugin's rights.
#[derive(Clone)]
pub(super) struct Peer {
    pub(super) pid: u32,
    /// The peer process's start, read once as it connected: whether it is a
    /// supervised plugin is looked up by both on every privileged call, so a
    /// recycled pid is never trusted, with no `/proc` read per call.
    pub(super) start: String,
    pub(super) relayed: Option<vendetta_plugins::Supervised>,
    pub(super) supervision: Supervision,
    /// The sandbox's reporter, in this worker's process: only a test runs one here.
    #[cfg(test)]
    pub(super) reporter: bool,
}

impl Peer {
    pub(super) fn supervised(&self) -> Option<vendetta_plugins::Supervised> {
        match &self.relayed {
            Some(relayed) => Some(relayed.clone()),
            None => self.supervision.supervised_as(self.pid, &self.start),
        }
    }

    pub(super) fn plugin(&self) -> Option<String> {
        self.supervised().map(|(name, _)| name)
    }

    /// A relayed plugin never serves a harness.
    pub(super) fn harness_plugin(&self) -> Option<(String, String)> {
        match self.relayed {
            Some(_) => None,
            None => self.supervision.harness_plugin_as(self.pid, &self.start),
        }
    }

    /// Refuses `method` unless the peer is a supervised plugin whose
    /// manifest grants it the role `has` reads (docs/plugins.md, "Roles").
    pub(super) fn role(
        &self,
        method: &str,
        role: &str,
        has: fn(&vendetta_plugins::Manifest) -> bool,
    ) -> Result<()> {
        ensure!(
            self.supervised()
                .is_some_and(|(_, manifest)| has(&manifest)),
            "{method} is only available to the supervised plugin that {role}"
        );
        Ok(())
    }
}

/// Whether the caller is told of the owner's group chats: the owner, a plugin that relays their
/// decisions, as their app does, one that delivers alerts, and the coordinator for its own of
/// these.
pub(super) fn hears_groups(peer: &Peer, control: &Control) -> bool {
    if let Some((_, manifest)) = peer.supervised() {
        return manifest.delivers_alerts || manifest.approves_secrets;
    }
    if control.tells_coordinator() {
        return true;
    }
    let owner = !control.is_coordinator_link()
        && !control.is_sandbox_link()
        && control.require_owner("alerts").is_ok();
    if !owner {
        // The call itself is answered, only with less.
        control.take_starting();
    }
    owner
}

/// Refuses what no other worker asks over the coordinator's link, whose
/// calls run as the owner's here: a secret of this worker's to any, and to
/// all but the owner's workers its open requests' cards ([`cards`]) and what
/// names a worker (`Reach::At`), such as its hosts. The coordinator refuses
/// them too.
pub(super) fn refuse_linked(control: &Control, method: &str) -> Result<()> {
    if !control.is_coordinator_link() {
        return Ok(());
    }
    ensure!(
        cards(method) || !vendetta_secrets::methods::serves(method),
        "owner_only: {method} is not served over the coordinator's link"
    );
    if cards(method)
        || vendetta_protocol::reach::reach(method) == Some(vendetta_protocol::reach::Reach::At)
    {
        control.require_linked_owner(method)?;
    }
    Ok(())
}

/// Refuses the message log and the owner's calls to their groups to every plugin but this worker's
/// own app. The coordinator's reads the copies there, not this log through its relay; only what
/// others share with this person it reads here, as no copy has that.
pub(super) fn refuse_log(peer: &Peer, method: &str, params: &serde_json::Value) -> Result<()> {
    use vendetta_protocol::rpc::{
        chat_log::log_person, group_chats::OWNERS, group_people::PERSONS,
    };
    let of_people = || match method {
        "chat_log" => params["people"] == true,
        _ => params["worker"].as_str().and_then(log_person).is_some(),
    };
    let app = |plugin: String| {
        plugin == "app" || plugin == crate::worker::relay::name("app") && of_people()
    };
    let may = match method {
        _ if method.starts_with("chat_log") => peer.plugin().is_none_or(app),
        _ if OWNERS.contains(&method) || PERSONS.contains(&method) => {
            peer.plugin().is_none_or(|plugin| plugin == "app")
        }
        _ => true,
    };
    ensure!(may, "owner_only: {method} is for the owner and their app");
    Ok(())
}

/// Whether `method` lists or decides open secret requests, which one of the
/// owner's workers does for another's.
pub(super) fn cards(method: &str) -> bool {
    use vendetta_protocol::secrets::{SECRET_DECIDE, SECRET_REQUESTS};
    [SECRET_REQUESTS, SECRET_DECIDE].contains(&method)
}

/// A live supervised peer as secrets' caller: its name, whether it
/// holds `approves_secrets`, and whether it is also the app plugin
/// (`serves_apps`), which alone changes the policy.
pub(super) fn secrets_plugin(peer: &Peer) -> Option<vendetta_secrets::Who> {
    peer.supervised()
        .map(|(name, manifest)| vendetta_secrets::Who::Plugin {
            name,
            approves: manifest.approves_secrets,
            apps: manifest.approves_secrets && manifest.serves_apps,
        })
}

/// A listed agent as secrets' caller.
pub(crate) fn agent_ref(agent: &Value) -> vendetta_protocol::secrets::AgentRef {
    let text = |name: &str| {
        agent[name]
            .as_str()
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    vendetta_protocol::secrets::AgentRef {
        conversation_key: text("conversation_key")
            .or_else(|| text("process_key"))
            .unwrap_or_default(),
        title: text("title"),
        provider: text("provider"),
        project: text("project"),
        sandbox: None,
        person: None,
        worker: None,
    }
}

/// The running agent of this worker's with `process_key`, which a caller
/// token names: its process's pid and start time are in the key, so a
/// token ends with its process.
pub(super) fn live_agent(
    control: &mut Control,
    process_key: &str,
) -> Option<vendetta_protocol::secrets::AgentRef> {
    let listing = control.call("list_agents", json!({})).ok()?;
    listing["agents"]
        .as_array()?
        .iter()
        .find(|agent| agent["process_key"].as_str() == Some(process_key))
        .map(agent_ref)
}

/// The running agent a caller token's key names, and the tools target it
/// runs in: this worker's own (`agents`), or a sandbox's of the admin's
/// (`sandbox:NAME`), while its link lists it.
pub(crate) fn caller_agent(
    control: &mut Control,
    key: &str,
) -> Option<(String, vendetta_protocol::secrets::AgentRef)> {
    if vendetta_protocol::sandbox_identity(key).is_some() {
        return vendetta_people::people::sandboxes::secrets::caller(key)
            .map(|(sandbox, agent)| (vendetta_protocol::sandbox_target(&sandbox), agent));
    }
    live_agent(control, key)
        .map(|agent| (vendetta_people::claude_proxy::HOST_TOOLS.to_owned(), agent))
}

/// `tools_caller`: a gateway session on `target`'s socket goes on only for a
/// caller token naming a running agent of that very target, so a host agent's
/// token opens no sandbox's socket, and no sandbox's agent the host's.
pub(crate) fn tools_caller(control: &mut Control, token: &str, target: &str) -> anyhow::Result<()> {
    let named = vendetta_people::secrets::worker()
        .caller_process(token)
        .and_then(|key| caller_agent(control, &key))
        .is_some_and(|(place, _)| place == target);
    anyhow::ensure!(
        named,
        "secrets_denied: the caller token names no running agent of {target}"
    );
    Ok(())
}

/// Whether process `pid` runs in a filler `[secrets] fillers` names: on
/// Linux the systemd user unit its cgroup names (`brave-mcp.service`); on
/// macOS a launchd job of this user's by its label: the job's own process or
/// one it started, as a unit holds every process it starts.
pub(super) fn filler_process(secrets: &vendetta_secrets::Secrets, pid: u32) -> bool {
    if cfg!(target_os = "macos") {
        return secrets.fillers().iter().any(|label| {
            launchd_job_pid(label)
                .is_some_and(|job| vendetta_protocol_rt::process::descendant(pid, job))
        });
    }
    systemd_unit(pid).is_some_and(|unit| secrets.filler(&unit))
}

/// The systemd unit a process runs in, from its cgroup (`brave-mcp.service`).
pub(super) fn systemd_unit(pid: u32) -> Option<String> {
    let cgroup = std::fs::read_to_string(format!("/proc/{pid}/cgroup")).ok()?;
    let path = cgroup.lines().find_map(|line| line.strip_prefix("0::"))?;
    path.rsplit('/')
        .find(|part| part.ends_with(".service"))
        .map(str::to_owned)
}

/// The running process of this user's launchd job `label`, from `launchctl
/// print gui/UID/LABEL`, bounded.
pub(super) fn launchd_job_pid(label: &str) -> Option<u32> {
    use std::io::Read;
    use std::time::{Duration, Instant};
    let valid = !label.is_empty()
        && label.len() <= 128
        && label
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    if !valid {
        return None;
    }
    let uid = vendetta_protocol_rt::process::uid();
    for domain in ["gui", "user"] {
        let mut child = vendetta_instance::command("launchctl")
            .arg("print")
            .arg(format!("{domain}/{uid}/{label}"))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .ok()?;
        let deadline = Instant::now() + Duration::from_secs(2);
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
        };
        if !status.is_some_and(|status| status.success()) {
            continue;
        }
        let mut text = String::new();
        let _ = child
            .stdout
            .take()?
            .take(256 * 1024)
            .read_to_string(&mut text);
        if let Some(pid) = launchd_pid(&text) {
            return Some(pid);
        }
    }
    None
}

/// The job's own `pid = N` in `launchctl print`'s output: at its top level,
/// one tab in, never a nested section's.
pub(super) fn launchd_pid(text: &str) -> Option<u32> {
    text.lines()
        .filter_map(|line| line.strip_prefix('\t'))
        .filter(|line| !line.starts_with(['\t', ' ']))
        .find_map(|line| line.strip_prefix("pid = "))
        .and_then(|pid| pid.trim().parse().ok())
        .filter(|pid| *pid > 1)
}

/// Who calls a `secret_*` method: a supervised plugin by its live manifest,
/// else the nearest agent, else the owner's terminal (never a plugin let
/// through as the owner), or why none; `worker_starting` while that is not known.
pub(super) fn secrets_caller(
    control: &mut Control,
    peer: &Peer,
    sandbox_link: bool,
) -> Result<Result<vendetta_secrets::Who, String>> {
    if sandbox_link {
        return Ok(Err("a sandbox's link does not serve secrets yet".into()));
    }
    if let Some(plugin) = secrets_plugin(peer) {
        return Ok(Ok(plugin));
    }
    let listed = super::ensure_listed();
    if let Some(agent) = control.calling_agent() {
        return Ok(Ok(vendetta_secrets::Who::Agent(agent_ref(&agent))));
    }
    let owner = control.terminal_owner_check();
    if let Err(why) = &owner {
        listed?;
        ensure!(*why != Refusal::Starting, "{why}");
    }
    Ok(owner
        .map(|()| vendetta_secrets::Who::Owner)
        .map_err(|why| why.to_string()))
}

/// Only the plugin that exposes (its manifest's `exposes`) reads its targets
/// and reports.
pub(super) fn expose_role(peer: &Peer, method: &str) -> Result<()> {
    peer.role(method, "exposes", |manifest| manifest.exposes)
}

/// Only the plugin that proxies (its manifest's `proxies`) reads its targets
/// and reports, and `shared-logins`, which lends to the fleet's targets beside
/// it: itself, or the coordinator asking on its holder's behalf.
pub(super) fn proxy_role(peer: &Peer, as_proxy: Option<&str>, method: &str) -> Result<()> {
    let logins = vendetta_base::proxies::LOGINS_PLUGIN;
    if as_proxy == Some(logins) || peer.plugin().is_some_and(|name| name == logins) {
        return Ok(());
    }
    peer.role(method, "proxies", |manifest| manifest.proxies)
}

/// Only the plugin that shares tools (`shares_tools`) reads its targets and
/// reports.
pub(super) fn tools_role(peer: &Peer, method: &str) -> Result<()> {
    peer.role(method, "shares_tools", |manifest| manifest.shares_tools)
}

/// Only the plugin that draws pictures (`draws_pictures`) reads its targets
/// and reports.
pub(super) fn pictures_role(peer: &Peer, method: &str) -> Result<()> {
    peer.role(method, "draws_pictures", |manifest| manifest.draws_pictures)
}

/// Only the plugin that proxies git (`proxies_git`) reads its targets and
/// reports.
pub(super) fn git_proxy_role(peer: &Peer, as_proxy: Option<&str>, method: &str) -> Result<()> {
    if as_proxy == Some(vendetta_base::proxies::GIT_PLUGIN) {
        return Ok(());
    }
    peer.role(method, "proxies_git", |manifest| manifest.proxies_git)
}

/// The first kind of caller a method allows that this peer is: a supervised
/// plugin, the owner or a plugin that speaks for them, the configured Master or one under it, then
/// anyone. The Master is looked up only when nothing before it matched; why
/// it could not be, when nothing matched, follows the refusal.
pub(super) fn service_caller(
    control: &mut Control,
    plugin: Option<String>,
    allowed: &[CallerKind],
) -> Result<Caller, String> {
    let caller = |kind, plugin| Caller {
        kind,
        plugin,
        on_behalf: None,
    };
    if allowed.contains(&CallerKind::Plugin) && plugin.is_some() {
        return Ok(caller(CallerKind::Plugin, plugin));
    }
    let mut why = String::new();
    if allowed.contains(&CallerKind::Owner) {
        match control.owner_check() {
            Ok(()) if control.decides_for_owner() => {
                return Ok(caller(CallerKind::Owner, None));
            }
            Ok(()) => why = ": owner_only: this plugin does not speak for the owner".into(),
            Err(why @ Refusal::Starting) => return Err(format!(": {why}")),
            Err(refusal) => why = format!(": owner_only: {refusal}"),
        }
    }
    if allowed.contains(&CallerKind::Master) {
        let project = control.master_project().unwrap_or_default();
        match control.caller_is_master(project) {
            Ok(true) => return Ok(caller(CallerKind::Master, None)),
            Ok(false) => {
                why = ": only the configured Master or a process it runs; same-user processes are not a security boundary".into();
            }
            Err(error) => why = format!(": {error:#}"),
        }
    }
    if allowed.contains(&CallerKind::Any) {
        return Ok(caller(CallerKind::Any, None));
    }
    Err(why)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn relayed(name: &str) -> Peer {
        let manifest = vendetta_plugins::shipped_manifest("app");
        Peer {
            pid: 1,
            start: String::new(),
            relayed: Some((name.into(), manifest.unwrap())),
            supervision: Supervision::default(),
            reporter: false,
        }
    }

    #[test]
    fn of_plugins_only_this_workers_app_has_its_groups() {
        use vendetta_protocol::rpc::{group_chats::OWNERS, group_people::PERSONS};
        for method in OWNERS.into_iter().chain(PERSONS) {
            assert!(refuse_log(&relayed("app"), method, &json!({})).is_ok());
            for other in ["coordinator-app", "telegram", "discord", "ntfy"] {
                let refused = refuse_log(&relayed(other), method, &json!({}));
                let refused = refused.expect_err(other).to_string();
                assert!(refused.starts_with("owner_only:"), "{method}: {refused}");
            }
        }
    }

    /// The coordinator's app has this worker's log from its copy there, and no other way.
    #[test]
    fn the_coordinators_app_reads_only_the_logs_of_people_here() {
        let app = relayed("coordinator-app");
        let methods = [
            "chat_log_chats",
            "chat_log_changes",
            "chat_log_page",
            "chat_log_row",
        ];
        for method in methods.into_iter().chain(["chat_log_file"]) {
            for own in [
                json!({}),
                json!({"worker": ""}),
                json!({"worker": "w1", "people": true}),
            ] {
                assert!(refuse_log(&app, method, &own).is_err(), "{method}");
            }
            let of_ana = json!({"worker": "person:ana"});
            assert!(refuse_log(&app, method, &of_ana).is_ok(), "{method}");
            for other in ["coordinator-ntfy", "ntfy"] {
                assert!(refuse_log(&relayed(other), method, &of_ana).is_err());
            }
        }
        assert!(refuse_log(&app, "chat_log", &json!({})).is_err());
        assert!(refuse_log(&app, "chat_log", &json!({"worker": "person:ana"})).is_err());
        assert!(refuse_log(&app, "chat_log", &json!({"people": true})).is_ok());
    }
}
