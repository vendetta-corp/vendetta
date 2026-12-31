//! Messages: what is given to agy, when, and what became of it. A prompt sent while agy works joins
//! the turn and can't be taken back, so one given then is held here until the step under way ends.

use super::choices::Choices;
use super::{Desk, request};
use crate::faults;
use base64::Engine;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use vendetta_harness::native::{Delivery, StoredRow};
use vendetta_harness::wire::valid_name;
use vendetta_keeper::given::{Given, choice};
use vendetta_keeper::wire::Settlement;
use vendetta_keeper::{MAX_FATES, nonce};
use vendetta_protocol::PHOTO_FILE_LEAD;

/// Before the message's id, in the id of the request that sends it.
pub(super) const REQUEST: &str = "p-";
/// How long one given at rest has to begin before it is told as waiting.
const BEGINS: Duration = Duration::from_millis(300);
/// How long an agent that no prompt is open of has to stop.
const STOPS: Duration = Duration::from_secs(2);
/// The most fates the next keeper gets.
const MAX_NOTED: usize = 64;
/// The largest picture sent, before it is encoded, and all of one message.
const MAX_PICTURE: u64 = 10 * 1024 * 1024;
const MAX_PICTURES: u64 = 2 * MAX_PICTURE;
/// The commands agy's server has of its own, all it takes until it says which.
pub(super) const COMMANDS: &[&str] = &[
    "goal", "compact", "schedule", "browser", "plan", "grill-me", "teamwork", "learn", "boost",
];

/// How long a prompt the keeper before may not have sent has to show that agy has it.
fn doubt() -> Duration {
    vendetta_protocol::timer("AGY_DOUBT", Duration::from_secs(10))
}

struct Held {
    id: String,
    text: String,
    blocks: Vec<Value>,
}

/// A prompt agy has not answered yet.
struct Sent {
    id: String,
    /// Unknown where another keeper sent it.
    text: Option<String>,
    /// Its row is in the transcript.
    rowed: bool,
    /// agy showed that it has it.
    heard: bool,
}

#[derive(Default)]
pub(super) struct Turns {
    given: Given,
    held: VecDeque<Held>,
    /// Oldest first: agy goes on with the last.
    sent: Vec<Sent>,
    /// The messages the turn that runs, or ran last, has.
    has: Vec<String>,
    /// The command that asked agy to stop, and until when it has to where no prompt is open.
    stopping: Option<(String, Instant)>,
    /// agy makes a summary of the conversation, and no reply began since.
    compacts: bool,
    /// The commands agy said it takes, without their slash.
    commands: Option<Vec<String>>,
    /// Another keeper sent what agy has.
    over: bool,
    doubt: Option<Instant>,
}

/// How a turn ended.
pub(super) enum End {
    Done,
    Stopped,
    Failed(faults::Fault),
}

impl Turns {
    pub(super) fn takes(&mut self, commands: Vec<String>) {
        self.commands = Some(commands);
    }

    /// The messages given and not read.
    pub(super) fn unread(&self) -> Vec<String> {
        self.given.unread().map(str::to_owned).collect()
    }

    /// Whether a message waits here for its turn.
    pub(super) fn holds(&self) -> bool {
        !self.held.is_empty()
    }

    /// Whether the owner asked agy to stop, and the turn is not over yet.
    pub(super) fn stops(&self) -> bool {
        self.stopping.is_some()
    }

    /// Whether what `command` names is not what runs: that has it alone.
    pub(super) fn is_other(&self, command: &Value, runs: bool) -> bool {
        let turn = command["turn"].as_str();
        turn.is_some_and(|turn| !runs || self.has != [turn])
    }

    /// Whether agy has a prompt it has not answered.
    pub(super) fn open(&self) -> bool {
        !self.sent.is_empty()
    }

    /// Whether every prompt agy has is in the transcript.
    pub(super) fn rowed(&self) -> bool {
        self.sent.iter().all(|sent| sent.rowed)
    }

    /// Whether the next keeper can go on from the notes alone.
    pub(super) fn rests(&self) -> bool {
        self.held.is_empty() && self.stopping.is_none() && self.sent.iter().all(|sent| sent.heard)
    }

