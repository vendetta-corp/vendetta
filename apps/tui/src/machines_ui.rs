//! The chooser's view of project machines' agents. The worker lists them with
//! `pid` 0 and no host pane, under `machine`; the chooser gives each a handle
//! of its own in place of that pid, above every Linux PID, so what it matches
//! by PID never confuses them with host agents or with each other. Whatever
//! acts on one goes to the worker by its wrapped `process_key`, never the handle.
use crate::terminal::TerminalRef;
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::collections::HashMap;
use vendetta_protocol::MachineState;

/// Every handle has this bit, which no Linux PID has (`pid_max` is at most 2^22).
const HANDLE: u32 = 1 << 31;

/// What the chooser knows of one machine agent or conversation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct MachineAgent {
    pub name: String,
    pub state: MachineState,
    pub process_key: String,
    /// Its wrapped conversation key, or its process key until it has one.
    pub conversation_key: String,
    /// The host project it is listed under: for a received one, its project
    /// and the sharer's name ([`received_project`]).
    pub project: String,
    /// Another person shares it with this one.
    pub shared: Option<vendetta_protocol::Shared>,
    /// A received one's project as its sharer names it.
    pub sharer_project: String,
    /// Who this person shares it with, by display name.
    pub shares: Vec<String>,
    /// Another worker of the coordinator runs it, by name: nothing about it
    /// is this computer's, so it is never attached or focused here.
    pub worker: Option<String>,
}

/// The project row a received project is listed as: its name and its sharer's.
pub(crate) fn received_project(project: &str, by: &str) -> String {
    format!("{project} ⇄ {by}")
}

/// Whether `key` names a machine's process or conversation: this person's own,
/// or another person's that they share.
pub(crate) fn machine_like(key: &str) -> bool {
    vendetta_protocol::machine_identity(key).is_some()
        || vendetta_protocol::peer_identity(key)
            .is_some_and(|(_, inner)| vendetta_protocol::machine_identity(inner).is_some())
}

/// The machine a machine or shared key names, and for a shared one, its sharer.
pub(crate) fn machine_of(key: &str) -> Option<(&str, Option<&str>)> {
    match vendetta_protocol::peer_identity(key) {
        Some((person, inner)) => {
            Some((vendetta_protocol::machine_identity(inner)?.0, Some(person)))
        }
        None => Some((vendetta_protocol::machine_identity(key)?.0, None)),
    }
}

/// A container project as `list_machines` lists it, agents or none.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Project {
    /// The project, which is the machine's name.
    pub name: String,
    /// Its state as the worker names it: `running`, `stopped`, `updating`,
    /// `unreachable`, `unavailable`, or `absent` (not created yet).
    pub state: String,
    /// The box it runs on; `None` on this computer.
    pub on_box: Option<String>,
    /// The project's repository on this computer.
    pub repo: String,
}

impl Project {
    /// Its state in a word, when it is not running.
    pub(crate) fn state_label(&self) -> Option<&str> {
        match self.state.as_str() {
            "running" => None,
            "absent" => Some("not created"),
            "" => Some("unknown"),
            other => Some(other),
        }
    }

    /// Where it runs, as the launch review says it.
    pub(crate) fn place(&self) -> String {
        match &self.on_box {
            Some(on) => format!("the machine {} on the box {on}", self.name),
            None => format!("the machine {} on this computer", self.name),
        }
    }
}

/// The container projects a `list_machines` reply lists, by name.
pub(crate) fn projects(listing: &Value) -> Vec<Project> {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let mut projects: Vec<Project> = listing["machines"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|machine| {
            let name = machine["project"]
                .as_str()
                .or_else(|| machine["name"].as_str())
                .filter(|name| !name.is_empty() && !name.chars().any(char::is_control))
                // A person's Chats machine is their Chats, listed as such, never a project row.
                .filter(|name| *name != vendetta_protocol::rpc::projects::CHATS_ID)?;
            Some(Project {
                name: name.to_owned(),
                state: text(&machine["state"]),
                on_box: machine["box"]
                    .as_str()
                    .filter(|on| !on.is_empty())
                    .map(str::to_owned),
                repo: text(&machine["repo"]),
            })
        })
        .collect();
    projects.sort_by(|a, b| a.name.cmp(&b.name));
    projects.dedup_by(|a, b| a.name == b.name);
    projects
}

