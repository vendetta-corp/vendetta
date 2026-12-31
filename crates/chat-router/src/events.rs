//! Core change events. A read is repeated only after the core reports a
//! change that could alter its answer; without an inbox (scripted control)
//! every read happens on every tick, as before.

use super::{Agent, Router, chats::Flags};
use crate::{app_wire::TopicDeletion, inbox::Inbox};
use anyhow::Result;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};
use vendetta_protocol::{Event, rpc::deletions::WaitingDeletions};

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
    /// describe. Activity is transcripts and typed input, both of which emit
    /// events; an agents event keeps those of unchanged agents, as `carried`.
    idle: HashMap<String, Idle>,
    /// No local deletion request needed work at the last check.
    deletions_settled: bool,
    /// Deletion requests were read under the creation lock since the last
    /// agents event.
    bindings_checked: bool,
    /// The deletions that wait for their computers, by conversation, as last
    /// listed; valid until a deletions event.
    waiting: Option<HashMap<String, TopicDeletion>>,
    /// What `list_history` last listed; valid until a history event.
    history: Option<History>,
    /// Process keys whose transcripts grew since their chats last synced:
    /// those chats go first. Agents events keep it; only a sync clears one.
    written: HashSet<String>,
}

/// One agent's inactivity inspection.
pub(super) struct Idle {
    process_key: String,
    status: super::idle_timeout::IdleStatus,
    at: Instant,
    /// An agents event came since: typed input may have changed it, so it is
    /// asked again once it is [`IDLE_RECHECK`] old.
    carried: bool,
}

/// How long an inspection survives agents events while its agent's listing
/// stays the same. Every change while any agent runs is an agents event; a
/// stop is guarded by the worker's own fresh inspection either way.
const IDLE_RECHECK: Duration = Duration::from_secs(60);

/// The early keys of each conversation that has some.
pub(super) type EarlyKeys = HashMap<String, Vec<String>>;

/// What the router reads from `list_history`.
pub(super) struct History {
    /// Names the owner gave conversations, by conversation key.
    names: HashMap<String, String>,
    /// The conversations whose agent is muted.
    muted: HashSet<String>,
    /// The conversations the owner keeps from auto-delete.
    kept: HashSet<String>,
    /// The conversations that go once idle.
    ephemeral: HashSet<String>,
    /// When auto-delete will remove each stopped conversation it would.
    deletes: HashMap<String, i64>,
    /// The picture drawn for each conversation that has one.
    pictures: HashMap<String, String>,
    /// The project sandbox of each conversation that ran in one.
    sandboxes: HashMap<String, crate::app_wire::AgentSandbox>,
    /// The worker of each conversation another worker of the coordinator ran.
    workers: HashMap<String, crate::app_wire::TopicWorker>,
    checkouts: HashMap<String, crate::app_wire::TopicCheckout>,
    /// The project file that declares each declared conversation.
    declared: HashMap<String, crate::app_wire::Declared>,
    /// Each conversation another person shares with this one.
    shared: HashMap<String, crate::app_wire::SharedFrom>,
    /// Who sees each conversation this person shares.
    shares: HashMap<String, Vec<crate::app_wire::ShareTo>>,
    /// The Master's conversations.
    masters: HashSet<String>,
    /// Every conversation it lists.
    listed: HashSet<String>,
    /// When each conversation last did something.
    pub(super) updated: Arc<HashMap<String, i64>>,
    /// The newest entry of each that ended lately (`missed.rs`).
    ended: Arc<HashMap<String, serde_json::Value>>,
    /// The early keys of each conversation that has some.
    early: Arc<EarlyKeys>,
    /// The process keys that name no conversation, or not their entry's.
    spent: Arc<HashSet<String>>,
}

impl Observed {
    pub(super) fn inbox(&self) -> Option<&Arc<Inbox>> {
        self.inbox.as_ref()
    }
}

