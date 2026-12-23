//! Any order of events: agents that work, exit and are cleared, links that
//! lose, double and delay, keepers that crash between any two steps. After
//! each the rules hold ([`Desk::at_once`], `Group::check`), and once nothing
//! new comes in, everything ends.

use crate::desk::*;
use proptest::prelude::*;
use std::collections::{HashMap, HashSet};
use vendetta_groups::*;
use vendetta_protocol::group_prompt::quoted_len;
use vendetta_protocol::rpc::groups::{Resume, TurnStarted, Why};

const AGENTS: No = 3;
/// The people's numbers follow the agents'.
const ANA: No = 4;
const BEN: No = 5;

#[derive(Clone, Debug)]
enum Act {
    Send {
        by: u8,
        to: u8,
    },
    /// The app sends a message again under its ID.
    Again(u8),
    Resend {
        by: u8,
        entry: u8,
    },
    Cancel {
        by: u8,
        entry: u8,
    },
    Release(u8),
    Stop {
        by: u8,
        one: Option<u8>,
    },
    Remove(u8),
    /// A person leaves.
    Leaves,
    Join,
    Clock(i32),
    /// The keeper's worker starts again, with the texts or without.
    Restart(bool),
    Linked,

    /// A call arrives: once or twice, seen taken or not, cut off or not.
    Arrives {
        call: u8,
        twice: bool,
        how: How,
    },
    /// A call is given up, and may arrive all the same.
    GivenUp {
        call: u8,
        lost: bool,
    },
    /// An answer arrives, once or twice.
    Answer {
        answer: u8,
        twice: bool,
    },
    /// An answer is lost.
    NoAnswer(u8),
    /// All goes well for a while: every call arrives and is answered.
    Delivers,
    /// So it does, and each agent at work names some in its answer and rests.
    Talk(u8),

    Tell(u8),
    More(u8),
    Away(u8),
    Says {
        no: u8,
        names: u8,
    },
    /// It answers in its own chat.
    Private(u8),
    Rests(u8),
    /// It gets a prompt that is not the group's.
    Busy(u8),
    Clears(u8),
    Exits(u8),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum How {
    Well,
    /// Submitted, and nobody saw it taken.
    Unseen,
    /// Not submitted, and that is not known either.
    Unsent,
}

fn act() -> impl Strategy<Value = Act> {
    let n = any::<u8>;
    let how = prop_oneof![
        6 => Just(How::Well),
        1 => Just(How::Unseen),
        1 => Just(How::Unsent),
    ];
    prop_oneof![
        20 => (n(), n()).prop_map(|(by, to)| Act::Send { by, to }),
        6 => n().prop_map(Act::Again),
        6 => (n(), n()).prop_map(|(by, entry)| Act::Resend { by, entry }),
        4 => (n(), n()).prop_map(|(by, entry)| Act::Cancel { by, entry }),
        6 => n().prop_map(Act::Release),
        3 => (n(), any::<Option<u8>>()).prop_map(|(by, one)| Act::Stop { by, one }),
        1 => n().prop_map(Act::Remove),
        1 => Just(Act::Leaves),
        3 => Just(Act::Join),
        3 => (-90_000..90_000).prop_map(Act::Clock),
        5 => any::<bool>().prop_map(Act::Restart),
        3 => Just(Act::Linked),
        40 => (n(), any::<bool>(), how).prop_map(|(call, twice, how)| Act::Arrives { call, twice, how }),
        6 => (n(), any::<bool>()).prop_map(|(call, lost)| Act::GivenUp { call, lost }),
        40 => (n(), any::<bool>()).prop_map(|(answer, twice)| Act::Answer { answer, twice }),
        6 => n().prop_map(Act::NoAnswer),
        15 => Just(Act::Delivers),
        20 => n().prop_map(Act::Talk),
        15 => n().prop_map(Act::Tell),
        12 => n().prop_map(Act::More),
        3 => n().prop_map(Act::Away),
        20 => (n(), n()).prop_map(|(no, names)| Act::Says { no, names }),
        3 => n().prop_map(Act::Private),
        15 => n().prop_map(Act::Rests),
        3 => n().prop_map(Act::Busy),
        4 => n().prop_map(Act::Clears),
        4 => n().prop_map(Act::Exits),
    ]
}

/// What stands in a transcript.
#[derive(Clone, Debug)]
enum Line {
    Prompt(String),
    Reply { turn: String, record: String },
    Elsewhere(String),
    Over(String, Option<Ended>),
}

/// An agent and its worker, as docs/protocol.md has it answer.
#[derive(Debug)]
struct Agent {
    no: No,
    /// Its conversations, the one it is in last.
    chats: Vec<Vec<Line>>,
    runs: Option<Runs>,
    exited: bool,
    away: bool,
    member: bool,
    records: HashMap<String, TurnStarted>,
}

#[derive(Clone, Debug, PartialEq)]
enum Runs {
    Turn(String),
    Private,
}

impl Agent {
    fn new(no: No) -> Self {
        Self {
            no,
            chats: vec![vec![]],
            runs: None,
            exited: false,
            away: false,
            member: true,
            records: HashMap::new(),
        }
    }

