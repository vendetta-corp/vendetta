//! Follows which chats the message log keeps, and what is newest in each, for the chats the apps
//! draw from it (`app/live_log.rs`); and reads a row a device names.

use super::{Shared, log, unsaved::Unsaved};
use crate::app::groups::{GroupRow, Uncounted};
use crate::app::live_log::{KeptChat, RowRead, in_a_line};
use crate::app::{LogOf, State, in_group, log_is_shared as is_shared, log_of};
use crate::app_wire as wire;
use anyhow::{Context, Result};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::{Arc, atomic::Ordering},
    thread,
    time::{Duration, Instant},
};
use vendetta_protocol::{Event, Topic, rpc::chat_log as rpc};
use vendetta_protocol_rt::{Answered, Client, deadline};

/// Running agents write their logs several times a second: what is new is asked for this often.
const REST: Duration = Duration::from_millis(500);
/// How long it waits for an event before it looks at what waits; `VENDETTA_TEST_LIVE_LOG_LOOK_MS` in a test.
const LOOK: Duration = Duration::from_secs(1);
/// How soon what could not be read is tried again; `VENDETTA_TEST_LIVE_LOG_AGAIN_MS` in a test.
const AGAIN: Duration = Duration::from_secs(5);
/// How soon a person who is there, but whose log can't be read, is asked again: they may have none.
const PERSON_AGAIN: Duration = Duration::from_secs(60);
/// How long a send waits for the row it quotes of a chat someone shares.
const QUOTED: Duration = Duration::from_secs(1);
/// What is new is taken in so many answers at once, and the rest a little later.
const ROUNDS: usize = 100;

fn again() -> Duration {
    vendetta_protocol::timer("LIVE_LOG_AGAIN", AGAIN)
}

/// The logs followed: the computers', or those of who shares chats with the owner, each on a thread
/// of its own, as a person's worker may take its time.
#[derive(Default)]
struct Follower {
    people: bool,
    events: Option<Client>,
    /// Where each computer's log stands here, and how many it lost.
    stands: HashMap<String, (rpc::LogPlace, u32)>,
    /// The computers with something new; and whether to ask which there are.
    news: BTreeSet<String>,
    all: bool,
    /// This computer's id as its chats were listed: their conversations are named by it.
    own: String,
    /// When a computer whose log could not be read is asked again.
    again: Option<Instant>,
    /// The chats there whose read row is asked for again then.
    later: Vec<(String, wire::ChatInLog)>,
    /// The computers whose log could not be read; and whether none could, as which there are is
    /// not known.
    failing: HashSet<String>,
    none: bool,
    unsaved: Unsaved,
}

pub(super) fn watch(shared: Arc<Shared>) -> Result<()> {
    for people in [false, true] {
        let shared = shared.clone();
        thread::Builder::new()
            .name("app-live-log".into())
            .spawn(move || {
                let mut follower = Follower {
                    people,
                    ..Follower::default()
                };
                while !shared.stop.load(Ordering::Acquire) {
                    if follower.step(&shared).is_err() {
                        // The worker is away: what the chats say of the log stays.
                        follower.events = None;
                        thread::sleep(again());
                    }
                }
            })?;
    }
    Ok(())
}

impl Follower {
    fn of(&self) -> LogOf {
        match self.people {
            true => LogOf::Person,
            false => LogOf::Computer,
        }
    }

    fn step(&mut self, shared: &Arc<Shared>) -> Result<()> {
        if self.events.as_ref().is_none_or(Client::closed) {
            let client = log::connect(shared, self.people)?;
            client.subscribe(&[Topic::ChatLog])?;
            self.events = Some(client);
            self.all = true;
        }
        let own = shared.hub.lock().log_worker();
        if self.own != own {
            self.own = own;
            self.stands.clear();
            self.all = true;
        }
        if self.all || self.again.is_some_and(|again| again <= Instant::now()) {
            self.again = None;
            for (topic, log) in self.later.drain(..) {
                shared.hub.lock().still_unplaced(topic, &log);
            }
            let listed = self.computers(shared);
            self.none = listed.is_err();
            if let Err(error) = listed {
                self.passed_over("", error)?;
            }
            self.all = false;
        }
        while let Some(worker) = self.news.pop_first() {
            if let Err(error) = self.changes(shared, &worker) {
                self.passed_over(&worker, error)?;
                self.stands.remove(&worker);
            }
        }
        self.place_reads(shared)?;
        if !self.people {
            // Those of the host are looked at as they are listed (`host_groups.rs`).
            if !shared.person {
                count_groups(shared, |worker, error| self.passed_over(worker, error))?;
            }
            let failing = |worker: &str| self.none || self.failing.contains(worker);
            self.unsaved.look(shared, failing)?;
        }
        let mut wait = vendetta_protocol::timer("LIVE_LOG_LOOK", LOOK);
        while let Some(event) = self
            .events
            .as_ref()
            .context("Not connected")?
            .next_event(wait)?
        {
            match event {
                // The other thread follows those.
                Event::ChatLog { worker } if is_shared(&worker) != self.people => {}
                Event::ChatLog { worker } if self.stands.contains_key(&worker) => {
                    self.news.insert(worker);
                }
                _ => self.all = true,
            }
            // What comes with it goes with it.
            if !wait.is_zero() {
                thread::sleep(REST);
            }
            wait = Duration::ZERO;
        }
        Ok(())
    }

