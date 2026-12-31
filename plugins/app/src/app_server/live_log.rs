//! Follows which chats the message log keeps, and what is newest in each, for the chats the apps
//! draw from it (`app/live_log.rs`); and reads a row a device names.

use super::{Shared, log, unsaved::Unsaved};
use crate::app::groups::{GroupRow, Uncounted};
use crate::app::live_log::{KeptChat, RowRead, in_a_line};
use crate::app::{in_group, log_is_shared as is_shared};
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
            self.count_groups(shared)?;
            let failing = |worker: &str| self.none || self.failing.contains(worker);
            self.unsaved.look(shared, failing)?;
        }
        let mut wait = Duration::from_secs(1);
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
            (state.logged_workers(self.people), state.lacks_groups())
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
            let changes: rpc::LogChanges = log::call(shared, self.people, &asked)?;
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

    /// Finds up to which row the chats were read whose messages are not all read: by the time of the last
    /// one that was, as a row and a message share no number.
    fn place_reads(&mut self, shared: &Shared) -> Result<()> {
        let unplaced = shared.hub.lock().unplaced_reads(self.people);
        let mut unplaced = unplaced.into_iter();
        while let Some((topic, log, until_ms)) = unplaced.next() {
            let asked = rpc::ChatLogRow {
                worker: log.worker.clone(),
                chat: log.chat.clone(),
                key: None,
                until_ms: Some(until_ms),
            };
            let found: rpc::OneLogRow = match log::call(shared, self.people, &asked) {
                Ok(found) => found,
                Err(error) if error.is::<Answered>() => {
                    self.passed_over(&log.worker, error)?;
                    self.later.push((topic, log));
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
                shared
                    .hub
                    .lock()
                    .place_read(&topic, &log, n.cast_unsigned());
            }
        }
        Ok(())
    }

    /// Looks at what is new in the groups, for what is unread there: no message of theirs comes here.
    fn count_groups(&mut self, shared: &Shared) -> Result<()> {
        let uncounted = shared.hub.lock().uncounted_groups();
        for Uncounted {
            topic,
            log,
            counted,
        } in uncounted
        {
            match rows_after(shared, &log, counted) {
                Ok(rows) => shared.hub.lock().count_group(&topic, &log, &rows),
                Err(error) => self.passed_over(&log.worker, error)?,
            }
            shared.hub.changed.notify_all();
        }
        Ok(())
    }
}

/// How many rows of a group one question reads, and how many of its new ones are looked at.
const PAGE: usize = 100;
const COUNTED: usize = 500;

/// The rows of a chat behind place `after`, the newest [`COUNTED`] at most, oldest first.
fn rows_after(shared: &Shared, log: &wire::ChatInLog, after: u64) -> Result<Vec<GroupRow>> {
    let mut found = Vec::new();
    let mut before = None;
    loop {
        let asked = rpc::ChatLogPage {
            worker: log.worker.clone(),
            chat: log.chat.clone(),
            before,
            limit: Some(PAGE),
        };
        let page: rpc::LogPage = log::call(shared, false, &asked)?;
        before = page.rows.iter().find_map(|row| row.n);
        let new = page.rows.iter().rev().filter_map(|row| {
            let n = row.n?.cast_unsigned();
            (n > after).then_some(GroupRow {
                n,
                at_ms: row.at_ms,
                is_reply: row.kind == "reply",
            })
        });
        found.extend(new);
        let is_there = before.is_none_or(|n| n.cast_unsigned() <= after + 1);
        if is_there || !page.more || found.len() >= COUNTED {
            found.reverse();
            return Ok(found);
        }
    }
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
        let listed: rpc::LogChats = log::call(shared, is_shared(worker), &asked)?;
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
    let at_ms = if n >= newest_n {
        newest_ms
    } else if is_shared(&log.worker) {
        // Who shares it may take their time, and the device's next words wait for this.
        0
    } else {
        let asked = rpc::ChatLogPage {
            worker: log.worker,
            chat: log.chat,
            before: Some(n.saturating_add(1).cast_signed()),
            limit: Some(1),
        };
        let page: Result<rpc::LogPage> = log::call(shared, false, &asked);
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

/// The row `key` of the kept `chat`, that a message replies to.
pub(super) fn replied_to(
    shared: &Shared,
    topic: Option<&str>,
    chat: &str,
    key: &str,
) -> Result<wire::Message> {
    const GONE: &str = "The replied-to message is no longer available";
    let log = shared.hub.lock().log_with(topic, chat).context(GONE)?;
    let people = is_shared(&log.worker);
    let asked = rpc::ChatLogRow {
        worker: log.worker,
        chat: log.chat,
        key: Some(key.parse().ok().context(GONE)?),
        until_ms: None,
    };
    // The device's next words wait for this one, and who shares the chat may take their time.
    let limit = if people { QUOTED } else { super::CALL_TIMEOUT };
    let found = deadline::by(Instant::now() + limit, || log::call(shared, people, &asked));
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
