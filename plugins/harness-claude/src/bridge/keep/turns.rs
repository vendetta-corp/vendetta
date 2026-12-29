//! Turns and messages: what is given to a headless Claude, under which id, and what became of it.

use super::super::MAX_FATES;
use super::super::wire::{Settlement, transcript};
use super::{Desk, answer};
use serde_json::{Value, json};
use std::collections::{HashSet, VecDeque};
use vendetta_harness::native::{Delivery, StoredRow};

/// The most ids of messages kept to know one that comes again.
const MAX_GIVEN: usize = 512;

/// A command id, 32 hex digits, as the UUID Claude takes, and back ([`plain`]).
pub(super) fn dashed(id: &str) -> String {
    let part = |from: usize, to: usize| id.get(from..to).unwrap_or_default();
    [
        part(0, 8),
        part(8, 12),
        part(12, 16),
        part(16, 20),
        part(20, 32),
    ]
    .join("-")
}
pub(super) fn plain(uuid: &str) -> String {
    uuid.replace('-', "")
}

#[derive(Default)]
pub(super) struct Turns {
    /// The messages given to this Claude, by command id, oldest first, and what became of each.
    given: VecDeque<(String, Delivery)>,
    /// Those of them Claude has not said it has: given again when they come again, as Claude runs
    /// one it knows by its id only once.
    unsure: Vec<String>,
    /// The ids its transcript has from before this process: one given then is not given again.
    earlier: HashSet<u128>,
    /// The commands Claude said it takes, without their slash.
    commands: HashSet<String>,
    /// The interrupt asked for, until Claude answers it: its request, and the command it is for.
    interrupt: Option<(String, String)>,
}

impl Turns {
    pub(super) fn new(earlier: HashSet<u128>) -> Self {
        Self {
            earlier,
            ..Self::default()
        }
    }

    /// For the next keeper ([`super`]): the messages not read yet, and whether Claude has each.
    pub(super) fn noted(&self) -> Value {
        let unread = self.unread().into_iter();
        unread
            .map(|id| json!({"id": id, "sure": !self.unsure.contains(&id)}))
            .collect()
    }

    /// The messages given and not read.
    pub(super) fn unread(&self) -> Vec<String> {
        let unread = self.given.iter();
        let unread = unread.filter(|(_, fate)| *fate == Delivery::Waiting);
        unread.map(|(id, _)| id.clone()).collect()
    }

    /// Whether Claude has a message it has not begun.
    pub(super) fn waits(&self) -> bool {
        self.unread().iter().any(|id| !self.unsure.contains(id))
    }

    pub(super) fn restore(&mut self, desk: &mut Desk, noted: &Value) {
        for message in noted.as_array().into_iter().flatten() {
            let Some(id) = message["id"].as_str().map(str::to_owned) else {
                continue;
            };
            if message["sure"] != true {
                self.unsure.push(id.clone());
            }
            self.note(id.clone(), Delivery::Waiting);
            if self.in_transcript(&id) {
                self.read(desk, id);
            }
        }
    }

    pub(super) fn rejoined(&mut self, desk: &mut Desk, claude: &Value) {
        // At rest it holds no message, so those it had are read. One it never said it has may not
        // have reached it.
        if claude["session_state"] == "idle" {
            for id in self.unread() {
                if !self.unsure.contains(&id) {
                    self.read(desk, id);
                }
            }
        }
    }

    fn read(&mut self, desk: &mut Desk, id: String) {
        self.unsure.retain(|unsure| *unsure != id);
        if let Some(fate) = self.fate(&id) {
            *fate = Delivery::Read;
        }
        desk.host.report(id, Delivery::Read);
    }

    fn in_transcript(&self, id: &str) -> bool {
        u128::from_str_radix(id, 16).is_ok_and(|id| self.earlier.contains(&id))
    }

    /// Claude's answer to the first request.
    pub(super) fn opened(&mut self, response: &Value) {
        self.commands = response["commands"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|command| {
                let aliases = command["aliases"].as_array().into_iter().flatten();
                std::iter::once(&command["name"]).chain(aliases)
            })
            .filter_map(|name| name.as_str().map(str::to_owned))
            .collect();
    }

