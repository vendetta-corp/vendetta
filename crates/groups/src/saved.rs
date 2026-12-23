//! A group on disk, `groups/ID.json`: written whole, and read back only when
//! it is all known here.

use crate::event::Refused;
use crate::keeper::{Keeper, Text};
use crate::model::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use vendetta_protocol::group_prompt::turn_id;

/// The form this build writes, and the only one it reads.
const VERSION: u32 = 1;
/// Later than any clock, with room for what comes after.
const NEVER_MS: i64 = i64::MAX / 2;

#[derive(Serialize)]
struct Write<'a> {
    version: u32,
    group: &'a Group,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Form {
    #[allow(dead_code, reason = "read before the rest")]
    version: u32,
    group: Group,
}

#[derive(Deserialize)]
struct Version {
    version: u32,
}

/// Why a saved group cannot be opened. Its file stays as it is, and only this
/// group is out of use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unreadable {
    /// A newer build wrote it, by its form or by a field or a word unknown
    /// here, which the next save would drop: opened by one that knows it.
    Newer(u32),
    /// What is wrong with it, without any of its content.
    Damaged(String),
}

impl std::fmt::Display for Unreadable {
    fn fmt(&self, to: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Self::Newer(version) => write!(to, "a newer Vendetta wrote it (form {version})"),
            Self::Damaged(what) => write!(to, "it is damaged: {what}"),
        }
    }
}

impl std::error::Error for Unreadable {}

impl Keeper {
    /// The group as it is saved.
    pub fn save(&self) -> Result<Vec<u8>, Refused> {
        let form = Write {
            version: VERSION,
            group: &self.group,
        };
        // A transcript's path may be no text.
        serde_json::to_vec(&form).map_err(|_| Refused::Unsaved)
    }

    /// A saved group after a restart. `texts` are the messages whose texts
    /// the last worker handed over. Nothing is asked of a member before its
    /// state is told; then everything open is asked about.
    pub fn open(saved: &[u8], texts: impl IntoIterator<Item = String>) -> Result<Self, Unreadable> {
        // serde's words name a field or a place, never a value of ours.
        let damaged = |error: serde_json::Error| {
            Unreadable::Damaged(format!("line {}, column {}", error.line(), error.column()))
        };
        let Version { version } = serde_json::from_slice(saved).map_err(damaged)?;
        if version > VERSION {
            return Err(Unreadable::Newer(version));
        }
        if version < VERSION {
            return Err(Unreadable::Damaged(format!("form {version}")));
        }
        let form: Form = serde_json::from_slice(saved).map_err(|error| {
            if error.is_data() {
                Unreadable::Newer(version)
            } else {
                damaged(error)
            }
        })?;
        form.group.check().map_err(Unreadable::Damaged)?;
        let mut keeper = Self::with(form.group);
        keeper.live.texts = texts.into_iter().map(|id| (id, Text::Here)).collect();
        Ok(keeper)
    }
}

impl Group {
    /// What a file must be to be this group. No step breaks any of it: what is
    /// only a limit on sending or joining is none of it.
    pub fn check(&self) -> Result<(), String> {
        let rule = |holds: bool, what: &str| {
            if holds { Ok(()) } else { Err(what.to_owned()) }
        };
        rule(!self.id.is_empty(), "no id")?;
        self.check_who(&rule)?;
        self.check_entries(&rule)?;
        self.check_asks(&rule)?;
        self.check_transcripts(&rule)
    }

    fn check_who(&self, rule: &impl Fn(bool, &str) -> Result<(), String>) -> Result<(), String> {
        let mut numbers = HashSet::new();
        for no in self
            .members
            .iter()
            .map(|member| member.no)
            .chain(self.people.iter().map(|person| person.no))
        {
            rule((1..=self.last_no).contains(&no), "a number never given")?;
            rule(numbers.insert(no), "a number given twice")?;
        }
        Ok(())
    }

