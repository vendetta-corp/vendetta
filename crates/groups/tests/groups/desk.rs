//! A keeper with what its worker has around it: a disk, a clock, the texts,
//! and the calls it was told to make.

use std::collections::{HashMap, HashSet};
use vendetta_groups::*;
use vendetta_protocol::FinalReference;
use vendetta_protocol::group_prompt::{self, quoted_len};
use vendetta_protocol::rpc::groups::{MemberState, Place, TurnStarted, Why};

/// An agent's or a person's first number, as [`Desk::of`] makes a group: the
/// agents from 1, then the people.
pub const API: No = 1;
pub const IOS: No = 2;
pub const DOCS: No = 3;

#[derive(Clone)]
pub struct Desk {
    pub keeper: Keeper,
    pub ms: i64,
    ids: u64,
    pub disk: Vec<u8>,
    /// The texts in the worker's memory, by entry.
    pub texts: HashMap<String, String>,
    /// Every transcript's records, by the record's ID.
    pub records: HashMap<String, String>,
    pub started: HashSet<String>,
    pub reading: HashSet<No>,
    cursor: u64,
    sends: u64,
}

pub fn joining(no: No, name: &str) -> Joining {
    Joining {
        no,
        address: Address {
            worker: None,
            key: format!("agent-{no}"),
        },
        name: String::new(),
        state: MemberState {
            ok: true,
            place: Some(Place::Own {}),
            name: name.into(),
            provider: "fixture".into(),
            conversation: format!("chat-{no}"),
            cursor: Some("joined".into()),
            ..MemberState::default()
        },
    }
}

pub fn inviting(name: &str, before: bool) -> Inviting {
    Inviting {
        address: Address {
            worker: Some("theirs".into()),
            key: name.into(),
        },
        name: name.into(),
        before,
    }
}

pub fn taken() -> TurnStarted {
    TurnStarted {
        taken: true,
        ..TurnStarted::default()
    }
}

pub fn not_confirmed() -> TurnStarted {
    TurnStarted {
        not_confirmed: true,
        ..TurnStarted::default()
    }
}

pub fn rejected(why: Why) -> TurnStarted {
    TurnStarted::refused(why)
}

impl Desk {
    /// A group of the owner's, "Nora", with these agents at rest and people.
    pub fn of(agents: &[&str], people: &[&str]) -> Self {
        let mut desk = Self::untold(agents, people);
        for no in 1..=agents.len() {
            desk.state(no as No, State::Rest);
            desk.read(no as No, vec![]);
        }
        desk
    }

    /// The same before any member's state is told.
    pub fn untold(agents: &[&str], people: &[&str]) -> Self {
        let mut ids = 0;
        let now = Now {
            ms: 1_000_000,
            ids: &mut || {
                ids += 1;
                ids
            },
        };
        let new = New {
            id: "group".into(),
            place: Place::Own {},
            title: "Release plan".into(),
            owner: "Nora".into(),
            members: (1..)
                .zip(agents)
                .map(|(no, name)| joining(no, name))
                .collect(),
            people: people.iter().map(|name| inviting(name, true)).collect(),
        };
        let keeper = Keeper::new(new, &now).unwrap();
        Self {
            disk: keeper.save().unwrap(),
            keeper,
            ms: 1_000_000,
            ids: 1000,
            texts: HashMap::new(),
            records: HashMap::new(),
            started: HashSet::new(),
            reading: HashSet::new(),
            cursor: 0,
            sends: 0,
        }
    }

    pub fn try_go(&mut self, event: Event) -> Result<(Done, Vec<Effect>), Refused> {
        self.ms += 1000;
        self.at_once(event)
    }

    /// Takes a step whose save fails: it never was. Whether it had anything
    /// to save.
    pub fn fails(&mut self, event: Event) -> bool {
        let mut ids = || u64::MAX;
        let mut now = Now {
            ms: self.ms,
            ids: &mut ids,
        };
        let step = self.keeper.step(&mut now, event);
        step.is_ok_and(|step| step.save.is_some())
    }

    /// Takes a step without the clock going on, and holds it to what is true
    /// of every step.
    pub fn at_once(&mut self, event: Event) -> Result<(Done, Vec<Effect>), Refused> {
        let before = self.keeper.group().clone();
        let mut now = Now {
            ms: self.ms,
            ids: &mut || {
                self.ids += 1;
                self.ids
            },
        };
        let step = self.keeper.step(&mut now, event)?;
        let done = step.done.clone();
        let save = step.save.clone();
        let effects = step.commit();
        let group = self.keeper.group();
        group.check().unwrap();
        let saved = save.is_some();
        self.disk = save.unwrap_or(std::mem::take(&mut self.disk));
        let mut again = Keeper::open(&self.disk, []).unwrap().group().clone();
        if !saved {
            // Nothing changed but up to where members are read.
            assert_eq!(group.entries, before.entries);
            for (saved, member) in again.members.iter_mut().zip(&group.members) {
                saved.cursor.clone_from(&member.cursor);
            }
        }
        assert_eq!(again, *group, "read back it is the same group");
        for effect in &effects {
            match effect {
                Effect::Start(start) => {
                    assert!(self.started.insert(start.turn.clone()), "started twice");
                    let turn = group.turn(&start.turn).expect("saved before it is sent");
                    assert_eq!(turn.state, TurnState::Sending);
                }
                Effect::Read { no, .. } => assert!(self.reading.insert(*no), "read twice at once"),
                _ => {}
            }
        }
        Ok((done, effects))
    }