/// Machine agents and conversations by handle.
pub(crate) type Machines = HashMap<u32, MachineAgent>;

/// Whether `pid` is a machine agent's handle rather than a host process.
pub(crate) fn is_handle(pid: u32) -> bool {
    pid & HANDLE != 0
}

/// The handle of the machine process `process_key`: the same in every list.
pub(crate) fn handle(process_key: &str) -> u32 {
    // FNV-1a, stable across runs.
    let hash = process_key.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    });
    HANDLE | (hash & !HANDLE)
}

impl MachineAgent {
    /// Where it runs, as the preview names it: a machine, another worker, or
    /// a machine on another worker.
    pub(crate) fn place(&self) -> String {
        match (&self.worker, self.name.is_empty()) {
            (Some(worker), true) => format!("on {worker}"),
            (Some(worker), false) => format!("machine {} on {worker}", self.name),
            (None, _) => format!("machine {}", self.name),
        }
    }
}

/// Gives each machine entry in `values` its handle as `pid`, and returns them.
/// Entries naming a machine without a wrapped `process_key` are dropped: the
/// chooser cannot tell them apart.
pub(crate) fn assign(values: &mut Vec<Value>) -> Machines {
    let mut machines = Machines::new();
    values.retain_mut(|value| {
        // Another worker's, through the coordinator: remote as a machine's is.
        let worker = value
            .get("worker")
            .filter(|worker| worker.is_object())
            .map(|worker| worker["name"].as_str().unwrap_or_default().to_owned());
        let null = Value::Null;
        let machine = value
            .get("machine")
            .filter(|machine| machine.is_object())
            .unwrap_or(&null)
            .clone();
        if machine.is_null() && worker.is_none() {
            // A host entry never carries a handle, whatever it says.
            return value["pid"]
                .as_u64()
                .is_none_or(|pid| u32::try_from(pid).is_ok_and(|pid| !is_handle(pid)));
        }
        let Some(key) = value["process_key"]
            .as_str()
            .filter(|key| match &worker {
                Some(_) => vendetta_protocol::worker_identity(key).is_some(),
                None => machine_like(key),
            })
            .map(str::to_owned)
        else {
            return false;
        };
        let shared: Option<vendetta_protocol::Shared> = value
            .get("shared")
            .filter(|shared| shared.is_object())
            .and_then(|shared| serde_json::from_value(shared.clone()).ok());
        // A received entry is the sharer's, its keys wrapped with their name;
        // anything else claiming to be shared, or not, is dropped.
        let sharer = vendetta_protocol::peer_identity(&key).map(|(person, _)| person.to_owned());
        if shared.as_ref().map(|shared| shared.person.as_str()) != sharer.as_deref() {
            return false;
        }
        let mut state = if machine.is_null() {
            MachineState::Running
        } else {
            serde_json::from_value(machine["state"].clone()).unwrap_or_default()
        };
        if shared
            .as_ref()
            .is_some_and(|shared| shared.state == vendetta_protocol::SharedState::Unreachable)
        {
            // The sharer's worker does not answer: the last state, refusing writes.
            state = MachineState::Unreachable;
        }
        let name = machine["name"].as_str().unwrap_or_default().to_owned();
        let mut project = value["project"].as_str().unwrap_or_default().to_owned();
        let sharer_project = shared.as_ref().map(|_| project.clone()).unwrap_or_default();
        if let Some(shared) = &shared {
            project = received_project(&project, &shared.by);
            value["project"] = json!(project);
            // The sharer's paths are never sent; nothing here is in their folders.
            value["cwd"] = json!("");
        }
        let shares = value["shares"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|share| share["name"].as_str().map(str::to_owned))
            .collect();
        let conversation_key = value["conversation_key"]
            .as_str()
            .filter(|key| machine_like(key))
            .unwrap_or(&key)
            .to_owned();
        let handle = handle(&key);
        value["pid"] = json!(handle);
        machines.insert(
            handle,
            MachineAgent {
                name,
                state,
                process_key: key,
                conversation_key,
                project,
                shared,
                sharer_project,
                shares,
                worker,
            },
        );
        true
    });
    machines
}

