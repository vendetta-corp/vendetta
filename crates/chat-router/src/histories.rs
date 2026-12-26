//! Reading chats' earlier messages from their transcripts, for a transport that keeps none
//! (`wants_history`), as after the plugin restarted. No read holds up a tick: each goes on a
//! thread of its own, one a worker (a lane) and few at once, so a worker that hangs delays its
//! own chats alone. First the chats an app opened, then running agents', then the exited ones
//! the transport names (`recent_histories`); any other waits until an app opens it.

use super::{Agent, Capability, Router, Topic, sandboxes, unique};
use crate::{Destination, HistoryEntry, backend::Backend, inbox::Inbox};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::Path,
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, Sender},
    },
    time::{Duration, Instant},
};
use vendetta_protocol_rt::Client;

/// Reads at once, over every worker. One slower than `SLOW` no longer counts: a worker that
/// hangs takes no other's turn.
const READS: usize = 4;
/// Of those, reads of exited chats no app opened.
const QUIET_READS: usize = 2;
const SLOW: Duration = Duration::from_secs(5);
/// How long a chat whose history could not be read waits to be read again, doubled
/// with each failure up to `RETRY_MAX`; `VENDETTA_TEST_HISTORY_RETRY_MS` in a test.
const RETRY: Duration = Duration::from_secs(30);
const RETRY_MAX: Duration = Duration::from_secs(3600);
/// How long a worker out of reach is not asked, doubled up to `AWAY_MAX`; one read then
/// tries it for all its chats.
const AWAY: Duration = Duration::from_secs(5);
const AWAY_MAX: Duration = Duration::from_secs(60);
/// One call of a read, past what the coordinator gives the worker it asks.
const CALL: Duration = Duration::from_secs(70);
/// How long a lane keeps its connection with nothing to read.
const LINGER: Duration = Duration::from_secs(5);

/// One chat's history to read.
struct Job {
    key: String,
    process_key: String,
    /// The agent's handle, on the router's own connection only.
    id: Option<String>,
    live: bool,
    /// Another worker may hold a key that names none (`away_from_worker`).
    fleet: bool,
}

/// A chat's transcript as its worker gave it.
struct Transcript {
    messages: Vec<HistoryEntry>,
    prompts: Value,
    /// Where its files are, on this host.
    cwd: Option<String>,
}

struct Done {
    key: String,
    /// None when no worker has the conversation any more.
    read: Result<Option<Transcript>>,
}

/// One worker's reads: its connection, and since when one runs.
#[derive(Default)]
struct Lane {
    client: Arc<Mutex<Option<Client>>>,
    /// The chat being read, and since when.
    reading: Option<(String, Instant)>,
    used: Option<Instant>,
    /// Out of reach: when it is asked again, and its failures in a row.
    away: Option<(Instant, u32)>,
}

pub(super) struct Histories {
    lanes: HashMap<String, Lane>,
    sender: Sender<Done>,
    done: Receiver<Done>,
    /// Read, and over the transport's budget for one tick: shown on a later one.
    held: Vec<(String, Vec<HistoryEntry>)>,
    /// When each chat whose own read failed is read again, and its failures in a row.
    retry: HashMap<String, (Instant, u32)>,
    /// Exited chats to read though no app opened them; none before the first tick.
    quiet: Option<VecDeque<String>>,
}

impl Default for Histories {
    fn default() -> Self {
        let (sender, done) = mpsc::channel();
        Self {
            lanes: HashMap::new(),
            sender,
            done,
            held: Vec::new(),
            retry: HashMap::new(),
            quiet: None,
        }
    }
}

impl Histories {
    /// Drops what is known of a conversation's reads.
    pub(super) fn forget(&mut self, key: &str) {
        self.retry.remove(key);
        self.held.retain(|(held, _)| held != key);
        for lane in self.lanes.values_mut() {
            // Its thread still runs: the lane stays taken until it answers.
            if let Some((reading, _)) = &mut lane.reading
                && reading == key
            {
                reading.clear();
            }
        }
    }

    /// Whether `key` is being read.
    pub(super) fn reads(&self, key: &str) -> bool {
        let lane = self.lanes.get(&lane_of(key));
        lane.is_some_and(|lane| lane.reading.as_ref().is_some_and(|(at, _)| at == key))
    }

    /// `old` goes by `key` now.
    pub(super) fn rekey(&mut self, old: &str, key: &str) {
        for name in [old, key] {
            self.forget(name);
        }
        for waiting in self.quiet.iter_mut().flatten() {
            if waiting == old {
                key.clone_into(waiting);
            }
        }
    }

