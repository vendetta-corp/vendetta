//! The agent a transcript is submitted to instead of pasted: the one shown in
//! the window that had focus, else the one in the tmux client used last, or
//! Master. They are found through the worker, which also submits the prompt
//! with its usual input guards. A kept recording is sent again to the same
//! agent, found by its conversation, or to Master.
use anyhow::{Result, bail};
use muxscope_dictation::{Recipient, Taken, kept::Destination};
use muxscope_protocol::rpc::conversation::{Origin, OriginKind, SendMessage};
use muxscope_protocol::{Client, InputBlockReason, State};
use muxscope_ui_common::plugin::control_socket;
use muxscope_ui_common::{desktop::descendant, tmux::Tmux};
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::BTreeSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant},
};

/// A pick lists the agents and asks tmux for its clients.
const PICK: Duration = Duration::from_secs(5);
const SUBMIT: Duration = Duration::from_secs(15);
/// How often the agents' states are read again while the text is transcribed.
const WATCH: Duration = Duration::from_secs(1);

#[derive(Clone, Deserialize)]
struct Agent {
    /// Valid only on the connection that listed it.
    id: String,
    pid: u32,
    #[serde(default)]
    pane: String,
    #[serde(default)]
    project: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    provider: String,
    #[serde(default)]
    state: State,
    #[serde(default)]
    conversation_key: String,
    #[serde(default)]
    process_key: String,
}

type Pick = Result<Option<(Agent, String)>, String>;

enum Choice {
    /// No focus was reported yet.
    Unfocused,
    Picking(Receiver<Pick>),
    Picked(Pick),
}

/// How long a submission took, for the session's line in the log.
#[derive(Clone, Copy, Debug, Default)]
pub struct Handover {
    /// Reading whether the agent works.
    pub checked: Duration,
    /// The worker's `send_message`, until it answered.
    pub sent: Duration,
}

pub struct Target {
    client: Arc<Client>,
    choice: Choice,
    /// A recording kept for it says where it was meant to go: this agent, or
    /// Master; otherwise whichever agent was picked.
    meant: Option<Destination>,
    handover: Arc<Mutex<Option<Handover>>>,
    /// What the agents were doing, read while the text was transcribed.
    watch: Option<Watch>,
}

/// The agents' states, read over and over on a connection of its own, since
/// the worker answers one connection's requests in turn and the submission
/// must not wait behind a listing.
struct Watch {
    /// Each running agent's process, as last read.
    running: Arc<Mutex<Option<BTreeSet<u32>>>>,
    stop: Arc<AtomicBool>,
}

impl Watch {
    fn start() -> Option<Self> {
        let control = control_socket().ok()?;
        let running: Arc<Mutex<Option<BTreeSet<u32>>>> = Arc::default();
        let stop = Arc::new(AtomicBool::new(false));
        let (read, stopped) = (running.clone(), stop.clone());
        thread::Builder::new()
            .name("dictation-watch".into())
            .spawn(move || {
                let Ok(client) = Client::connect(&control, "dictation") else {
                    return;
                };
                while !stopped.load(Ordering::Acquire) {
                    if let Ok(agents) = list(&client) {
                        *read.lock().unwrap() = Some(
                            agents
                                .iter()
                                .filter(|agent| agent.state == State::Running)
                                .map(|agent| agent.pid)
                                .collect(),
                        );
                    }
                    let next = Instant::now() + WATCH;
                    while Instant::now() < next && !stopped.load(Ordering::Acquire) {
                        thread::sleep(Duration::from_millis(50));
                    }
                }
            })
            .ok()?;
        Some(Self { running, stop })
    }