    fn settled(&mut self, desk: &mut Desk, id: &str, now: Delivery) {
        // One of ours, for a plan, is nobody's message.
        if self.given.fate(id).is_none() {
            return;
        }
        self.given.became(id, now);
        desk.host.report(id.to_owned(), now);
        if now != Delivery::Dropped {
            desk.settles(id, now);
        }
    }

    fn read(&mut self, desk: &mut Desk, at: usize) {
        if let Some(sent) = self.sent.get_mut(at)
            && !std::mem::replace(&mut sent.heard, true)
        {
            let id = sent.id.clone();
            self.settled(desk, &id, Delivery::Read);
        }
    }

    /// Whether agy compacts the conversation: it says nothing of that, so for as long as the owner's
    /// `/compact` runs without a step after it.
    pub(super) fn compacts(&self) -> bool {
        self.compacts
    }

    /// agy works: on the prompt it has, where it has one alone.
    pub(super) fn works(&mut self, desk: &mut Desk) {
        self.compacts = false;
        if self.sent.len() == 1 {
            self.read(desk, 0);
        }
    }

    /// The transcript has a message of the owner's, `text`, as the row `id`.
    pub(super) fn row(&mut self, desk: &mut Desk, id: &str, text: &str) {
        let waits = |sent: &Sent| !sent.rowed;
        let same = |sent: &Sent| sent.text.as_deref().map(str::trim) == Some(text.trim());
        let mut sent = self.sent.iter();
        let exact = sent.position(|sent| waits(sent) && same(sent));
        // agy may write one otherwise than it got it, such as with `/plan ` before it.
        let Some(at) = exact.or_else(|| self.sent.iter().position(waits)) else {
            return;
        };
        self.sent[at].rowed = true;
        self.read(desk, at);
        let message = &self.sent[at].id;
        if self.given.fate(message).is_some() {
            let rows = &mut desk.host.rows;
            if rows.len() >= MAX_FATES {
                rows.pop_front();
            }
            rows.push_back(StoredRow {
                id: message.clone(),
                row: id.to_owned(),
                part: 0,
            });
        }
    }

    /// agy's answer to the prompt `id`: how the turn ended, if it did.
    pub(super) fn answered(&mut self, desk: &mut Desk, id: &str, line: &Value) -> Option<End> {
        let at = self.sent.iter().position(|sent| sent.id == id)?;
        let error = line.get("error");
        if error.is_none() || self.sent[at].heard {
            self.read(desk, at);
        } else {
            self.settled(desk, id, Delivery::Dropped);
            if desk.waiting() == Some(id) {
                desk.refuse("Antigravity did not take the message.");
            }
        }
        self.sent.remove(at);
        let result = &line["result"];
        if !self.sent.is_empty() {
            // It ended for the next one, which goes on with its turn.
            if error.is_none() && result["stopReason"] == "end_turn" && result["usage"].is_null() {
                self.read(desk, 0);
            } else {
                // It was over by itself: another began with those.
                let sent = &self.sent;
                self.has
                    .retain(|has| sent.iter().any(|sent| sent.id == *has));
            }
            return None;
        }
        Some(match error {
            Some(error) => End::Failed(faults::answered(error)),
            None if result["stopReason"] == "cancelled" => End::Stopped,
            None => End::Done,
        })
    }

    /// The turn is over: what waits here goes on, as the next one.
    pub(super) fn ended(&mut self, desk: &mut Desk) {
        self.compacts = false;
        if let Some((command, _)) = self.stopping.take()
            && desk.waiting() == Some(&command)
        {
            desk.host.finish(Settlement::Accepted, None, None);
        }
        if let Some(next) = self.held.pop_front() {
            self.send(desk, next);
        }
    }

    /// A step ended within a turn: agy takes up what waits before the next.
    pub(super) fn boundary(&mut self, desk: &mut Desk) {
        if self.stopping.is_some() {
            return;
        }
        while let Some(next) = self.held.pop_front() {
            self.send(desk, next);
        }
    }