    pub fn go(&mut self, event: Event) -> Vec<Effect> {
        self.try_go(event).unwrap().1
    }

    pub fn state(&mut self, no: No, state: State) -> Vec<Effect> {
        self.go(Event::State { no, state })
    }

    pub fn not(&mut self, no: No, why: Why) -> Vec<Effect> {
        self.state(no, State::not(why))
    }

    /// A message as an app sends it.
    pub fn message(&self, by: No, to: &[No], text: &str, send: &str) -> Event {
        Event::Send {
            by,
            send: send.into(),
            to: to.to_vec(),
            re: None,
            size: Size::of(text),
            files: Vec::new(),
        }
    }

    pub fn try_send(
        &mut self,
        by: No,
        to: &[No],
        text: &str,
    ) -> Result<(String, Vec<Effect>), Refused> {
        self.sends += 1;
        let send = format!("send-{}", self.sends);
        let event = self.message(by, to, text, &send);
        self.sent(event, text)
    }

    pub fn sent(&mut self, event: Event, text: &str) -> Result<(String, Vec<Effect>), Refused> {
        let (done, effects) = self.try_go(event)?;
        let Done::Entry(entry) = done else {
            panic!("no entry: {done:?}")
        };
        self.texts.insert(entry.clone(), text.to_owned());
        Ok((entry, effects))
    }

    pub fn send(&mut self, by: No, to: &[No], text: &str) -> (String, Vec<Effect>) {
        self.try_send(by, to, text).unwrap()
    }

    /// What an entry says, where its text is kept: the worker's memory, a
    /// reply's record, or the prompt that carried it.
    pub fn text(&self, id: &str) -> Option<String> {
        let entry = self.keeper.group().entry(id)?;
        if let Kind::Reply(record) = &entry.kind {
            return self.records.get(&record.id).cloned();
        }
        self.texts.get(id).cloned().or_else(|| {
            let (prompt, nth) = self.keeper.group().prompts(entry).next()?;
            asked_in(self.records.get(&prompt.id)?).into_iter().nth(nth)
        })
    }

    /// Writes a turn's prompt, as it would be sent.
    pub fn write(&self, start: &Start) -> Result<String, Vec<String>> {
        self.write_with(start, |entry| self.text(entry))
    }