/// A prompt's sender, as its first line names them, and the rest of its text:
/// the sender line of a shared conversation (`Vendetta: from "Ana".`), which
/// only the sharer's worker writes. `text` may be the prompt as written or one
/// paragraph of it, as the overview's peek has it. Only a machine's prompts
/// have their lookalike lines quoted, so only theirs are read.
pub(crate) fn sender(key: &str, text: &str) -> Option<(String, String)> {
    use vendetta_protocol::sharing::{SENDER_PREFIX, Sender, read_sender};
    if !machine_like(key) || !text.starts_with(SENDER_PREFIX) {
        return None;
    }
    let (sender, rest) = match read_sender(text) {
        Some((sender, rest)) => (sender, rest.to_owned()),
        // One paragraph: the line ends at the first `.` that makes it exact.
        None => text
            .char_indices()
            .filter(|(at, c)| {
                *c == '.' && matches!(text[at + 1..].chars().next(), None | Some(' '))
            })
            .find_map(|(at, _)| {
                Some((
                    Sender::parse(&text[..=at])?,
                    text[at + 1..].trim_start().to_owned(),
                ))
            })?,
    };
    let label = match sender.agent {
        Some(agent) => format!("{} · {agent}", sender.name),
        None => sender.name,
    };
    Some((label, rest))
}

/// A worker error as the chooser shows it: a machine refusal's sentence
/// without its reason code, and a share refusal as a sentence of its own.
pub(crate) fn refusal(error: &str) -> &str {
    for (code, sentence) in [
        ("share_none: ", "This is not shared with you, or no longer."),
        ("sharer_only: ", "The sharer keeps that for themselves."),
        (
            "machine_busy: ",
            "The machine is busy; try again in a moment.",
        ),
        ("share_revoked: ", "This share was revoked."),
        (
            "peer_unsupported: ",
            "That is for your own agents, not ones shared with you.",
        ),
    ] {
        if error.contains(code) {
            return sentence;
        }
    }
    for code in [
        "peer_unreachable: ",
        "machine_stopped: ",
        "machine_unreachable: ",
        "machine_unavailable: ",
        "machine_unsupported: ",
    ] {
        if let Some(at) = error.find(code) {
            return &error[at + code.len()..];
        }
    }
    error
}

/// Refuses a host shell or agent in a machine's folder under the state
/// directory: its clone's hooks and git config are the machine's to run, never
/// the host's.
pub(crate) fn host_cwd(cwd: &str) -> Result<()> {
    anyhow::ensure!(
        !inside_machines(
            std::path::Path::new(cwd),
            &vendetta_protocol::state_directory()
        ),
        "That folder is a project machine's; open its agents instead, or start in the project's own repository."
    );
    Ok(())
}