    fn waits(&self, key: &str) -> bool {
        self.retry
            .get(key)
            .is_some_and(|(due, _)| Instant::now() < *due)
    }

    fn away(&self, key: &str) -> bool {
        self.lanes
            .get(&lane_of(key))
            .and_then(|lane| lane.away)
            .is_some_and(|(due, _)| Instant::now() < due)
    }

    /// Whether `key` may be read now, `most` reads running at once.
    fn free(&self, key: &str, most: usize) -> bool {
        let running = |lane: &&Lane| {
            lane.reading
                .as_ref()
                .is_some_and(|(_, since)| since.elapsed() < SLOW)
        };
        !self.waits(key)
            && !self.away(key)
            && self
                .lanes
                .get(&lane_of(key))
                .is_none_or(|lane| lane.reading.is_none())
            && self.lanes.values().filter(running).count() < most
    }

    /// Reads `job` on a thread of its lane's; `inbox` wakes the router with what it gave.
    fn start(&mut self, job: Job, router: &Arc<Client>, inbox: Option<Arc<Inbox>>) {
        let lane = self.lanes.entry(lane_of(&job.key)).or_default();
        lane.reading = Some((job.key.clone(), Instant::now()));
        let (client, router, sender) = (lane.client.clone(), router.clone(), self.sender.clone());
        let key = job.key.clone();
        let spawned = vendetta_instance::Builder::new()
            .name("chat history".into())
            .spawn(move || {
                let read = read_over(&job, &client, &router);
                let _ = sender.send(Done { key: job.key, read });
                if let Some(inbox) = inbox {
                    inbox.notify();
                }
            });
        if let Err(error) = spawned {
            let read = Err(error.into());
            let _ = self.sender.send(Done { key, read });
        }
    }

    /// Lets go of connections with nothing to read, and of lanes with nothing to remember.
    fn rest(&mut self) {
        self.lanes.retain(|_, lane| {
            lane.reading.is_some()
                || lane.away.is_some()
                || lane.used.is_some_and(|used| used.elapsed() < LINGER)
        });
    }
}

/// The lane a conversation's reads go through: its worker, person or sandbox.
fn lane_of(key: &str) -> String {
    if let Some((worker, _)) = vendetta_protocol::worker_identity(key) {
        format!("worker {worker}")
    } else if let Some((person, _)) = vendetta_protocol::peer_identity(key) {
        format!("person {person}")
    } else if let Some((sandbox, _)) = vendetta_protocol::sandbox_identity(key) {
        format!("sandbox {sandbox}")
    } else {
        String::new()
    }
}

/// Whether a read failed for all of its lane's chats: the way there is down or
/// busy, rather than one transcript unreadable.
fn unreachable(error: &anyhow::Error) -> bool {
    if error
        .chain()
        .any(|cause| cause.is::<vendetta_protocol_rt::Uncertain>() || cause.is::<std::io::Error>())
    {
        return true;
    }
    let text = format!("{error:#}");
    [
        "worker_unreachable",
        "coordinator_unreachable",
        "coordinator_busy",
        "Control connection",
        "Control socket",
    ]
    .iter()
    .any(|code| text.contains(code))
}

fn read_over(
    job: &Job,
    client: &Mutex<Option<Client>>,
    router: &Client,
) -> Result<Option<Transcript>> {
    let mut client = client.lock().unwrap();
    if client.as_ref().is_none_or(Client::closed) {
        *client = router.open_sibling()?;
    }
    let read = {
        let client = client.as_ref().context("Control socket not named")?;
        read(job, &mut |method, args| {
            client.call_timeout(method, args, CALL)
        })
    };
    // One that did not answer in time may answer yet: never on this connection.
    if read.as_ref().is_err_and(unreachable) {
        *client = None;
    }
    read
}