    fn chat(&self, at: usize) -> String {
        match at {
            0 => format!("chat-{}", self.no),
            _ => format!("chat-{}-{at}", self.no),
        }
    }

    fn write(&mut self, line: Line) {
        self.chats.last_mut().unwrap().push(line);
    }

    /// Its turn ends, or its private one.
    fn ends(&mut self, why: Option<Ended>) {
        if let Some(Runs::Turn(turn)) = self.runs.take() {
            self.write(Line::Over(turn, why));
        }
    }

    fn state(&self) -> State {
        if self.away {
            State::Away
        } else if self.exited {
            State::not(Why::Exited)
        } else if self.runs.is_some() {
            State::not(Why::Working)
        } else {
            State::Rest
        }
    }

    /// Why it takes no turn now.
    fn refuses(&self, start: &Start) -> Option<Why> {
        if !self.member {
            Some(Why::NotMember)
        } else if self.exited && start.resume < Some(Resume::Person) {
            Some(Why::Exited)
        } else if start.conversation != self.chat(self.chats.len() - 1) {
            Some(Why::Conversation)
        } else if self.runs.is_some() {
            Some(Why::Working)
        } else {
            None
        }
    }

    /// What it has after `from`, a few lines at a time.
    fn reads(&self, from: &Position) -> (Vec<Line>, Option<usize>, Position, bool) {
        let chat = (0..self.chats.len())
            .find(|at| self.chat(*at) == from.conversation)
            .unwrap();
        let read = match from.cursor.as_deref() {
            None | Some("joined") => 0,
            Some(cursor) => cursor.parse().unwrap(),
        };
        let lines: Vec<Line> = self.chats[chat][read..].iter().take(3).cloned().collect();
        let read = read + lines.len();
        let ended = read == self.chats[chat].len();
        let next = Position {
            conversation: from.conversation.clone(),
            cursor: Some(read.to_string()),
        };
        if ended && chat + 1 < self.chats.len() {
            let next = Position {
                conversation: self.chat(chat + 1),
                cursor: None,
            };
            return (lines, Some(chat + 1), next, true);
        }
        (lines, None, next, !ended)
    }
}

/// A call on its way, from the keeper of its time.
#[derive(Clone, Debug)]
struct Sent {
    keeper: u32,
    effect: Effect,
    text: String,
    given_up: bool,
}

struct World {
    desk: Desk,
    agents: Vec<Agent>,
    calls: Vec<Sent>,
    answers: Vec<(Call, Event)>,
    /// Which keeper this is: an answer to one before it is lost.
    keeper: u32,
    /// What apps sent, its entry and its text, to send it again.
    sends: Vec<(Event, String, String)>,
    /// The prompts each member got: turn, conversation, and the entries it was
    /// asked and read.
    got: Vec<Got>,
    /// Turns nobody saw taken.
    unseen: HashSet<String>,
}

struct Got {
    no: No,
    turn: String,
    chat: String,
    asked: Vec<String>,
    read: Vec<String>,
}

fn call(effect: &Effect) -> Option<(Call, No)> {
    Some(match effect {
        Effect::Start(start) => (Call::Turn(start.turn.clone()), start.no),
        Effect::Ask { no, turn } => (Call::Turn(turn.clone()), *no),
        Effect::Stop { no, turn } => (Call::Stop(turn.clone()), *no),
        Effect::Read { no, .. } => (Call::Read(*no), *no),
        Effect::Leave { .. } | Effect::Tell { .. } => return None,
    })
}

impl World {
    fn new() -> Self {
        let names = ["Backend API", "iOS app", "Docs lead"];
        Self {
            desk: Desk::untold(&names, &["Ana", "Ben"]),
            agents: (1..=AGENTS).map(Agent::new).collect(),
            calls: Vec::new(),
            answers: Vec::new(),
            keeper: 0,
            sends: Vec::new(),
            got: Vec::new(),
            unseen: HashSet::new(),
        }
    }