    fn send(&mut self, desk: &mut Desk, message: Held) {
        let session = &desk.host.identity.session_id;
        let params = json!({"sessionId": session, "prompt": message.blocks});
        let line = request(
            &format!("{REQUEST}{}", message.id),
            "session/prompt",
            params,
        );
        desk.out.push(line);
        // Words of our own go on with the turn that was.
        if self.given.fate(&message.id).is_some() {
            // Beside a command left in the background too, it begins one.
            if self.sent.is_empty() || !desk.running {
                self.has.clear();
            }
            self.has.push(message.id.clone());
        }
        desk.running = true;
        self.compacts = command_word(&message.text) == Some("compact");
        self.sent.push(Sent {
            id: message.id,
            text: Some(message.text),
            rowed: false,
            heard: false,
        });
    }

    /// Words of our own: for the owner's answer to a plan, or to go on after a fault.
    pub(super) fn say(&mut self, desk: &mut Desk, text: &str) -> anyhow::Result<()> {
        let message = Held {
            id: nonce()?,
            text: text.to_owned(),
            blocks: vec![json!({"type": "text", "text": text})],
        };
        self.send(desk, message);
        Ok(())
    }

    /// Why `text` is not given to agy: a sentence for the owner.
    fn refuses(&self, text: &str) -> Option<String> {
        if text.starts_with('!') {
            return Some("An agent without a terminal runs no `!` commands. Ask for the command in words, or start the message with something else.".into());
        }
        let word = command_word(text)?;
        if matches!(word, "clear" | "new" | "reset") {
            return Some(format!(
                "/{word} starts another conversation, which only a terminal can do. Create a new agent instead. Nothing was sent."
            ));
        }
        (!self.has(word) && valid_name(word))
            .then(|| format!("Antigravity has no /{word} without a terminal. Nothing was sent."))
    }

    /// Whether agy takes the command `word`.
    fn has(&self, word: &str) -> bool {
        match &self.commands {
            Some(commands) => commands.iter().any(|command| command == word),
            None => COMMANDS.contains(&word),
        }
    }

    pub(super) fn submit(&mut self, desk: &mut Desk, choices: &mut Choices, command: &Value) {
        let id = command["id"].as_str().unwrap_or_default().to_owned();
        let text = command["text"].as_str().unwrap_or_default().trim_start();
        // One that comes again is told how it stands. One that never reached agy is sent.
        let known = self.given.fate(&id);
        if let Some(fate) = known.filter(|fate| *fate != Delivery::Dropped) {
            return desk.host.finish(Settlement::Accepted, Some(fate), None);
        }
        let chosen = choice(text);
        if chosen.is_none()
            && let Some(why) = self.refuses(text)
        {
            return desk.refuse(&why);
        }
        let mut text = text.to_owned();
        // The sign for a slash that is no command, which readers take off again.
        if text.starts_with('/') && command_word(&text).is_none_or(|word| !self.has(word)) {
            text.insert(0, '\u{2060}');
        }
        let blocks = match blocks(&text, &vendetta_protocol_rt::state_directory()) {
            Ok(blocks) => blocks,
            Err(why) => return desk.refuse(why),
        };
        match known {
            Some(_) => self.given.became(&id, Delivery::Waiting),
            None => self.given.note(id.clone(), Delivery::Waiting),
        }
        if let Some((what, to)) = chosen {
            return choices.change(desk, &id, what, to);
        }
        let message = Held {
            id: id.clone(),
            text,
            blocks,
        };
        if desk.running {
            self.held.push_back(message);
            desk.host.report(id.clone(), Delivery::Waiting);
            return desk.settles(&id, Delivery::Waiting);
        }
        self.send(desk, message);
        desk.within(&id, BEGINS);
    }

    /// The model or effort asked for with the message `id` is set, or was refused.
    pub(super) fn chose(&mut self, desk: &mut Desk, id: &str, result: Result<String, String>) {
        match result {
            Ok(told) => {
                // Nothing but this says that it ran: agy writes no row of it.
                if desk.waiting() == Some(id) {
                    let told = Some(told);
                    desk.host
                        .finish(Settlement::Accepted, Some(Delivery::Read), told);
                }
                self.settled(desk, id, Delivery::Read);
            }
            Err(why) => {
                self.settled(desk, id, Delivery::Dropped);
                if desk.waiting() == Some(id) {
                    desk.refuse(&why);
                }
            }
        }
    }