    /// The last reading, ending the watch.
    fn take(self) -> Option<BTreeSet<u32>> {
        self.stop.store(true, Ordering::Release);
        self.running.lock().unwrap().take()
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

impl Target {
    /// The agent in the window that had focus; paste when there is none.
    pub fn focused(client: Arc<Client>) -> Self {
        Self {
            client,
            choice: Choice::Unfocused,
            meant: None,
            handover: Arc::default(),
            watch: None,
        }
    }

    /// The agent a kept recording was meant for, if it still runs: the same
    /// conversation, or else the same process.
    pub fn agent(client: Arc<Client>, meant: Destination) -> Self {
        let Destination::Agent {
            name,
            conversation_key,
            process_key,
        } = meant.clone()
        else {
            return Self::focused(client);
        };
        let choice = Self::picking(client.clone(), move |client| {
            let agents = list(client)?;
            let same = |key: &str, of: fn(&Agent) -> &str| {
                agents
                    .iter()
                    .find(|agent| !key.is_empty() && of(agent) == key)
                    .cloned()
            };
            same(&conversation_key, |agent| &agent.conversation_key)
                .or_else(|| same(&process_key, |agent| &agent.process_key))
                .map(|agent| Some((agent, name.clone())))
                .ok_or_else(|| format!("{name} is not running"))
        });
        Self {
            client,
            choice,
            meant: Some(meant),
            handover: Arc::default(),
            watch: None,
        }
    }

    /// Where the last submission's time went.
    pub fn handover(&self) -> Arc<Mutex<Option<Handover>>> {
        self.handover.clone()
    }

    /// The Master agent of `project`, whatever has focus.
    pub fn master(client: Arc<Client>, project: String) -> Self {
        let choice = Self::picking(client.clone(), move |client| {
            if project.is_empty() {
                return Err("Set [master] project to dictate to Master".into());
            }
            let agents = list(client)?;
            let mut masters = agents.into_iter().filter(|agent| agent.project == project);
            match (masters.next(), masters.next()) {
                (Some(master), None) => Ok(Some((master, "Master".into()))),
                (None, _) => Err("Master is not running".into()),
                _ => Err("Several agents run in the Master project".into()),
            }
        });
        Self {
            client,
            choice,
            meant: Some(Destination::Master),
            handover: Arc::default(),
            watch: None,
        }
    }

    fn picking(client: Arc<Client>, pick: impl FnOnce(&Client) -> Pick + Send + 'static) -> Choice {
        let (done, picked) = mpsc::channel();
        let spawned = thread::Builder::new()
            .name("dictation-pick".into())
            .spawn(move || {
                let _ = done.send(pick(&client));
            });
        match spawned {
            Ok(_) => Choice::Picking(picked),
            Err(error) => Choice::Picked(Err(format!("Could not look for the agent: {error}"))),
        }
    }

    fn settle(&mut self, wait: Option<Duration>) {
        if let Choice::Picking(picked) = &self.choice {
            let result = match wait {
                Some(wait) => picked.recv_timeout(wait),
                None => picked.try_recv().map_err(|error| match error {
                    mpsc::TryRecvError::Empty => RecvTimeoutError::Timeout,
                    mpsc::TryRecvError::Disconnected => RecvTimeoutError::Disconnected,
                }),
            };
            match result {
                Ok(pick) => self.choice = Choice::Picked(pick),
                Err(RecvTimeoutError::Timeout) if wait.is_none() => {}
                Err(_) => {
                    self.choice = Choice::Picked(Err("The agent could not be found in time".into()))
                }
            }
        }
    }
}

impl Recipient for Target {
    fn focused(&mut self, pid: u32) {
        if matches!(self.choice, Choice::Unfocused) {
            self.choice = Self::picking(self.client.clone(), move |client| in_window(client, pid));
        }
    }

    fn picked(&mut self) -> Option<Result<String, String>> {
        self.settle(None);
        match &self.choice {
            Choice::Picked(Ok(Some((_, name)))) => Some(Ok(name.clone())),
            Choice::Picked(Err(error)) => Some(Err(error.clone())),
            _ => None,
        }
    }

    fn pick(&mut self) -> Result<Option<String>, String> {
        self.settle(Some(PICK));
        match &self.choice {
            Choice::Picked(Ok(Some((_, name)))) => Ok(Some(name.clone())),
            Choice::Picked(Err(error)) => Err(error.clone()),
            _ => Ok(None),
        }
    }

    fn submit(&mut self, text: &str) -> Result<Taken> {
        let Choice::Picked(Ok(Some((agent, _)))) = &self.choice else {
            bail!("No agent was picked");
        };
        // A working agent reads the prompt once its current step ends; only
        // what the dictation says depends on it. Read while the text was
        // transcribed, else now.
        let started = Instant::now();
        let running = self.watch.take().and_then(Watch::take).or_else(|| {
            list(&self.client).ok().map(|agents| {
                agents
                    .iter()
                    .filter(|agent| agent.state == State::Running)
                    .map(|agent| agent.pid)
                    .collect()
            })
        });
        let working = running.is_some_and(|running| running.contains(&agent.pid));
        let checked = Instant::now();
        // An unconfirmed submission stays `Uncertain`: it may have arrived.
        let reply = self.client.request_timeout(
            &SendMessage {
                id: agent.id.clone(),
                text: prompt(text),
                require_idle: false,
                origin: Some(Origin::of(OriginKind::Dictation, None)),
            },
            SUBMIT,
        );
        *self.handover.lock().unwrap() = Some(Handover {
            checked: checked - started,
            sent: checked.elapsed(),
        });
        let reply = reply?;
        if reply["submitted"] == true {
            return Ok(if working { Taken::Queued } else { Taken::Now });
        }
        let reason = serde_json::from_value::<InputBlockReason>(reply["reason"].clone())
            .unwrap_or(InputBlockReason::Unavailable);
        bail!("{}", reason.message().trim_end_matches('.'))
    }

    fn transcribing(&mut self) {
        if self.watch.is_none() {
            self.watch = Watch::start();
        }
    }

    fn destination(&mut self) -> Destination {
        if let Some(meant) = &self.meant {
            return meant.clone();
        }
        self.settle(Some(PICK));
        match &self.choice {
            Choice::Picked(Ok(Some((agent, name)))) => Destination::Agent {
                name: name.clone(),
                conversation_key: agent.conversation_key.clone(),
                process_key: agent.process_key.clone(),
            },
            _ => Destination::Paste,
        }
    }
}

fn list(client: &Client) -> Result<Vec<Agent>, String> {
    let reply = client
        .call_timeout("list_agents", json!({}), PICK)
        .map_err(|error| format!("Could not list the agents: {error:#}"))?;
    Ok(reply["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|agent| serde_json::from_value(agent.clone()).ok())
        .collect())
}

/// The one agent shown in the window of `pid`: in the active pane of the
/// worker's tmux clients running there, or running there directly. Several
/// panes or agents could be the one with focus, so they paste instead. A
/// window with neither, such as a browser, gets the last used client's.
fn in_window(client: &Client, pid: u32) -> Pick {
    let agents = list(client)?;
    // A tmux server that is not running has no clients.
    let listed = Tmux::new(&client.welcome().tmux_socket)
        .call(&[
            "list-clients",
            "-F",
            "#{client_pid}\t#{pane_id}\t#{client_activity}",
        ])
        .unwrap_or_default();
    let clients: Vec<(u32, &str, u64)> = listed
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            Some((
                fields.next()?.parse().ok()?,
                fields.next()?,
                fields.next()?.parse().ok()?,
            ))
        })
        .collect();
    let panes: BTreeSet<&str> = clients
        .iter()
        .filter(|(client, _, _)| descendant(*client, pid))
        .map(|(_, pane, _)| *pane)
        .collect();
    let direct: Vec<&Agent> = agents
        .iter()
        .filter(|agent| agent.pane.is_empty() && descendant(agent.pid, pid))
        .collect();
    let shown: Vec<&Agent> = match (panes.len(), direct.len()) {
        (1, 0) => agents
            .iter()
            .filter(|agent| panes.contains(agent.pane.as_str()))
            .collect(),
        (0, 0) => last_used(&agents, &clients),
        (0, _) => direct,
        _ => Vec::new(),
    };
    Ok(match shown[..] {
        [agent] => Some((agent.clone(), name(agent))),
        _ => None,
    })
}

/// The agents in the active pane of the tmux client used most recently.
fn last_used<'a>(agents: &'a [Agent], clients: &[(u32, &str, u64)]) -> Vec<&'a Agent> {
    let Some((_, pane, _)) = clients.iter().max_by_key(|(_, _, activity)| *activity) else {
        return Vec::new();
    };
    agents.iter().filter(|agent| agent.pane == *pane).collect()
}