    fn go(&mut self, event: Event) -> Option<Done> {
        self.says_so(event, None)
    }

    /// Takes a step, with the text of what it sends, and makes its calls.
    fn says_so(&mut self, event: Event, text: Option<&str>) -> Option<Done> {
        let (done, effects) = self.desk.at_once(event).ok()?;
        if let (Done::Entry(entry), Some(text)) = (&done, text) {
            self.desk.texts.insert(entry.clone(), text.to_owned());
        }
        for effect in effects {
            if let Effect::Tell { entry, to, why } = effect {
                self.go(Event::Told { entry, to, why });
                continue;
            }
            let mut text = String::new();
            if let Effect::Start(start) = &effect {
                match self.writes(start) {
                    Ok(written) => text = written,
                    Err(entries) => {
                        let turn = start.turn.clone();
                        let entries = entries.into_iter().map(|one| (one, Unread::Now));
                        let entries = entries.collect();
                        self.go(Event::Unwritten { turn, entries });
                        continue;
                    }
                }
            }
            self.calls.push(Sent {
                keeper: self.keeper,
                effect,
                text,
                given_up: false,
            });
        }
        self.holds();
        Some(done)
    }

    /// Writes a prompt without the replies that stand on hosts out of reach.
    fn writes(&self, start: &Start) -> Result<String, Vec<String>> {
        self.desk.write_with(start, |entry| {
            let from = self.desk.entry(entry).from;
            let away = |agent: &Agent| agent.no == from && agent.away;
            if self.agents.iter().any(away) {
                None
            } else {
                self.desk.text(entry)
            }
        })
    }

    /// The limits of a round hold: of what was said since the owner wrote, no
    /// more than six asks of agents and twenty of a person go on by themselves.
    fn holds(&self) {
        let group = self.desk.keeper.group();
        let round = group
            .entries
            .iter()
            .rposition(|entry| entry.from == OWNER && entry.kind == Kind::Message);
        let mut goes: HashMap<No, usize> = HashMap::new();
        for entry in &group.entries[round.unwrap_or(0)..] {
            let on = entry.asks.iter().filter(|ask| {
                ask.released_ms.is_none()
                    && matches!(ask.state, AskState::Waiting | AskState::InTurn { .. })
            });
            // All agents' count as one's.
            let whose = if [ANA, BEN].contains(&entry.from) {
                entry.from
            } else {
                1
            };
            if entry.from != OWNER {
                *goes.entry(whose).or_default() += on.count();
            }
        }
        assert!(goes.get(&1).is_none_or(|asks| *asks <= AGENT_ASKS as usize));
        assert!(goes.values().all(|asks| *asks <= PERSON_ASKS as usize));
    }

    fn agent(&mut self, no: No) -> &mut Agent {
        self.agents.iter_mut().find(|agent| agent.no == no).unwrap()
    }

    fn pick(&self, at: u8) -> No {
        self.agents[at as usize % self.agents.len()].no
    }

    fn entry(&self, at: u8) -> Option<String> {
        let entries = &self.desk.keeper.group().entries;
        // The latest first, so that small numbers mean what just happened.
        let at = at as usize % entries.len().max(1);
        entries.iter().rev().nth(at).map(|entry| entry.id.clone())
    }

