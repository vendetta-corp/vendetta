//! This worker's links to other people's workers: one supervised connection
//! each for events and listings, kept as a snapshot the listings serve
//! without waiting, and short-lived connections for calls. Everything a link
//! reads is untrusted input from that person.

use super::{Peers, identity::Person};
use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Condvar, Mutex},
    thread,
    time::{Duration, Instant},
};
use vendetta_protocol::{Event, Topic, peer_key};
use vendetta_protocol_rt::Client;

/// Each listing refresh's calls take at most this long.
const REFRESH_CALL: Duration = Duration::from_secs(10);
/// Refreshes are at least this far apart. An event names what changed and
/// refreshes only the listings that shows; every listing is read again at
/// least this often, for what no event announces.
const REFRESH_GAP: Duration = Duration::from_millis(300);
const REFRESH_EVERY: Duration = Duration::from_secs(15);

/// The listings a refresh reads, as bits.
const AGENTS: u8 = 1;
const HISTORY: u8 = 2;
const SHARES: u8 = 4;
const PROVIDERS: u8 = 8;
const TEAMS: u8 = 32;
const ALL: u8 = AGENTS | HISTORY | SHARES | PROVIDERS | TEAMS;
/// A transcript grew: the overview's previews may have changed, though no
/// listing did.
const PREVIEWS: u8 = 16;

/// What an event from a person's worker may have changed. The shares, a
/// short list, come with the agents and the history, so a listing never
/// shows what a share reveals before the share.
fn changed_by(event: &Event) -> u8 {
    match event {
        // Listing names a new conversation in its team.
        Event::Agents => AGENTS | SHARES | TEAMS,
        Event::Teams => TEAMS,
        Event::History => HISTORY | SHARES,
        // A page of theirs changed: their providers' state may have.
        Event::Ui { .. } => PROVIDERS,
        // Read by who follows it, and nobody else's groups are shown.
        Event::ChatLog { .. } | Event::Groups => 0,
        // Shares and people change what every listing may show; a resync,
        // or anything else, may have changed anything.
        _ => ALL,
    }
}

/// Tells the apps to read on where `event` may mean something new: in the person's log, and in the
/// groups that the host keeps.
fn tell_reading(peers: &Peers, link: &Link, event: &Event) {
    if matches!(event, Event::ChatLog { .. } | Event::Shares | Event::Resync) {
        (peers.context.publish)(&super::log::event(&link.name()));
    }
    if matches!(event, Event::Groups | Event::Resync) && link.is_host() {
        (peers.context.publish)(&Event::Groups);
    }
}

/// A value's fingerprint, to tell a reading that changed from one that did not.
pub(super) fn fingerprint(value: &Value) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    value.to_string().hash(&mut hasher);
    hasher.finish()
}

/// Whether their prompts changed since `seen`, which takes the new reading;
/// true too when they could not be read, so nothing is missed.
fn prompts_changed(seen: &mut Option<u64>, read: Option<u64>) -> bool {
    match read {
        Some(now) => seen.replace(now) != Some(now),
        None => {
            *seen = None;
            true
        }
    }
}

/// The most entries of a person's listing kept.
const MAX_AGENTS: usize = 500;
const MAX_HISTORY: usize = 2000;
/// A link thread beats at least this often: its longest wait is a refresh,
/// seven calls of [`REFRESH_CALL`] and the directory's, or the backoff.
const WATCH: Duration = Duration::from_secs(120);
/// How often the directory is read again for people added, removed, or renamed;
/// `VENDETTA_TEST_PEER_RELOAD_MS` in a test.
const RELOAD_EVERY: Duration = Duration::from_secs(5);
/// The longest frame another person's worker may send: a reply with its
/// images fits.
const MAX_FRAME: usize = 24 * 1024 * 1024;
/// The largest listing entry kept; a larger one is left out.
const MAX_ENTRY: usize = 64 * 1024;
/// Idle call connections kept per link.
const POOL: usize = 4;

