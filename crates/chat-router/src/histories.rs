//! Reading chats' earlier messages from their transcripts, for a transport that keeps none
//! (`wants_history`), as after the plugin restarted. No read holds up a tick: each goes on a
//! thread of its own, one a worker (a lane) and few at once, so a worker that hangs delays its
//! own chats alone. First the chats an app opened, then running agents', then the exited ones
//! something may have been missed in; all others last, one at a time while nothing else is read.
//! A chat that did something while its worker was out of reach is read again (`find_changed`).

use super::{Agent, Capability, Router, Topic, sandboxes, unique};
use crate::{Destination, HistoryEntry, HistoryPage, backend::place, inbox::Inbox};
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
/// A chat active this lately is read before the ones nobody asked for.
const RECENT_MS: i64 = 24 * 60 * 60 * 1000;
const SLOW: Duration = Duration::from_secs(5);
/// How long a chat whose history could not be read waits to be read again, doubled
/// with each failure up to `RETRY_MAX`; `VENDETTA_TEST_HISTORY_RETRY_MS` in a test.
const RETRY: Duration = Duration::from_secs(30);
const RETRY_MAX: Duration = Duration::from_secs(3600);
/// How long a worker out of reach is not asked, doubled up to `AWAY_MAX`; one read then
/// tries it for all its chats. `VENDETTA_TEST_HISTORY_AWAY_MS` in a test.
const AWAY: Duration = Duration::from_secs(5);
const AWAY_MAX: Duration = Duration::from_secs(60);
/// One call of a read, past what the coordinator gives the worker it asks.
const CALL: Duration = Duration::from_secs(70);
/// How long a lane keeps its connection with nothing to read.
const LINGER: Duration = Duration::from_secs(5);
/// How long what a running agent did takes to come to its chat.
const FOLLOWED: Duration = Duration::from_secs(5);
/// Between reads of chats nobody asked for; `VENDETTA_TEST_HISTORY_REST_MS` in a test.
const REST: Duration = Duration::from_secs(2);
/// The most entries and bytes of text one `read_agent_history` gives: with fewer, the
/// transcript has none before them.
const PAGE: usize = 60;
const PAGE_BYTES: usize = 480 * 1024;
/// Pages one read goes back over what was missed: as many messages as a chat keeps in memory.
const PAGES: usize = 7;
/// Clocks of two hosts may differ by this much.
const SKEW_MS: i64 = 2 * 60 * 1000;

/// One chat's history to read.
struct Job {
    key: String,
    process_key: String,
    /// The agent's handle, on the router's own connection only.
    id: Option<String>,
    live: bool,
    /// Its key does not say which worker holds it ([`Router::unnamed`]).
    unnamed: bool,
    /// Until when the chat shows everything once this is read (`Transport::history_whole`).
    whole: i64,
    /// Read back at least to here (`Transport::history_since`).
    since: Option<i64>,
    /// Read this page alone, not the newest entries.
    page: Option<HistoryPage>,
}

/// A chat's transcript as its worker gave it.
struct Transcript {
    messages: Vec<HistoryEntry>,
    prompts: Value,
    /// Where its files are, on this host.
    cwd: Option<String>,
    /// The transcript has entries before these.
    goes_on: bool,
}

struct Done {
    key: String,
    whole: i64,
    page: Option<HistoryPage>,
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
    held: Vec<Held>,
    /// When each chat whose own read failed is read again, and its failures in a row.
    retry: HashMap<String, (Instant, u32)>,
    /// Exited chats to read though no app opened them; none before the first tick.
    quiet: Option<VecDeque<String>>,
    /// The chats nobody asked for, and when the last of them was read, or the first may be.
    rest: VecDeque<String>,
    rested: Option<Instant>,
    /// Until when each chat shows everything (`Transport::history_whole`).
    whole: HashMap<String, i64>,
    /// The history last looked through for changes, and the agents running then.
    updated: Option<Arc<HashMap<String, i64>>>,
    /// It is to be looked through again: a chat went on while it was read.
    look_again: bool,
    running: HashSet<String>,
    /// Running chats that did something, since when it shows, and when: the transport is told
    /// once what they did had the time to come.
    followed: HashMap<String, (i64, Instant)>,
    /// Opened chats that said their computer is not known.
    told: HashSet<String>,
    /// Opened ones not known yet to be over or not.
    untold: Vec<String>,
    /// The chats whose prompts wait for their history to be read.
    pub(super) skipped: HashSet<String>,
}

