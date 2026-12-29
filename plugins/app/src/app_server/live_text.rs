//! The reply an agent writes, shown as it is written to the devices that have its chat open
//! (`live_text`, `reply_text`: docs/app-protocol.md, "A reply as it is written"). One reader for each
//! such chat asks its worker (`read_agent_live`), however many devices show it, and ends with the
//! last. Each session takes what is new past its own place as it can send it, so nothing waits here
//! for a slow one. The text is in memory alone.

use super::{CALL_TIMEOUT, Shared};
use crate::app_wire as wire;
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, MutexGuard, atomic::Ordering},
    thread,
    time::{Duration, Instant},
};
use vendetta_harness::live::Live;
use vendetta_protocol::rpc::conversation::{AgentLive, ReadAgentLive};
use vendetta_protocol_rt::{Client, deadline};

/// How long one read waits; a reader nobody needs any more ends within it.
const WAIT: Duration = Duration::from_secs(5);
/// What is written is told this often at most.
const PACE: Duration = Duration::from_millis(150);
/// How soon a read that failed is tried again, once at first, as after a `/clear`, and while it goes on
/// failing; `VENDETTA_TEST_LIVE_TEXT_AGAIN_MS` in a test.
const SOON: Duration = Duration::from_secs(1);
const AGAIN: Duration = Duration::from_secs(5);
/// The chats read along at once. Each holds a connection to the worker.
const READERS: usize = 16;

#[derive(Default)]
pub(super) struct Texts {
    chats: HashMap<String, Chat>,
    /// The chat each connection shows, and its place in that one's text.
    looks: HashMap<u64, (String, Option<String>)>,
}

struct Chat {
    live: Live,
    /// The worker's names for the blocks, each numbered as it came.
    blocks: Vec<(String, u64)>,
    last: u64,
    reader: Reader,
}

enum Reader {
    Reads,
    /// The chat has no text to read: asked again as this changes, or as a device opens it.
    None(Without),
}

/// What a chat was as it had no text: its conversation, once it has one, and the process asked, if any
/// ran.
type Without = (Option<String>, Option<String>);

impl Texts {
    fn is_shown(&self, topic: &str) -> bool {
        self.looks.values().any(|(shown, _)| shown == topic)
    }
}

impl Chat {
    fn new() -> Result<Self> {
        Ok(Self {
            live: Live::new(vendetta_protocol_rt::process::uuid()?.replace('-', "")),
            blocks: Vec::new(),
            last: 0,
            reader: Reader::Reads,
        })
    }

    /// Takes what a read answered; whether it says anything new.
    fn take(&mut self, answer: AgentLive) -> bool {
        if answer.reset {
            self.clear();
        }
        let is_new = answer.reset || !answer.blocks.is_empty();
        for new in answer.blocks {
            let known = self.blocks.iter().find(|(name, _)| *name == new.block);
            let number = match known {
                Some((_, number)) => *number,
                None if new.at > 0 || new.gone => continue,
                None => {
                    self.last += 1;
                    self.blocks.push((new.block, self.last));
                    // `Live` holds fewer.
                    let old = self.blocks.len().saturating_sub(64);
                    self.blocks.drain(..old);
                    self.last
                }
            };
            if new.gone {
                self.live.take_back(number);
                continue;
            }
            self.live.write_at(number, new.at as usize, &new.text);
            if let Some(source) = new.source {
                self.live.stored(number, &source);
            }
        }
        is_new
    }

    fn clear(&mut self) {
        self.live.clear();
        self.blocks.clear();
    }
}

fn texts(shared: &Shared) -> MutexGuard<'_, Texts> {
    shared.live_text.lock().unwrap_or_else(|p| p.into_inner())
}

/// `connection` shows the chat `topic` from now on, from the beginning of what is being written; or
/// none. What it is told at once of the one it left: queued, it could come after more of that one.
pub(super) fn look(shared: &Arc<Shared>, connection: u64, topic: Option<String>) -> Option<Value> {
    let mut texts = texts(shared);
    let left = texts.looks.remove(&connection).map(|(left, _)| left);
    let left = left.filter(|left| topic.as_ref() != Some(left));
    if let Some(topic) = topic {
        texts.looks.insert(connection, (topic.clone(), None));
        read(shared, &mut texts, topic);
    }
    tidy(&mut texts);
    left.map(|topic| {
        let over = wire::ReplyText {
            topic,
            reset: true,
            blocks: Vec::new(),
        };
        wire::tagged("reply_text", &over)
    })
}

