//! The agent a transcript is submitted to instead of pasted: the one shown in
//! the window that had focus, else the one in the tmux client used last, or
//! Master. They are found through the worker, which also submits the prompt
//! with its usual input guards.
use anyhow::{Result, anyhow, bail};
use muxscope_dictation::{Recipient, Taken};
use muxscope_protocol::{Client, InputBlockReason, State, uncertain};
use muxscope_ui_common::{desktop::descendant, tmux::Tmux};
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::BTreeSet,
    sync::{
        Arc,
        mpsc::{self, Receiver, RecvTimeoutError},
    },
    thread,
    time::Duration,
};

/// A pick lists the agents and asks tmux for its clients.
const PICK: Duration = Duration::from_secs(5);
const SUBMIT: Duration = Duration::from_secs(15);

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
}

type Pick = Result<Option<(Agent, String)>, String>;

enum Choice {
    /// No focus was reported yet.
    Unfocused,
    Picking(Receiver<Pick>),
    Picked(Pick),
}

pub struct Target {
    client: Arc<Client>,
    choice: Choice,
}

impl Target {
    /// The agent in the window that had focus; paste when there is none.
    pub fn focused(client: Arc<Client>) -> Self {
        Self {
            client,
            choice: Choice::Unfocused,
        }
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
        Self { client, choice }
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
        // what the dictation says depends on it.
        let working = list(&self.client).is_ok_and(|agents| {
            agents
                .iter()
                .any(|now| now.pid == agent.pid && now.state == State::Running)
        });
        let reply = self
            .client
            .call_timeout(
                "send_message",
                json!({"id": agent.id, "text": prompt(text)}),
                SUBMIT,
            )
            .map_err(|error| {
                if uncertain(&error) {
                    anyhow!("the worker did not confirm it, so it may have arrived")
                } else {
                    error
                }
            })?;
        if reply["submitted"] == true {
            return Ok(if working { Taken::Queued } else { Taken::Now });
        }
        let reason = serde_json::from_value::<InputBlockReason>(reply["reason"].clone())
            .unwrap_or(InputBlockReason::Unavailable);
        bail!("{}", reason.message().trim_end_matches('.'))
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
            "#{client_pid}\x1f#{pane_id}\x1f#{client_activity}",
        ])
        .unwrap_or_default();
    let clients: Vec<(u32, &str, u64)> = listed
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\x1f');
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
        };
        assert_eq!(name(&agent), "muxscope");
        agent.title = "Fix the overlay".into();
        assert_eq!(name(&agent), "Fix the overlay");
        agent.title = "x".repeat(60);
        assert_eq!(name(&agent), format!("{}…", "x".repeat(47)));
    }
}