    fn who(by: u8) -> No {
        match by % 8 {
            0..5 => ANA,
            5 => BEN,
            _ => OWNER,
        }
    }

    fn act(&mut self, act: Act) {
        self.desk.ms += 1000;
        match act {
            Act::Send { by, to } => {
                let by = Self::who(by);
                let all: Vec<No> = self
                    .agents
                    .iter()
                    .map(|agent| agent.no)
                    .chain([ANA])
                    .collect();
                let to: Vec<No> = (0..8)
                    .filter(|bit| to >> bit & 1 == 1)
                    .filter_map(|bit| all.get(bit).copied())
                    .collect();
                let text = format!("Message {}", self.sends.len());
                let event = self.desk.message(by, &to, &text, &text);
                if let Some(Done::Entry(entry)) = self.says_so(event.clone(), Some(&text)) {
                    self.sends.push((event, entry, text));
                }
            }
            Act::Again(at) => {
                let sent = self.sends.iter().rev();
                let sent = sent.cycle().nth(at.into()).cloned();
                if let Some((event, _, text)) = sent {
                    self.says_so(event, Some(&text));
                }
            }
            Act::Resend { by, entry } => {
                if let Some(entry) = self.entry(entry) {
                    self.go(Event::Resend {
                        by: Self::who(by),
                        entry,
                        member: None,
                    });
                }
            }
            Act::Cancel { by, entry } => {
                if let Some(entry) = self.entry(entry) {
                    self.go(Event::Cancel {
                        by: Self::who(by),
                        entry,
                        member: None,
                    });
                }
            }
            Act::Release(entry) => {
                if let Some(entry) = self.entry(entry) {
                    self.go(Event::Release { entry });
                }
            }
            Act::Stop { by, one } => {
                let member = one.map(|one| self.pick(one));
                self.go(Event::Stop {
                    by: Self::who(by),
                    member,
                });
            }
            Act::Remove(no) => {
                let no = self.pick(no);
                self.go(Event::Remove { by: OWNER, no });
            }
            Act::Leaves => {
                self.go(Event::Remove { by: BEN, no: BEN });
            }
            Act::Join => {
                if self.desk.keeper.group().agents().count() <= AGENTS as usize {
                    let Some(Done::Number(no)) = self.go(Event::Number) else {
                        panic!("no number")
                    };
                    self.go(Event::Join(Box::new(joining(no, "New one"))));
                    self.agents.push(Agent::new(no));
                }
            }
            Act::Clock(by) => self.desk.ms += i64::from(by),
            Act::Restart(handed_over) => {
                self.desk.restart(handed_over);
                self.keeper += 1;
                self.answers.clear();
            }
            Act::Linked => {
                self.go(Event::Linked);
            }
            Act::Arrives { call, twice, how } => {
                if !self.calls.is_empty() {
                    let sent = self.calls.remove(call as usize % self.calls.len());
                    self.arrives(&sent, how);
                    if twice {
                        // Whatever became of the first, the second starts nothing.
                        let got = self.got.len();
                        self.arrives(&sent, How::Well);
                        assert_eq!(self.got.len(), got, "submitted twice");
                    }
                }
            }
            Act::GivenUp { call: at, lost } => {
                if !self.calls.is_empty() {
                    let at = at as usize % self.calls.len();
                    let sent = &mut self.calls[at];
                    if sent.keeper == self.keeper
                        && !sent.given_up
                        && let Some((call, _)) = call(&sent.effect)
                    {
                        sent.given_up = true;
                        self.answers.push((call.clone(), Event::NoAnswer(call)));
                    }
                    if lost {
                        self.calls.remove(at);
                    }
                }
            }
            Act::Answer { answer, twice } => {
                if !self.answers.is_empty() {
                    let (_, event) = self.answers.remove(answer as usize % self.answers.len());
                    self.hears(event, twice);
                }
            }
            Act::NoAnswer(at) => {
                if !self.answers.is_empty() {
                    let (call, _) = self.answers.remove(at as usize % self.answers.len());
                    self.hears(Event::NoAnswer(call), false);
                }
            }
            Act::Delivers => self.delivers(),
            Act::Talk(names) => {
                self.delivers();
                for no in self.agents.iter().map(|agent| agent.no).collect::<Vec<_>>() {
                    self.says(no, names);
                    self.agent(no).ends(None);
                    self.go(Event::More { no });
                    self.tell(no);
                }
                self.delivers();
            }
            Act::Tell(no) => self.tell(self.pick(no)),
            Act::More(no) => {
                let no = self.pick(no);
                self.go(Event::More { no });
            }
            Act::Away(no) => {
                let no = self.pick(no);
                let agent = self.agent(no);
                agent.away = !agent.away;
                self.tell(no);
            }
            Act::Says { no, names } => {
                let no = self.pick(no);
                self.says(no, names);
            }
            Act::Private(no) => {
                let no = self.pick(no);
                let agent = self.agent(no);
                if let Some(Runs::Turn(turn)) = agent.runs.clone() {
                    agent.write(Line::Elsewhere(turn));
                }
            }
            Act::Rests(no) => {
                let no = self.pick(no);
                self.agent(no).ends(None);
            }
            Act::Busy(no) => {
                let no = self.pick(no);
                let agent = self.agent(no);
                if agent.runs.is_none() {
                    agent.exited = false;
                    agent.runs = Some(Runs::Private);
                }
            }
            Act::Clears(no) => {
                let no = self.pick(no);
                let agent = self.agent(no);
                if !agent.exited {
                    agent.ends(Some(Ended::Cleared));
                    agent.chats.push(vec![]);
                }
            }
            Act::Exits(no) => {
                let no = self.pick(no);
                let agent = self.agent(no);
                agent.ends(Some(Ended::Exited));
                agent.exited = true;
            }
        }
    }

