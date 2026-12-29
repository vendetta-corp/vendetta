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
    /// The conversation has turns of an earlier process, whose messages only its transcript knows.
    resumed: bool,
    /// The commands Claude said it takes, without their slash.
    commands: HashSet<String>,
    /// The interrupt asked for, until Claude answers it.
    interrupt: Option<String>,
}

impl Turns {
    pub(super) fn new(resumed: bool) -> Self {
        Self {
            resumed,
            ..Self::default()
        }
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
        if let Some(answered) = answer(line, self.interrupt.as_deref()) {
            let status = match answered {
                Ok(_) => Settlement::Accepted,
                Err(_) => Settlement::Rejected,
            };
            self.interrupt = None;
            desk.host.finish(status, None, None);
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

    pub(super) fn submit(&mut self, desk: &mut Desk, command: &Value) {
        let id = command["id"].as_str().unwrap_or_default().to_owned();
        let text = command["text"].as_str().unwrap_or_default();
        // One that comes again is told how it stands, never run.
        if let Some(fate) = self.fate(&id).map(|fate| *fate) {
            return desk.host.finish(Settlement::Accepted, Some(fate), None);
        }
        let uuid = dashed(&id);
        let session = desk.host.identity.session_id.clone();
        if self.resumed && recorded(&session, &uuid) {
            self.note(id, Delivery::Read);
            return desk
                .host
                .finish(Settlement::Accepted, Some(Delivery::Read), None);
        }
        let text = text.trim_start();
        if let Some(why) = self.refuses(text, desk.running) {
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
        self.note(id, Delivery::Waiting);
    }

    pub(super) fn interrupt(&mut self, desk: &mut Desk) {
        match desk.ask(json!({"subtype": "interrupt"})) {
            Ok(id) => self.interrupt = Some(id),
            Err(_) => desk.refuse("The turn could not be interrupted. Try again."),
        }
    }
}

/// Whether the transcript of `session` names the message `uuid`, whether it began a turn or joined
/// one: Claude itself runs one that joined again in a new process.
fn recorded(session: &str, uuid: &str) -> bool {
    use std::io::BufRead;
    let Some(file) = transcript(session).and_then(|path| std::fs::File::open(path).ok()) else {
        return false;
    };
    let wanted = uuid.as_bytes();
    std::io::BufReader::new(file)
        .split(b'\n')
        .map_while(Result::ok)
        .any(|line| line.windows(wanted.len()).any(|part| part == wanted))
}