/// What was read and is still to be shown.
struct Held {
    key: String,
    entries: Vec<HistoryEntry>,
    goes_on: bool,
    whole: i64,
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
            rest: VecDeque::new(),
            rested: None,
            whole: HashMap::new(),
            updated: None,
            look_again: false,
            running: HashSet::new(),
            followed: HashMap::new(),
            told: HashSet::new(),
            untold: Vec::new(),
            skipped: HashSet::new(),
        }
    }
}

impl Histories {
    /// Drops what is known of a conversation's reads.
    pub(super) fn forget(&mut self, key: &str) {
        self.retry.remove(key);
        self.whole.remove(key);
        self.followed.remove(key);
        self.held.retain(|held| held.key != key);
        for lane in self.lanes.values_mut() {
            // Its thread still runs: the lane stays taken until it answers.
            if let Some((reading, _)) = &mut lane.reading
                && reading == key
            {
                reading.clear();
            }
        }
    }

    /// The router's first look around is over.
    pub(super) fn begun(&self) -> bool {
        self.quiet.is_some()
    }

    /// Whether `key` is being read.
    pub(super) fn reads(&self, key: &str) -> bool {
        let lane = self.lanes.get(&lane_of(key));
        lane.is_some_and(|lane| lane.reading.as_ref().is_some_and(|(at, _)| at == key))
    }

    /// Whether `key` is being read, or was and is still to be shown.
    pub(super) fn pending(&self, key: &str) -> bool {
        self.reads(key) || self.held.iter().any(|held| held.key == key)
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
        let (key, whole, page) = (job.key.clone(), job.whole, job.page.clone());
        let spawned = vendetta_instance::Builder::new()
            .name("chat history".into())
            .spawn(move || {
                let read = read_over(&job, &client, &router);
                let _ = sender.send(Done {
                    key: job.key,
                    whole: job.whole,
                    page: job.page,
                    read,
                });
                if let Some(inbox) = inbox {
                    inbox.notify();
                }
            });
        if let Err(error) = spawned {
            let read = Err(error.into());
            let _ = self.sender.send(Done {
                key,
                whole,
                page,
                read,
            });
        }
    }

    /// Lets go of connections with nothing to read, and of lanes with nothing to remember.
    fn let_go(&mut self) {
        self.lanes.retain(|_, lane| {
            lane.reading.is_some()
                || lane.away.is_some()
                || lane.used.is_some_and(|used| used.elapsed() < LINGER)
        });
    }
}

/// The lane a conversation's reads go through: its place, as one that hangs rests (`silent.rs`).
fn lane_of(key: &str) -> String {
    place(key).unwrap_or_default()
}

/// Whether a read failed for all of its lane's chats: the way there is down or
/// busy, rather than one transcript unreadable.
fn unreachable(error: &anyhow::Error) -> bool {
    let text = format!("{error:#}");
    vendetta_protocol_rt::unanswered(error)
        || error.chain().any(|cause| cause.is::<std::io::Error>())
        // This worker's own: the connection a lane made to it.
        || ["Control connection", "Control socket"].iter().any(|own| text.contains(own))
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
    let mut before = job.page.as_ref().map(|page| page.before_ms);
    let mut messages: Vec<HistoryEntry> = Vec::new();
    let mut goes_on = true;
    for _ in 0..PAGES {
        let mut args = json!({"id": id, "responses": true, "reasoning": true});
        if let Some(before) = before {
            args["before_ms"] = json!(before);
        }
        let answer = match ask("read_agent_history", args) {
            // Its worker is older and reads no page.
            Err(error) if before.is_some() && format!("{error:#}").contains("before_ms") => {
                goes_on = false;
                break;
            }
            answer => answer?,
        };
        let mut read: Vec<HistoryEntry> = serde_json::from_value(answer["messages"].clone())?;
        let bytes: usize = read.iter().map(|entry| entry.text.len()).sum();
        goes_on = read.len() >= PAGE || bytes >= PAGE_BYTES;
        // A page ends with what the one after it began with.
        let had = messages.first().map(|entry| (entry.ts_ms, entry.key));
        if let Some(had) = had {
            let end = read
                .iter()
                .position(|entry| (entry.ts_ms, entry.key) == had);
            read.truncate(end.unwrap_or(read.len()));
        }
        let oldest = read.first().map(|entry| entry.ts_ms);
        read.append(&mut messages);
        messages = read;
        let missed = |oldest: i64| job.since.is_some_and(|since| oldest > since - SKEW_MS);
        match oldest.filter(|oldest| goes_on && missed(*oldest)) {
            Some(oldest) if job.page.is_none() && before != Some(oldest) => before = Some(oldest),
            _ => break,
        }
    }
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
        goes_on,
    }))
}