    /// Every computer whose log can be read: its chats, all of one not followed yet.
    fn computers(&mut self, shared: &Shared) -> Result<()> {
        let listed = log::listed(shared, self.people)?;
        let mut there = BTreeSet::new();
        self.failing.clear();
        for computer in listed {
            let Some(at) = computer.at.filter(|_| !computer.failed) else {
                // A person who is away is told of as they come back; one who did not answer is not,
                // nor a log that can be read again.
                if self.people && computer.as_of_ms.is_none() {
                    self.again = Some(Instant::now() + PERSON_AGAIN);
                }
                if computer.failed {
                    if !self.people {
                        self.again = Some(Instant::now() + again());
                    }
                    self.failing.insert(computer.worker);
                }
                continue;
            };
            there.insert(computer.worker.clone());
            let earlier = computer.earlier;
            match self.stands.get(&computer.worker) {
                Some((_, known)) if *known == earlier => {
                    self.news.insert(computer.worker);
                }
                _ => match list(shared, &computer.worker) {
                    Ok(()) => drop(self.stands.insert(computer.worker, (at, earlier))),
                    Err(error) => self.passed_over(&computer.worker, error)?,
                },
            }
        }
        self.stands.retain(|worker, _| there.contains(worker));
        let (known, lacks_groups) = {
            let state = shared.hub.lock();
            (state.logged_workers(self.of()), state.lacks_groups())
        };
        // Nothing but its log has a group's messages: the coordinator's keeps its chats meanwhile.
        let waits = |worker: &str| {
            worker == rpc::COORDINATOR && (lacks_groups || self.failing.contains(worker))
        };
        let gone = |worker: &&String| !there.contains(*worker) && !waits(worker);
        for worker in known.iter().filter(gone) {
            shared.hub.lock().logs_listed(worker, Vec::new(), true);
            shared.hub.changed.notify_all();
        }
        Ok(())
    }

    /// One computer's log that cannot be read holds up no other's: it is listed anew later. No
    /// answer at all ends the step.
    fn passed_over(&mut self, worker: &str, error: anyhow::Error) -> Result<()> {
        if !error.is::<Answered>() {
            return Err(error);
        }
        self.again = Some(Instant::now() + again());
        self.failing.insert(worker.to_owned());
        Ok(())
    }

    fn changes(&mut self, shared: &Shared, worker: &str) -> Result<()> {
        for round in 0.. {
            let Some((at, earlier)) = self.stands.get_mut(worker) else {
                break;
            };
            if self.people && round == ROUNDS {
                self.again = Some(Instant::now() + PERSON_AGAIN);
                break;
            }
            let asked = rpc::ChatLogChanges {
                worker: worker.to_owned(),
                after: at.clone(),
                open: Vec::new(),
            };
            let changes: rpc::LogChanges = log::ask(shared, &asked)?;
            // One that is behind tells when it has more.
            if changes.behind {
                break;
            }
            // Nor do they name a chat that only a lost log had.
            if changes.anew || changes.earlier.is_some_and(|now| now != *earlier) {
                self.stands.remove(worker);
                self.all = true;
                break;
            }
            *at = changes.at.context("No place in the message log")?;
            let chats = kept(shared, worker, changes.chats);
            let mut state = shared.hub.lock();
            if !changes.gone.is_empty() {
                state.logs_gone(worker, &changes.gone);
            }
            state.logs_listed(worker, chats, false);
            drop(state);
            shared.hub.changed.notify_all();
            if !changes.more {
                break;
            }
        }
        Ok(())
    }

    /// [`place_read_in`] for the logs followed here.
    fn place_reads(&mut self, shared: &Shared) -> Result<()> {
        let of = self.of();
        place_read_in(shared, of, |topic, log, error| {
            self.passed_over(&log.worker, error)?;
            self.later.push((topic, log));
            Ok(())
        })
    }
}

