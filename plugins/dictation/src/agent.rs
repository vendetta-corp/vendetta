//! The agent a transcript is submitted to instead of pasted: the one shown in
//! the window that had focus, else the one in the terminal used last, or
//! Master. They are found through the worker, which also submits the prompt
//! with its usual input guards. A kept recording is sent again to the same
//! agent, found by its conversation, or to Master.
use anyhow::{Result, bail};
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
use vendetta_dictation::{Recipient, Taken, kept::Destination};
use vendetta_plugin_rt::control_socket;
use vendetta_protocol::rpc::{
    agents::{AgentInWindow, ListAgents},
    conversation::{Origin, OriginKind, SendMessage, SendRefusal},
};
use vendetta_protocol::{InputBlockReason, State};
use vendetta_protocol_rt::Client;

/// A pick asks the worker for the agent in the focused window.
const PICK: Duration = Duration::from_secs(5);
const SUBMIT: Duration = Duration::from_secs(15);
/// How often the agents' states are read again while the text is transcribed.
const WATCH: Duration = Duration::from_secs(1);

/// A listed agent; its `id` is valid only on the connection that listed it.
type Agent = vendetta_protocol::AgentInfo;

type Pick = Result<Option<(Agent, String)>, String>;

// One per recording: its size does not matter.
enum Choice {
    /// No focus was reported yet.
    Unfocused,
    Picking(Receiver<Pick>),
    Picked(Box<Pick>),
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

    /// The Master agent, as the worker marks it, whatever has focus; `on`
    /// is whether there is one.
    pub fn master(client: Arc<Client>, on: bool) -> Self {
        let choice = Self::picking(client.clone(), move |client| {
            if !on {
                return Err("Set [master.start] to dictate to Master".into());
            }
            let agents = list(client)?;
            let mut masters = agents.into_iter().filter(|agent| agent.master);
            match (masters.next(), masters.next()) {
                (Some(master), None) => Ok(Some((master, "Master".into()))),
                (None, _) => Err("Master is not running".into()),
                _ => Err("Several agents are marked the Master".into()),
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
            Err(error) => Choice::Picked(Box::new(Err(format!(
                "Could not look for the agent: {error}"
            )))),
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
                Ok(pick) => self.choice = Choice::Picked(Box::new(pick)),
                Err(RecvTimeoutError::Timeout) if wait.is_none() => {}
                Err(_) => {
                    self.choice =
                        Choice::Picked(Box::new(Err("The agent could not be found in time".into())))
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
            Choice::Picked(picked) => match picked.as_ref() {
                Ok(Some((_, name))) => Some(Ok(name.clone())),
                Err(error) => Some(Err(error.clone())),
                Ok(None) => None,
            },
            _ => None,
        }
    }

    fn pick(&mut self) -> Result<Option<String>, String> {
        self.settle(Some(PICK));
        match &self.choice {
            Choice::Picked(picked) => match picked.as_ref() {
                Ok(Some((_, name))) => Ok(Some(name.clone())),
                Err(error) => Err(error.clone()),
                Ok(None) => Ok(None),
            },
            _ => Ok(None),
        }
    }

    fn submit(&mut self, text: &str) -> Result<Taken> {
        let Choice::Picked(picked) = &self.choice else {
            bail!("No agent was picked");
        };
        let Ok(Some((agent, _))) = picked.as_ref() else {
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
                request: None,
                ..Default::default()
            },
            SUBMIT,
        );
        *self.handover.lock().unwrap() = Some(Handover {
            checked: checked - started,
            sent: checked.elapsed(),
        });
        let reply = reply?;
        if reply.submitted {
            return Ok(if working { Taken::Queued } else { Taken::Now });
        }
        let reason = match reply.reason {
            Some(SendRefusal::Blocked(reason)) => reason,
            _ => InputBlockReason::Unavailable,
        };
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
            Choice::Picked(picked) => match picked.as_ref() {
                Ok(Some((agent, name))) => Destination::Agent {
                    name: name.clone(),
                    conversation_key: agent.conversation_key.clone(),
                    process_key: agent.process_key.clone(),
                },
                _ => Destination::Paste,
            },
            _ => Destination::Paste,
        }
    }
}

fn list(client: &Client) -> Result<Vec<Agent>, String> {
    client
        .request_timeout(&ListAgents {}, PICK)
        .map(|listed| listed.agents)
        .map_err(|error| format!("Could not list the agents: {error:#}"))
}

/// The one agent shown in the window of `pid`, which the worker finds through
/// whichever host's terminal is in it: the pane it shows, or an agent running
/// in it outside every host. Several that could be the one with focus paste
/// instead. A window with neither, such as a browser, gets the agent of the
/// most recently used terminal.
fn in_window(client: &Client, pid: u32) -> Pick {
    let shown = client
        .request_timeout(&AgentInWindow { pid }, PICK)
        .map_err(|error| format!("Could not find the agent in focus: {error:#}"))?;
    Ok(shown.agent.map(|agent| {
        let name = name(&agent);
        (agent, name)
    }))
}

/// Short enough for the overlay.
fn name(agent: &Agent) -> String {
    const MAX: usize = 48;
    let name = [
        agent.title.as_str(),
        agent.project.as_str(),
        agent.provider.as_str(),
    ]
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
    use serde_json::json;

    #[test]
    fn prompts_keep_only_newlines_and_tabs() {
        assert_eq!(
            prompt("  one\r\ntwo\rthree\tfour\u{7}  \n"),
            "one\ntwo\nthree\tfour"
        );
    }

    #[test]
    fn agents_are_named_by_title_then_project() {
        let mut agent: Agent = serde_json::from_value(json!({"id": "a1", "pid": 1, "pane": "%1",
            "project": "vendetta", "title": " ", "provider": "codex", "state": "running"}))
        .unwrap();
        assert_eq!(name(&agent), "vendetta");
        agent.title = "Fix the overlay".into();
        assert_eq!(name(&agent), "Fix the overlay");
        agent.title = "x".repeat(60);
        assert_eq!(name(&agent), format!("{}…", "x".repeat(47)));
    }
}