/// Reads one chat's transcript through `ask`.
fn read(
    job: &Job,
    ask: &mut dyn FnMut(&str, Value) -> Result<Value>,
) -> Result<Option<Transcript>> {
    let mut entry = Value::Null;
    let id = match &job.id {
        Some(id) => id.clone(),
        None => {
            entry = entry_of(job, ask)?;
            if entry.is_null() && job.live {
                // Not in the history yet: by its agent's own handle.
                let listed = ask("list_agents", json!({}))?;
                entry = listed["agents"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|agent| agent["conversation_key"] == job.key.as_str())
                    .cloned()
                    .context("Its agent is not listed now")?;
            }
            if entry.is_null() {
                return Ok(None);
            }
            entry["id"]
                .as_str()
                .context("A history entry without an id")?
                .to_owned()
        }
    };
    // The app always shows thinking, marked for each device to show or hide.
    let answer = ask(
        "read_agent_history",
        json!({"id": id, "responses": true, "reasoning": true}),
    )?;
    let messages: Vec<HistoryEntry> = serde_json::from_value(answer["messages"].clone())?;
    // Best effort, as wherever prompts are labelled.
    let prompts = match messages.iter().any(|message| message.owner) {
        true => ask("prompts", json!({"conversation_key": job.key})).unwrap_or_default(),
        false => Value::Null,
    };
    let cwd = entry["cwd"]
        .as_str()
        .filter(|cwd| !cwd.is_empty() && entry.get("sandbox").is_none_or(Value::is_null))
        .map(str::to_owned);
    Ok(Some(Transcript {
        messages,
        prompts,
        cwd,
    }))
}

/// The history entry of a job's conversation, null when nothing has it. A listing that
/// could not ask everyone fails: the conversation is then unread, never empty.
fn entry_of(job: &Job, ask: &mut dyn FnMut(&str, Value) -> Result<Value>) -> Result<Value> {
    let mut listed = ask("list_history", json!({"conversation_key": job.key}))?;
    let mine = |entry: &&Value| entry["conversation_key"] == job.key.as_str();
    let entries = listed["entries"].as_array();
    let entries = || entries.into_iter().flatten().filter(mine);
    if let Some(entry) = entries()
        .find(|entry| entry["process_key"] == job.process_key.as_str())
        .or_else(|| entries().next())
    {
        return Ok(entry.clone());
    }
    if job.fleet && vendetta_protocol::worker_identity(&job.key).is_none() {
        // The worker this one is relayed to answers a plain key from its own history
        // alone; asked for a list, every worker does, another's under its wrapped key.
        listed = ask("list_history", json!({"conversation_keys": [job.key]}))?;
        let own = |entry: &&Value| {
            entry["conversation_key"].as_str().is_some_and(|key| {
                vendetta_protocol::worker_identity(key).map_or(key, |(_, own)| own) == job.key
            })
        };
        if let Some(entry) = listed["entries"].as_array().into_iter().flatten().find(own) {
            return Ok(entry.clone());
        }
    }
    if listed["incomplete"] == true {
        bail!("worker_unreachable: a worker that may have it did not answer");
    }
    Ok(Value::Null)
}

impl Router {
    /// Whether this chat's history is still to be read.
    fn unread_history(&mut self, topic: usize) -> bool {
        let Topic {
            deleted,
            superseded,
            destination,
            conversation_key,
            provider,
            ..
        } = &self.state.topics[topic];
        if *deleted
            || *superseded
            || destination.is_none()
            || self.history_shown.contains(conversation_key)
        {
            return false;
        }
        let provider = provider.clone();
        self.has(&provider, Capability::Transcripts)
    }

    /// The chat of a conversation, while it has one.
    fn history_chat(&self, key: &str) -> Option<(usize, Destination)> {
        self.state
            .topics
            .iter()
            .position(|topic| topic.conversation_key == key && !topic.deleted && !topic.superseded)
            .and_then(|index| Some((index, self.state.topics[index].destination.clone()?)))
    }

    /// A running agent's chat shows its history, read once per conversation and process.
    /// Failures only cost the backfill; routing never depends on it.
    pub(super) fn show_history(&mut self, agent: &Agent) {
        if self.transport.capabilities().wants_history
            && !self.history_shown.contains(&agent.conversation_key)
            && self.has(agent.provider.as_str(), Capability::Transcripts)
            && self.histories.free(&agent.conversation_key, READS)
        {
            self.read_history(&agent.conversation_key, Some(agent));
        }
    }

    fn read_history(&mut self, key: &str, agent: Option<&Agent>) {
        let Some((index, destination)) = self.history_chat(key) else {
            return;
        };
        self.history_shown.insert(key.to_owned());
        let process_key = agent.map_or(&self.state.topics[index].process_key, |agent| {
            &agent.process_key
        });
        let mut job = Job {
            key: key.to_owned(),
            process_key: process_key.clone(),
            id: None,
            live: agent.is_some(),
            fleet: self.transport.capabilities().away_from_worker,
        };
        if let Backend::Client(client) = &self.control {
            let client = client.clone();
            let inbox = self.observed.inbox().cloned();
            self.transport.unrecorded().history_reading(&destination);
            self.histories.start(job, &client, inbox);
            return;
        }
        // A scripted worker answers at once.
        job.id = agent.map(|agent| agent.id.clone());
        let control = self.control.clone();
        let read = read(&job, &mut |method, args| control.call(method, args));
        self.history_read(Done { key: job.key, read });
    }