/// Finds up to which row the chats were read whose messages are not all read: by the time of the
/// last one that was, as a row and a message share no number. `passed_over` takes a chat whose log
/// can't be read.
fn place_read_in(
    shared: &Shared,
    of: LogOf,
    mut passed_over: impl FnMut(String, wire::ChatInLog, anyhow::Error) -> Result<()>,
) -> Result<()> {
    let unplaced = shared.hub.lock().unplaced_reads(of);
    let mut unplaced = unplaced.into_iter();
    while let Some((topic, log, until_ms)) = unplaced.next() {
        let asked = rpc::ChatLogRow {
            worker: log.worker.clone(),
            chat: log.chat.clone(),
            key: None,
            until_ms: Some(until_ms),
        };
        let found = match log::ask(shared, &asked) {
            Ok(found) => found,
            Err(error) if error.is::<Answered>() => {
                passed_over(topic, log, error)?;
                continue;
            }
            Err(error) => {
                let mut state = shared.hub.lock();
                state.still_unplaced(topic, &log);
                for (topic, log, _) in unplaced {
                    state.still_unplaced(topic, &log);
                }
                return Err(error);
            }
        };
        if let Some(n) = found.row.and_then(|row| row.n) {
            let mut state = shared.hub.lock();
            state.place_read(&topic, &log, n.cast_unsigned());
        }
    }
    Ok(())
}

/// [`place_read_in`] for the groups of the host this person is in.
pub(super) fn place_reads(shared: &Shared) -> Result<()> {
    place_read_in(shared, LogOf::Host, |topic, log, _| {
        shared.hub.lock().still_unplaced(topic, &log);
        Ok(())
    })
}

/// Looks at what is new in the groups, for what is unread there: no message of theirs comes here.
/// `passed_over` takes one whose log can't be read, by its worker.
pub(super) fn count_groups(
    shared: &Shared,
    mut passed_over: impl FnMut(&str, anyhow::Error) -> Result<()>,
) -> Result<()> {
    let uncounted = shared.hub.lock().uncounted_groups();
    for new in uncounted {
        match rows_after(shared, &new) {
            Ok(rows) => {
                let mut state = shared.hub.lock();
                state.count_group(&new.topic, &new.log, &rows);
            }
            Err(error) => passed_over(&new.log.worker, error)?,
        }
        shared.hub.changed.notify_all();
    }
    Ok(())
}

/// How many rows of a group one question reads, and how many of its new ones are looked at.
const PAGE: usize = 100;
const COUNTED: usize = 500;

/// The rows of a chat that were not looked at, the newest [`COUNTED`] at most, oldest first.
fn rows_after(shared: &Shared, new: &Uncounted) -> Result<Vec<GroupRow>> {
    let (log, after) = (&new.log, new.counted);
    let mut found = Vec::new();
    let mut before = None;
    loop {
        let asked = rpc::ChatLogPage {
            worker: log.worker.clone(),
            chat: log.chat.clone(),
            before,
            limit: Some(PAGE),
        };
        let page = log::ask(shared, &asked)?;
        before = page.rows.iter().find_map(|row| row.n);
        let state = shared.hub.lock();
        let rows = page.rows.iter().rev();
        let rows = rows.filter_map(|row| group_row(&state, &new.topic, row));
        found.extend(rows.filter(|row| row.n > after));
        drop(state);
        let is_there = before.is_none_or(|n| n.cast_unsigned() <= after + 1);
        if is_there || !page.more || found.len() >= COUNTED {
            found.reverse();
            return Ok(found);
        }
    }
}

/// A row of the group `topic` as its unread are counted: replies, and what others wrote.
fn group_row(state: &State, topic: &str, row: &rpc::LogRow) -> Option<GroupRow> {
    let group = state.group_chat_of(topic).map(|record| &record.group);
    let you = group.map_or(wire::GROUP_OWNER, |group| group.you());
    let answers = row.kind == "reply";
    let said = in_group(row).filter(|_| answers || row.kind == "message");
    let others = said.filter(|said| said.by != you);
    // The owner is told by the group's keeper.
    let to_you =
        (others.as_ref()).filter(|said| you != wire::GROUP_OWNER && said.to.contains(&you));
    let to_you = to_you.map(|said| {
        let name = said.name.as_deref();
        let name = name.or_else(|| group?.name_of(said.by));
        (name.unwrap_or("Someone").to_owned(), answers)
    });
    Some(GroupRow {
        n: row.n?.cast_unsigned(),
        at_ms: row.at_ms,
        counts: others.is_some(),
        to_you,
    })
}

fn list(shared: &Shared, worker: &str) -> Result<()> {
    let mut chats = Vec::new();
    let mut after = None;
    let mut taken = 0;
    loop {
        let asked = rpc::ChatLogChats {
            worker: worker.to_owned(),
            after,
            limit: None,
        };
        let listed: rpc::LogChats = log::ask(shared, &asked)?;
        after = (listed.chats.last()).map(|last| (last.at_ms, last.id.clone()));
        taken += listed.chats.len();
        chats.append(&mut kept(shared, worker, listed.chats));
        if !listed.more || is_shared(worker) && taken >= log::MOST_CHATS {
            break;
        }
    }
    shared.hub.lock().logs_listed(worker, chats, true);
    shared.hub.changed.notify_all();
    Ok(())
}