/// Whether `path`, symlinks resolved, is in `state`'s `machines` folder.
fn inside_machines(path: &std::path::Path, state: &std::path::Path) -> bool {
    use std::path::{Component, PathBuf};
    // The deepest folder that exists, symlinks resolved, then the rest as written.
    let resolved = |path: &std::path::Path| {
        let mut lexical = PathBuf::new();
        for component in path.components() {
            match component {
                Component::ParentDir => {
                    lexical.pop();
                }
                Component::CurDir => {}
                other => lexical.push(other),
            }
        }
        let mut base = lexical.as_path();
        let mut rest = Vec::new();
        loop {
            if let Ok(real) = base.canonicalize() {
                return rest.iter().rev().fold(real, |path, part| path.join(part));
            }
            match (base.parent(), base.file_name()) {
                (Some(parent), Some(name)) => {
                    rest.push(name.to_owned());
                    base = parent;
                }
                _ => return lexical,
            }
        }
    };
    let path = resolved(path);
    [state.join("machines"), resolved(state).join("machines")]
        .iter()
        .any(|machines| path.starts_with(machines) || path.starts_with(resolved(machines)))
}

/// Opens a machine agent: the worker selects it inside its machine and makes
/// sure the host pane attached to the machine's tmux exists; the chooser then
/// navigates to that pane on the worker's tmux server `server`.
pub(crate) fn focus(
    tmux_socket: &std::path::Path,
    server: &str,
    process_key: &str,
) -> Result<TerminalRef> {
    let receipt = crate::server::shared(tmux_socket)?
        .call("focus_machine_agent", json!({ "process_key": process_key }))?;
    target(server, &receipt)
}

/// The host pane a `focus_machine_agent` receipt names.
fn target(server: &str, receipt: &Value) -> Result<TerminalRef> {
    let field = |key: &str| {
        receipt[key]
            .as_str()
            .filter(|value| !value.is_empty())
            .with_context(|| format!("The machine's attach pane has no {key}"))
    };
    Ok(TerminalRef::new(
        server.to_owned(),
        format!(
            "{}:{}.{}",
            field("tmux_session_id")?,
            field("window")?,
            field("host_pane")?
        ),
    ))
}