pub(super) fn forget(shared: &Shared, connection: u64) {
    let mut texts = texts(shared);
    texts.looks.remove(&connection);
    tidy(&mut texts);
}

/// `connection` got its chats anew: the text too goes to it from the beginning.
pub(super) fn again(shared: &Shared, connection: u64) {
    if let Some((_, place)) = texts(shared).looks.get_mut(&connection) {
        *place = None;
    }
}

/// Lets go of the chats nobody shows; a reader does so itself.
fn tidy(texts: &mut Texts) {
    let shown: Vec<String> = (texts.looks.values())
        .map(|(topic, _)| topic.clone())
        .collect();
    (texts.chats)
        .retain(|topic, chat| matches!(chat.reader, Reader::Reads) || shown.contains(topic));
}

/// The agents were listed: a chat whose agent had no text to read and is another process now is read.
pub(super) fn listed(shared: &Arc<Shared>) {
    let mut texts = texts(shared);
    let without: Vec<_> = (texts.chats.iter())
        .filter_map(|(topic, chat)| match &chat.reader {
            Reader::None((_, process)) => Some((topic.clone(), process.clone())),
            Reader::Reads => None,
        })
        .collect();
    for (topic, process) in without {
        let runs = shared.hub.lock().runs(&topic).and_then(|(_, runs)| runs);
        if runs.is_some() && runs != process {
            read(shared, &mut texts, topic);
        }
    }
}

/// Reads the chat `connection` shows if it had no text and is another conversation now, as a new chat
/// that got its first.
fn bound(shared: &Arc<Shared>, texts: &mut Texts, connection: u64) {
    let Some((topic, _)) = texts.looks.get(&connection) else {
        return;
    };
    let Some(Reader::None((was, _))) = texts.chats.get(topic).map(|chat| &chat.reader) else {
        return;
    };
    let is = shared.hub.lock().runs(topic).map(|(key, _)| key);
    if is.is_some() && is != *was {
        let topic = topic.clone();
        read(shared, texts, topic);
    }
}

/// A reader ended: the chats shown that had to go without one get theirs.
fn fill(shared: &Arc<Shared>, texts: &mut Texts) {
    if shared.stop.load(Ordering::Acquire) {
        return;
    }
    let shown = texts.looks.values().map(|(topic, _)| topic);
    let without = shown.filter(|topic| !texts.chats.contains_key(*topic));
    for topic in without.cloned().collect::<Vec<_>>() {
        read(shared, texts, topic);
    }
}

/// Starts the reader of the chat `topic`, unless it has one.
fn read(shared: &Arc<Shared>, texts: &mut Texts, topic: String) {
    let is_read = |chat: &Chat| matches!(chat.reader, Reader::Reads);
    if texts.chats.get(&topic).is_some_and(is_read)
        || texts.chats.values().filter(|chat| is_read(chat)).count() >= READERS
    {
        return;
    }
    let Ok(chat) = Chat::new() else { return };
    texts.chats.insert(topic.clone(), chat);
    let (of, reads) = (topic.clone(), shared.clone());
    let started = thread::Builder::new()
        .name("app-live-text".into())
        .spawn(move || run(&reads, &of));
    if started.is_err() {
        texts.chats.remove(&topic);
    }
}