    pub(super) fn heard(&mut self, desk: &mut Desk, line: &Value) {
        let asked = self.interrupt.as_ref().map(|(request, _)| request.as_str());
        if let Some(answered) = answer(line, asked) {
            let status = match answered {
                Ok(_) => Settlement::Accepted,
                Err(_) => Settlement::Rejected,
            };
            let command = self.interrupt.take().map(|(_, command)| command);
            // Late, another command waits by now, or none.
            if command.is_some() && command == waiting(desk) {
                desk.host.finish(status, None, None);
            }
        }
        match line["type"].as_str().unwrap_or_default() {
            "system" if line["subtype"] == "session_state_changed" => {
                let running = line["state"] != "idle";
                // The line's own id names the turn it began.
                if running && !desk.running {
                    desk.snapshot().turn = line["uuid"].as_str().map(str::to_owned);
                }
                desk.running = running;
            }
            "command_lifecycle" => self.became(desk, line),
            // Said back as the transcript stores it, under the id it was given by.
            "user" if line["isReplay"] == true => {
                let uuid = line["uuid"].as_str().unwrap_or_default();
                let id = plain(uuid);
                let rows = &mut desk.host.rows;
                if self.fate(&id).is_some() && !rows.iter().any(|row| row.id == id) {
                    if rows.len() >= MAX_FATES {
                        rows.pop_front();
                    }
                    let row = uuid.to_owned();
                    rows.push_back(StoredRow { id, row, part: 0 });
                }
            }
            _ => {}
        }
    }

    fn fate(&mut self, id: &str) -> Option<&mut Delivery> {
        self.given
            .iter_mut()
            .find(|(given, _)| given == id)
            .map(|(_, fate)| fate)
    }

    fn note(&mut self, id: String, fate: Delivery) {
        if self.given.len() >= MAX_GIVEN {
            self.given.pop_front();
        }
        self.given.push_back((id, fate));
    }

    /// What Claude says became of a message: `queued` is given, `started` read.
    fn became(&mut self, desk: &mut Desk, line: &Value) {
        let id = plain(line["command_uuid"].as_str().unwrap_or_default());
        let now = match line["state"].as_str() {
            Some("queued") => Delivery::Waiting,
            Some("started") => Delivery::Read,
            Some("cancelled") => Delivery::Cancelled,
            _ => return,
        };
        self.unsure.retain(|unsure| *unsure != id);
        let Some(fate) = self.fate(&id) else { return };
        // Claude may say `queued` once more of one it began.
        if *fate != Delivery::Waiting {
            return;
        }
        *fate = now;
        if desk.host.pending.as_ref().is_some_and(|p| p.id == id) {
            desk.host.finish(Settlement::Accepted, Some(now), None);
        }
        desk.host.report(id, now);
    }

    /// Why `text` is not given to Claude as it is now: a sentence for the owner.
    fn refuses(&self, text: &str, running: bool) -> Option<String> {
        if text.starts_with('!') {
            return Some("An agent without a terminal runs no `!` commands. Ask for the command in words, or start the message with something else.".into());
        }
        let word = text.strip_prefix('/')?.split_whitespace().next()?;
        // A path, or words that only begin with a slash.
        if word.contains('/') {
            return None;
        }
        if matches!(word, "clear" | "new" | "reset" | "model") {
            return Some(format!(
                "/{word} doesn't work in an agent without a terminal yet. Nothing was sent."
            ));
        }
        if !self.commands.contains(word) {
            return Some(format!(
                "Claude has no /{word} without a terminal. Nothing was sent."
            ));
        }
        running.then(|| {
            format!("/{word} can't run in the middle of a turn without a terminal yet. Send it when the turn is over.")
        })
    }

    /// Whether `command` is a message this Claude was given.
    pub(super) fn had(&mut self, command: &Value) -> bool {
        self.fate(command["id"].as_str().unwrap_or_default())
            .is_some()
    }