/// The chats of `worker` whose conversation is known, by that as this endpoint names it.
fn kept(shared: &Shared, worker: &str, chats: Vec<rpc::LogChat>) -> Vec<(String, KeptChat)> {
    super::people::know_me(shared, chats.iter().filter_map(|chat| chat.said.as_ref()));
    let kept = chats.into_iter().filter_map(|chat| {
        // Let go between chats: there may be hundreds.
        let state = shared.hub.lock();
        let conversation = chat.conversation?;
        let topic = state.log_topic(worker, &conversation);
        let by = (chat.said.as_ref()).and_then(|row| Some(in_group(row)?.by));
        let said = chat.said.and_then(|row| {
            let message = shared.hub.log_message(&state, &topic, &row)?;
            Some((row.at_ms, in_a_line(message)?))
        });
        let kept = KeptChat {
            log: wire::ChatInLog {
                worker: worker.to_owned(),
                chat: chat.id,
            },
            n: chat.n.cast_unsigned(),
            at_ms: chat.at_ms,
            created_ms: chat.created_ms,
            said,
            by,
            queue: chat.queue,
            queue_only: chat.queue_only,
        };
        Some((state.log_key(worker, &conversation)?, kept))
    });
    kept.collect()
}

/// The newest row a device read of a chat, when it names one of the log the chat has now.
pub(super) fn row_read(shared: &Shared, mark: &wire::ReadMark) -> Option<RowRead> {
    let (topic, n, log_chat) = (mark.topic.as_ref()?, mark.n?, mark.log_chat.as_ref()?);
    let (log, newest_n, newest_ms) = shared.hub.lock().newest_row(topic, log_chat)?;
    let of = log_of(&log.worker);
    let at_ms = if n >= newest_n {
        newest_ms
    } else if of == LogOf::Person {
        // Who shares it may take their time, and the device's next words wait for this.
        0
    } else {
        let asked = rpc::ChatLogPage {
            worker: log.worker,
            chat: log.chat,
            before: Some(n.saturating_add(1).cast_signed()),
            limit: Some(1),
        };
        // So may the host of a group: what is unread there is known by its rows alone.
        let limit = if of == LogOf::Host {
            QUOTED
        } else {
            super::CALL_TIMEOUT
        };
        let page = deadline::by(Instant::now() + limit, || log::ask(shared, &asked));
        // Not to be had, its messages are read up to the one the device names.
        let row = page.ok().and_then(|page| page.rows.into_iter().next());
        row.map_or(0, |row| row.at_ms)
    };
    Some(RowRead {
        log_chat: log_chat.clone(),
        n,
        at_ms,
    })
}

/// Nobody answered for the row a message replies to.
#[derive(Clone, Copy, Debug)]
pub(super) struct NotRead;

impl std::fmt::Display for NotRead {
    fn fmt(&self, out: &mut std::fmt::Formatter) -> std::fmt::Result {
        out.write_str(
            "The message you reply to can't be read right now. Try again, or send without it.",
        )
    }
}

/// How long a message waits for the row it replies to. The device's next words wait for one of a
/// chat someone shares; what goes to a group has a lane of its own.
pub(super) fn quoted_within(of: LogOf) -> Duration {
    match of {
        LogOf::Person => QUOTED,
        LogOf::Computer | LogOf::Host => super::CALL_TIMEOUT,
    }
}

/// The row `key` of the kept `chat`, that a message replies to.
pub(super) fn replied_to(
    shared: &Shared,
    topic: Option<&str>,
    chat: &str,
    key: &str,
) -> Result<wire::Message> {
    const GONE: &str = "The replied-to message is no longer available";
    let log = shared.hub.lock().log_with(topic, chat).context(GONE)?;
    let limit = quoted_within(log_of(&log.worker));
    let asked = rpc::ChatLogRow {
        worker: log.worker,
        chat: log.chat,
        key: Some(key.parse().ok().context(GONE)?),
        until_ms: None,
    };
    let found = deadline::by(Instant::now() + limit, || log::ask(shared, &asked));
    let found: rpc::OneLogRow = match found {
        Err(error) if super::groups::is_out_of_reach(&error) => {
            return Err(error.context(NotRead));
        }
        found => found?,
    };
    let row = found.row.context(GONE)?;
    super::people::know_me(shared, [&row]);
    let topic = topic.map(str::to_owned);
    let message = shared.hub.log_message(&shared.hub.lock(), &topic, &row);
    let mut message = message.context(GONE)?;
    // A response of a turn is a message of its own here.
    if message.text.is_empty() {
        message.text = std::mem::take(&mut message.responses).join("\n\n");
    }
    Ok(message)
}