    /// Shows what was read since the last tick, and reads the chats whose turn it is.
    pub(super) fn read_histories(&mut self, agents: &[Agent]) {
        if !self.transport.capabilities().wants_history {
            return;
        }
        if self.histories.quiet.is_none() {
            self.begin_histories();
        }
        for (key, entries) in std::mem::take(&mut self.histories.held) {
            self.show_entries(key, entries);
        }
        while let Ok(done) = self.histories.done.try_recv() {
            self.history_read(done);
        }
        self.histories.rest();
        // What waits to be shown is in memory: no more is read behind it.
        if !self.histories.held.is_empty() {
            return;
        }
        self.retry_histories();
        let running = |key: &str| {
            agents
                .iter()
                .find(|agent| agent.conversation_key == key && unique(agents, agent))
        };
        for destination in self.transport.unrecorded().opened_histories() {
            let topics = self.state.topics.iter();
            let Some(index) = topics
                .enumerate()
                .filter(|(_, topic)| !topic.deleted && !topic.superseded)
                .find(|(_, topic)| topic.destination.as_ref() == Some(&destination))
                .map(|(index, _)| index)
            else {
                continue;
            };
            if !self.unread_history(index) {
                continue;
            }
            let key = self.state.topics[index].conversation_key.clone();
            if self.histories.free(&key, READS) {
                self.read_history(&key, running(&key));
            } else if self.histories.away(&key) {
                self.say_history(&destination, true);
            }
        }
        for agent in agents.iter().filter(|agent| unique(agents, agent)) {
            self.show_history(agent);
        }
        let mut waiting = self.histories.quiet.take().unwrap_or_default();
        let mut later = VecDeque::new();
        let mut read = 0;
        while read < QUIET_READS
            && let Some(key) = waiting.pop_front()
        {
            let Some((index, _)) = self.history_chat(&key) else {
                continue;
            };
            if running(&key).is_some() || !self.unread_history(index) {
                continue;
            }
            if self.histories.free(&key, QUIET_READS) {
                read += 1;
                self.read_history(&key, None);
                // Read again should it fail; passed over once it is read.
            }
            later.push_back(key);
        }
        // Those tried go last: one worker's never hold up the next's.
        waiting.extend(later);
        self.histories.quiet = Some(waiting);
    }

    /// What this router finds when it starts: chats the transport still holds, as after its
    /// connection was lost, are not read again; it says which others wait for their history.
    fn begin_histories(&mut self) {
        let mut waiting = HashSet::new();
        for index in 0..self.state.topics.len() {
            if !self.unread_history(index) {
                continue;
            }
            let topic = &self.state.topics[index];
            let (Some(destination), key) = (&topic.destination, &topic.conversation_key) else {
                continue;
            };
            if self.transport.holds_history(destination) {
                self.history_shown.insert(key.clone());
            } else {
                waiting.insert(destination.clone());
            }
        }
        let transport = self.transport.unrecorded();
        transport.histories_waiting(&waiting);
        let recent = transport.recent_histories();
        let topics: HashMap<&Destination, &str> = self
            .state
            .topics
            .iter()
            .filter(|topic| !topic.deleted && !topic.superseded)
            .filter_map(|topic| {
                Some((topic.destination.as_ref()?, topic.conversation_key.as_str()))
            })
            .collect();
        self.histories.quiet = Some(
            recent
                .iter()
                .filter_map(|destination| topics.get(destination))
                .map(|key| (*key).to_owned())
                .collect(),
        );
    }

    /// The owner's Retry: each chat is read again now, whatever failed before; one
    /// with nothing to read says so at once.
    fn retry_histories(&mut self) {
        for destination in self.transport.unrecorded().take_history_retries() {
            let index = self.state.topics.iter().position(|topic| {
                topic.destination.as_ref() == Some(&destination)
                    && !topic.deleted
                    && !topic.superseded
            });
            match index.filter(|index| self.unread_history(*index)) {
                Some(index) => {
                    let key = &self.state.topics[index].conversation_key;
                    self.histories.retry.remove(key);
                    if let Some(lane) = self.histories.lanes.get_mut(&lane_of(key)) {
                        lane.away = None;
                    }
                }
                None => self.say_history(&destination, false),
            }
        }
    }