    fn tell(&mut self, no: No) {
        let state = self.agent(no).state();
        self.go(Event::State { no, state });
    }

    /// A member's agent says something in the turn it is on, naming some.
    fn says(&mut self, no: No, names: u8) {
        let Some(Runs::Turn(turn)) = self.agent(no).runs.clone() else {
            return;
        };
        let group = self.desk.keeper.group();
        let named: Vec<String> = group
            .agents()
            .enumerate()
            .filter(|(at, member)| names >> at & 1 == 1 && member.no != no)
            .map(|(_, member)| format!("@{}", member.name))
            .collect();
        let record = format!("said-{}", self.desk.records.len());
        self.desk
            .records
            .insert(record.clone(), format!("Look. {}", named.join(", ")));
        self.agent(no).write(Line::Reply { turn, record });
    }

    /// A call at the member's worker.
    fn arrives(&mut self, sent: &Sent, how: How) {
        if let Effect::Leave { no } = sent.effect {
            self.agent(no).member = false;
            return;
        }
        let Some((call, no)) = call(&sent.effect) else {
            return;
        };
        if self.agent(no).away {
            if sent.keeper == self.keeper && !sent.given_up {
                self.answers.push((call.clone(), Event::NoAnswer(call)));
            }
            return;
        }
        let event = match &sent.effect {
            Effect::Start(start) => {
                let answer = self.starts(start, &sent.text, how);
                let turn = start.turn.clone();
                Event::Started { turn, answer }
            }
            Effect::Ask { no, turn } => {
                let records = &mut self.agent(*no).records;
                let known = records.entry(turn.clone()).or_insert(rejected(Why::Unsent));
                Event::Started {
                    turn: turn.clone(),
                    answer: known.clone(),
                }
            }
            Effect::Stop { no, turn } => {
                let agent = self.agent(*no);
                let known = agent.records.contains_key(turn);
                if !known {
                    let stopped = rejected(Why::Stopped);
                    agent.records.insert(turn.clone(), stopped);
                }
                if agent.runs == Some(Runs::Turn(turn.clone())) {
                    agent.ends(Some(Ended::Stopped));
                }
                Event::Stopped {
                    turn: turn.clone(),
                    over: how == How::Well || !known,
                }
            }
            Effect::Read { no, from } => Event::Read(Box::new(self.found(*no, from))),
            Effect::Leave { .. } | Effect::Tell { .. } => return,
        };
        if sent.keeper == self.keeper && !sent.given_up {
            self.answers.push((call, event));
        }
    }