    pub fn write_with(
        &self,
        start: &Start,
        text: impl FnMut(&str) -> Option<String>,
    ) -> Result<String, Vec<String>> {
        let written = start.write(text, |ms| format!("{ms}"))?;
        assert!(written.text.len() <= group_prompt::MAX_PROMPT, "too long");
        let found = group_prompt::find(&written.text);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].turn, start.turn);
        Ok(written.text)
    }

    /// The agent takes a turn: its prompt stands in the transcript.
    pub fn take(&mut self, start: &Start) -> String {
        let text = self.write(start).unwrap();
        self.records
            .insert(prompt_record(&start.turn), text.clone());
        self.go(Event::Started {
            turn: start.turn.clone(),
            answer: taken(),
        });
        self.read(start.no, vec![prompt(&start.turn)]);
        text
    }

    /// Answers a member's read with what was found.
    pub fn read(&mut self, no: No, found: Vec<Found>) -> Vec<Effect> {
        if !self.reading.contains(&no) {
            self.go(Event::More { no });
        }
        let event = self.reads(no, found);
        self.reading.remove(&no);
        self.go(event)
    }

    /// The answer to a member's read from where it is read to now.
    pub fn reads(&mut self, no: No, found: Vec<Found>) -> Event {
        let member = self.keeper.group().member(no).unwrap();
        let from = Position {
            conversation: member.conversation.clone(),
            cursor: member.cursor.clone(),
        };
        self.cursor += 1;
        let conversation = found
            .iter()
            .rev()
            .find_map(|found| match found {
                Found::Cleared { conversation, .. } => Some(conversation.clone()),
                _ => None,
            })
            .unwrap_or_else(|| from.conversation.clone());
        Event::Read(Box::new(Read {
            no,
            from,
            found,
            next: Position {
                conversation,
                cursor: Some(format!("cursor-{}", self.cursor)),
            },
            more: false,
        }))
    }

    pub fn reply_found(&mut self, no: No, turn: &str, text: &str) -> Found {
        self.cursor += 1;
        let record = format!("reply-{}", self.cursor);
        self.records.insert(record.clone(), text.to_owned());
        Found::Reply {
            turn: turn.into(),
            reference: Box::new(reference(&record)),
            size: quoted_len(text),
            named: self.keeper.group().named(no, Some(turn), text),
        }
    }

    /// A member's reply lands; its entry, and what is to be done of it.
    pub fn reply(&mut self, no: No, turn: &str, text: &str) -> (String, Vec<Effect>) {
        let found = self.reply_found(no, turn, text);
        let effects = self.read(no, vec![found]);
        let entry = self.keeper.group().entries.iter().rev();
        let entry = entry
            .clone()
            .find(|entry| matches!(entry.kind, Kind::Reply(_)));
        (entry.unwrap().id.clone(), effects)
    }

    pub fn over(&mut self, no: No, turn: &str, why: Option<Ended>) -> Vec<Effect> {
        let turn = turn.to_owned();
        self.read(no, vec![Found::Over { turn, why }])
    }

    /// The owner asks one member something, and it is on it.
    pub fn working(&mut self, no: No, text: &str) -> (String, String) {
        let (entry, effects) = self.send(OWNER, &[no], text);
        let start = one_start(&effects);
        self.take(&start);
        (entry, start.turn)
    }

    /// The keeper's worker starts again, with what the last one handed over,
    /// or after a crash with nothing.
    pub fn restart(&mut self, handed_over: bool) {
        if !handed_over {
            self.texts.clear();
        }
        self.keeper = Keeper::open(&self.disk, self.texts.keys().cloned()).unwrap();
        self.reading.clear();
    }

    /// Opens the group as if it had been saved as `change` leaves it.
    pub fn changed(&mut self, change: impl FnOnce(&mut Group)) {
        let mut group = self.keeper.group().clone();
        change(&mut group);
        let form = serde_json::json!({ "version": 1, "group": group });
        self.disk = form.to_string().into_bytes();
        self.restart(true);
    }

    pub fn entry(&self, id: &str) -> &Entry {
        self.keeper.group().entry(id).unwrap()
    }

    pub fn shown(&self, entry: &str, no: No) -> Shown {
        self.ask(entry, no).shown
    }

    pub fn ask(&self, entry: &str, no: No) -> AskShown {
        let asks = self.keeper.asks(self.entry(entry));
        asks.into_iter().find(|ask| ask.member == no).unwrap()
    }

    /// The replies in the timeline.
    pub fn replies(&self) -> Vec<&Entry> {
        let entries = self.keeper.group().entries.iter();
        entries
            .filter(|entry| matches!(entry.kind, Kind::Reply(_)))
            .collect()
    }
}

pub fn prompt_record(turn: &str) -> String {
    format!("prompt-{turn}")
}

pub fn prompt(turn: &str) -> Found {
    Found::Prompt {
        turn: turn.into(),
        reference: Box::new(reference(&prompt_record(turn))),
    }
}

pub fn elsewhere(turn: &str) -> Found {
    Found::Elsewhere {
        turn: turn.into(),
        reference: Box::new(reference("private")),
    }
}

pub fn cleared(chat: &str) -> Found {
    Found::Cleared {
        key: chat.into(),
        conversation: chat.into(),
    }
}

/// Where a record stands in a transcript.
pub fn reference(record: &str) -> FinalReference {
    FinalReference {
        provider: "claude".into(),
        session_id: "5ad6254a-78be-0281-edde-6854df00967a".into(),
        conversation: "vendetta:conversation:v1/6:claude/36:5ad6254a-78be-0281-edde-6854df00967a"
            .into(),
        path: "/home/someone/.claude/projects/-home-someone-shop/5ad6254a.jsonl".into(),
        record_id: record.into(),
        digest: "0123456789abcdef".repeat(4),
        offset: 123_456,
        device: 66_306,
        inode: 12_345_678,
        sandbox: None,
        peer: None,
        worker: None,
    }
}

/// The messages a prompt asks its member, as they were sent.
pub fn asked_in(prompt: &str) -> Vec<String> {
    let found = &group_prompt::find(prompt)[0];
    let asks = |at: usize| {
        let mark = format!("\n[{} {}] ", found.turn, at + 1);
        let header = prompt.split_once(&mark).unwrap().1;
        header.split_once(":\n").unwrap().0.contains(", to you, ")
    };
    let entries = found.entries.iter().enumerate();
    entries
        .filter(|(at, _)| asks(*at))
        .map(|(_, text)| text.clone())
        .collect()
}

pub fn starts(effects: &[Effect]) -> Vec<Start> {
    let start = |effect: &Effect| match effect {
        Effect::Start(start) => Some((**start).clone()),
        _ => None,
    };
    effects.iter().filter_map(start).collect()
}

pub fn one_start(effects: &[Effect]) -> Start {
    let mut starts = starts(effects);
    assert_eq!(starts.len(), 1, "{effects:?}");
    starts.remove(0)
}

/// Whom an effect alerts to what.
pub fn told(effects: &[Effect]) -> Vec<(No, Told)> {
    let tell = |effect: &Effect| match effect {
        Effect::Tell { to, why, .. } => Some((*to, *why)),
        _ => None,
    };
    effects.iter().filter_map(tell).collect()
}