    fn say_history(&mut self, destination: &Destination, failed: bool) {
        if let Some(transport) = self.effect_or_skip() {
            transport.history_failed(destination, failed);
        }
    }

    /// One chat's history as its lane read it, or why it could not.
    fn history_read(&mut self, done: Done) {
        let Done { key, read } = done;
        let lane = self.histories.lanes.entry(lane_of(&key)).or_default();
        let forgotten = lane
            .reading
            .take()
            .is_some_and(|(reading, _)| reading != key);
        lane.used = Some(Instant::now());
        let away = read.as_ref().is_err_and(unreachable);
        let failures = lane.away.map_or(0, |(_, failures)| failures);
        lane.away = away.then(|| {
            (
                Instant::now() + wait(AWAY, AWAY_MAX, failures),
                failures + 1,
            )
        });
        // Renamed or deleted meanwhile: read again under its new key, if it has one.
        let chat = self.history_chat(&key).filter(|_| !forgotten);
        let Some((_, destination)) = chat else {
            self.history_shown.remove(&key);
            return;
        };
        match read {
            Ok(Some(transcript)) => {
                self.histories.retry.remove(&key);
                let entries = self.history_entries(&key, transcript);
                self.show_entries(key, entries);
            }
            Ok(None) => {
                self.histories.retry.remove(&key);
                self.say_history(&destination, false);
            }
            Err(error) => {
                // Never taken for empty: read again until it can be.
                self.history_shown.remove(&key);
                if !away {
                    self.retry_later(key);
                }
                self.say_history(&destination, true);
                // A sandbox that is down says so on its own chat; a worker, once.
                if sandboxes::refused(&error).is_none() && (!away || failures == 0) {
                    eprintln!(
                        "A chat's history could not be read ({}), read again later",
                        super::delivery_diagnostics::cause_of(&error)
                    );
                }
            }
        }
    }

    fn retry_later(&mut self, key: String) {
        let failures = self
            .histories
            .retry
            .get(&key)
            .map_or(0, |(_, failures)| *failures);
        let due = Instant::now() + wait(crate::timer("HISTORY_RETRY", RETRY), RETRY_MAX, failures);
        self.histories.retry.insert(key, (due, failures + 1));
    }

    /// A transcript's entries as the chat shows them: who sent each prompt, and the
    /// files each reply names.
    fn history_entries(&mut self, key: &str, transcript: Transcript) -> Vec<HistoryEntry> {
        let Transcript {
            mut messages,
            prompts,
            cwd,
        } = transcript;
        self.label_listed(key, &mut messages, prompts);
        // A sandbox's files are inside it; its replies show as text.
        let agent = self.handles.get(key);
        let cwd = cwd.or_else(|| {
            agent
                .filter(|agent| agent.sandbox.is_none())
                .map(|agent| agent.cwd.to_string_lossy().into_owned())
        });
        if self.transport.capabilities().takes_media
            && let Some(cwd) = cwd
        {
            for message in messages
                .iter_mut()
                .filter(|message| !message.owner && !message.response)
            {
                message.files = crate::replies::reply_files(&message.text, Path::new(&cwd));
            }
        }
        messages
    }

    fn show_entries(&mut self, key: String, entries: Vec<HistoryEntry>) {
        let Some((_, destination)) = self.history_chat(&key) else {
            return;
        };
        let shown = self
            .effect()
            .and_then(|transport| transport.show_history(&destination, &entries));
        match shown {
            Ok(()) => self.say_history(&destination, false),
            Err(error) if error.is::<crate::HistoryDeferred>() => {
                self.histories.held.push((key, entries));
            }
            Err(error) => {
                self.history_shown.remove(&key);
                self.retry_later(key);
                self.say_history(&destination, true);
                eprintln!(
                    "A chat's history could not be shown ({}), read again later",
                    super::delivery_diagnostics::cause_of(&error)
                );
            }
        }
    }

    /// Every chat waiting after a failed history read is due now.
    #[cfg(feature = "testing")]
    pub fn retry_history_now(&mut self) {
        self.histories.retry.clear();
        for lane in self.histories.lanes.values_mut() {
            lane.away = None;
        }
    }
}

/// `first`, doubled with each of the `failures` before, up to `most`.
fn wait(first: Duration, most: Duration, failures: u32) -> Duration {
    first.saturating_mul(1 << failures.min(12)).min(most)
}