    fn starts(&mut self, start: &Start, text: &str, how: How) -> TurnStarted {
        let agent = self.agent(start.no);
        if let Some(known) = agent.records.get(&start.turn) {
            return known.clone();
        }
        if let Some(why) = agent.refuses(start) {
            let answer = rejected(why);
            agent.records.insert(start.turn.clone(), answer.clone());
            return answer;
        }
        let answer = if how == How::Well {
            taken()
        } else {
            not_confirmed()
        };
        agent.records.insert(start.turn.clone(), answer.clone());
        if how != How::Well {
            self.unseen.insert(start.turn.clone());
        }
        if how == How::Unsent {
            return answer;
        }
        let agent = self.agent(start.no);
        agent.exited = false;
        agent.runs = Some(Runs::Turn(start.turn.clone()));
        agent.write(Line::Prompt(start.turn.clone()));
        self.desk
            .records
            .insert(prompt_record(&start.turn), text.to_owned());
        self.gets(start, text);
        answer
    }

    /// A prompt reaches an agent: nothing in it was asked of it before, but by
    /// another ask, or read twice in one conversation.
    fn gets(&mut self, start: &Start, text: &str) {
        let of = |asked: bool| -> Vec<String> {
            let carried = start.carried.iter().filter(|one| one.asked == asked);
            carried.map(|one| one.entry.clone()).collect()
        };
        let (asked, read) = (of(true), of(false));
        assert_eq!(asked_in(text).len(), asked.len());
        for entry in &asked {
            let times = self
                .got
                .iter()
                .filter(|got| got.no == start.no && got.asked.contains(entry))
                .count();
            let asks = &self.desk.entry(entry).asks;
            let asks = asks.iter().filter(|ask| ask.member == start.no).count();
            assert!(times < asks, "asked twice");
        }
        for got in &self.got {
            if (got.no, &got.chat) == (start.no, &start.conversation) {
                let twice = |entry: &&String| {
                    got.asked.contains(entry)
                        || (got.read.contains(entry) && !self.unseen.contains(&got.turn))
                };
                assert_eq!(read.iter().find(twice), None, "read twice");
            }
        }
        self.got.push(Got {
            no: start.no,
            turn: start.turn.clone(),
            chat: start.conversation.clone(),
            asked,
            read,
        });
    }

    fn found(&mut self, no: No, from: &Position) -> Read {
        let (lines, cleared, next, more) = self.agent(no).reads(from);
        let group = self.desk.keeper.group();
        let mut found: Vec<Found> = lines
            .into_iter()
            .map(|line| match line {
                Line::Prompt(turn) => prompt(&turn),
                Line::Elsewhere(turn) => elsewhere(&turn),
                Line::Over(turn, why) => Found::Over { turn, why },
                Line::Reply { turn, record } => {
                    let text = &self.desk.records[&record];
                    Found::Reply {
                        reference: Box::new(reference(&record)),
                        size: quoted_len(text),
                        named: group.named(no, Some(&turn), text),
                        turn,
                    }
                }
            })
            .collect();
        if cleared.is_some() {
            found.push(crate::desk::cleared(&next.conversation));
        }
        Read {
            no,
            from: from.clone(),
            found,
            next,
            more,
        }
    }

    fn hears(&mut self, event: Event, twice: bool) {
        for _ in 0..=usize::from(twice) {
            // A doubled answer that found nothing passes for the next one's.
            match &event {
                Event::Read(read) => self.desk.reading.remove(&read.no),
                Event::NoAnswer(Call::Read(no)) => self.desk.reading.remove(no),
                _ => false,
            };
            self.go(event.clone());
        }
    }

    /// Every call arrives and every answer comes.
    fn delivers(&mut self) {
        for calls in 0.. {
            assert!(calls < 2000, "it calls forever: {:#?}", self.desk.keeper);
            self.desk.ms += 1000;
            if !self.answers.is_empty() {
                let (_, event) = self.answers.remove(0);
                self.hears(event, false);
            } else if !self.calls.is_empty() {
                let sent = self.calls.remove(0);
                self.arrives(&sent, How::Well);
            } else {
                return;
            }
        }
    }