    /// Settles the command whose time is up by what is known of it: whether anything is.
    pub(super) fn overdue(&mut self, desk: &mut Desk) -> bool {
        let Some(id) = desk.waiting().map(str::to_owned) else {
            return false;
        };
        if self.stopping.take_if(|(stop, _)| *stop == id).is_some() {
            desk.refuse("The turn could not be interrupted. Try again.");
            return true;
        }
        let fate = self.given.fate(&id);
        if let Some(fate) = fate {
            desk.host.finish(Settlement::Accepted, Some(fate), None);
        }
        fate.is_some()
    }

    /// Ends the turn. For Send now only while its message waits here; one the turn took before stays
    /// in the conversation. Whether agy was asked.
    pub(super) fn interrupt(&mut self, desk: &mut Desk, command: &Value) -> bool {
        if command["held"] == true {
            let waits = match command["prompt"].as_str() {
                Some(id) => self.held.iter().any(|held| held.id == id),
                None => !self.held.is_empty(),
            };
            if !waits {
                desk.host.finish(Settlement::Taken, None, None);
                return false;
            }
        }
        let id = desk.waiting().unwrap_or_default().to_owned();
        let session = &desk.host.identity.session_id;
        let stop = json!({"jsonrpc": "2.0", "method": "session/cancel",
            "params": {"sessionId": session}});
        desk.out.push(stop);
        self.stopping = Some((id, Instant::now() + STOPS));
        true
    }

    /// Takes a message back that agy does not have.
    pub(super) fn withdraw(&mut self, desk: &mut Desk, command: &Value) {
        let id = command["prompt"].as_str().unwrap_or_default();
        let Some(at) = self.held.iter().position(|held| held.id == id) else {
            return desk.host.finish(Settlement::Rejected, None, None);
        };
        self.held.remove(at);
        self.settled(desk, id, Delivery::Cancelled);
        desk.host.finish(Settlement::Accepted, None, None);
    }

    /// How the turn ended, where it did and agy did not say so.
    pub(super) fn tick(&mut self, desk: &mut Desk, now: Instant, finished: bool) -> Option<End> {
        // It has no prompt to answer: something else had woken it.
        if self.sent.is_empty() {
            let late = |(_, until): &(String, Instant)| now >= *until;
            return self
                .stopping
                .as_ref()
                .is_some_and(late)
                .then_some(End::Stopped);
        }
        // The keeper before may have ended before it sent this, or after it read agy's answer.
        let alone = self.over && self.sent.len() == 1;
        let (heard, rowed) = self
            .sent
            .first()
            .map_or((false, false), |sent| (sent.heard, sent.rowed));
        if !alone || (heard && !(rowed && finished && desk.running)) {
            self.doubt = None;
            return None;
        }
        if now < *self.doubt.get_or_insert_with(|| now + doubt()) {
            return None;
        }
        (self.doubt, self.over) = (None, false);
        let sent = self.sent.remove(0);
        if heard {
            return Some(End::Done);
        }
        self.settled(desk, &sent.id, Delivery::Dropped);
        Some(End::Stopped)
    }

    /// agy said something: what is doubted about its turn is looked at anew.
    pub(super) fn sign(&mut self) {
        self.doubt = None;
    }

    pub(super) fn due(&self) -> Option<Instant> {
        let stops = self.stopping.as_ref().filter(|_| self.sent.is_empty());
        self.doubt.into_iter().chain(stops.map(|stop| stop.1)).min()
    }

    /// Ids alone: what another keeper needs to go on.
    pub(super) fn noted(&self) -> Value {
        let sent = self.sent.iter();
        let sent = sent.map(|s| json!({"id": s.id, "rowed": s.rowed, "heard": s.heard}));
        let mut fates: Vec<_> = self.given.all().rev().take(MAX_NOTED).collect();
        fates.reverse();
        json!({"sent": sent.collect::<Vec<_>>(), "fates": fates, "compacts": self.compacts,
            "stopping": self.stops(), "commands": self.commands, "has": self.has})
    }

