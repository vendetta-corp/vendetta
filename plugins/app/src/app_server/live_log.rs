//! Follows which chats the message log keeps, and what is newest in each, for the chats the apps
//! draw from it (`app/live_log.rs`); and reads a row a device names.

use super::{Shared, log};
use crate::app::live_log::{KeptChat, RowRead, in_a_line};
use crate::app_wire as wire;
use anyhow::{Context, Result};
use std::{
    collections::{BTreeSet, HashMap},
    sync::{Arc, atomic::Ordering},
    thread,
    time::Duration,
};
use vendetta_protocol::{Event, Topic, rpc::chat_log as rpc};
use vendetta_protocol_rt::Client;

/// Running agents write their logs several times a second: what is new is asked for this often.
const REST: Duration = Duration::from_millis(500);
/// How soon what could not be read is tried again.
const AGAIN: Duration = Duration::from_secs(5);

/// The logs followed.
#[derive(Default)]
struct Follower {
    events: Option<Client>,
    /// Where each computer's log stands here, and how many it lost.
    stands: HashMap<String, (rpc::LogPlace, u32)>,
    /// The computers with something new; and whether to ask which there are.
    news: BTreeSet<String>,
    all: bool,
}

pub(super) fn watch(shared: Arc<Shared>) -> Result<()> {
    thread::Builder::new()
        .name("app-live-log".into())
        .spawn(move || {
            let mut follower = Follower::default();
            while !shared.stop.load(Ordering::Acquire) {
                if follower.step(&shared).is_err() {
                    // The worker is away: what the chats say of the log stays.
                    follower.events = None;
                    thread::sleep(AGAIN);
                }
            }
        })?;
    Ok(())
}

impl Follower {
    fn step(&mut self, shared: &Shared) -> Result<()> {
        if self.events.as_ref().is_none_or(Client::closed) {
            let client = log::connect(shared)?;
            client.subscribe(&[Topic::ChatLog])?;
            self.events = Some(client);
            self.all = true;
        }
        if self.all {
            self.computers(shared)?;
            self.all = false;
        }
        while let Some(worker) = self.news.pop_first() {
            if let Err(error) = self.changes(shared, &worker) {
                self.news.insert(worker);
                return Err(error);
            }
        }
        place_reads(shared)?;
        let mut wait = Duration::from_secs(1);
        while let Some(event) = self
            .events
            .as_ref()
            .context("Not connected")?
            .next_event(wait)?
        {
            match event {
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
        let listed: rpc::ChatLogs = log::call(shared, &rpc::ChatLog {})?;
        let mut there = BTreeSet::new();
        for computer in listed.computers {
            let Some(at) = computer.at.filter(|_| !computer.failed) else {
                continue;
            };
            there.insert(computer.worker.clone());
            let earlier = computer.earlier;
            match self.stands.get(&computer.worker) {
                Some((_, known)) if *known == earlier => {
                    self.news.insert(computer.worker);
                }
                _ => {
                    list(shared, &computer.worker)?;
                    self.stands.insert(computer.worker, (at, earlier));
                }
            }
        }
        self.stands.retain(|worker, _| there.contains(worker));
        let known = shared.hub.lock().logged_workers();
        for worker in known.iter().filter(|worker| !there.contains(*worker)) {
            shared.hub.lock().logs_listed(worker, Vec::new(), true);
            shared.hub.changed.notify_all();
        }
        Ok(())
    }

    fn changes(&mut self, shared: &Shared, worker: &str) -> Result<()> {
        while let Some((at, _)) = self.stands.get_mut(worker) {
            let asked = rpc::ChatLogChanges {
                worker: worker.to_owned(),
                after: at.clone(),
                open: Vec::new(),
            };
            let changes: rpc::LogChanges = log::call(shared, &asked)?;
            // One that is behind tells when it has more.
            if changes.behind {
                break;
            }
            if changes.anew {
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
}

fn list(shared: &Shared, worker: &str) -> Result<()> {
    let mut chats = Vec::new();
    let mut after = None;
    loop {
        let asked = rpc::ChatLogChats {
            worker: worker.to_owned(),
            after,
            limit: None,
        };
        let listed: rpc::LogChats = log::call(shared, &asked)?;
        after = (listed.chats.last()).map(|last| (last.at_ms, last.id.clone()));
        chats.append(&mut kept(shared, worker, listed.chats));
        if !listed.more {
            break;
        }
    }
    shared.hub.lock().logs_listed(worker, chats, true);
    shared.hub.changed.notify_all();
    Ok(())
}

/// The chats of `worker` whose conversation is known, by that as this endpoint names it.
fn kept(shared: &Shared, worker: &str, chats: Vec<rpc::LogChat>) -> Vec<(String, KeptChat)> {
    let kept = chats.into_iter().filter_map(|chat| {
        // Let go between chats: there may be hundreds.
        let state = shared.hub.lock();
        let conversation = chat.conversation?;
        let topic = state.log_topic(worker, &conversation);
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
        };
        Some((state.log_key(worker, &conversation)?, kept))
    });
    kept.collect()
}

/// Finds up to which row the chats were read whose messages are not all read: by the time of the last
/// one that was, as a row and a message share no number.
fn place_reads(shared: &Shared) -> Result<()> {
    let unplaced = shared.hub.lock().unplaced_reads();
    for (topic, log, until_ms) in unplaced {
        let asked = rpc::ChatLogRow {
            worker: log.worker.clone(),
            chat: log.chat.clone(),
            key: None,
            until_ms: Some(until_ms),
        };
        let found: rpc::OneLogRow = log::call(shared, &asked)?;
        if let Some(n) = found.row.and_then(|row| row.n) {
            shared
                .hub
                .lock()
                .place_read(&topic, &log, n.cast_unsigned());
        }
    }
    Ok(())
}

/// The newest row a device read of a chat, when it names one of the log the chat has now.
pub(super) fn row_read(shared: &Shared, mark: &wire::ReadMark) -> Option<RowRead> {
    let (topic, n, log_chat) = (mark.topic.as_ref()?, mark.n?, mark.log_chat.as_ref()?);
    let (log, newest_n, newest_ms) = shared.hub.lock().newest_row(topic, log_chat)?;
    let at_ms = if n >= newest_n {
        newest_ms
    } else {
        let asked = rpc::ChatLogPage {
            worker: log.worker,
            chat: log.chat,
            before: Some(n.saturating_add(1).cast_signed()),
            limit: Some(1),
        };
        let page: Result<rpc::LogPage> = log::call(shared, &asked);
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

/// The row `key` of the kept `chat`, that a message replies to.
pub(super) fn replied_to(
    shared: &Shared,
    topic: Option<&str>,
    chat: &str,
    key: &str,
) -> Result<wire::Message> {
    const GONE: &str = "The replied-to message is no longer available";
    let log = shared.hub.lock().log_with(chat).context(GONE)?;
    let asked = rpc::ChatLogRow {
        worker: log.worker,
        chat: log.chat,
        key: Some(key.parse().ok().context(GONE)?),
        until_ms: None,
    };
    let found: rpc::OneLogRow = log::call(shared, &asked)?;
    let row = found.row.context(GONE)?;
    let topic = topic.map(str::to_owned);
    let message = shared.hub.log_message(&shared.hub.lock(), &topic, &row);
    let mut message = message.context(GONE)?;
    // A response of a turn is a message of its own here.
    if message.text.is_empty() {
        message.text = std::mem::take(&mut message.responses).join("\n\n");
    }
    Ok(message)
}