impl Router {
    pub(crate) fn set_inbox(&mut self, inbox: Arc<Inbox>) {
        self.transport.unrecorded().set_inbox(inbox.clone());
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
                    let history = self.observed.history.take();
                    let waiting = self.observed.waiting.take();
                    let mut idle = std::mem::take(&mut self.observed.idle);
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
                    // Reads stay current for agents the next discovery finds unchanged,
                    // and history until it changes.
                    if event == Event::Agents {
                        self.observed.current = current;
                        self.observed.previous = previous;
                        self.observed.history = history;
                        self.observed.waiting = waiting;
                        for entry in idle.values_mut() {
                            entry.carried = true;
                        }
                        self.observed.idle = idle;
                    }
                    // A lost event may have been an alert or a prompt's fate.
                    self.alerts.due |= event == Event::Resync;
                    self.live.due |= event == Event::Resync;
                    self.live.overview_due = true;
                    self.notes.due |= event == Event::Resync;
                    if event == Event::Resync {
                        self.person_notes.reread_all();
                    }
                    self.receipts.due |= event == Event::Resync;
                    self.secrets.due |= event == Event::Resync;
                    self.harnesses_read &= event != Event::Resync;
                }
                Event::Harnesses => self.harnesses_read = false,
                Event::Alerts => self.alerts.due = true,
                Event::Secrets { changed } => self.secrets.changed(&changed),
                Event::Workers => self.secret_workers_changed(),
                Event::Live => self.live.due = true,
                Event::Notes => self.notes.due = true,
                Event::Prompts => self.receipts.due = true,
                Event::Shares => {
                    self.shared.due = true;
                    self.person_notes.reread_all();
                }
                Event::PersonNotes { conversation_key } => {
                    self.person_notes.changed(conversation_key);
                }
                // A link came up or went: a note written meanwhile has no event here.
                Event::People => self.person_notes.reread_all(),
                Event::Transcript { process_key } => {
                    self.silent.alive(&process_key);
                    self.observed.current.remove(&process_key);
                    self.observed.written.insert(process_key.clone());
                    self.observed
                        .idle
                        .retain(|_, idle| idle.process_key != process_key);
                }
                Event::History | Event::Deletions => {
                    self.observed.deletions_settled = false;
                    self.observed.history = None;
                    self.observed.waiting = None;
                    self.chats_changed();
                }
                Event::Tasks
                | Event::Schedules
                | Event::Dictation
                | Event::Notifications
                | Event::Activity { .. }
                | Event::Coordinator
                | Event::ChatLog { .. }
                | Event::Groups
                | Event::Canvas
                | Event::Projects
                | Event::Teams
                | Event::Order
                | Event::Pins
                | Event::ListOrder
                | Event::Actions
                | Event::Sandboxes
                | Event::ProjectFiles
                | Event::Jobs
                | Event::Sharing
                | Event::ProxyTargets
                | Event::ExposeTargets
                | Event::Services
                | Event::ServiceCall { .. }
                | Event::ServiceCancelled { .. }
                | Event::Ui { .. }
                | Event::UiCall { .. }
                | Event::UiWanted { .. }
                | Event::HostCall { .. }
                | Event::HostCallEnded { .. }
                | Event::FocusMaster { .. }
                | Event::AgentStarted(_)
                | Event::AgentExited(_)
                | Event::Choosers => {}
            }
        }
    }

    /// Lists the agents anew: the last listing left out those of the harnesses the
    /// worker did not list then.
    pub(super) fn list_again(&mut self) {
        let observed = &mut self.observed;
        observed.previous = observed.agents.take().or_else(|| observed.previous.take());
        observed.deletions_settled = false;
        observed.bindings_checked = false;
    }

    /// Discovery for periodic work: reuses the last result until the core
    /// reports a change. Guarded actions keep calling `discover` directly.
    pub(super) fn discover_observed(&mut self) -> Result<Vec<Agent>> {
        self.apply_events();
        // Read before the held listing is taken: a change of it drops that.
        self.harnesses();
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

    /// When each conversation last did something, while events keep the history current.
    pub(super) fn history_updated(&mut self) -> Option<Arc<HashMap<String, i64>>> {
        self.observed.inbox.as_ref()?;
        Some(self.history()?.updated.clone())
    }

    /// The entries of those that ended lately, beside [`Self::history_updated`].
    pub(super) fn history_ended(&mut self) -> Option<Arc<HashMap<String, serde_json::Value>>> {
        self.observed.inbox.as_ref()?;
        Some(self.history()?.ended.clone())
    }

    /// The name the owner gave a conversation, if any.
    pub(super) fn owner_name(&mut self, conversation_key: &str) -> Option<String> {
        self.history()?.names.get(conversation_key).cloned()
    }

    /// Every name the owner gave, while events keep the history current;
    /// without them, `None` rather than a read each call.
    pub(super) fn owner_names(&mut self) -> Option<HashMap<String, String>> {
        self.observed.inbox.as_ref()?;
        Some(self.history()?.names.clone())
    }

    /// What history lists for each conversation's chat (muted, kept, and
    /// when auto-delete removes it); `None` when it cannot be read.
    pub(super) fn history_flags(&mut self) -> Option<HashMap<String, Flags>> {
        let has_master = self.has_master;
        let history = self.history()?;
        let keys = history
            .muted
            .iter()
            .chain(&history.kept)
            .chain(&history.ephemeral)
            .chain(history.deletes.keys())
            .chain(history.pictures.keys())
            .chain(history.sandboxes.keys())
            .chain(history.workers.keys())
            .chain(history.checkouts.keys())
            .chain(history.declared.keys())
            .chain(history.shared.keys())
            .chain(history.shares.keys())
            .chain(&history.masters)
            .chain(&history.listed);
        Some(
            keys.map(|key| {
                let flags = Flags {
                    muted: history.muted.contains(key),
                    kept: history.kept.contains(key),
                    ephemeral: history.ephemeral.contains(key),
                    deletes_ms: history.deletes.get(key).copied(),
                    picture: history.pictures.get(key).cloned(),
                    sandbox: history.sandboxes.get(key).cloned(),
                    worker: history.workers.get(key).cloned(),
                    local: history.listed.contains(key) && !history.workers.contains_key(key),
                    checkout: history.checkouts.get(key).cloned(),
                    declared: history.declared.get(key).cloned(),
                    shared: history.shared.get(key).cloned(),
                    shares: history.shares.get(key).cloned().unwrap_or_default(),
                    master: has_master && history.masters.contains(key),
                    // Exited: nothing to reload, no status to go stale.
                    reload_pending: false,
                    stale_ms: None,
                    limit_resets_ms: None,
                    background: None,
                    turn_started_ms: None,
                    permission_mode: None,
                    stopping_ms: None,
                    stale_build: None,
                    // The teams' listing places exited ones.
                    managers: Vec::new(),
                    provider: String::new(),
                };
                (key.clone(), flags)
            })
            .collect(),
        )
    }

    /// The early keys the history gives, by conversation, and the process
    /// keys it says are spent; none while it cannot be read.
    pub(super) fn history_early(&mut self) -> (Arc<EarlyKeys>, Arc<HashSet<String>>) {
        self.history()
            .map(|history| (history.early.clone(), history.spent.clone()))
            .unwrap_or_default()
    }

    /// History read once per history change (on every call without events).
    fn history(&mut self) -> Option<&History> {
        self.apply_events();
        if self.observed.history.is_none() || self.observed.inbox.is_none() {
            let listed = self.call("list_history", serde_json::json!({})).ok()?;
            let entries = listed["entries"].as_array()?;
            let key =
                |entry: &serde_json::Value| entry["conversation_key"].as_str().map(str::to_owned);
            self.observed.history = Some(History {
                names: entries
                    .iter()
                    .filter(|entry| entry["named"] == true)
                    .filter_map(|entry| Some((key(entry)?, entry["title"].as_str()?.to_owned())))
                    .collect(),
                muted: entries
                    .iter()
                    .filter(|entry| entry["muted"] == true)
                    .filter_map(key)
                    .collect(),
                kept: entries
                    .iter()
                    .filter(|entry| entry["kept"] == true)
                    .filter_map(key)
                    .collect(),
                ephemeral: entries
                    .iter()
                    .filter(|entry| entry["ephemeral"] == true)
                    .filter_map(key)
                    .collect(),
                deletes: entries
                    .iter()
                    .filter_map(|entry| Some((key(entry)?, entry["deletes_ms"].as_i64()?)))
                    .collect(),
                pictures: entries
                    .iter()
                    .filter_map(|entry| Some((key(entry)?, entry["picture"].as_str()?.to_owned())))
                    .collect(),
                sandboxes: entries
                    .iter()
                    .filter_map(|entry| {
                        Some((key(entry)?, crate::app_wire::sandbox_from_entry(entry)?))
                    })
                    .collect(),
                workers: entries
                    .iter()
                    .filter_map(|entry| {
                        let worker = serde_json::from_value(entry["worker"].clone()).ok()?;
                        Some((key(entry)?, crate::app_wire::worker_from_info(&worker)?))
                    })
                    .collect(),
                checkouts: entries
                    .iter()
                    .filter_map(|entry| {
                        Some((key(entry)?, crate::app_wire::checkout_from_entry(entry)?))
                    })
                    .collect(),
                declared: entries
                    .iter()
                    .filter_map(|entry| {
                        Some((key(entry)?, crate::app_wire::declared_from_entry(entry)?))
                    })
                    .collect(),
                shared: entries
                    .iter()
                    .filter_map(|entry| {
                        Some((key(entry)?, crate::app_wire::shared_from_entry(entry)?))
                    })
                    .collect(),
                shares: entries
                    .iter()
                    .filter_map(|entry| {
                        let shares = crate::app_wire::shares_from_entry(entry);
                        (!shares.is_empty()).then(|| Some((key(entry)?, shares)))?
                    })
                    .collect(),
                masters: entries
                    .iter()
                    .filter(|entry| entry["master"] == true)
                    .filter_map(key)
                    .collect(),
                listed: entries.iter().filter_map(key).collect(),
                updated: Arc::new(entries.iter().fold(HashMap::new(), |mut updated, entry| {
                    if let Some((key, at)) = key(entry).zip(entry["updated_ms"].as_i64()) {
                        let last = updated.entry(key).or_insert(at);
                        *last = at.max(*last);
                    }
                    updated
                })),
                ended: Arc::new(
                    // The newest come first.
                    entries
                        .iter()
                        .rev()
                        .filter(|entry| super::missed::ended_lately(entry))
                        .filter_map(|entry| Some((key(entry)?, entry.clone())))
                        .collect(),
                ),
                early: Arc::new(
                    entries
                        .iter()
                        .filter_map(|entry| {
                            let early = serde_json::from_value(entry.get("early_keys")?.clone());
                            Some((key(entry)?, early.ok()?))
                        })
                        .collect(),
                ),
                spent: Arc::new(
                    entries
                        .iter()
                        .filter(|entry| entry["process_key_spent"] == true)
                        .filter_map(|entry| Some(entry["process_key"].as_str()?.to_owned()))
                        .collect(),
                ),
            });
        }
        self.observed.history.as_ref()
    }

    /// Remember a successful discovery; a later event invalidates it.
    pub(super) fn observe_agents(&mut self, agents: &[Agent]) {
        if let Some(previous) = &self.observed.previous {
            // An inspection outlives an agents event only for an agent the
            // event did not change.
            self.observed.idle.retain(|_, idle| {
                let listed = |agents: &[Agent]| {
                    agents
                        .iter()
                        .find(|agent| agent.process_key == idle.process_key)
                        .cloned()
                };
                !idle.carried
                    || matches!((listed(agents), listed(previous)),
                        (Some(now), Some(then)) if now == then)
            });
        }
        // Against the last listing seen, the event's or one read since it: a
        // listing read outside the event path (a press's own) that already
        // holds a change must not hide it from the event that announces it.
        let previous = self
            .observed
            .previous
            .take()
            .or_else(|| self.observed.agents.clone());
        if previous.as_deref() != Some(agents) {
            self.chats_changed();
        }
        if let Some(previous) = previous {
            for agent in agents.iter().filter(|agent| !previous.contains(agent)) {
                self.silent.alive(&agent.process_key);
            }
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

    /// The last listing, while no agents event came since.
    pub(super) fn held_agents(&self) -> Option<Vec<Agent>> {
        self.observed.agents.clone()
    }

    /// Whether what was listed is held, so an event says when it changes.
    pub(super) fn listings_held(&self) -> bool {
        self.observed.agents.is_some() && self.observed.waiting.is_some()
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

    /// Mark an agent's reads current after a complete, successful sync of `agent`. One listed
    /// otherwise since, as when the reads themselves took the event, is read again: what it
    /// waits on now was not asked for, and no other event need come.
    pub(super) fn reads_complete(&mut self, agent: &Agent) {
        let observed = &mut self.observed;
        let failed = observed.failed.remove(&agent.process_key);
        let listed = observed.agents.as_ref().or(observed.previous.as_ref());
        let as_listed = listed.is_some_and(|agents| agents.contains(agent));
        if observed.inbox.is_some() && !failed && as_listed {
            observed.current.insert(agent.process_key.clone());
        }
    }

    pub(super) fn begin_reads(&mut self, process_key: &str) {
        self.observed.failed.remove(process_key);
    }

    pub(super) fn cached_idle(
        &self,
        agent: &Agent,
        timeout_secs: u64,
    ) -> Option<super::idle_timeout::IdleStatus> {
        self.observed.inbox.as_ref()?;
        let recheck = IDLE_RECHECK.min(Duration::from_secs((timeout_secs / 2).max(10)));
        self.observed
            .idle
            .get(&agent.conversation_key)
            .filter(|idle| idle.process_key == agent.process_key)
            .filter(|idle| !idle.carried || idle.at.elapsed() < recheck)
            .map(|idle| idle.status.clone())
    }

    pub(super) fn remember_idle(
        &mut self,
        agent: &Agent,
        status: &super::idle_timeout::IdleStatus,
    ) {
        if self.observed.inbox.is_some() {
            self.observed.idle.insert(
                agent.conversation_key.clone(),
                Idle {
                    process_key: agent.process_key.clone(),
                    status: status.clone(),
                    at: Instant::now(),
                    carried: false,
                },
            );
        }
    }

    /// The owner's deletions that wait for their computers, by conversation;
    /// none while they can't be read.
    pub(super) fn waiting_deletions(&mut self) -> HashMap<String, TopicDeletion> {
        if let (Some(_), Some(waiting)) = (&self.observed.inbox, &self.observed.waiting) {
            return waiting.clone();
        }
        let listed = self
            .call("waiting_deletions", serde_json::json!({}))
            .and_then(|listed| Ok(serde_json::from_value::<WaitingDeletions>(listed)?));
        let Ok(listed) = listed else {
            return HashMap::new();
        };
        let waiting: HashMap<_, _> = listed
            .deletions
            .into_iter()
            .map(|one| {
                let told = crate::app_wire::deletion_from_info(one.deletion);
                (one.conversation_key, told)
            })
            .collect();
        self.observed.waiting = Some(waiting.clone());
        waiting
    }

    /// They changed by a call made here.
    pub(super) fn reread_waiting_deletions(&mut self) {
        self.observed.waiting = None;
        self.chats_changed();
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
            || agents
                .iter()
                .any(|agent| !self.has_topic(&agent.conversation_key))
    }

    pub(super) fn bindings_checked(&mut self) {
        self.observed.bindings_checked = self.observed.inbox.is_some();
    }
}
