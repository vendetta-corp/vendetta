//! A keeper among agents that work, exit and are cleared, links that lose,
//! double and delay, and a disk that fails: what holds after every step
//! ([`World::holds`], [`Desk::at_once`]), of every turn as it is sent
//! ([`World::may_start`]), and once nothing new comes in ([`World::settles`]).

use crate::desk::*;
use std::collections::{HashMap, HashSet};
use vendetta_groups::*;
use vendetta_protocol::group_prompt::quoted_len;
use vendetta_protocol::rpc::groups::{Resume, TurnStarted, Why};

pub const AGENTS: No = 3;
/// The people's numbers follow the agents'.
pub const ANA: No = 4;
pub const BEN: No = 5;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum How {
    Well,
    /// Submitted, and nobody saw it taken.
    Unseen,
    /// Not submitted, and that is not known either.
    Unsent,
}

/// What stands in a transcript.
#[derive(Clone, Debug)]
pub enum Line {
    Prompt(String),
    Reply { turn: String, record: String },
    Elsewhere(String),
    Over(String, Option<Ended>),
}

/// An agent and its worker, as docs/protocol.md has it answer.
#[derive(Debug)]
pub struct Agent {
    pub no: No,
    /// Its conversations, the one it is in last.
    chats: Vec<Vec<Line>>,
    pub runs: Option<Runs>,
    /// Exited, or paused by the owner.
    pub down: Option<Why>,
    /// It cannot be started again.
    pub broken: bool,
    pub limited: bool,
    pub away: bool,
    member: bool,
    records: HashMap<String, TurnStarted>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Runs {
    Turn(String),
    Private,
}

impl Agent {
    pub fn new(no: No) -> Self {
        Self {
            no,
            chats: vec![vec![]],
            runs: None,
            down: None,
            broken: false,
            limited: false,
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

    pub fn write(&mut self, line: Line) {
        self.chats.last_mut().unwrap().push(line);
    }

    /// Its turn ends, or its private one.
    pub fn ends(&mut self, why: Option<Ended>) {
        if let Some(Runs::Turn(turn)) = self.runs.take() {
            self.write(Line::Over(turn, why));
        }
    }

    pub fn goes_down(&mut self, why: Why) {
        self.ends(Some(Ended::Exited));
        self.down = Some(why);
    }

    pub fn clears(&mut self) {
        if self.down.is_none() {
            self.ends(Some(Ended::Cleared));
            self.chats.push(vec![]);
        }
    }

    /// The last of the group's turns in the chat it is in.
    fn last(&self) -> Option<String> {
        let lines = self.chats.last()?.iter().rev();
        lines.clone().find_map(|line| match line {
            Line::Prompt(turn) => Some(turn.clone()),
            _ => None,
        })
    }

    fn state(&self) -> State {
        if self.away {
            State::Away
        } else if let Some(why) = self.down {
            State::not(why)
        } else if self.limited {
            State::Not {
                why: Why::Limit,
                resets_ms: Some(9_000_000),
                since_ms: Some(1),
            }
        } else if self.runs.is_some() {
            State::not(Why::Working)
        } else {
            State::Rest
        }
    }

    /// Why it takes no turn now.
    fn refuses(&self, start: &Start) -> Option<Why> {
        let needs = match self.down {
            None => None,
            Some(Why::Paused) => Some(Resume::Owner),
            Some(_) => Some(Resume::Person),
        };
        if !self.member {
            Some(Why::NotMember)
        } else if start.resume < needs {
            self.down
        } else if start.conversation != self.chat(self.chats.len() - 1) {
            Some(Why::Conversation)
        } else if self.limited {
            Some(Why::Limit)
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
pub struct Sent {
    keeper: u32,
    effect: Effect,
    text: String,
    /// Who is in the group as its prompt says.
    names: Vec<(No, String)>,
    given_up: bool,
}

pub struct World {
    pub desk: Desk,
    pub agents: Vec<Agent>,
    pub calls: Vec<Sent>,
    pub answers: Vec<(Call, Event)>,
    /// Which keeper this is: an answer to one before it is lost.
    keeper: u32,
    /// The next save fails; whether the worker gives its event again then.
    pub fails: Option<bool>,
    /// What apps sent, its entry and its text, to send it again.
    pub sends: Vec<(Event, String, String)>,
    /// The messages whose files are on the keeper's disk.
    files: HashSet<String>,
    /// The prompts each member got.
    got: Vec<Got>,
    /// Turns nobody saw taken.
    unseen: HashSet<String>,
    /// What agents wrote, by record.
    said: HashMap<String, Said>,
    /// Turns begun before a Stop of their member, and when that was.
    stopped: HashMap<String, i64>,
    /// How often an entry had asked a member when a Stop ended that.
    ended: HashMap<(String, No), usize>,
    /// Turns that were to start an agent, and could not.
    broke: HashSet<String>,
    /// Why each member takes no turn, as this keeper was told last.
    told: HashMap<No, Option<Why>>,
    /// Members it was told of since it gave their last start.
    heard: HashSet<No>,
    /// Members that could not be started, and how they were told to stand.
    failed: HashMap<No, Option<Why>>,
}

struct Got {
    no: No,
    turn: String,
    chat: String,
    names: Vec<(No, String)>,
    asked: Vec<String>,
    read: Vec<String>,
}

struct Said {
    turn: String,
    text: String,
    /// Whom it names.
    named: Vec<No>,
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

/// The call an event answers.
fn answers(event: &Event) -> Option<Call> {
    match event {
        Event::Started { turn, .. } | Event::Unwritten { turn, .. } => {
            Some(Call::Turn(turn.clone()))
        }
        Event::Stopped { turn, .. } => Some(Call::Stop(turn.clone())),
        Event::Read(read) => Some(Call::Read(read.no)),
        _ => None,
    }
}

/// Whether someone asked for it, who hears that it failed.
fn wished(event: &Event) -> bool {
    matches!(
        event,
        Event::Send { .. }
            | Event::Resend { .. }
            | Event::Cancel { .. }
            | Event::Release { .. }
            | Event::Stop { .. }
            | Event::Number
            | Event::Join(_)
            | Event::Invite(_)
            | Event::Remove { .. }
            | Event::Rename { .. }
            | Event::Title(_)
    )
}

fn why(state: State) -> Option<Why> {
    match state {
        State::Not { why, .. } => Some(why),
        State::Rest | State::Away => None,
    }
}

/// How a name reads.
fn reads(name: &str) -> String {
    let words: Vec<String> = name.split_whitespace().map(str::to_lowercase).collect();
    words.join(" ")
}

impl World {
    /// Three agents, and Ana, Ben and more people to be `people` in all.
    pub fn new(people: usize) -> Self {
        let more = (3..=people).map(|no| format!("Person {no}"));
        let people: Vec<String> = ["Ana".into(), "Ben".into()]
            .into_iter()
            .chain(more)
            .collect();
        let people: Vec<&str> = people.iter().map(String::as_str).collect();
        Self {
            desk: Desk::untold(&["Backend API", "iOS app", "Docs lead"], &people),
            agents: (1..=AGENTS).map(Agent::new).collect(),
            calls: Vec::new(),
            answers: Vec::new(),
            keeper: 0,
            fails: None,
            sends: Vec::new(),
            files: HashSet::new(),
            got: Vec::new(),
            unseen: HashSet::new(),
            said: HashMap::new(),
            stopped: HashMap::new(),
            ended: HashMap::new(),
            broke: HashSet::new(),
            told: HashMap::new(),
            heard: HashSet::new(),
            failed: HashMap::new(),
        }
    }

    pub fn go(&mut self, event: Event) -> Option<Done> {
        self.says_so(event, None)
    }

    /// Takes a step, with the text of what it sends, and makes its calls.
    pub fn says_so(&mut self, event: Event, text: Option<&str>) -> Option<Done> {
        let event = self.saved(event)?;
        self.knows(&event);
        let (done, effects) = self.desk.at_once(event.clone()).ok()?;
        if let (Done::Entry(entry), Some(text)) = (&done, text) {
            self.desk.texts.insert(entry.clone(), text.to_owned());
            self.files.insert(entry.clone());
        }
        let keeps: HashSet<String> = self.desk.keeper.keeps().map(|one| one.id.clone()).collect();
        self.files.retain(|entry| keeps.contains(entry));
        self.asked(&event);
        let mut told = HashSet::new();
        for effect in &effects {
            match effect {
                Effect::Start(start) => {
                    self.may_start(start);
                    self.heard.remove(&start.no);
                }
                Effect::Tell { entry, to, .. } => {
                    assert!(told.insert((entry, to)), "two alerts to one entry");
                }
                _ => {}
            }
        }
        for effect in effects {
            if let Effect::Tell { entry, to, why } = effect {
                self.go(Event::Told { entry, to, why });
                continue;
            }
            let (mut text, mut names) = (String::new(), Vec::new());
            if let Effect::Start(start) = &effect {
                names = self.names();
                match self.writes(start) {
                    Ok(written) => text = written,
                    Err(entries) => {
                        let turn = start.turn.clone();
                        self.go(Event::Unwritten { turn, entries });
                        continue;
                    }
                }
            }
            self.calls.push(Sent {
                keeper: self.keeper,
                effect,
                text,
                names,
                given_up: false,
            });
        }
        self.holds();
        Some(done)
    }

    /// The event to give now that the save of its step may have failed: the
    /// same again, or none for its call. A wish is refused.
    fn saved(&mut self, event: Event) -> Option<Event> {
        let Some(again) = self.fails.take() else {
            return Some(event);
        };
        if !self.desk.fails(event.clone()) || again {
            return Some(event);
        }
        match answers(&event) {
            Some(call) => Some(Event::NoAnswer(call)),
            None if wished(&event) => None,
            None => Some(event),
        }
    }

    /// Notes how members stand as the keeper hears it.
    fn knows(&mut self, event: &Event) {
        match event {
            Event::State { no, state } => {
                let why = why(*state);
                self.told.insert(*no, why);
                self.heard.insert(*no);
                self.failed
                    .retain(|failed, told| failed != no || *told == why);
            }
            Event::NoAnswer(call) => {
                let turn = |turn: &String| self.desk.keeper.group().turn(turn);
                let no = match call {
                    Call::Turn(id) | Call::Stop(id) => turn(id).map(|turn| turn.member),
                    Call::Read(no) => Some(*no),
                };
                self.told.remove(&no.unwrap_or_default());
            }
            Event::Started { turn, answer } if self.broke.contains(turn) => {
                let turn = self.desk.keeper.group().turn(turn);
                if let Some(turn) = turn.filter(|turn| turn.state == TurnState::Sending) {
                    let no = turn.member;
                    let told = self.told.get(&no).copied().flatten();
                    let down = told.filter(|why| matches!(why, Why::Exited | Why::Paused));
                    // Told since that it is up, that is newer than this.
                    if down.is_some() || !self.heard.contains(&no) {
                        self.failed.insert(no, down.or(answer.reason));
                        self.told.insert(no, answer.reason);
                    }
                }
            }
            _ => {}
        }
    }

    /// Someone asked once more: a start that failed may be tried again.
    fn asked(&mut self, event: &Event) {
        match event {
            Event::Send { by: OWNER, to, .. } => {
                let group = self.desk.keeper.group();
                if to.iter().any(|no| group.is_agent(*no)) {
                    self.failed.clear();
                }
            }
            Event::Send { to, .. } => self.failed.retain(|no, _| !to.contains(no)),
            Event::Resend { entry, .. } | Event::Release { entry } => {
                let entry = self.desk.entry(entry);
                self.failed.retain(|no, _| entry.ask(*no).is_none());
            }
            _ => {}
        }
    }

    /// Who is in the group, as a prompt written now says.
    fn names(&self) -> Vec<(No, String)> {
        let group = self.desk.keeper.group();
        let agents = group.agents().map(|one| (one.no, one.name.clone()));
        let people = group.readers().map(|one| (one.no, one.name.clone()));
        agents.chain(people).collect()
    }

    fn writes(&self, start: &Start) -> Result<String, Vec<(String, Unread)>> {
        let written = self.desk.write_with(start, |entry| self.text(entry).ok());
        let why = |entry: String| {
            let why = self.text(&entry).unwrap_err();
            (entry, why)
        };
        written.map_err(|entries| entries.into_iter().map(why).collect())
    }

    /// An entry's text as the keeper's worker finds it: in its memory, or in a
    /// transcript on a host that may be away.
    fn text(&self, id: &str) -> Result<String, Unread> {
        if let Some(text) = self.desk.texts.get(id) {
            return Ok(text.clone());
        }
        let entry = self.desk.entry(id);
        let prompts = self.desk.keeper.group().prompts(entry);
        let prompts = prompts.map(|(record, nth)| (record, Some(nth)));
        let records = entry.record().map(|record| (record, None));
        let mut away = false;
        for (record, nth) in records.into_iter().chain(prompts) {
            let turn = self.got.iter();
            let turn = turn
                .clone()
                .find(|got| prompt_record(&got.turn) == record.id);
            let no = turn.map_or(entry.from, |got| got.no);
            if self.agents.iter().any(|agent| agent.no == no && agent.away) {
                away = true;
            } else if let Some(text) = self.desk.records.get(&record.id) {
                return Ok(match nth {
                    Some(nth) => asked_in(text).swap_remove(nth),
                    None => text.clone(),
                });
            }
        }
        Err(if away { Unread::Now } else { Unread::Gone })
    }

    /// The transcripts an entry's text stands in are removed.
    pub fn loses(&mut self, id: &str) {
        let entry = self.desk.entry(id);
        let prompts = self.desk.keeper.group().prompts(entry);
        let records = entry.record().into_iter();
        let records = records.chain(prompts.map(|(record, _)| record));
        let records: Vec<String> = records.map(|record| record.id.clone()).collect();
        if !records.is_empty() {
            self.desk.texts.remove(id);
        }
        for record in records {
            self.desk.records.remove(&record);
        }
    }

    /// What holds of every turn as it is given to be sent.
    fn may_start(&self, start: &Start) {
        let group = self.desk.keeper.group();
        assert!(
            !self.failed.contains_key(&start.no),
            "it could not be started, and nothing changed"
        );
        for carried in start.carried.iter().filter(|one| one.asked) {
            let entry = self.desk.entry(&carried.entry);
            let asks = entry.asks.iter().filter(|ask| ask.member == start.no);
            let asks = asks.count();
            let ended = self.ended.get(&(entry.id.clone(), start.no));
            assert!(
                ended.is_none_or(|ended| asks > *ended),
                "asked again after a Stop"
            );
            let here = group.is_agent(entry.from) || group.is_reader(entry.from);
            let word = entry.ask(start.no).unwrap().released_ms.is_some();
            assert!(here || word, "asked for one who left");
            let files = entry.files.is_empty() || self.files.contains(&entry.id);
            assert!(files || asks > 1, "its files are gone");
        }
    }

    /// What holds of a group after every step.
    fn holds(&self) {
        let group = self.desk.keeper.group();
        self.holds_round(group);
        let mut names = HashSet::from([reads(&group.owner)]);
        for (_, name) in self.names() {
            assert!(names.insert(reads(&name)), "two of one name: {name}");
        }
        for person in group.readers() {
            let theirs = |entry: &&Entry| {
                let own = |ask: &Ask| ask.waits() && ask.released_ms.is_none();
                entry.from == person.no && entry.asks.iter().any(own)
            };
            let waiting = group.entries.iter().filter(theirs).count();
            assert!(waiting <= PERSON_WAITING, "too much of a person waits");
        }
        for entry in &group.entries {
            if let Kind::Reply(record) = &entry.kind {
                self.holds_reply(group, entry, &self.said[&record.id]);
            } else if entry.asks.iter().any(Ask::waits) {
                let asks = self.desk.keeper.asks(entry);
                if asks.iter().any(|ask| ask.shown == Shown::NotDelivered) {
                    let text = self.text(&entry.id);
                    assert_eq!(text, Err(Unread::Gone), "it is somewhere");
                }
            }
        }
    }

    /// Of what was said since the owner wrote, no more than six asks of agents
    /// and twenty of a person go on by themselves.
    fn holds_round(&self, group: &Group) {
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
            let person = group.person(entry.from).map(|person| person.no);
            if entry.from != OWNER {
                *goes.entry(person.unwrap_or(1)).or_default() += on.count();
            }
        }
        assert!(goes.get(&1).is_none_or(|asks| *asks <= AGENT_ASKS as usize));
        assert!(goes.values().all(|asks| *asks <= PERSON_ASKS as usize));
    }

    /// A reply names whom its writer meant, by the names its prompt had, and
    /// asks nobody if its turn began before a Stop.
    fn holds_reply(&self, group: &Group, entry: &Entry, said: &Said) {
        let stop = self.stopped.get(&said.turn);
        if stop.is_some_and(|stop| entry.at_ms > *stop) {
            assert!(entry.asks.is_empty(), "it asks after a Stop");
        }
        let here = |no: &&No| group.is_agent(**no) || group.is_reader(**no);
        let named: Vec<&No> = said.named.iter().filter(here).collect();
        for no in &named {
            assert!(entry.to.contains(no), "it named {no}: {}", said.text);
        }
        if named.len() == said.named.len() {
            assert_eq!(
                entry.to.len(),
                named.len(),
                "it named no more: {}",
                said.text
            );
        }
    }

    pub fn agent(&mut self, no: No) -> &mut Agent {
        self.agents.iter_mut().find(|agent| agent.no == no).unwrap()
    }

    /// An app sends a message.
    pub fn sends(&mut self, by: No, to: &[No], re: Option<String>, file: bool) {
        let text = format!("Message {}", self.sends.len());
        let file = file.then(|| File {
            id: format!("file-{}", self.sends.len()),
            name: "plan.pdf".into(),
            bytes: 9,
        });
        let event = Event::Send {
            by,
            send: format!("send-{}", self.sends.len()),
            to: to.to_vec(),
            re,
            size: Size::of(&text),
            files: file.into_iter().collect(),
        };
        if let Some(Done::Entry(entry)) = self.says_so(event.clone(), Some(&text)) {
            self.sends.push((event, entry, text));
        }
    }

    /// Someone stops all, or one member.
    pub fn stops(&mut self, by: No, member: Option<No>) {
        let group = self.desk.keeper.group();
        let of = |no: No| member.is_none_or(|member| member == no);
        let turns = group.turns.iter().filter(|turn| of(turn.member));
        let turns: Vec<String> = turns.map(|turn| turn.id.clone()).collect();
        let mut ended = Vec::new();
        for entry in &group.entries {
            for ask in entry.asks.iter().filter(|ask| of(ask.member)) {
                let turn = ask.turn().and_then(|turn| group.turn(turn));
                if turn.is_some_and(Turn::open) || (member.is_none() && ask.waits()) {
                    let asks = entry.asks.iter().filter(|one| one.member == ask.member);
                    ended.push(((entry.id.clone(), ask.member), asks.count()));
                }
            }
        }
        if self.go(Event::Stop { by, member }).is_some() {
            let last = self.desk.keeper.group().entries.last();
            let last = last.map_or(0, |entry| entry.at_ms);
            for turn in turns {
                self.stopped.entry(turn).or_insert(last);
            }
            self.ended.extend(ended);
        }
    }

    /// An agent joins, if there is room.
    pub fn joins(&mut self, name: &str) {
        if self.desk.keeper.group().agents().count() > AGENTS as usize {
            return;
        }
        if let Some(Done::Number(no)) = self.go(Event::Number)
            && let Some(Done::Yes) = self.go(Event::Join(Box::new(joining(no, name))))
        {
            self.agents.push(Agent::new(no));
        }
    }

    pub fn invites(&mut self, name: &str) {
        let key = format!("{name} {}", self.desk.keeper.group().last_no);
        self.go(Event::Invite(Inviting {
            address: Address {
                worker: Some("theirs".into()),
                key,
            },
            ..inviting(name, true)
        }));
    }

    /// The keeper's worker starts again, with the texts or without.
    pub fn restarts(&mut self, handed_over: bool) {
        self.desk.restart(handed_over);
        self.keeper += 1;
        self.answers.clear();
        self.told.clear();
        self.failed.clear();
    }

    pub fn tell(&mut self, no: No) {
        let state = self.agent(no).state();
        self.go(Event::State { no, state });
    }

    /// A member's agent says something in the turn it is on, or after it as
    /// its work in the background ends, naming some as its prompt called them.
    pub fn says(&mut self, no: No, names: u8, late: bool) {
        let agent = self.agent(no);
        let turn = match agent.runs.clone() {
            Some(Runs::Turn(turn)) => Some(turn),
            None if late && agent.down.is_none() => agent.last(),
            _ => None,
        };
        let Some(turn) = turn else { return };
        let got = self.got.iter().find(|got| got.turn == turn).unwrap();
        let of: Vec<&(No, String)> = (0..8)
            .filter(|bit| names >> bit & 1 == 1)
            .filter_map(|bit| got.names.get(bit))
            .filter(|(named, _)| *named != no)
            .collect();
        let text: Vec<String> = of.iter().map(|(_, name)| format!("@{name}")).collect();
        let text = format!("Look. {}", text.join(", "));
        let record = format!("said-{}", self.said.len());
        self.desk.records.insert(record.clone(), text.clone());
        let said = Said {
            turn: turn.clone(),
            text,
            named: of.iter().map(|(no, _)| *no).collect(),
        };
        self.said.insert(record.clone(), said);
        self.agent(no).write(Line::Reply { turn, record });
    }

    /// Gives call `at` up, and may lose it, too.
    pub fn gives_up(&mut self, at: usize, lost: bool) {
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

    /// Call `at` arrives, once or twice.
    pub fn arrives_so(&mut self, at: usize, twice: bool, how: How) {
        let sent = self.calls.remove(at);
        self.arrives(&sent, how);
        if twice {
            // Whatever became of the first, the second starts nothing.
            let got = self.got.len();
            self.arrives(&sent, How::Well);
            assert_eq!(self.got.len(), got, "submitted twice");
        }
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
                let answer = self.starts(start, sent, how);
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

    fn starts(&mut self, start: &Start, sent: &Sent, how: How) -> TurnStarted {
        let agent = self.agent(start.no);
        if let Some(known) = agent.records.get(&start.turn) {
            return known.clone();
        }
        let broken = agent.down.filter(|_| agent.broken);
        let refused = agent.refuses(start);
        if let Some(why) = refused.or(broken) {
            let answer = rejected(why);
            agent.records.insert(start.turn.clone(), answer.clone());
            if refused.is_none() {
                self.broke.insert(start.turn.clone());
            }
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
        agent.down = None;
        agent.runs = Some(Runs::Turn(start.turn.clone()));
        agent.write(Line::Prompt(start.turn.clone()));
        self.desk
            .records
            .insert(prompt_record(&start.turn), sent.text.clone());
        self.gets(start, sent);
        answer
    }

    /// A prompt reaches an agent: nothing in it was asked of it before, but by
    /// another ask, or read twice in one conversation.
    fn gets(&mut self, start: &Start, sent: &Sent) {
        let of = |asked: bool| -> Vec<String> {
            let carried = start.carried.iter().filter(|one| one.asked == asked);
            carried.map(|one| one.entry.clone()).collect()
        };
        let (asked, read) = (of(true), of(false));
        assert_eq!(asked_in(&sent.text).len(), asked.len());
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
            names: sent.names.clone(),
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
                    let text = &self.said[&record].text;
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

    pub fn hears(&mut self, event: Event, twice: bool) {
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
    pub fn delivers(&mut self) {
        for calls in 0.. {
            assert!(calls < 2000, "it calls forever: {:#?}", self.desk.keeper);
            self.desk.ms += 1000;
            if !self.answers.is_empty() {
                let (_, event) = self.answers.remove(0);
                self.hears(event, false);
            } else if !self.calls.is_empty() {
                self.arrives_so(0, false, How::Well);
            } else {
                return;
            }
        }
    }

    /// Nothing new comes in: all is delivered, what is broken or paused is
    /// started by hand, agents end what they are on and name nobody, apps give
    /// once more what has no text.
    pub fn settles(&mut self) {
        self.fails = None;
        let mut same = 0;
        for passes in 0.. {
            assert!(passes < 100, "it never ends: {:#?}", self.desk.keeper);
            let before = self.desk.keeper.group().clone();
            for at in 0..self.agents.len() {
                let agent = &mut self.agents[at];
                let no = agent.no;
                (agent.away, agent.limited) = (false, false);
                if agent.broken || agent.down == Some(Why::Paused) {
                    (agent.broken, agent.down) = (false, None);
                }
                if agent.runs.is_some() {
                    self.says(no, 0, false);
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
        self.has_ended();
    }

    /// Every ask has come to something, and every reply is there once.
    fn has_ended(&self) {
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
