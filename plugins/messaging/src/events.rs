//! Core change events. A read is repeated only after the core reports a
//! change that could alter its answer; without an inbox (scripted control)
//! every read happens on every tick, as before.

use super::{Agent, Router};
use crate::inbox::Inbox;
use anyhow::Result;
use muxscope_protocol::Event;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

#[derive(Default)]
pub(super) struct Observed {
    inbox: Option<Arc<Inbox>>,
    /// The last discovery, valid until an agents event.
    agents: Option<Vec<Agent>>,
    /// Process keys whose transcript, progress, todo, and question reads are
    /// current. An agents event clears those of agents whose listing changed,
    /// whose state can change what they return; a resync clears all.
    current: HashSet<String>,
    /// The discovery before an agents event, to tell which agents changed.
    previous: Option<Vec<super::Agent>>,
    /// Reads that failed this tick; their keys never become current.
    failed: HashSet<String>,
    /// Inactivity inspections by conversation key, with the process they
    /// describe. Activity is transcripts and typed input, both of which emit events.
    idle: HashMap<String, (String, super::idle_timeout::IdleStatus)>,
    /// No local deletion request needed work at the last check.
    deletions_settled: bool,
    /// Deletion requests were read under the creation lock since the last
    /// agents event.
    bindings_checked: bool,
    /// Names the owner gave conversations, by conversation key, as
    /// `list_history` last listed them; valid until a history event.
    names: Option<HashMap<String, String>>,
    /// Process keys whose transcripts grew since their chats last synced:
    /// those chats go first. Agents events keep it; only a sync clears one.
    written: HashSet<String>,
}

impl Observed {
    pub(super) fn inbox(&self) -> Option<&Arc<Inbox>> {
        self.inbox.as_ref()
    }
}

impl Router {
    pub(crate) fn set_inbox(&mut self, inbox: Arc<Inbox>) {
        self.transport.set_inbox(inbox.clone());
        self.observed = Observed {
            inbox: Some(inbox),
            ..Observed::default()
        };
    }

    pub(super) fn apply_events(&mut self) {
        let Some(inbox) = &self.observed.inbox else {
            return;
        };
        for event in inbox.take() {
            match event {
                Event::Agents | Event::Resync => {
                    let inbox = self.observed.inbox.take();
                    let written = std::mem::take(&mut self.observed.written);
                    let current = std::mem::take(&mut self.observed.current);
                    let previous = self
                        .observed
                        .agents
                        .take()
                        .or_else(|| self.observed.previous.take());
                    self.observed = Observed {
                        inbox,
                        written,
                        ..Observed::default()
                    };
                    // Reads stay current for agents the next discovery finds unchanged.
                    if event == Event::Agents {
                        self.observed.current = current;
                        self.observed.previous = previous;
                    }
                    // A lost event may have been an alert.
                    self.alerts.due |= event == Event::Resync;
                }
                Event::Alerts => self.alerts.due = true,
                Event::Transcript { process_key } => {
                    self.observed.current.remove(&process_key);
                    self.observed.written.insert(process_key.clone());
                    self.observed
                        .idle
                        .retain(|_, (process, _)| *process != process_key);
                }
                Event::History | Event::Deletions => {
                    self.observed.deletions_settled = false;
                    self.observed.names = None;
                }
                Event::Tasks
                | Event::Dictation
                | Event::Notifications
                | Event::Canvas
                | Event::Teams
                | Event::Actions => {}
            }
        }
    }

    /// Discovery for periodic work: reuses the last result until the core
    /// reports a change. Guarded actions keep calling `discover` directly.
    pub(super) fn discover_observed(&mut self) -> Result<Vec<Agent>> {
        self.apply_events();
        if self.observed.inbox.is_some()
            && let Some(agents) = self.observed.agents.clone()
        {
            self.personal_master = self
                .master(&agents)
                .map(|master| (master.conversation_key.clone(), master.process_key.clone()));
            return Ok(agents);
        }
        self.discover()
    }