/// The worker's plan for deleting the exited machine conversation `process_key`,
/// with what it deletes, listed on the chooser's connection so its `id` is valid.
pub(crate) fn plan_deletion(
    tmux_socket: &std::path::Path,
    process_key: &str,
) -> Result<vendetta_protocol::rpc::deletions::HistoryDeletionPlan> {
    let server = crate::server::shared(tmux_socket)?;
    let listed = server.call("list_history", json!({"limit": 2000}))?;
    let id = listed["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|value| value["process_key"] == process_key && value["exited"] == true)
        .and_then(|value| value["id"].as_str())
        .context("This conversation is no longer in the worker's history")?
        .to_owned();
    server.request(&vendetta_protocol::rpc::deletions::PlanHistoryDeletion { id })
}

/// A machine agent's visible screen, from the worker's `screen`, for the
/// read-only preview, on `server`. `id` keeps its handle on that connection,
/// cleared when a call fails so the next one lists the agents again.
fn screen(
    server: &crate::server::Server,
    process_key: &str,
    id: &mut Option<(String, String)>,
) -> Result<crate::preview::Preview> {
    let handle = match id.as_ref().filter(|(key, _)| key == process_key) {
        Some((_, handle)) => handle.clone(),
        None => {
            let listed = server.call("list_agents", json!({}))?;
            let handle = listed["agents"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|agent| agent["process_key"] == process_key)
                .and_then(|agent| agent["id"].as_str())
                .context("This agent is no longer listed")?
                .to_owned();
            *id = Some((process_key.to_owned(), handle.clone()));
            handle
        }
    };
    match server.call("screen", json!({ "id": handle })) {
        Ok(screen) => Ok(preview(&screen)),
        Err(error) => {
            *id = None;
            Err(error)
        }
    }
}

#[derive(Default)]
struct Feed {
    /// The machine agent wanted, by process key, and how often.
    want: Option<(String, std::time::Duration)>,
    /// The newest screen, and whose.
    latest: Option<(String, std::result::Result<crate::preview::Preview, String>)>,
    stop: bool,
}

/// A machine agent's screen, captured on a thread and connection of its own:
/// a machine that is slow to answer, or paused, never holds up the chooser's
/// keys or its other calls.
pub(crate) struct Screens {
    shared: std::sync::Arc<(std::sync::Mutex<Feed>, std::sync::Condvar)>,
}

impl Screens {
    pub(crate) fn new(
        tmux_socket: &std::path::Path,
        wake: std::sync::mpsc::SyncSender<()>,
    ) -> Self {
        let shared = std::sync::Arc::new((
            std::sync::Mutex::new(Feed::default()),
            std::sync::Condvar::new(),
        ));
        let (feed, socket) = (shared.clone(), tmux_socket.to_path_buf());
        std::thread::spawn(move || {
            let (lock, ready) = &*feed;
            let mut server: Option<crate::server::Server> = None;
            let mut id = None;
            loop {
                let (key, interval) = {
                    let mut state = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                    while state.want.is_none() && !state.stop {
                        state = ready
                            .wait(state)
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                    }
                    if state.stop {
                        return;
                    }
                    state.want.clone().unwrap_or_default()
                };
                if server.as_ref().is_none_or(crate::server::Server::closed) {
                    id = None;
                    server = crate::server::dedicated(&socket).ok();
                }
                let captured = match &server {
                    Some(server) => screen(server, &key, &mut id),
                    None => Err(anyhow::anyhow!("The worker is not answering")),
                }
                .map_err(|error| format!("{error:#}"));
                {
                    let mut state = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                    if state.stop {
                        return;
                    }
                    state.latest = Some((key.clone(), captured));
                }
                let _ = wake.try_send(());
                let state = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                // Sooner when another agent is wanted.
                let _ = ready.wait_timeout_while(state, interval, |state| {
                    !state.stop && state.want.as_ref().map(|(want, _)| want) == Some(&key)
                });
            }
        });
        Self { shared }
    }

    /// Capture `process_key`'s screen every `interval`, or nothing.
    pub(crate) fn want(&self, wanted: Option<(&str, std::time::Duration)>) {
        let (lock, ready) = &*self.shared;
        let mut state = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let wanted = wanted.map(|(key, interval)| (key.to_owned(), interval));
        if state.want != wanted {
            state.want = wanted;
            ready.notify_all();
        }
    }

    /// The newest screen of `process_key` not yet taken.
    pub(crate) fn take(
        &self,
        process_key: &str,
    ) -> Option<std::result::Result<crate::preview::Preview, String>> {
        let mut state = self
            .shared
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match state.latest.take() {
            Some((key, captured)) if key == process_key => Some(captured),
            _ => None,
        }
    }
}

impl Drop for Screens {
    fn drop(&mut self) {
        let (lock, ready) = &*self.shared;
        lock.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .stop = true;
        ready.notify_all();
    }
}

/// A `screen` reply's runs as a terminal screen.
fn preview(screen: &Value) -> crate::preview::Preview {
    let number = |key: &str| {
        screen[key]
            .as_u64()
            .and_then(|n| u16::try_from(n).ok())
            .unwrap_or(1)
            .clamp(1, 300)
    };
    let (cols, rows) = (number("cols"), number("rows"));
    let mut text = String::new();
    for line in screen["lines"]
        .as_array()
        .into_iter()
        .flatten()
        .take(usize::from(rows))
    {
        for run in line.as_array().into_iter().flatten() {
            let mut codes = vec!["0".to_owned()];
            for (key, code) in [("b", "1"), ("d", "2"), ("i", "3"), ("u", "4"), ("v", "7")] {
                if run[key] == true {
                    codes.push(code.into());
                }
            }
            codes.extend(run["fg"].as_str().and_then(|color| sgr(color, false)));
            codes.extend(run["bg"].as_str().and_then(|color| sgr(color, true)));
            text.push_str(&format!("\x1b[{}m", codes.join(";")));
            // Untrusted output: only its text, never its own escapes.
            text.extend(
                run["t"]
                    .as_str()
                    .unwrap_or_default()
                    .chars()
                    .filter(|c| !c.is_control()),
            );
        }
        text.push_str("\x1b[0m\n");
    }
    crate::preview::Preview::new(&text, cols, rows, 0, 0, false)
}

/// The SGR parameters of a `screen` color: a palette index or `#rrggbb`.
fn sgr(color: &str, background: bool) -> Option<String> {
    if let Some(hex) = color.strip_prefix('#') {
        let channel = |at: usize| u8::from_str_radix(hex.get(at..at + 2)?, 16).ok();
        return (hex.len() == 6).then_some(()).and_then(|()| {
            Some(format!(
                "{};2;{};{};{}",
                if background { 48 } else { 38 },
                channel(0)?,
                channel(2)?,
                channel(4)?
            ))
        });
    }
    let index: u8 = color.parse().ok().filter(|index| *index < 16)?;
    let base = match (background, index < 8) {
        (false, true) => 30,
        (false, false) => 82,
        (true, true) => 40,
        (true, false) => 92,
    };
    Some((base + index).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine_entry(inner: &str, state: &str) -> Value {
        json!({
            "provider": "claude", "pid": 0, "pane": "", "window": "", "project": "groceries",
            "process_key": vendetta_protocol::machine_key("groceries", inner).unwrap(),
            "machine": {"name": "groceries", "state": state, "pid": 170, "pane": "%3",
                        "window": "@1", "session": "$0", "host_pane": "%41"},
        })
    }

    fn inner(pid: u32) -> String {
        vendetta_protocol::process_key("boot", "claude", pid, "1")
    }

    #[test]
    fn the_preview_names_another_workers_agent_by_its_worker_never_an_empty_machine() {
        let on = |worker: Option<&str>, name: &str| {
            MachineAgent {
                worker: worker.map(str::to_owned),
                name: name.into(),
                ..MachineAgent::default()
            }
            .place()
        };
        assert_eq!(on(Some("b"), ""), "on b");
        assert_eq!(on(Some("b"), "groceries"), "machine groceries on b");
        assert_eq!(on(None, "groceries"), "machine groceries");
    }

    #[test]
    fn another_workers_agents_are_remote_with_handles_never_a_local_pid() {
        let id = "00112233aabbccdd";
        let own = vendetta_protocol::worker_key(id, &inner(1339509)).unwrap();
        let machined = vendetta_protocol::worker_key(
            id,
            &vendetta_protocol::machine_key("groceries", &inner(170)).unwrap(),
        )
        .unwrap();
        let worker = json!({"id": id, "name": "vm", "pid": 1339509, "pane": "%0", "window": "@0",
            "session": "$0"});
        let mut values = vec![
            json!({"provider": "claude", "pid": 0, "pane": "", "project": "shop", "process_key": own,
                "worker": worker}),
            json!({"provider": "claude", "pid": 0, "pane": "", "project": "groceries", "process_key": machined,
                "worker": worker, "machine": {"name": "groceries", "state": "running", "pid": 170,
                "pane": "%3", "window": "@1", "session": "$0", "host_pane": null}}),
            // Claiming another worker with a key that is not its own: dropped.
            json!({"provider": "claude", "pid": 0, "process_key": inner(9), "worker": worker}),
        ];
        let machines = assign(&mut values);
        assert_eq!(values.len(), 2);
        for value in &values {
            let pid = value["pid"].as_u64().unwrap() as u32;
            assert!(is_handle(pid), "{value}");
            let agent = &machines[&pid];
            assert_eq!(agent.worker.as_deref(), Some("vm"));
        }
        assert_eq!(
            machines[&(values[1]["pid"].as_u64().unwrap() as u32)].name,
            "groceries"
        );
        assert_eq!(
            machines[&(values[0]["pid"].as_u64().unwrap() as u32)].state,
            MachineState::Running
        );
    }

    #[test]
    fn machine_agents_get_distinct_handles_no_host_pid_has() {
        let mut values = vec![
            machine_entry(&inner(170), "running"),
            machine_entry(&inner(171), "unreachable"),
            json!({"provider": "claude", "pid": 4242, "pane": "%1"}),
            // A host entry claiming a handle, or a machine one without a key, is dropped.
            json!({"provider": "claude", "pid": HANDLE | 7, "pane": ""}),
            json!({"provider": "claude", "pid": 0, "machine": {"name": "groceries"}}),
        ];
        let machines = assign(&mut values);
        assert_eq!(values.len(), 3);
        let pids: Vec<u32> = values
            .iter()
            .map(|value| value["pid"].as_u64().unwrap() as u32)
            .collect();
        assert!(is_handle(pids[0]) && is_handle(pids[1]) && pids[0] != pids[1]);
        assert_eq!(pids[2], 4242);
        assert!(!is_handle(4_194_304));
        assert_eq!(machines[&pids[1]].state, MachineState::Unreachable);
        assert_eq!(machines[&pids[0]].project, "groceries");
        assert_eq!(machines[&pids[0]].name, "groceries");
        // The same process has the same handle in every list.
        let mut again = vec![machine_entry(&inner(170), "stopped")];
        assign(&mut again);
        assert_eq!(again[0]["pid"], pids[0]);
    }

    #[test]
    fn screens_draw_their_runs_without_their_escapes() {
        let screen = json!({"cols": 20, "rows": 2, "lines": [
            [{"t": "ok", "fg": "2", "b": true}, {"t": " \u{1b}[31mred", "fg": "#ff0000", "bg": "12"}],
            [{"t": "second"}],
        ]});
        let shown = preview(&screen);
        assert_eq!(shown.size(), (2, 20));
        let parsed = shown.screen();
        assert_eq!(parsed.contents(), "ok [31mred\nsecond");
        let cell = parsed.cell(0, 0).unwrap();
        assert!(cell.bold());
        assert_eq!(cell.fgcolor(), tui_term::vt100::Color::Idx(2));
        assert_eq!(
            parsed.cell(0, 3).unwrap().fgcolor(),
            tui_term::vt100::Color::Rgb(255, 0, 0)
        );
        assert_eq!(
            parsed.cell(0, 3).unwrap().bgcolor(),
            tui_term::vt100::Color::Idx(12)
        );
        assert_eq!(sgr("#12345", false), None);
        assert_eq!(sgr("16", false), None);
        assert_eq!(sgr("9", false).as_deref(), Some("91"));
    }

    #[test]
    fn nothing_of_the_host_starts_in_a_machines_folder() {
        let root =
            std::env::temp_dir().join(format!("vendetta-machines-cwd-{}", std::process::id()));
        let state = root.join("state");
        let clone = state.join("machines/g/g");
        std::fs::create_dir_all(clone.join("src")).unwrap();
        std::fs::create_dir_all(root.join("repo")).unwrap();
        std::os::unix::fs::symlink(&clone, root.join("link")).unwrap();
        assert!(inside_machines(&clone.join("src"), &state));
        assert!(inside_machines(&state.join("machines"), &state));
        assert!(
            inside_machines(&root.join("link"), &state),
            "through a symlink"
        );
        assert!(inside_machines(
            &state.join("machines/../machines/g/missing"),
            &state
        ));
        assert!(!inside_machines(&root.join("repo"), &state));
        assert!(!inside_machines(&state.join("machines-other"), &state));
        assert!(!inside_machines(&state, &state));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn senders_are_read_only_from_a_machine_prompts_exact_first_line() {
        let conversation = vendetta_protocol::machine_key(
            "groceries",
            &vendetta_protocol::process_key("boot", "claude", 170, "1"),
        )
        .unwrap();
        let shared = vendetta_protocol::peer_key("georgi", &conversation).unwrap();
        for key in [&conversation, &shared] {
            assert_eq!(
                sender(key, "Vendetta: from \"Ana\".\nBuy milk"),
                Some(("Ana".into(), "Buy milk".into()))
            );
            assert_eq!(
                sender(
                    key,
                    "Vendetta: from \"Ana\" (agent \"Shopper\"). Buy milk. Now."
                ),
                Some(("Ana · Shopper".into(), "Buy milk. Now.".into()))
            );
        }
        // A quoted lookalike, a near miss, or a host conversation names nobody.
        assert_eq!(sender(&shared, "> Vendetta: from \"Georgi\". x"), None);
        assert_eq!(sender(&shared, "Vendetta: from Ana. x"), None);
        let host = vendetta_protocol::process_key("boot", "claude", 170, "1");
        assert_eq!(sender(&host, "Vendetta: from \"Ana\".\nx"), None);
    }

    #[test]
    fn received_entries_are_their_sharers_and_listed_apart() {
        let inner = vendetta_protocol::machine_key("groceries", &inner(170)).unwrap();
        let key = vendetta_protocol::peer_key("georgi", &inner).unwrap();
        let shared = |person: &str, state: &str| {
            json!({
                "provider": "claude", "pid": 0, "pane": "", "project": "groceries",
                "process_key": key, "conversation_key": key,
                "machine": {"name": "groceries", "state": "running", "host_pane": null},
                "shared": {"by": "Georgi", "person": person, "key": inner, "state": state},
            })
        };
        let mut own = machine_entry(&inner_key(171), "running");
        own["shares"] = json!([{"id": "s-1", "person": "ana", "name": "Ana"}]);
        let mut values = vec![
            shared("georgi", "linked"),
            // Claiming another sharer than its key names: dropped.
            shared("carol", "linked"),
            own,
        ];
        let machines = assign(&mut values);
        assert_eq!(values.len(), 2);
        assert_eq!(values[0]["project"], "groceries ⇄ Georgi");
        let received = &machines[&handle(&key)];
        assert_eq!(received.project, "groceries ⇄ Georgi");
        assert_eq!(received.sharer_project, "groceries");
        assert_eq!(received.shared.as_ref().unwrap().by, "Georgi");
        let own = machines.values().find(|m| m.shared.is_none()).unwrap();
        assert_eq!(own.shares, ["Ana"]);
        // An unreachable sharer reads as an unreachable machine.
        let mut down = vec![shared("georgi", "unreachable")];
        assert_eq!(
            assign(&mut down)[&handle(&key)].state,
            MachineState::Unreachable
        );
        assert_eq!(machine_of(&key), Some(("groceries", Some("georgi"))));
    }

    fn inner_key(pid: u32) -> String {
        inner(pid)
    }

    #[test]
    fn refusals_show_their_sentence() {
        assert_eq!(
            refusal("machine_stopped: The machine groceries is stopped."),
            "The machine groceries is stopped."
        );
        assert_eq!(
            refusal("worker error: machine_unreachable: Its link is down."),
            "Its link is down."
        );
        assert_eq!(refusal("Unknown agent handle"), "Unknown agent handle");
        assert_eq!(
            refusal("peer_unreachable: Georgi's Vendetta cannot be reached right now"),
            "Georgi's Vendetta cannot be reached right now"
        );
        assert_eq!(
            refusal("worker error: sharer_only: only the person who shares it stops an agent"),
            "The sharer keeps that for themselves."
        );
        assert_eq!(
            refusal("machine_busy: every channel of the machine's link is in use; try again"),
            "The machine is busy; try again in a moment."
        );
        assert_eq!(
            refusal("share_none: nobody called x"),
            "This is not shared with you, or no longer."
        );
    }

    #[test]
    fn focus_receipts_name_the_attach_pane() {
        let receipt = json!({"id": "a1", "host_pane": "%41", "tmux_session_id": "$2",
                             "window": "@7", "window_index": 0, "created": true});
        let pane = target("server", &receipt).unwrap();
        assert_eq!(pane.server, "server");
        assert_eq!(pane.target, "$2:@7.%41");
        assert!(target("server", &json!({"host_pane": null})).is_err());
    }
}