    /// `/plan` is done: the message that came with it goes now.
    pub(super) fn planned(&mut self, desk: &mut Desk, command: &Value) {
        if command["text"] != "" {
            return self.submit(desk, command);
        }
        let id = command["id"].as_str().unwrap_or_default().to_owned();
        self.note(id.clone(), Delivery::Read);
        desk.host
            .finish(Settlement::Accepted, Some(Delivery::Read), None);
        desk.host.report(id, Delivery::Read);
    }

    pub(super) fn submit(&mut self, desk: &mut Desk, command: &Value) {
        let id = command["id"].as_str().unwrap_or_default().to_owned();
        let text = command["text"].as_str().unwrap_or_default();
        // One that comes again is told how it stands, never run.
        let known = self.fate(&id).map(|fate| *fate);
        if let Some(fate) = known.filter(|_| !self.unsure.contains(&id)) {
            return desk.host.finish(Settlement::Accepted, Some(fate), None);
        }
        let uuid = dashed(&id);
        let session = desk.host.identity.session_id.clone();
        if self.in_transcript(&id) {
            self.note(id, Delivery::Read);
            return desk
                .host
                .finish(Settlement::Accepted, Some(Delivery::Read), None);
        }
        let text = text.trim_start();
        if known.is_none()
            && let Some(why) = self.refuses(text, desk.running)
        {
            return desk.refuse(&why);
        }
        let word = text.split_whitespace().next().unwrap_or_default();
        // The Mod's sign for a slash that is no command, which readers take off again.
        let sign = if text.starts_with('/') && !self.commands.contains(&word[1..]) {
            "\u{2060}"
        } else {
            ""
        };
        desk.out.push(json!({
            "type": "user",
            "message": {"role": "user", "content": format!("{sign}{text}")},
            "parent_tool_use_id": null,
            "session_id": session,
            "uuid": uuid,
        }));
        // Settled once Claude says it has it.
        if known.is_none() {
            self.unsure.push(id.clone());
            self.note(id, Delivery::Waiting);
        }
    }

    pub(super) fn interrupt(&mut self, desk: &mut Desk) {
        match desk.ask(json!({"subtype": "interrupt"})) {
            Ok(id) => self.interrupt = waiting(desk).map(|command| (id, command)),
            Err(_) => desk.refuse("The turn could not be interrupted. Try again."),
        }
    }
}

/// The id of the command that waits for its answer.
pub(super) fn waiting(desk: &Desk) -> Option<String> {
    desk.host.pending.as_ref().map(|pending| pending.id.clone())
}

/// Every id in the transcript of `session`, read once: a message's stands there whether it began a
/// turn or joined one, and Claude itself runs one that joined again in a new process.
pub(super) fn earlier(session: &str) -> HashSet<u128> {
    let mut ids = HashSet::new();
    if let Some(file) = transcript(session).and_then(|path| std::fs::File::open(path).ok()) {
        let _ = quoted_ids(file, &mut ids);
    }
    ids
}

/// The quoted UUIDs in `text`.
pub(super) fn quoted_ids(
    mut text: impl std::io::Read,
    ids: &mut HashSet<u128>,
) -> std::io::Result<()> {
    /// A UUID with its quotes.
    const LONG: usize = 38;
    let (mut read, mut kept) = (vec![0; 256 * 1024], 0);
    loop {
        let more = text.read(&mut read[kept..])?;
        let whole = kept + more;
        for (at, _) in read[..whole]
            .iter()
            .enumerate()
            .filter(|(_, b)| **b == b'"')
        {
            if let Some(quoted) = read[at..whole].get(1..LONG)
                && quoted[LONG - 2] == b'"'
                && [8, 13, 18, 23].iter().all(|dash| quoted[*dash] == b'-')
                && let Ok(id) = std::str::from_utf8(&quoted[..LONG - 2])
                && let Ok(id) = u128::from_str_radix(&plain(id), 16)
            {
                ids.insert(id);
            }
        }
        if more == 0 {
            return Ok(());
        }
        // One may go on in what comes next.
        kept = whole.min(LONG - 1);
        read.copy_within(whole - kept..whole, 0);
    }
}