/// The next frame `connection` is due, if something is new past its place.
pub(super) fn next(shared: &Arc<Shared>, connection: u64) -> Option<Value> {
    let mut texts = texts(shared);
    bound(shared, &mut texts, connection);
    let Texts { chats, looks } = &mut *texts;
    let (topic, place) = looks.get_mut(&connection)?;
    let answer = chats.get(topic.as_str())?.live.read(place.as_deref());
    let is_first = place.is_none();
    let is_due = is_first || answer.news();
    *place = Some(answer.cursor);
    let block = |new: vendetta_harness::live::LiveBlock| wire::TextBlock {
        block: new.block,
        at: u32::try_from(new.at).unwrap_or(u32::MAX),
        text: new.text,
        source: new.source,
        gone: new.gone,
    };
    let text = wire::ReplyText {
        topic: topic.clone(),
        reset: is_first || answer.reset,
        blocks: answer.blocks.into_iter().map(block).collect(),
    };
    is_due.then(|| wire::tagged("reply_text", &text))
}

/// Why a reader has nothing more to read for now.
enum Over {
    /// Nobody shows the chat, or it is another conversation's by now.
    Moved,
    None(Without),
}

fn run(shared: &Arc<Shared>, topic: &str) {
    let mut failed: Option<Instant> = None;
    loop {
        let over = follow(shared, topic);
        let mut texts = texts(shared);
        let is_shown = texts.is_shown(topic) && !shared.stop.load(Ordering::Acquire);
        let Some(chat) = texts.chats.get_mut(topic).filter(|_| is_shown) else {
            texts.chats.remove(topic);
            fill(shared, &mut texts);
            return;
        };
        // What was being written there is not followed any more.
        chat.clear();
        let is_over = if let Ok(Over::None(without)) = &over {
            chat.reader = Reader::None(without.clone());
            true
        } else {
            false
        };
        wake(shared, &texts, topic);
        if is_over {
            fill(shared, &mut texts);
            return;
        }
        drop(texts);
        if over.is_err() {
            let is_new = failed.is_none_or(|at| at.elapsed() > 2 * AGAIN);
            let wait = if is_new { SOON } else { AGAIN };
            failed = Some(Instant::now());
            thread::sleep(vendetta_protocol::timer("LIVE_TEXT_AGAIN", wait));
        }
    }
}

fn wake(shared: &Shared, texts: &Texts, topic: &str) {
    let shows =
        |connection| (texts.looks.get(&connection)).is_some_and(|(shown, _)| shown == topic);
    shared.hub.lock().wakers.wake_if(shows);
}

/// Reads the reply of the chat `topic` as its agent writes it, while a device shows it.
fn follow(shared: &Shared, topic: &str) -> Result<Over> {
    let conversation = || shared.hub.lock().runs(topic).map(|(key, _)| key);
    let is_over = || !texts(shared).is_shown(topic) || shared.stop.load(Ordering::Acquire);
    if is_over() {
        return Ok(Over::Moved);
    }
    let Some(of) = conversation() else {
        return Ok(Over::None((None, None)));
    };
    // A read holds its connection, and a handle is its connection's own.
    let client = deadline::by(Instant::now() + CALL_TIMEOUT, || {
        Client::connect(&shared.control, "messaging")
    })?;
    let listed = client.call_timeout("list_agents", json!({}), CALL_TIMEOUT)?;
    let agents = listed["agents"].as_array().context("No agents")?;
    let mut running = agents.iter().filter(|a| a["conversation_key"] == of);
    let (Some(agent), None) = (running.next(), running.next()) else {
        return Ok(Over::None((Some(of), None)));
    };
    let mut ask = ReadAgentLive {
        id: agent["id"].as_str().context("No handle")?.to_owned(),
        after: None,
        wait_ms: Some(WAIT.as_millis() as u64),
    };
    loop {
        if is_over() {
            return Ok(Over::Moved);
        }
        let answer = client.request_timeout(&ask, WAIT + CALL_TIMEOUT)?;
        // The chat may have become another conversation's as it waited.
        if conversation().as_ref() != Some(&of) {
            return Ok(Over::Moved);
        }
        if !answer.supported {
            let process = agent["process_key"].as_str().map(str::to_owned);
            return Ok(Over::None((Some(of), process)));
        }
        ask.after = answer.cursor.clone();
        let mut texts = texts(shared);
        if (texts.chats.get_mut(topic)).is_some_and(|chat| chat.take(answer)) {
            wake(shared, &texts, topic);
        }
        drop(texts);
        // Also after an answer that came at once and said nothing.
        thread::sleep(PACE);
    }
}