/// The history entry of a job's conversation, null when nothing has it. A listing that
/// could not ask everyone fails: the conversation is then unread, never empty.
fn entry_of(job: &Job, ask: &mut dyn FnMut(&str, Value) -> Result<Value>) -> Result<Value> {
    if job.unnamed {
        bail!("worker_unreachable: which worker has it is not known");
    }
    let listed = ask("list_history", json!({"conversation_key": job.key}))?;
    let mine = |entry: &&Value| entry["conversation_key"] == job.key.as_str();
    let entries = listed["entries"].as_array();
    let entries = || entries.into_iter().flatten().filter(mine);
    if let Some(entry) = entries()
        .find(|entry| entry["process_key"] == job.process_key.as_str())
        .or_else(|| entries().next())
    {
        return Ok(entry.clone());
    }
    if listed["incomplete"] == true {
        bail!("worker_unreachable: a worker that may have it did not answer");
    }
    Ok(Value::Null)
}

impl Router {
    /// Whether this chat's history is still to be read, and its harness is listed to read it.
    fn unread_history(&mut self, topic: usize) -> bool {
        let provider = self.state.topics[topic].provider.clone();
        self.lacks_history(topic) && self.has(&provider, Capability::Transcripts)
    }

    /// Whether this chat's history is still to be read. One whose harness is not listed, as
    /// while its worker is out of reach, has one until its harness says it keeps none.
    fn lacks_history(&mut self, topic: usize) -> bool {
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
        let harnesses = self.harnesses();
        harnesses
            .get(&provider)
            .is_none_or(|harness| harness.has(Capability::Transcripts))
    }