    /// Nothing new comes in: all is delivered, agents end what they are on
    /// and name nobody, apps give once more what has no text.
    fn settles(&mut self) {
        let mut same = 0;
        for passes in 0.. {
            assert!(passes < 100, "it never ends: {:#?}", self.desk.keeper);
            let before = self.desk.keeper.group().clone();
            for at in 0..self.agents.len() {
                let no = self.agents[at].no;
                self.agents[at].away = false;
                if self.agents[at].runs.is_some() {
                    self.says(no, 0);
                    self.agents[at].ends(None);
                }
                self.go(Event::More { no });
                self.tell(no);
            }
            self.go(Event::Linked);
            for (event, entry, text) in self.sends.clone() {
                let entry = self.desk.keeper.group().entry(&entry);
                let asks = entry.map_or(vec![], |entry| self.desk.keeper.asks(entry));
                if asks.iter().any(|ask| ask.shown == Shown::NotDelivered) {
                    self.says_so(event, Some(&text));
                }
            }
            self.delivers();
            // What is known now may only show in the pass after.
            same = if *self.desk.keeper.group() == before {
                same + 1
            } else {
                0
            };
            if same == 2 {
                break;
            }
        }
        self.ended();
    }

    /// Every ask has come to something, and every reply is there once.
    fn ended(&self) {
        let group = self.desk.keeper.group();
        assert!(group.turns.iter().all(|turn| !turn.open()));
        for entry in &group.entries {
            for ask in &entry.asks {
                assert_ne!(ask.state, AskState::Waiting, "lost without a word");
            }
            for shown in self.desk.keeper.asks(entry) {
                let times = self
                    .got
                    .iter()
                    .filter(|got| got.no == shown.member && got.asked.contains(&entry.id))
                    .count();
                match shown.shown {
                    Shown::Read => assert!(times > 0, "read by one who never got it"),
                    Shown::Not(Dropped::Cancelled | Dropped::Stopped | Dropped::Newer) => {
                        let asks = entry.asks.iter().filter(|ask| ask.member == shown.member);
                        assert!(times < asks.count(), "dropped, and sent all the same");
                    }
                    _ => {}
                }
            }
        }
        let mut landed: HashMap<&str, usize> = HashMap::new();
        for entry in &group.entries {
            if let Kind::Reply(record) = &entry.kind {
                *landed.entry(&record.id).or_default() += 1;
            }
        }
        assert!(landed.values().all(|times| *times == 1), "a reply twice");
        for agent in &self.agents {
            let left = !group.is_agent(agent.no);
            for line in agent.chats.iter().flatten() {
                if let Line::Reply { record, .. } = line {
                    assert!(left || landed.contains_key(record.as_str()), "a lost reply");
                }
            }
        }
    }
}

/// A group's whole life; `spent`, as if each person had asked nearly all they
/// may.
fn lives(spent: bool, acts: Vec<Act>) {
    let mut world = World::new();
    if spent {
        world.desk.changed(|group| {
            for person in &mut group.people {
                person.asks = PERSON_ASKS - 3;
            }
        });
    }
    for no in 1..=AGENTS {
        world.tell(no);
    }
    for act in acts {
        world.act(act);
    }
    world.settles();
}

fn many() -> impl Strategy<Value = Vec<Act>> {
    prop::collection::vec(act(), 1..150)
}

/// As many cases as `PROPTEST_CASES` says, or its default.
fn orders() -> ProptestConfig {
    ProptestConfig {
        failure_persistence: None,
        max_shrink_iters: 20_000,
        ..ProptestConfig::default()
    }
}

proptest! {
    #![proptest_config(orders())]

    /// Marked slow (`.config/nextest.toml`): the gate runs the few below.
    #[test]
    fn the_rules_hold_in_any_order(spent in any::<bool>(), acts in many()) {
        lives(spent, acts);
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 12, ..orders() })]

    #[test]
    fn the_rules_hold_in_a_few_orders(spent in any::<bool>(), acts in many()) {
        lives(spent, acts);
    }
}