/// Short enough for the overlay.
fn name(agent: &Agent) -> String {
    const MAX: usize = 48;
    let name = [&agent.title, &agent.project, &agent.provider]
        .into_iter()
        .map(|name| name.trim())
        .find(|name| !name.is_empty())
        .unwrap_or("the agent");
    if name.chars().count() <= MAX {
        return name.into();
    }
    let mut short: String = name.chars().take(MAX - 1).collect();
    short.push('…');
    short
}

/// The worker takes newlines and tabs, but no other control characters.
fn prompt(text: &str) -> String {
    let text: String = text
        .replace("\r\n", "\n")
        .chars()
        .map(|c| match c {
            '\r' => '\n',
            c if c.is_control() && c != '\n' && c != '\t' => ' ',
            c => c,
        })
        .collect();
    text.trim().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompts_keep_only_newlines_and_tabs() {
        assert_eq!(
            prompt("  one\r\ntwo\rthree\tfour\u{7}  \n"),
            "one\ntwo\nthree\tfour"
        );
    }

    #[test]
    fn with_no_terminal_focused_the_last_used_clients_agent_is_picked() {
        let agent = |id: &str, pane: &str| Agent {
            id: id.into(),
            pid: 1,
            pane: pane.into(),
            project: "p".into(),
            title: String::new(),
            provider: "codex".into(),
            state: State::Idle,
            conversation_key: String::new(),
            process_key: String::new(),
        };
        let agents = [agent("a1", "%1"), agent("a2", "%2")];
        let clients = [(10, "%1", 100), (11, "%2", 300), (12, "%3", 200)];
        let picked: Vec<&str> = last_used(&agents, &clients)
            .iter()
            .map(|agent| agent.id.as_str())
            .collect();
        assert_eq!(picked, ["a2"]);
        // A shell in the last used client's pane is no agent.
        assert!(last_used(&agents, &[(12, "%3", 200)]).is_empty());
        assert!(last_used(&agents, &[]).is_empty());
    }

    #[test]
    fn agents_are_named_by_title_then_project() {
        let mut agent = Agent {
            id: "a1".into(),
            pid: 1,
            pane: "%1".into(),
            project: "muxscope".into(),
            title: " ".into(),
            provider: "codex".into(),
            state: State::Running,
            conversation_key: String::new(),
            process_key: String::new(),
        };
        assert_eq!(name(&agent), "muxscope");
        agent.title = "Fix the overlay".into();
        assert_eq!(name(&agent), "Fix the overlay");
        agent.title = "x".repeat(60);
        assert_eq!(name(&agent), format!("{}…", "x".repeat(47)));
    }
}
