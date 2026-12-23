//! A group on disk, `groups/ID.json`: written whole, read back with every rule
//! checked.

use crate::keeper::Keeper;
use crate::model::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use vendetta_protocol::group_prompt::{plain_name, turn_id};

/// The form this build writes, and the only one it reads.
const VERSION: u32 = 1;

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
    /// A newer build wrote it: opened again by one that knows its form.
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
    pub fn save(&self) -> Vec<u8> {
        let form = Write {
            version: VERSION,
            group: &self.group,
        };
        // Its keys are strings and its numbers whole: nothing can fail.
        serde_json::to_vec(&form).unwrap_or_default()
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
        let form: Form = serde_json::from_slice(saved).map_err(damaged)?;
        form.group.check().map_err(Unreadable::Damaged)?;
        let mut keeper = Self::with(form.group);
        keeper.live.texts = texts.into_iter().collect();
        Ok(keeper)
    }
}

impl Group {
    /// The rules that hold of a group after every step.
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
        rule(self.agents().count() <= MAX_MEMBERS, "too many members")?;
        rule(self.readers().count() <= MAX_PEOPLE, "too many people")?;
        rule(self.agent_asks <= AGENT_ASKS, "too many asks of agents")?;
        rule(
            self.people.iter().all(|person| person.asks <= PERSON_ASKS),
            "too many asks of a person",
        )?;
        let names = self
            .agents()
            .map(|member| &member.name)
            .chain(self.readers().map(|person| &person.name));
        let mut taken = HashSet::from([self.owner.to_lowercase()]);
        for name in names {
            rule(!name.is_empty() && plain_name(name) == *name, "a bad name")?;
            rule(taken.insert(name.to_lowercase()), "two of one name")?;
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
            rule(
                known.contains(&entry.from) && entry.to.iter().all(|to| known.contains(to)),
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
        rule(
            self.entries
                .iter()
                .rev()
                .skip(MAX_ENTRIES)
                .all(|entry| !entry.asks.is_empty()),
            "too many entries",
        )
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
        rule(asked.len() == turns.len(), "a turn that asks nothing")?;
        for person in self.readers() {
            let waits =
                |entry: &&Entry| entry.from == person.no && entry.asks.iter().any(Ask::waits);
            rule(
                self.entries.iter().filter(waits).count() <= PERSON_WAITING,
                "too many messages of a person wait",
            )?;
        }
        Ok(())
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