/// Whether a person's worker answers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Linked,
    #[default]
    Unreachable,
}

/// What a person's worker last listed of what it shares with this one.
#[derive(Clone, Default)]
pub struct Snapshot {
    pub agents: Vec<Value>,
    pub history: Vec<Value>,
    /// Their display name, from this worker's directory.
    pub by: String,
    /// `shares_with_me`'s shares.
    pub shares: Vec<Value>,
    /// Their overview of what they share: attention, running, ready, ended.
    pub overview: Option<Value>,
    /// Their own providers' state, for the admin: name, icon, status, account.
    pub providers: Vec<Value>,
    /// Their `teams` of what they share: `{teams, managers}`.
    pub teams: Value,
}

pub struct Link {
    pub person: Mutex<Person>,
    state: Mutex<State>,
    snapshot: Mutex<Snapshot>,
    pool: Mutex<Vec<Client>>,
    /// The listings due again, as [`ALL`]'s bits.
    dirty: (Mutex<u8>, Condvar),
    /// Set to connect again at once rather than after the backoff.
    retry: (Mutex<bool>, Condvar),
    /// The directory this link's supervisor last sent, so it sends again
    /// only when it changes.
    sent: Mutex<Option<Value>>,
    /// Their running build, as their hello said.
    pub build: Mutex<Option<String>>,
    /// When it was last linked, once it no longer is.
    left_ms: Mutex<Option<i64>>,
}

#[derive(Default)]
pub struct Links {
    map: Mutex<HashMap<String, Arc<Link>>>,
}

impl Links {
    pub fn get(&self, name: &str) -> Option<Arc<Link>> {
        self.map.lock().unwrap().get(name).cloned()
    }

    pub fn all(&self) -> Vec<Arc<Link>> {
        let mut links: Vec<_> = self.map.lock().unwrap().values().cloned().collect();
        links.sort_by_key(|link| link.person.lock().unwrap().name.clone());
        links
    }

    /// Links everyone in the directory, and drops anyone no longer in it.
    pub fn sync(&self, peers: &Peers) {
        let directory = peers.directory();
        let mut map = self.map.lock().unwrap();
        map.retain(|name, _| directory.by_name(name).is_some());
        for person in &directory.people {
            match map.get(&person.name) {
                Some(link) => {
                    *link.person.lock().unwrap() = person.clone();
                    link.wake(ALL);
                }
                None => {
                    map.insert(person.name.clone(), Arc::new(Link::new(person.clone())));
                }
            }
        }
    }
}

impl Link {
    fn new(person: Person) -> Self {
        Self {
            person: Mutex::new(person),
            state: Mutex::new(State::Unreachable),
            snapshot: Mutex::new(Snapshot::default()),
            pool: Mutex::new(Vec::new()),
            dirty: (Mutex::new(ALL), Condvar::new()),
            retry: (Mutex::new(false), Condvar::new()),
            sent: Mutex::new(None),
            build: Mutex::new(None),
            left_ms: Mutex::new(None),
        }
    }

    /// Whether it leads to the worker of the host itself, whose people have groups there.
    fn is_host(&self) -> bool {
        self.person.lock().unwrap().admin
    }

    pub fn name(&self) -> String {
        self.person.lock().unwrap().name.clone()
    }

    pub fn state(&self) -> State {
        *self.state.lock().unwrap()
    }

    pub fn snapshot(&self) -> Snapshot {
        self.snapshot.lock().unwrap().clone()
    }

    /// Whether they share anything with this person, as last listed.
    pub fn gives(&self) -> bool {
        !self.snapshot.lock().unwrap().shares.is_empty()
    }

    pub fn left_ms(&self) -> Option<i64> {
        *self.left_ms.lock().unwrap()
    }

    fn wake(&self, parts: u8) {
        *self.dirty.0.lock().unwrap() |= parts;
        self.dirty.1.notify_all();
    }