    pub(super) fn restore(&mut self, desk: &mut Desk, noted: &Value) {
        self.over = true;
        self.compacts = noted["compacts"] == true;
        // The command that asked for it ended with the keeper that had it.
        let stopping = noted["stopping"] == true;
        self.stopping = stopping.then(|| (String::new(), Instant::now() + STOPS));
        self.commands = serde_json::from_value(noted["commands"].clone()).unwrap_or_default();
        self.has = serde_json::from_value(noted["has"].clone()).unwrap_or_default();
        for sent in noted["sent"].as_array().into_iter().flatten() {
            self.sent.push(Sent {
                id: sent["id"].as_str().unwrap_or_default().to_owned(),
                text: None,
                rowed: sent["rowed"] == true,
                heard: sent["heard"] == true,
            });
        }
        let fates: Vec<(String, Delivery)> =
            serde_json::from_value(noted["fates"].clone()).unwrap_or_default();
        for (id, fate) in fates {
            let has = self.sent.iter().any(|sent| sent.id == id);
            self.given.note(id.clone(), fate);
            // It was held, and its words are gone with the keeper that held them.
            if fate == Delivery::Waiting && !has {
                self.settled(desk, &id, Delivery::Dropped);
            }
        }
    }
}

/// The command `text` begins with; none for a path, or words that only begin with a slash.
fn command_word(text: &str) -> Option<&str> {
    let word = text.split_whitespace().next()?.strip_prefix('/')?;
    valid_name(word).then_some(word)
}

/// `text` as agy takes it, with the pictures it names beside it: those that Vendetta, which keeps
/// its state in `state`, got for it. The words stay whole, for the history to show the same pictures.
pub(super) fn blocks(text: &str, state: &Path) -> Result<Vec<Value>, &'static str> {
    let mut blocks = vec![json!({"type": "text", "text": text})];
    let mut left = MAX_PICTURES;
    for line in text.lines() {
        let path = line.strip_prefix(PHOTO_FILE_LEAD);
        let path = path.and_then(|path| serde_json::from_str::<String>(path.trim()).ok());
        if let Some(path) = path.and_then(|path| received(Path::new(&path), state)) {
            blocks.push(picture(&path, &mut left)?);
        }
    }
    Ok(blocks)
}

/// The file `path` names, its links resolved, where it is directly in a media folder of a plugin's
/// or the worker's own under `state`. It may be gone by now.
fn received(path: &Path, state: &Path) -> Option<PathBuf> {
    let folder = path.parent()?.canonicalize().ok()?;
    let path = folder.join(path.file_name()?);
    let path = path.canonicalize().unwrap_or(path);
    let folder = path.parent()?;
    let media = vendetta_protocol::is_media_folder(folder.file_name()?.to_str()?);
    let kept = folder.parent()?.parent()? == state.canonicalize().ok()?;
    (media && kept).then_some(path)
}

/// The picture at `path`, which takes its size of what is `left` for its message.
fn picture(path: &Path, left: &mut u64) -> Result<Value, &'static str> {
    const GONE: &str = "The picture can't be read any more. Nothing was sent.";
    let size = path.metadata().map_err(|_| GONE)?.len();
    if size > MAX_PICTURE {
        return Err("The picture is over 10 MB, more than Antigravity takes. Nothing was sent.");
    }
    let bytes = vendetta_safe_fs::read_regular_bytes(path, MAX_PICTURE).map_err(|_| GONE)?;
    *left = left.checked_sub(bytes.len() as u64).ok_or(
        "The pictures are over 20 MB together. Send them in several messages. Nothing was sent.",
    )?;
    let kind = match &*bytes {
        [0x89, b'P', b'N', b'G', ..] => "image/png",
        [0xff, 0xd8, 0xff, ..] => "image/jpeg",
        [b'G', b'I', b'F', b'8', ..] => "image/gif",
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => "image/webp",
        [_, _, _, _, b'f', b't', b'y', b'p', b'h' | b'm', ..] => "image/heic",
        _ => return Err("Antigravity takes no picture of this kind. Nothing was sent."),
    };
    let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Ok(json!({"type": "image", "mimeType": kind, "data": data}))
}