    /// The name the owner gave a conversation, if any, read from history once
    /// per history change (on every call without events).
    pub(super) fn owner_name(&mut self, conversation_key: &str) -> Option<String> {
        self.apply_events();
        if self.observed.names.is_none() {
            let history = self.call("list_history", serde_json::json!({})).ok()?;
            let names: HashMap<String, String> = history["entries"]
                .as_array()?
                .iter()
                .filter(|entry| entry["named"] == true)
                .filter_map(|entry| {
                    Some((
                        entry["conversation_key"].as_str()?.to_owned(),
                        entry["title"].as_str()?.to_owned(),
                    ))
                })
                .collect();
            if self.observed.inbox.is_none() {
                return names.get(conversation_key).cloned();
            }
            self.observed.names = Some(names);
        }
        self.observed.names.as_ref()?.get(conversation_key).cloned()
    }

    /// Remember a successful discovery; a later event invalidates it.
    pub(super) fn observe_agents(&mut self, agents: &[Agent]) {
        if let Some(previous) = self.observed.previous.take() {
            self.observed.current.retain(|process_key| {
                let now = agents
                    .iter()
                    .find(|agent| &agent.process_key == process_key);
                let then = previous
                    .iter()
                    .find(|agent| &agent.process_key == process_key);
                matches!((now, then), (Some(now), Some(then)) if now == then)
            });
        }
        if self.observed.inbox.is_some() {
            self.observed.agents = Some(agents.to_vec());
        }
    }

    /// Whether this agent's reads must run: always without events.
    pub(super) fn read_due(&self, process_key: &str) -> bool {
        self.observed.inbox.is_none() || !self.observed.current.contains(process_key)
    }

    pub(super) fn read_failed(&mut self, process_key: &str) {
        self.observed.failed.insert(process_key.to_owned());
    }

    /// Whether this agent wrote to its transcript since its chat last synced;
    /// without events, any agent may have.
    pub(super) fn wrote(&self, process_key: &str) -> bool {
        self.observed.inbox.is_none() || self.observed.written.contains(process_key)
    }

    /// Its chat synced: what it wrote has been read.
    pub(super) fn synced(&mut self, process_key: &str) {
        self.observed.written.remove(process_key);
    }

    /// Forgets what agents no longer live wrote.
    pub(super) fn keep_written(&mut self, live: &HashSet<&str>) {
        self.observed
            .written
            .retain(|process_key| live.contains(process_key.as_str()));
    }

    /// Mark an agent's reads current after a complete, successful sync.
    pub(super) fn reads_complete(&mut self, process_key: &str) {
        if self.observed.inbox.is_some() && !self.observed.failed.remove(process_key) {
            self.observed.current.insert(process_key.to_owned());
        }
    }

    pub(super) fn begin_reads(&mut self, process_key: &str) {
        self.observed.failed.remove(process_key);
    }

    pub(super) fn cached_idle(&self, agent: &Agent) -> Option<super::idle_timeout::IdleStatus> {
        self.observed.inbox.as_ref()?;
        self.observed
            .idle
            .get(&agent.conversation_key)
            .filter(|(process, _)| *process == agent.process_key)
            .map(|(_, status)| status.clone())
    }

    pub(super) fn remember_idle(
        &mut self,
        agent: &Agent,
        status: &super::idle_timeout::IdleStatus,
    ) {
        if self.observed.inbox.is_some() {
            self.observed.idle.insert(
                agent.conversation_key.clone(),
                (agent.process_key.clone(), status.clone()),
            );
        }
    }

    pub(super) fn deletions_due(&mut self) -> bool {
        self.apply_events();
        self.observed.inbox.is_none() || !self.observed.deletions_settled
    }

    pub(super) fn deletions_settled(&mut self, settled: bool) {
        self.observed.deletions_settled = settled && self.observed.inbox.is_some();
    }

    /// Whether reconciliation must reread deletion requests under the
    /// creation lock: a deletion is confirmed before its agent exits, so after
    /// any change to the agents (always, without events), and while a
    /// conversation lacks a topic and could gain one.
    pub(super) fn bindings_due(&mut self, agents: &[Agent]) -> bool {
        self.apply_events();
        self.observed.inbox.is_none()
            || !self.observed.bindings_checked
            || agents.iter().any(|agent| {
                !self
                    .state
                    .topics
                    .iter()
                    .any(|topic| topic.conversation_key == agent.conversation_key)
            })
    }

    pub(super) fn bindings_checked(&mut self) {
        self.observed.bindings_checked = self.observed.inbox.is_some();
    }
}