    fn check_entries(
        &self,
        rule: &impl Fn(bool, &str) -> Result<(), String>,
    ) -> Result<(), String> {
        let known: HashSet<No> = self
            .members
            .iter()
            .map(|member| member.no)
            .chain(self.people.iter().map(|person| person.no))
            .chain([OWNER])
            .collect();
        let (mut ids, mut last) = (HashSet::new(), 0);
        for entry in &self.entries {
            rule(turn_id(&entry.id), "a bad entry id")?;
            rule(ids.insert(&entry.id), "an entry twice")?;
            rule(entry.at_ms > last, "entries out of order")?;
            last = entry.at_ms;
            let tell = entry.tell.iter().map(|tell| &tell.to);
            rule(
                known.contains(&entry.from)
                    && entry.to.iter().chain(tell).all(|to| known.contains(to)),
                "an entry of or for nobody known",
            )?;
            let agent = self.member(entry.from).is_some();
            let writes = match entry.kind {
                Kind::Message | Kind::Note => !agent && entry.send.is_some(),
                Kind::Reply(_) | Kind::Elsewhere(_) => agent && entry.send.is_none(),
                _ => entry.send.is_none(),
            };
            rule(writes, "an entry of the wrong author")?;
            let asks = match entry.kind {
                Kind::Message => !entry.asks.is_empty(),
                Kind::Reply(_) => true,
                _ => entry.asks.is_empty(),
            };
            rule(asks, "an entry with the wrong asks")?;
        }
        rule(last < NEVER_MS, "an entry that never was")
    }

    fn check_asks(&self, rule: &impl Fn(bool, &str) -> Result<(), String>) -> Result<(), String> {
        let (mut turns, mut last) = (HashMap::new(), 0);
        for turn in &self.turns {
            rule(turn_id(&turn.id), "a bad turn id")?;
            rule(
                turns.insert(turn.id.as_str(), turn).is_none(),
                "a turn twice",
            )?;
            rule(turn.at_ms > last, "turns out of order")?;
            last = turn.at_ms;
            rule(
                self.member(turn.member)
                    .is_some_and(|member| !member.left || !turn.open()),
                "a turn of nobody",
            )?;
        }
        rule(last < NEVER_MS, "a turn that never was")?;
        let mut open = HashSet::new();
        for turn in self.turns.iter().filter(|turn| turn.open()) {
            rule(open.insert(turn.member), "two open turns of a member")?;
        }
        let (mut places, mut asked) = (HashSet::new(), HashSet::new());
        for entry in &self.entries {
            for ask in &entry.asks {
                rule(entry.to.contains(&ask.member), "an ask of one not named")?;
                rule(ask.member != entry.from, "an ask of its author")?;
                rule(
                    !ask.waits() || self.is_agent(ask.member),
                    "an ask that waits for nobody",
                )?;
                let last = entry.ask(ask.member) == Some(ask);
                rule(!ask.waits() || last, "an ask behind another")?;
                if let AskState::InTurn { turn, nth } = &ask.state {
                    asked.insert(turn.as_str());
                    rule(places.insert((turn, *nth)), "two asks in one place")?;
                    rule(
                        turns
                            .get(turn.as_str())
                            .is_some_and(|turn| turn.member == ask.member),
                        "an ask in no turn of its member",
                    )?;
                }
            }
            let waits = entry.asks.iter().filter(|ask| ask.waits());
            let mut members = HashSet::new();
            for ask in waits {
                rule(members.insert(ask.member), "an ask twice")?;
            }
        }
        rule(asked.len() == turns.len(), "a turn that asks nothing")
    }

    fn check_transcripts(
        &self,
        rule: &impl Fn(bool, &str) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut known = HashSet::new();
        for transcript in &self.transcripts {
            rule(known.insert(transcript.no), "a transcript twice")?;
        }
        let used: HashSet<u32> = self.records().map(|record| record.transcript).collect();
        rule(used == known, "a record of no transcript, or one of none")
    }
}