    /// Whether a chat that waited for its history has none to be read any more. One whose harness,
    /// listed only now, keeps none says so.
    fn passes_over(&mut self, index: usize) -> bool {
        if self.lacks_history(index) {
            return false;
        }
        let topic = &self.state.topics[index];
        if !self.history_shown.contains(&topic.conversation_key)
            && let Some(destination) = topic.destination.clone()
        {
            let transport = self.transport.unrecorded();
            transport.history_failed(&destination, false);
        }
        true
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
            self.read_history(&agent.conversation_key, Some(agent), None);
        }
    }

    fn read_history(&mut self, key: &str, agent: Option<&Agent>, page: Option<HistoryPage>) {
        let Some((index, destination)) = self.history_chat(key) else {
            return;
        };
        if page.is_none() {
            self.history_shown.insert(key.to_owned());
        }
        let updated = self.histories.updated.as_ref();
        let whole = updated.and_then(|updated| updated.get(key).copied());
        let process_key = agent.map_or(&self.state.topics[index].process_key, |agent| {
            &agent.process_key
        });
        let job = Job {
            key: key.to_owned(),
            process_key: process_key.clone(),
            id: None,
            live: agent.is_some(),
            unnamed: self.unnamed(index),
            whole: whole.unwrap_or(0),
            since: self.transport.history_since(&destination),
            page,
        };
        if let Some(client) = self.control.connection() {
            let inbox = self.observed.inbox().cloned();
            if job.page.is_none() {
                self.transport.unrecorded().history_reading(&destination);
            }
            self.histories.start(job, &client, inbox);
            return;
        }
        // A scripted worker answers at once.
        #[cfg(any(test, feature = "testing"))]
        {
            let mut job = job;
            job.id = agent.map(|agent| agent.id.clone());
            let control = self.control.clone();
            let read = read(&job, &mut |method, args| control.call(method, args));
            self.history_read(Done {
                key: job.key,
                whole: job.whole,
                page: job.page,
                read,
            });
        }
    }

    /// Says once, in the opened chat of conversation `key`, that its computer is not known;
    /// one that is over says that instead.
    pub(super) fn tell_unnamed(&mut self, key: String) {
        if self.histories.told.contains(&key) || self.ended_already(&key).is_some() {
            return;
        }
        if self.chats.unread.contains(&key) {
            self.histories.untold.push(key);
            return;
        }
        let Some((index, _)) = self
            .history_chat(&key)
            .filter(|(index, _)| self.unnamed(*index))
        else {
            return;
        };
        let Some(destination) = self.state.topics[index].destination.clone() else {
            return;
        };
        self.histories.told.insert(key);
        let sentence = self.unnamed_sentence();
        let _ = self.notice(&destination, &sentence);
    }

    /// Shows what was read since the last tick, and reads the chats whose turn it is.
    pub(super) fn read_histories(&mut self, agents: &[Agent]) {
        if !self.transport.capabilities().wants_history {
            return;
        }
        if self.histories.quiet.is_none() {
            self.begin_histories();
        }
        self.find_changed(agents);
        self.say_followed();
        for held in std::mem::take(&mut self.histories.held) {
            self.show_entries(held);
        }
        while let Ok(done) = self.histories.done.try_recv() {
            self.history_read(done);
        }
        self.histories.let_go();
        self.show_skipped(agents);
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
        for page in self.transport.unrecorded().wanted_pages() {
            let topics = &self.state.topics;
            let topic = topics.iter().find(|topic| {
                !topic.deleted
                    && !topic.superseded
                    && topic.destination.as_ref() == Some(&page.destination)
            });
            let Some(key) = topic.map(|topic| topic.conversation_key.clone()) else {
                let _ = self.transport.unrecorded().show_page(&page, &[], false);
                continue;
            };
            if self.histories.free(&key, READS) {
                self.read_history(&key, None, Some(page));
            }
        }
        for key in std::mem::take(&mut self.histories.untold) {
            self.tell_unnamed(key);
        }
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
            let key = self.state.topics[index].conversation_key.clone();
            if self.unnamed(index) {
                self.tell_unnamed(key.clone());
            }
            // Its transport may hold less of it than was read.
            if !self.histories.pending(&key) {
                self.history_shown.remove(&key);
            }
            if !self.unread_history(index) {
                continue;
            }
            if self.histories.free(&key, READS) {
                self.read_history(&key, running(&key), None);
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
            if self.passes_over(index) {
                continue;
            }
            // A running one is read as such; it may end before that.
            if running(&key).is_none()
                && self.unread_history(index)
                && self.histories.free(&key, QUIET_READS)
            {
                read += 1;
                self.read_history(&key, None, None);
                // Read again should it fail; passed over once it is read.
            }
            later.push_back(key);
        }
        // Those tried go last: one worker's never hold up the next's.
        waiting.extend(later);
        self.histories.quiet = Some(waiting);
        self.read_rest(&running);
    }

    /// Reads one of the chats nobody asked for, while nothing else is read.
    fn read_rest<'a>(&mut self, running: &impl Fn(&str) -> Option<&'a Agent>) {
        let histories = &self.histories;
        let rested = histories.rested.map_or(Duration::MAX, |at| at.elapsed());
        if rested < crate::timer("HISTORY_REST", REST)
            || histories.lanes.values().any(|lane| lane.reading.is_some())
        {
            return;
        }
        for _ in 0..self.histories.rest.len() {
            let Some(key) = self.histories.rest.pop_front() else {
                break;
            };
            let Some((index, _)) = self.history_chat(&key) else {
                continue;
            };
            if self.passes_over(index) || running(&key).is_some() {
                continue;
            }
            // Read again should it fail; passed over once it is read.
            self.histories.rest.push_back(key.clone());
            if self.unread_history(index) && self.histories.free(&key, 1) {
                self.histories.rested = Some(Instant::now());
                self.read_history(&key, None, None);
                break;
            }
        }
    }

    /// The prompts that came while their chat's history was read.
    fn show_skipped(&mut self, agents: &[Agent]) {
        for key in std::mem::take(&mut self.histories.skipped) {
            let agent = agents.iter().find(|agent| agent.conversation_key == key);
            let Some((_, destination)) = self.history_chat(&key) else {
                continue;
            };
            match agent {
                Some(agent) => {
                    self.reading(agent, |router| router.show_prompts(&destination, agent));
                }
                None => self.read_again(&key, &destination),
            }
        }
    }

    /// The chat lacks something of its history: it is read again, whatever becomes of its agent
    /// or this router meanwhile.
    pub(super) fn read_again(&mut self, key: &str, destination: &Destination) {
        self.history_shown.remove(key);
        self.histories.followed.remove(key);
        self.transport.unrecorded().history_lacking(destination);
        let quiet = self.histories.quiet.get_or_insert_default();
        if !quiet.iter().any(|waiting| waiting == key) {
            quiet.push_front(key.to_owned());
        }
    }

    /// Tells the transport until when the running chats show everything.
    fn say_followed(&mut self) {
        let wait = crate::timer("HISTORY_FOLLOWED", FOLLOWED);
        let come = |(_, (_, since)): &(&String, &(i64, Instant))| since.elapsed() >= wait;
        let due = self.histories.followed.iter().filter(come);
        let due: Vec<(String, i64)> = due.map(|(key, (at, _))| (key.clone(), *at)).collect();
        for (key, at) in due {
            self.histories.followed.remove(&key);
            if self.histories.skipped.contains(&key) || !self.history_shown.contains(&key) {
                continue;
            }
            if let Some((_, destination)) = self.history_chat(&key) {
                self.transport.unrecorded().history_whole(&destination, at);
            }
        }
    }

    /// Looks through a history that changed for chats that did something nobody here saw: one
    /// resumed and left while its worker, or this router, was away, or a running agent's that
    /// went on meanwhile. They are read again; what they show already stays as it is.
    fn find_changed(&mut self, agents: &[Agent]) {
        let running: HashSet<String> = agents
            .iter()
            .map(|agent| agent.conversation_key.clone())
            .collect();
        let before = std::mem::replace(&mut self.histories.running, running);
        let Some(updated) = self.history_updated() else {
            return;
        };
        let known = self.histories.updated.replace(updated.clone());
        let again = std::mem::take(&mut self.histories.look_again);
        if !again && known.is_some_and(|known| Arc::ptr_eq(&known, &updated)) {
            return;
        }
        for index in 0..self.state.topics.len() {
            let topic = &self.state.topics[index];
            let key = topic.conversation_key.clone();
            let (Some(at), Some(destination)) = (updated.get(&key), topic.destination.clone())
            else {
                continue;
            };
            let shown = self.history_shown.contains(&key) && !self.histories.pending(&key);
            let whole = self.histories.whole.get(&key).copied();
            if topic.deleted || topic.superseded || !shown || whole.is_some_and(|to| to >= *at) {
                continue;
            }
            let provider = topic.provider.clone();
            if !self.has(&provider, Capability::Transcripts) {
                continue;
            }
            let runs = self.histories.running.contains(&key);
            if runs && before.contains(&key) && !self.unread.contains(&key) {
                // Followed all along: what it did came as it did it.
                self.histories.whole.insert(key.clone(), *at);
                let followed = self.histories.followed.entry(key);
                followed.or_insert((*at, Instant::now())).0 = *at;
                continue;
            }
            self.read_again(&key, &destination);
        }
    }

    /// What this router finds when it starts: chats the transport still holds, as after its
    /// connection was lost, are not read again; it says which others wait for their history.
    fn begin_histories(&mut self) {
        let mut waiting = HashSet::new();
        for index in 0..self.state.topics.len() {
            if !self.lacks_history(index) {
                continue;
            }
            let topic = &self.state.topics[index];
            let (Some(destination), key) = (&topic.destination, &topic.conversation_key) else {
                continue;
            };
            if let Some(whole) = self.transport.holds_history(destination) {
                self.history_shown.insert(key.clone());
                self.histories.whole.insert(key.clone(), whole);
            } else {
                waiting.insert(destination.clone());
            }
        }
        let transport = self.transport.unrecorded();
        transport.histories_waiting(&waiting);
        let (unread, recent) = transport.unread_histories();
        let topics: HashMap<&Destination, &str> = self
            .state
            .topics
            .iter()
            .filter(|topic| !topic.deleted && !topic.superseded)
            .filter_map(|topic| {
                Some((topic.destination.as_ref()?, topic.conversation_key.as_str()))
            })
            .collect();
        let keys = |chats: &[Destination]| -> VecDeque<String> {
            let keys = chats
                .iter()
                .filter_map(|destination| topics.get(destination));
            keys.map(|key| (*key).to_owned()).collect()
        };
        let (soon, last) = unread.split_at(recent.min(unread.len()));
        let (mut soon, last) = (keys(soon), keys(last));
        // One that did something while nobody was here to see it.
        let recent = chrono::Utc::now().timestamp_millis() - RECENT_MS;
        let updated = self.history_updated().unwrap_or_default();
        let (seen, last): (Vec<_>, Vec<_>) = last
            .into_iter()
            .partition(|key| updated.get(key).is_some_and(|at| *at > recent));
        soon.extend(seen);
        self.histories.quiet = Some(soon);
        self.histories.rest = last.into();
        self.histories.rested = Some(Instant::now());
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
            let key = index.map(|index| self.state.topics[index].conversation_key.clone());
            // Being read, or just read as the owner asked: how that goes, the chat says.
            if key.is_some_and(|key| {
                self.histories.pending(&key) || self.history_shown.contains(&key)
            }) {
                continue;
            }
            match index.filter(|index| self.lacks_history(*index)) {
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
        let Done {
            key,
            whole,
            page,
            read,
        } = done;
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
                Instant::now() + wait(crate::timer("HISTORY_AWAY", AWAY), AWAY_MAX, failures),
                failures + 1,
            )
        });
        if let Some(page) = page {
            self.page_read(key, &page, away, read);
            return;
        }
        // Renamed or deleted meanwhile: read again under its new key, if it has one.
        let chat = self.history_chat(&key).filter(|_| !forgotten);
        let Some((_, destination)) = chat else {
            self.history_shown.remove(&key);
            return;
        };
        match read {
            Ok(Some(transcript)) => {
                self.histories.retry.remove(&key);
                let goes_on = transcript.goes_on;
                let entries = self.history_entries(&key, transcript);
                self.show_entries(Held {
                    key,
                    entries,
                    goes_on,
                    whole,
                });
            }
            Ok(None) => {
                self.histories.retry.remove(&key);
                self.transport.unrecorded().history_missing(&destination);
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

    /// A page an app asked for, as its lane read it: asked for again until it can be.
    fn page_read(
        &mut self,
        key: String,
        page: &HistoryPage,
        away: bool,
        read: Result<Option<Transcript>>,
    ) {
        let shown = match read {
            Ok(Some(transcript)) => {
                let goes_on = transcript.goes_on;
                let entries = self.history_entries(&key, transcript);
                let transport = self.transport.unrecorded();
                transport.show_page(page, &entries, goes_on)
            }
            Ok(None) => self.transport.unrecorded().show_page(page, &[], false),
            Err(error) => Err(error),
        };
        match shown {
            Ok(()) => {
                self.histories.retry.remove(&key);
            }
            Err(error) if away || error.is::<crate::HistoryDeferred>() => {}
            Err(_) => self.retry_later(key),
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
            goes_on: _,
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

    fn show_entries(&mut self, held: Held) {
        let Some((_, destination)) = self.history_chat(&held.key) else {
            return;
        };
        let shown = self.effect().and_then(|transport| {
            transport.history_goes_on(&destination, held.goes_on);
            transport.show_history(&destination, &held.entries)
        });
        let Held { key, whole, .. } = &held;
        match shown {
            Ok(()) => {
                self.histories.whole.insert(key.clone(), *whole);
                let updated = self.histories.updated.as_ref();
                let updated = updated.and_then(|updated| updated.get(key));
                self.histories.look_again |= updated.is_some_and(|at| at > whole);
                let transport = self.transport.unrecorded();
                transport.history_read(&destination);
                transport.history_whole(&destination, *whole);
            }
            Err(error) if error.is::<crate::HistoryDeferred>() => {
                self.histories.held.push(held);
            }
            Err(error) => {
                self.history_shown.remove(key);
                self.retry_later(held.key);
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A place that rests for the tick is away for its histories as well, and no other is.
    #[test]
    fn a_place_that_leaves_a_read_unanswered_is_away_for_its_chats_alone() {
        use vendetta_protocol_rt::{Answered, Uncertain};
        for code in [
            "worker_uncertain",
            "worker_unreachable",
            "peer_unreachable",
            "sandbox_unreachable",
            "coordinator_busy",
        ] {
            let error = Answered(format!("{code}: no answer")).into();
            assert!(unreachable(&error), "{code}");
        }
        assert!(unreachable(&Uncertain("Timed out".into()).into()));
        assert!(unreachable(&anyhow::anyhow!(
            "Control connection is closed"
        )));
        let own = Answered("Transcript is unreadable".into()).into();
        assert!(!unreachable(&own));

        let conversation = vendetta_protocol::conversation_key("boot", "claude", 1, "1", "a");
        let sandbox = vendetta_protocol::sandbox_key("groceries", &conversation).unwrap();
        let on = |key: &str| vendetta_protocol::worker_key(&"1".repeat(16), key).unwrap();
        assert_ne!(lane_of(&on(&sandbox)), lane_of(&on(&conversation)));
        assert_ne!(lane_of(&on(&sandbox)), lane_of(&sandbox));
        assert_eq!(lane_of(&conversation), "");
    }
}