    /// Refreshes the listings soon, after a call that changes them.
    pub(crate) fn wake_now(&self) {
        self.wake(ALL);
    }

    /// Connects again at once, cutting short a backoff, as when this
    /// person's Vendetta has just been set up.
    pub(crate) fn retry_now(&self) {
        *self.retry.0.lock().unwrap() = true;
        self.retry.1.notify_all();
    }

    /// Waits out the backoff before the next attempt, or less if asked to retry.
    fn backoff(&self, wait: Duration) {
        let guard = self.retry.0.lock().unwrap();
        let (mut asked, _) = self
            .retry
            .1
            .wait_timeout_while(guard, wait, |asked| !*asked)
            .unwrap();
        *asked = false;
    }

    /// A new connection to this person's worker, checked to be theirs.
    fn connect(&self, me: &str) -> Result<Client, State> {
        let person = self.person.lock().unwrap().clone();
        let stream = super::serve::connect(&person.socket).map_err(|_| State::Unreachable)?;
        Client::over_bounded(stream, &format!("peer:{me}"), REFRESH_CALL, MAX_FRAME)
            .map_err(|_| State::Unreachable)
    }

    /// Calls `method` on a connection of its own, for a caller; an outcome
    /// lost after the call was written is uncertain, as `Client` says.
    pub fn call(
        &self,
        peers: &Peers,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value> {
        let client = self.lease(peers)?;
        let result = client.call_timeout(method, params, timeout);
        if !client.closed() && result.as_ref().is_ok_or_refused() {
            let mut pool = self.pool.lock().unwrap();
            if pool.len() < POOL {
                pool.push(client);
            }
        }
        result
    }

    /// Several calls on one connection, whose handles stay valid between them.
    pub fn with<T>(&self, peers: &Peers, work: impl FnOnce(&Client) -> Result<T>) -> Result<T> {
        let client = self.lease(peers)?;
        let result = work(&client);
        if !client.closed() && result.is_ok() {
            let mut pool = self.pool.lock().unwrap();
            if pool.len() < POOL {
                pool.push(client);
            }
        }
        result
    }

    /// A connection of its own, never pooled: one long call that a caller may
    /// end by closing it.
    pub(crate) fn connect_fresh(&self, peers: &Peers) -> Result<Client> {
        let directory = peers.directory();
        self.connect(&directory.me.name).map_err(|_| {
            anyhow::anyhow!(
                "peer_unreachable: {}'s Vendetta cannot be reached",
                self.person.lock().unwrap().display_name
            )
        })
    }

    fn lease(&self, peers: &Peers) -> Result<Client> {
        if let Some(client) = self.pool.lock().unwrap().pop()
            && !client.closed()
        {
            return Ok(client);
        }
        let directory = peers.directory();
        self.connect(&directory.me.name).map_err(|state| {
            let _ = state;
            anyhow::anyhow!(
                "peer_unreachable: {}'s Vendetta cannot be reached",
                self.person.lock().unwrap().display_name,
            )
        })
    }
}

trait OkOrRefused {
    fn is_ok_or_refused(&self) -> bool;
}

impl OkOrRefused for Result<&Value, &anyhow::Error> {
    fn is_ok_or_refused(&self) -> bool {
        match self {
            Ok(_) => true,
            Err(error) => !vendetta_protocol_rt::uncertain(error),
        }
    }
}

/// Keeps every link up: connects, subscribes, refreshes on events and on a
/// timer, and relinks with backoff.
pub fn supervise(peers: Arc<Peers>) {
    let spawned = vendetta_instance::Builder::new()
        .name("peer-links".into())
        .spawn(move || {
            let heartbeat = vendetta_protocol_rt::Heartbeat::new("Peer links", WATCH);
            let mut running: HashMap<String, thread::JoinHandle<()>> = HashMap::new();
            let mut reloaded = Instant::now();
            loop {
                heartbeat.beat();
                // A person added or removed, or renamed, joins or leaves here.
                if reloaded.elapsed() >= vendetta_protocol::timer("PEER_RELOAD", RELOAD_EVERY) {
                    peers.reload();
                    reloaded = Instant::now();
                }
                running.retain(|_, thread| !thread.is_finished());
                for link in peers.links.all() {
                    let name = link.name();
                    if running.contains_key(&name) {
                        continue;
                    }
                    let peers = peers.clone();
                    if let Ok(thread) = vendetta_instance::Builder::new()
                        .name("peer-link".into())
                        .spawn(move || run(&peers, &link))
                    {
                        running.insert(name, thread);
                    }
                }
                thread::sleep(Duration::from_secs(1));
            }
        });
    if let Err(error) = spawned {
        eprintln!("Instance links not started: {error}");
    }
}

/// One link's life, until its person leaves the directory.
fn run(peers: &Arc<Peers>, link: &Arc<Link>) {
    let heartbeat =
        vendetta_protocol_rt::Heartbeat::new(format!("Peer link {}", link.name()), WATCH);
    let mut backoff = Duration::from_secs(1);
    loop {
        heartbeat.beat();
        if peers
            .links
            .get(&link.name())
            .is_none_or(|current| !Arc::ptr_eq(&current, link))
        {
            return;
        }
        let directory = peers.directory();
        match link.connect(&directory.me.name) {
            Ok(client) => {
                backoff = Duration::from_secs(1);
                let result = linked(peers, link, &client, &heartbeat);
                if let Err(error) = result {
                    eprintln!("Link to {} ended: {error:#}", link.name());
                }
            }
            Err(state) => set_state(peers, link, state),
        }
        set_state(peers, link, link.state().min_down());
        link.backoff(backoff);
        backoff = (backoff * 2).min(Duration::from_secs(30));
    }
}

impl State {
    /// What a link that just ended is.
    fn min_down(self) -> State {
        State::Unreachable
    }
}

fn set_state(peers: &Peers, link: &Link, state: State) {
    let changed = {
        let mut current = link.state.lock().unwrap();
        let changed = *current != state;
        *current = state;
        changed
    };
    if changed {
        let now = || chrono::Utc::now().timestamp_millis();
        *link.left_ms.lock().unwrap() = (state != State::Linked).then(now);
        let log = super::log::event(&link.name());
        for event in [Event::People, Event::Agents, Event::History, log] {
            (peers.context.publish)(&event);
        }
        if link.is_host() {
            (peers.context.publish)(&Event::Groups);
        }
    }
}

/// Asks for what a link follows, with the groups of the `host`; of a worker that refuses, as one too
/// old to know of the log's news does, for the rest.
fn subscribe(host: bool, mut ask: impl FnMut(Vec<Topic>) -> Result<Value>) -> Result<()> {
    let topics = super::serve::TOPICS.to_vec();
    let reading = [Topic::ChatLog, Topic::Groups];
    let reading = &reading[..if host { 2 } else { 1 }];
    match ask([&topics[..], reading].concat()) {
        Err(error) if error.is::<vendetta_protocol_rt::Answered>() => ask(topics)?,
        subscribed => subscribed?,
    };
    Ok(())
}

fn linked(
    peers: &Arc<Peers>,
    link: &Arc<Link>,
    client: &Client,
    heartbeat: &vendetta_protocol_rt::Heartbeat,
) -> Result<()> {
    subscribe(link.is_host(), |topics| {
        let asked = serde_json::to_value(vendetta_protocol::Subscribe { topics })?;
        client.call_timeout("subscribe", asked, REFRESH_CALL)
    })?;
    let hello = client.call_timeout("peer_hello", json!({}), REFRESH_CALL)?;
    set_state(peers, link, State::Linked);
    let person = link.name();
    *link.build.lock().unwrap() = hello["build"].as_str().map(str::to_owned);
    let mut last = Instant::now() - REFRESH_EVERY;
    let mut last_full = last;
    // Their prompts as last read, and whether an event asked to read them
    // again: told on only when they changed, so a prompts event never goes
    // back and forth between two workers that link each other.
    let mut prompts_seen: Option<u64> = None;
    let mut prompts_due = false;
    loop {
        heartbeat.beat();
        if peers
            .links
            .get(&person)
            .is_none_or(|current| !Arc::ptr_eq(&current, link))
        {
            return Ok(());
        }
        send_directory(peers, link, client)?;
        if last_full.elapsed() >= vendetta_protocol::timer("PEER_REFRESH", REFRESH_EVERY) {
            link.wake(ALL);
        }
        if last.elapsed() >= REFRESH_GAP {
            let due = std::mem::take(&mut *link.dirty.0.lock().unwrap());
            if prompts_due {
                prompts_due = false;
                let read = client
                    .call_timeout("prompts", json!({}), REFRESH_CALL)
                    .map(|prompts| fingerprint(&prompts));
                if prompts_changed(&mut prompts_seen, read.ok()) {
                    (peers.context.publish)(&Event::Prompts);
                }
                last = Instant::now();
            }
            if due != 0 {
                if let Err(error) = refresh(peers, link, client, &hello, due) {
                    // What failed is read again with the next refresh.
                    link.wake(due);
                    return Err(error);
                }
                last = Instant::now();
                if due & ALL == ALL {
                    last_full = last;
                }
            }
        }
        // Events say only what changed; each makes the next refresh due.
        match client.next_event(REFRESH_GAP)? {
            Some(Event::Transcript { process_key }) => {
                link.wake(PREVIEWS);
                if let Some(key) = peer_key(&person, &process_key) {
                    (peers.context.publish)(&Event::Transcript { process_key: key });
                }
            }
            Some(Event::Prompts) => prompts_due = true,
            Some(Event::PersonNotes { conversation_key }) => {
                if let Some(key) = peer_key(&person, &conversation_key) {
                    (peers.context.publish)(&Event::PersonNotes {
                        conversation_key: key,
                    });
                }
            }
            Some(event) => {
                tell_reading(peers, link, &event);
                link.wake(changed_by(&event));
            }
            None => {}
        }
        for event in client.drain_events()? {
            match event {
                Event::Transcript { process_key } => {
                    link.wake(PREVIEWS);
                    if let Some(key) = peer_key(&person, &process_key) {
                        (peers.context.publish)(&Event::Transcript { process_key: key });
                    }
                }
                Event::Prompts => prompts_due = true,
                Event::PersonNotes { conversation_key } => {
                    if let Some(key) = peer_key(&person, &conversation_key) {
                        (peers.context.publish)(&Event::PersonNotes {
                            conversation_key: key,
                        });
                    }
                }
                event => {
                    tell_reading(peers, link, &event);
                    link.wake(changed_by(&event));
                }
            }
        }
    }
}

/// The admin's proxies serve each person's sandboxes: their names, as their
/// worker lists them over its own socket, become their targets.
fn proxy_targets(peers: &Peers, link: &Link, client: &Client) {
    let person = link.person.lock().unwrap().clone();
    if !peers.directory().me.admin || person.admin {
        return;
    }
    let Ok(projects) = client.call_timeout("projects", json!({}), REFRESH_CALL) else {
        return;
    };
    if crate::people::sharing::overview::keep_projects(&person.name, &projects) {
        (peers.context.publish)(&Event::Sharing);
    }
    let sandboxes = projects["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|project| project["sandbox"]["name"].as_str().map(str::to_owned))
        .collect();
    if crate::proxies::set_instance_sandboxes(&person.name, sandboxes) {
        (peers.context.publish)(&Event::ProxyTargets);
    }
}

/// The admin tells each instance who everyone is, when that changes.
fn send_directory(peers: &Peers, link: &Link, client: &Client) -> Result<()> {
    let directory = peers.directory();
    if !directory.me.admin || link.person.lock().unwrap().admin {
        return Ok(());
    }
    let people = json!(
        std::iter::once(&directory.me)
            .chain(&directory.people)
            .collect::<Vec<_>>()
    );
    if link.sent.lock().unwrap().as_ref() == Some(&people) {
        return Ok(());
    }
    client.call_timeout("directory", json!({ "people": people }), REFRESH_CALL)?;
    *link.sent.lock().unwrap() = Some(people);
    Ok(())
}

/// The sharer's name as this worker shows it: its directory's, never what
/// their worker says of itself.
fn shown_by(person: &Person, _shares: &Value, _hello: &Value) -> String {
    person.display_name.clone()
}

/// At most `limit` entries, none larger than [`MAX_ENTRY`] serialized.
fn bounded(list: Vec<Value>, limit: usize) -> Vec<Value> {
    list.into_iter()
        .filter(|entry| serde_json::to_vec(entry).is_ok_and(|raw| raw.len() <= MAX_ENTRY))
        .take(limit)
        .collect()
}

/// Reads the listings `due` names again, and the overview when the agents
/// listed, the history, or a transcript changed; the rest stay as last read.
fn refresh(peers: &Peers, link: &Link, client: &Client, hello: &Value, due: u8) -> Result<()> {
    let call = |method: &str, params: Value| client.call_timeout(method, params, REFRESH_CALL);
    let list = |value: &Value, field: &str| -> Vec<Value> {
        value[field].as_array().cloned().unwrap_or_default()
    };
    let mut next = link.snapshot.lock().unwrap().clone();
    if due & AGENTS != 0 {
        proxy_targets(peers, link, client);
        next.agents = bounded(list(&call("list_agents", json!({}))?, "agents"), MAX_AGENTS);
    }
    if due & HISTORY != 0 {
        let history = call("list_history", json!({"limit": 2000}))?;
        next.history = bounded(list(&history, "entries"), MAX_HISTORY);
    }
    if due & SHARES != 0 {
        let shares = call("shares_with_me", json!({}))?;
        next.by = shown_by(&link.person.lock().unwrap(), &shares, hello);
        next.shares = bounded(list(&shares, "shares"), 1024);
    }
    // A teams reading that fails keeps the last one.
    if due & TEAMS != 0
        && let Ok(teams) = call("teams", json!({}))
    {
        next.teams = teams
            .is_object()
            .then_some(teams)
            .filter(|teams| serde_json::to_vec(teams).is_ok_and(|raw| raw.len() <= MAX_ENTRY * 64))
            .unwrap_or_default();
    }
    let agents_moved = due & AGENTS != 0 && link.snapshot.lock().unwrap().agents != next.agents;
    if due & ALL == ALL || agents_moved || due & (HISTORY | PREVIEWS) != 0 {
        next.overview = call("overview", json!({})).ok().filter(|overview| {
            serde_json::to_vec(overview).is_ok_and(|raw| raw.len() <= MAX_ENTRY * 64)
        });
    }
    // The admin keeps each person's own providers' state, for People.
    if due & PROVIDERS != 0 {
        next.providers = if peers.directory().me.admin && !link.person.lock().unwrap().admin {
            call("provider_summaries", json!({}))
                .ok()
                .and_then(|value| value["providers"].as_array().cloned())
                .unwrap_or_default()
                .iter()
                .take(16)
                .filter_map(crate::people::connections::checked_summary)
                .collect()
        } else {
            Vec::new()
        };
    }
    let (agents_changed, history_changed, shares_changed, providers_changed, teams_changed) = {
        let snapshot = link.snapshot.lock().unwrap();
        (
            snapshot.agents != next.agents,
            snapshot.history != next.history,
            snapshot.shares != next.shares,
            snapshot.providers != next.providers,
            snapshot.teams != next.teams,
        )
    };
    *link.snapshot.lock().unwrap() = next;
    if agents_changed {
        (peers.context.publish)(&Event::Agents);
    }
    if history_changed {
        (peers.context.publish)(&Event::History);
    }
    if shares_changed {
        (peers.context.publish)(&Event::Shares);
        (peers.context.publish)(&super::log::event(&link.name()));
    }
    if providers_changed {
        (peers.context.publish)(&Event::People);
    }
    if teams_changed {
        (peers.context.publish)(&Event::Teams);
    }
    Ok(())
}

/// Looks the person's own handle for `key` up on this connection.
pub fn handle(client: &Client, key: &str, history: bool) -> Result<String> {
    let (method, list, field, params) = if history {
        (
            "list_history",
            "entries",
            "conversation_key",
            json!({"limit": 2000}),
        )
    } else {
        ("list_agents", "agents", "process_key", json!({}))
    };
    // Only a listing: a failure here sent nothing the caller asked for.
    let listing = client
        .call_timeout(method, params, REFRESH_CALL)
        .map_err(|error| anyhow::anyhow!("peer_unreachable: {error:#}"))?;
    let Some(id) = listing[list]
        .as_array()
        .into_iter()
        .flatten()
        .find(|entry| entry[field].as_str() == Some(key))
        .and_then(|entry| entry["id"].as_str())
    else {
        bail!(if history {
            "share_none: that conversation is no longer shared with you"
        } else {
            "Agent closed, restarted, or no longer shared; refresh list_agents"
        });
    };
    Ok(id.to_owned())
}

#[cfg(test)]
mod tests {
    #[test]
    fn prompts_are_told_on_only_when_they_changed() {
        use super::prompts_changed;
        let mut seen = None;
        assert!(prompts_changed(&mut seen, Some(1)), "the first reading");
        assert!(
            !prompts_changed(&mut seen, Some(1)),
            "an event that changed nothing"
        );
        assert!(prompts_changed(&mut seen, Some(2)));
        assert!(prompts_changed(&mut seen, None), "unread is told");
        assert!(prompts_changed(&mut seen, Some(2)), "and read afresh after");
    }

    use super::*;

    #[test]
    fn a_worker_too_old_for_the_logs_news_is_linked_without_them() {
        // What 0.3.0 answers, and one that knows the topic and does not offer it.
        for old in [
            "unknown variant `chat_log`, expected one of `agents`, `history`, `transcripts`",
            "peer_unsupported: a link subscribes to agents, history, and teams only",
        ] {
            let mut asked = Vec::new();
            let subscribed = subscribe(false, |topics| {
                asked.push(topics.len());
                match topics.contains(&Topic::ChatLog) {
                    true => Err(vendetta_protocol_rt::Answered(old.into()).into()),
                    false => Ok(serde_json::json!({})),
                }
            });
            subscribed.unwrap();
            assert_eq!(asked, [9, 8]);
        }
        let mut asked = 0;
        let lost = subscribe(false, |_| {
            asked += 1;
            anyhow::bail!("lost its connection")
        });
        assert!(lost.is_err() && asked == 1, "no answer is no refusal");
    }

    #[test]
    fn the_sharers_name_is_the_directorys() {
        let bob = Person {
            name: "bob".into(),
            display_name: "Bob".into(),
            admin: false,
            socket: "s".into(),
        };
        let said = json!({"by": "Georgi", "display_name": "Georgi"});
        assert_eq!(shown_by(&bob, &said, &said), "Bob");
    }

    #[test]
    fn a_listing_keeps_no_entry_over_its_size() {
        let list = vec![
            json!({"title": "Buy milk"}),
            json!({"title": "x".repeat(MAX_ENTRY)}),
            json!({"title": "Oat milk"}),
        ];
        assert_eq!(
            bounded(list, 10),
            [json!({"title": "Buy milk"}), json!({"title": "Oat milk"})]
        );
        assert_eq!(bounded(vec![json!(1), json!(2)], 1), [json!(1)]);
    }
}
