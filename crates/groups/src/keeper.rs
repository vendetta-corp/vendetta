//! One group's keeper: what the owner asks of it, what the members' workers answer, and the calls
//! that follow. Every step goes the same way: its rows are appended, what the rows behind the last
//! one taken say is taken in, the turns that follow are made, the file is saved, and only then is it
//! so and are the calls made. A step that fails anywhere changed nothing but the log, and what that
//! has more is taken in by the next one.

use crate::{
    Failed, Host,
    call::{
        Answer, Call, NoMember, Starts, StopState, TurnEnd, TurnRead, TurnState, TurnWait, What,
    },
    group::{
        AskState, Cancelled, Group, MemberIs, No, OWNER, PersonIs, Place, Turn, TurnIs, Unreadable,
    },
    names, prompt,
    row::{Data, Draft, Kind, Source, Was, Who, Words},
};
use std::{
    collections::HashMap,
    sync::atomic::{AtomicU64, Ordering},
};
use vendetta_protocol::group_prompt::{MAX_ASKED, cut_to, plain_name};

pub const MAX_AGENTS: usize = 8;
/// How many asks of agents go on by themselves after a message of the owner's.
pub const AGENT_ASKS: u32 = 6;
pub const MAX_PEOPLE: usize = 32;
/// How many asks of one person go on by themselves after a message of the owner's.
pub const PERSON_ASKS: u32 = 20;
/// How many messages a person writes in a minute, how many of theirs wait at once and how many more
/// are held, and how large the files of one are together.
pub const PERSON_MINUTE: usize = 10;
pub const PERSON_WAITING: usize = 8;
pub const PERSON_BYTES: usize = 8 * 1024 * 1024;
const MINUTE_MS: i64 = 60_000;
/// How many rows are taken in at once.
const ROWS: i64 = 50;
/// How often a member's worker may say between two looks that it isn't as the group has it. A chat
/// that moves there and back needs a few; one that never comes right is left until the next look.
const SETBACKS: u32 = 8;
/// The next call's id: never one of a keeper before in this process.
static CALLS: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    Failed,
    /// More than [`MAX_ASKED`] bytes once quoted.
    TooLong,
    Full,
    /// It has [`MAX_PEOPLE`].
    ManyPeople,
    /// A person wrote [`PERSON_MINUTE`] messages in the last minute.
    TooFast,
    /// [`PERSON_WAITING`] of theirs wait, or are held.
    TooManyWait,
    /// More than [`PERSON_BYTES`] of files.
    TooLarge,
    AlreadyIn,
    /// It works in another place than the group.
    OtherPlace,
    NotIn,
    /// The message that this one answers is not in the group.
    NoMessage,
    /// No such message, or it asks nothing that this could change.
    NotNow,
}

impl From<Failed> for Refused {
    fn from(Failed: Failed) -> Self {
        Self::Failed
    }
}

/// A message of the owner's or of a person in the group.
#[derive(Clone, Debug)]
pub struct Send {
    pub from: No,
    /// Its app's id of it: sent again it is the same message.
    pub id: String,
    pub text: Words,
    /// The row it answers.
    pub re: Option<i64>,
    /// How many files come with it.
    pub files: usize,
    /// And their bytes.
    pub bytes: usize,
}

/// An agent to add, as its worker describes it.
#[derive(Clone, Debug)]
pub struct Joining {
    pub agent: String,
    pub harness: String,
    pub name: String,
    pub place: Place,
}

/// A person to add, as their worker describes them.
#[derive(Clone, Debug)]
pub struct JoiningPerson {
    pub is: PersonIs,
    pub name: String,
    /// They read what was said before, too.
    pub all: bool,
}

pub struct Keeper {
    group: Group,
    live: Live,
}

/// What the workers said last, and the calls on their way. A restart forgets it and asks again.
#[derive(Default)]
struct Live {
    members: HashMap<No, LiveMember>,
    turns: HashMap<String, LiveTurn>,
    flights: HashMap<u64, Flight>,
}

#[derive(Default)]
struct LiveMember {
    /// The call that joins it or has it leave.
    flight: Option<u64>,
    /// It could not be asked: nothing is until the next look.
    away: bool,
    /// How often it had to join or leave anew since the last look, or since its worker last
    /// answered of a turn.
    setbacks: u32,
    /// The first call after it had to: those before say nothing of its membership now.
    since: u64,
}

#[derive(Default)]
struct LiveTurn {
    flight: Option<u64>,
    /// What a turn that waits waits for.
    waits: Option<TurnWait>,
    /// What holds it up, also while it runs, and until when a limit does.
    held_up: Option<(TurnWait, Option<i64>)>,
    /// How it stands was asked since the last look.
    asked: bool,
    /// So was the stop of one that is stopped.
    stop_asked: bool,
    /// Its worker has that stop. Whether the turn goes on nevertheless is read before the next.
    stop_heard: bool,
    have: Vec<String>,
}

struct Flight {
    id: u64,
    no: No,
    /// The conversation it was made for.
    agent: String,
    turn: Option<String>,
    leaves: bool,
    /// It gave the turn.
    gives: bool,
}

/// A notice that is not appended yet.
fn notice(host: &mut impl Host, what: Was, who: Option<Who>) -> Draft {
    Draft {
        kind: Kind::Notice,
        source: Source::event(&host.new_id()),
        at_ms: host.now_ms(),
        text: Words::default(),
        data: Data {
            what: Some(what),
            who,
            ..Data::default()
        },
    }
}

impl Keeper {
    /// A new group, once it is saved.
    pub fn create(
        host: &mut impl Host,
        id: String,
        place: Place,
        title: &str,
    ) -> Result<Self, Failed> {
        let group = Group::new(id, place, plain_name(title), host.now_ms());
        host.save(&group.file())?;
        Ok(Self::of(group))
    }

    /// The group of a file. [`Keeper::look`] has it go on.
    pub fn open(file: &[u8]) -> Result<Self, Unreadable> {
        Group::read(file).map(Self::of)
    }

    fn of(group: Group) -> Self {
        Self {
            group,
            live: Live::default(),
        }
    }

    pub fn group(&self) -> &Group {
        &self.group
    }

    /// What a member's open turn waits for, before it is given or while it runs, as its worker said
    /// last; and until when, where that is a limit whose end is known.
    pub fn waits_for(&self, turn: &str) -> Option<(TurnWait, Option<i64>)> {
        self.live.turns.get(turn)?.held_up
    }

    /// Writes down a message and gives its number. It is saved then, whatever
    /// becomes of the rest: that is made up for at the next step.
    pub fn send(&mut self, host: &mut impl Host, send: &Send) -> Result<i64, Refused> {
        self.step(host, |it, host| {
            let from = send.from;
            let source = Source::send(from, &send.id);
            let there = host.find(&source)?;
            if let Some(row) = &there
                && from == OWNER
            {
                let _ = it.change(host, |_| ());
                return Ok(row.n);
            }
            if there.is_none() && cut_to(&send.text.0, MAX_ASKED).1 {
                return Err(Refused::TooLong);
            }
            it.change(host, |_| ())?;
            // The last row that they know nothing of.
            let hidden = match from {
                OWNER => 0,
                from => it.person(from)?.from_n,
            };
            if let Some(row) = there {
                return Ok(row.n);
            }
            let mut to = it.named(from, &[], &send.text.0);
            if let Some(re) = send.re {
                if !(hidden + 1..=it.group.taken).contains(&re) {
                    return Err(Refused::NoMessage);
                }
                let row = host.rows(re - 1, re)?.pop().ok_or(Refused::NoMessage)?;
                let author = row.data.from.filter(|_| row.data.what.is_none());
                to.extend(author.filter(|author| *author != from && it.is_there(*author)));
                to.sort_unstable();
                to.dedup();
            }
            if from != OWNER {
                it.within_limits(host.now_ms(), send, &to)?;
            }
            let row = Draft {
                kind: Kind::Message,
                source,
                at_ms: host.now_ms(),
                text: send.text.clone(),
                data: Data {
                    from: Some(from),
                    to,
                    re: send.re,
                    files: send.files,
                    ..Data::default()
                },
            };
            let n = host.append(&row)?;
            let _ = it.change(host, |_| ());
            Ok(n)
        })
    }

    /// Refuses what a person writes too much of. A message that asks nobody waits for nobody.
    fn within_limits(&self, now_ms: i64, send: &Send, to: &[No]) -> Result<(), Refused> {
        let person = self.person(send.from)?;
        // A clock that went back holds nobody up.
        let lately = |at: &&i64| (0..MINUTE_MS).contains(&(now_ms - **at));
        let asks = to.iter().filter(|no| self.group.is_agent(**no)).count();
        if send.bytes > PERSON_BYTES {
            return Err(Refused::TooLarge);
        }
        self.has_room(person, asks)?;
        if person.sent_ms.iter().filter(lately).count() >= PERSON_MINUTE {
            Err(Refused::TooFast)
        } else {
            Ok(())
        }
    }

    /// Refuses that `person` asks `asks` more while too many of their messages wait, or, when some
    /// of these would be held, while too many are.
    fn has_room(&self, person: &crate::Person, asks: usize) -> Result<(), Refused> {
        let left = PERSON_ASKS.saturating_sub(person.asks) as usize;
        let waits = self.group.waiting_of(person.no) >= PERSON_WAITING;
        let is_held = asks > left && self.group.held_of(person.no) >= PERSON_WAITING;
        match asks > 0 && (waits || is_held) {
            true => Err(Refused::TooManyWait),
            false => Ok(()),
        }
    }

    /// Adds a person and gives their number.
    pub fn add_person(
        &mut self,
        host: &mut impl Host,
        joining: JoiningPerson,
    ) -> Result<No, Refused> {
        self.step(host, |it, host| {
            it.change(host, |_| ())?;
            if it.group.person_who(&joining.is).is_some() {
                return Err(Refused::AlreadyIn);
            }
            if it.group.people().count() >= MAX_PEOPLE {
                return Err(Refused::ManyPeople);
            }
            let no = it.next_no();
            let name = match plain_name(&joining.name) {
                name if name.is_empty() => &joining.is.name,
                _ => &joining.name,
            };
            let who = Who {
                no,
                name: it.free_name(no, name),
                person: Some(joining.is),
                all: joining.all,
                ..Who::default()
            };
            it.tell(host, Was::Joined, Some(who))?;
            Ok(no)
        })
    }

    fn next_no(&self) -> No {
        let members = self.group.members.iter().map(|one| one.no);
        let all = members.chain(self.group.people.iter().map(|one| one.no));
        all.max().unwrap_or(OWNER) + 1
    }

    /// Adds an agent and gives its number.
    pub fn add(&mut self, host: &mut impl Host, joining: Joining) -> Result<No, Refused> {
        self.step(host, |it, host| {
            it.change(host, |_| ())?;
            if joining.place != it.group.place {
                return Err(Refused::OtherPlace);
            }
            if it.group.agents().any(|one| one.agent == joining.agent) {
                return Err(Refused::AlreadyIn);
            }
            if it.group.agents().count() >= MAX_AGENTS {
                return Err(Refused::Full);
            }
            let no = it.next_no();
            let who = Who {
                no,
                name: it.free_name(no, &joining.name),
                agent: joining.agent,
                harness: joining.harness,
                ..Who::default()
            };
            it.tell(host, Was::Joined, Some(who))?;
            Ok(no)
        })
    }

    /// Takes a member or a person out: the owner, or `why` it can be none any more.
    pub fn remove(
        &mut self,
        host: &mut impl Host,
        no: No,
        why: Option<NoMember>,
    ) -> Result<(), Refused> {
        self.step(host, |it, host| it.leaves(host, no, why))
    }

    fn leaves(
        &mut self,
        host: &mut impl Host,
        no: No,
        why: Option<NoMember>,
    ) -> Result<(), Refused> {
        self.change(host, |_| ())?;
        let name = self.name(no)?;
        let who = Who {
            no,
            name,
            why,
            ..Who::default()
        };
        self.tell(host, Was::Left, Some(who))
    }

    pub fn rename(&mut self, host: &mut impl Host, no: No, name: &str) -> Result<(), Refused> {
        self.step(host, |it, host| {
            it.change(host, |_| ())?;
            let was = it.name(no)?;
            let name = it.free_name(no, name);
            if name == was {
                return Ok(());
            }
            let who = Who {
                no,
                name,
                was,
                ..Who::default()
            };
            it.tell(host, Was::Renamed, Some(who))
        })
    }

    pub fn entitle(&mut self, host: &mut impl Host, title: &str) -> Result<(), Refused> {
        self.step(host, |it, host| {
            let title = plain_name(title);
            Ok(it.change(host, |group| group.title = title)?)
        })
    }

    /// Has the owner alerted of nothing in it, or again.
    pub fn mute(&mut self, host: &mut impl Host, muted: bool) -> Result<(), Refused> {
        self.step(host, |it, host| {
            Ok(it.change(host, |group| group.muted = muted)?)
        })
    }

    /// Ends all that waits and runs, or what one member has.
    pub fn stop(&mut self, host: &mut impl Host, by: No, no: Option<No>) -> Result<(), Refused> {
        self.step(host, |it, host| {
            it.change(host, |_| ())?;
            let person = match by {
                OWNER => None,
                by => Some(it.person(by)?.name.clone()),
            };
            let who = match no {
                Some(no) if !it.group.is_agent(no) => return Err(Refused::NotIn),
                Some(no) => Some(Who {
                    no,
                    name: it.name(no)?,
                    ..Who::default()
                }),
                None => None,
            };
            if !it.group.stops(no) {
                return Ok(());
            }
            let mut row = notice(host, Was::Stopped, who);
            if person.is_some() && it.group.stops_owners(no) {
                row.data.to.push(OWNER);
            }
            row.data.by = person;
            host.append(&row)?;
            Ok(it.change(host, |_| ())?)
        })
    }

    /// Asks again what a turn of a message left without an answer: `by` the owner, who also lets go
    /// what is held, or by the person who wrote it, as one more ask of theirs.
    pub fn ask_again(
        &mut self,
        host: &mut impl Host,
        by: No,
        row: i64,
        no: No,
    ) -> Result<(), Refused> {
        self.step(host, |it, host| {
            it.change(host, |_| ())?;
            let ask = it.ask_of(by, row, no);
            if !it.group.is_agent(no) {
                return Err(Refused::NotIn);
            }
            let ask = ask?;
            let turn = ask.turn.as_deref().and_then(|turn| it.group.turn(turn));
            let over = turn.is_none_or(|turn| !turn.is.is_open() && !turn.answered);
            let held = by != OWNER && ask.state == AskState::Held;
            if ask.state == AskState::Waiting || held || !over {
                return Err(Refused::NotNow);
            }
            if by != OWNER {
                it.has_room(it.person(by)?, 1)?;
            }
            it.change(host, |group| {
                let state = match by {
                    OWNER => AskState::Waiting,
                    by => group.counted(by),
                };
                if let Some(ask) = group.ask_mut(row, no) {
                    ask.state = state;
                    ask.released = by == OWNER;
                    ask.turn = None;
                }
            })?;
            Ok(())
        })
    }

    /// Cancels one ask, while it waits: any for the owner, for a person one of theirs.
    pub fn cancel(
        &mut self,
        host: &mut impl Host,
        by: No,
        row: i64,
        no: No,
    ) -> Result<(), Refused> {
        self.step(host, |it, host| {
            it.change(host, |_| ())?;
            let ask = it.ask_of(by, row, no)?;
            let turn = ask.turn.as_deref().and_then(|turn| it.group.turn(turn));
            let made = turn.is_some_and(|turn| turn.is == TurnIs::Made);
            if !ask.is_waiting() && !made {
                return Err(Refused::NotNow);
            }
            let why = match by {
                OWNER => Cancelled::Owner,
                _ => Cancelled::Author,
            };
            it.change(host, |group| {
                if let Some(ask) = group.ask_mut(row, no) {
                    // One in a turn is cancelled once that is taken back.
                    match made {
                        true => (ask.dropped, ask.by_author) = (true, by != OWNER),
                        false => ask.state = AskState::Cancelled(why),
                    }
                }
            })?;
            Ok(())
        })
    }

    /// The ask of a message that `by` may change. A person is told of no other than their own.
    fn ask_of(&self, by: No, row: i64, no: No) -> Result<&crate::Ask, Refused> {
        if by != OWNER {
            self.person(by)?;
        }
        let ask = self.group.ask(row, no);
        ask.filter(|ask| by == OWNER || ask.from == by)
            .ok_or(Refused::NotNow)
    }

    fn person(&self, no: No) -> Result<&crate::Person, Refused> {
        let mut people = self.group.people();
        people.find(|person| person.no == no).ok_or(Refused::NotIn)
    }

    /// Whether it can be named and answered: the owner, or who is in the group.
    fn is_there(&self, no: No) -> bool {
        no == OWNER || self.group.is_agent(no) || self.group.is_person(no)
    }

    /// Asks a member, or all, how things stand: when its listing changed, its computer is back, a
    /// step failed, or the group was opened.
    pub fn look(&mut self, host: &mut impl Host, no: Option<No>) -> Result<(), Failed> {
        self.step(host, |it, host| {
            let its = |member: No| no.is_none_or(|no| no == member);
            for (member, live) in &mut it.live.members {
                if its(*member) {
                    live.away = false;
                    live.setbacks = 0;
                }
            }
            for turn in it.group.turns.iter().filter(|turn| its(turn.member)) {
                if let Some(live) = it.live.turns.get_mut(&turn.id) {
                    live.asked = false;
                    live.stop_asked = false;
                }
            }
            it.change(host, |_| ())
        })
    }

    /// What came of a call. One that is asked after no more says nothing.
    pub fn answered(
        &mut self,
        host: &mut impl Host,
        call: u64,
        answer: Answer,
    ) -> Result<(), Failed> {
        let Some(flight) = self.live.flights.remove(&call) else {
            return Ok(());
        };
        let member = self.live.members.entry(flight.no).or_default();
        if member.flight == Some(call) {
            member.flight = None;
        }
        if let Some(turn) = &flight.turn {
            let turn = self.live.turns.entry(turn.clone()).or_default();
            if turn.flight != Some(call) {
                return Ok(());
            }
            turn.flight = None;
        }
        self.step(host, |it, host| {
            let heard = it.hear(host, &flight, answer);
            if heard.is_err() {
                it.is_away(&flight);
            }
            heard
        })
    }

    /// Nothing came of a call: it is made again after the next look.
    fn is_away(&mut self, flight: &Flight) {
        self.live.members.entry(flight.no).or_default().away = true;
        self.unasked(flight);
    }

    /// What a call asked is still to be asked.
    fn unasked(&mut self, flight: &Flight) {
        if let Some(turn) = &flight.turn {
            let turn = self.live.turns.entry(turn.clone()).or_default();
            turn.asked = false;
            turn.stop_asked = false;
            turn.stop_heard = false;
        }
    }

    fn hear(
        &mut self,
        host: &mut impl Host,
        flight: &Flight,
        answer: Answer,
    ) -> Result<(), Failed> {
        let no = flight.no;
        let before = (self.live.members.get(&no)).is_some_and(|live| flight.id < live.since);
        match answer {
            Answer::Left | Answer::NotMember if before => {
                self.unasked(flight);
                self.change(host, |_| ())
            }
            // Its worker won't hear that it left.
            Answer::Refused(_) if flight.leaves => self.hear(host, flight, Answer::Nothing),
            Answer::Nothing => {
                self.is_away(flight);
                self.change(host, |_| ())
            }
            Answer::Joined { conversation } => self.change(host, |group| {
                let has_turn = group.open_turn(no).is_some();
                if let Some(member) = group.member_mut(no) {
                    if member.is == MemberIs::Joining {
                        member.is = MemberIs::In;
                    }
                    // One with a turn may have been told of it: how that stands says so.
                    if member.read_n == 0 && !has_turn && !conversation.is_empty() {
                        member.agent = conversation;
                    }
                }
            }),
            Answer::Refused(why) => self.is_none(host, no, why),
            Answer::IsMember(other) if self.group.is_agent(other) => {
                self.is_none(host, no, NoMember::AlreadyIn)
            }
            Answer::IsMember(other) => self.leaves_again(host, flight, other),
            Answer::Left => self.left(host, no),
            Answer::NotMember if flight.leaves => self.left(host, no),
            Answer::NotMember => self.rejoin(host, flight),
            Answer::Turn(read) => self.hear_turn(host, flight, read),
            Answer::Stop(state) => {
                let state = match state {
                    StopState::Cancelled => TurnState::Cancelled,
                    StopState::Given => TurnState::Given,
                };
                let read = TurnRead {
                    state,
                    why: None,
                    waits_for: None,
                    resets_ms: None,
                    conversation: String::new(),
                    replies: Vec::new(),
                    more: false,
                    own_chat: false,
                    closed: false,
                };
                self.hear_turn(host, flight, read)?;
                // What it did until then is still to be read.
                if let Some(turn) = &flight.turn
                    && let Some(turn) = self.live.turns.get_mut(turn)
                {
                    turn.asked = false;
                    turn.stop_heard = turn.stop_asked;
                }
                Ok(())
            }
        }
    }

    fn is_none(&mut self, host: &mut impl Host, no: No, why: NoMember) -> Result<(), Failed> {
        match self.leaves(host, no, Some(why)) {
            Err(Refused::Failed) => Err(Failed),
            _ => Ok(()),
        }
    }

    fn left(&mut self, host: &mut impl Host, no: No) -> Result<(), Failed> {
        self.change(host, |group| {
            if let Some(member) = group.member_mut(no) {
                member.is = MemberIs::Left;
            }
        })
    }

    /// Its worker doesn't know it, or not any more: it is joined where it is now, and what was asked
    /// is asked there again under the same id.
    fn rejoin(&mut self, host: &mut impl Host, flight: &Flight) -> Result<(), Failed> {
        self.unasked(flight);
        let joins = self
            .live
            .members
            .entry(flight.no)
            .or_default()
            .starts_anew();
        self.change(host, |group| {
            if joins {
                group.joins_again(flight.no);
            }
        })
    }

    /// Its worker has its agent as a member that left: the chat came back to a computer that never
    /// heard of it, or a late call joined it again. That one leaves there first.
    fn leaves_again(
        &mut self,
        host: &mut impl Host,
        flight: &Flight,
        other: No,
    ) -> Result<(), Failed> {
        let joining = self.group.member(flight.no).filter(|member| member.is_in());
        let agent = joining.map(|member| member.agent.clone());
        let live = self.live.members.entry(flight.no).or_default();
        let (Some(agent), Some(_), true) = (agent, self.group.member(other), live.starts_anew())
        else {
            return self.change(host, |_| ());
        };
        let live = self.live.members.entry(other).or_default();
        live.starts_anew();
        // Whatever was asked of it before went to where the chat was.
        live.flight = None;
        live.away = false;
        self.change(host, |group| {
            if let Some(member) = group.member_mut(other) {
                member.agent = agent;
                member.is = MemberIs::Leaving;
            }
        })
    }

    fn hear_turn(
        &mut self,
        host: &mut impl Host,
        flight: &Flight,
        read: TurnRead,
    ) -> Result<(), Failed> {
        let Some(id) = &flight.turn else {
            return Ok(());
        };
        self.change(host, |_| ())?;
        let (Some(member), Some(turn)) = (self.group.member(flight.no), self.group.turn(id)) else {
            return Ok(());
        };
        if !member.is_in() || turn.closed {
            return self.change(host, |_| ());
        }
        if turn.is == TurnIs::Made
            && read.state == TurnState::Cancelled
            && read.why == Some(TurnEnd::Moved)
        {
            // It never went, and never will under this id: that worker keeps what it answered. Where
            // the chat is now it is asked in a new one.
            let joins = self
                .live
                .members
                .entry(flight.no)
                .or_default()
                .starts_anew();
            return self.change(host, |group| {
                if let Some(turn) = group.turn_mut(id) {
                    turn.recalled = true;
                }
                group.take_back(id, read.why, false);
                if joins {
                    group.joins_again(flight.no);
                }
            });
        }
        // Only a call that named the conversation it was in can tell that it is in another.
        let of_now = flight.agent == member.agent;
        let went_on = of_now && !read.conversation.is_empty() && read.conversation != member.agent;
        // Until a conversation was told anything the next is as good, and nobody hears of it.
        let not_given = matches!(
            read.state,
            TurnState::Unknown | TurnState::Waiting | TurnState::Cancelled | TurnState::Refused
        );
        let unread = went_on && member.read_n == 0 && turn.is == TurnIs::Made && not_given;
        let who = Who {
            no: member.no,
            name: member.name.clone(),
            ..Who::default()
        };
        let mut rows = self.replies(host, turn, &read)?;
        if read.own_chat && !turn.own_chat {
            let mut row = notice(host, Was::OwnChat, Some(who.clone()));
            row.source = Source::own_chat(id);
            row.data.turn = Some(id.clone());
            rows.push(row);
        }
        if read.why == Some(TurnEnd::Deleted) {
            let who = Who {
                why: Some(NoMember::Gone),
                ..who
            };
            rows.push(notice(host, Was::Left, Some(who)));
        } else if went_on && !unread {
            let who = Who {
                agent: read.conversation.clone(),
                ..who
            };
            rows.push(notice(host, Was::Cleared, Some(who)));
        }
        for row in &rows {
            host.append(row)?;
        }
        let live = self.live.turns.entry(id.clone()).or_default();
        let exited = live.waits == Some(TurnWait::Exited);
        live.held_up = read.waits_for.map(|waits| (waits, read.resets_ms));
        live.waits =
            (read.state == TurnState::Waiting).then(|| read.waits_for.unwrap_or(TurnWait::Working));
        if flight.gives && read.state == TurnState::Unknown && of_now && !went_on {
            // Not taken, and not said why: not at once again.
            self.is_away(flight);
        }
        self.change(host, |group| {
            if unread && let Some(member) = group.member_mut(flight.no) {
                member.agent.clone_from(&read.conversation);
            }
            let made = group.turn(id).is_some_and(|turn| turn.is == TurnIs::Made);
            if went_on && made && read.state == TurnState::Unknown {
                // It was written for the conversation before, and that worker took it for none.
                if let Some(turn) = group.turn_mut(id) {
                    turn.recalled = true;
                }
                group.take_back(id, None, false);
            } else {
                group.hear(id, &read, exited);
            }
        })?;
        self.live.members.entry(flight.no).or_default().setbacks = 0;
        let live = self.live.turns.entry(id.clone()).or_default();
        let more = read.more && !read.replies.is_empty();
        live.have
            .extend(read.replies.into_iter().map(|reply| reply.part));
        if more {
            live.asked = false;
        }
        Ok(())
    }

    /// The rows of the replies that the log has not.
    fn replies(
        &self,
        host: &mut impl Host,
        turn: &Turn,
        read: &TurnRead,
    ) -> Result<Vec<Draft>, Failed> {
        let mut rows = Vec::new();
        for reply in &read.replies {
            let source = Source::reply(&turn.id, &reply.part);
            if host.find(&source)?.is_some() {
                continue;
            }
            let mut to = self.named(turn.member, &turn.names, &reply.text.0);
            if turn.stopped {
                to.retain(|no| !self.group.is_agent(*no));
            }
            // It answers the people whose asks it has, named or not.
            for ask in self.group.asks_in(&turn.id) {
                if self.group.person(ask.from).is_some() && !to.contains(&ask.from) {
                    to.push(ask.from);
                }
            }
            rows.push(Draft {
                kind: Kind::Reply,
                source,
                at_ms: reply.at_ms,
                text: reply.text.clone(),
                data: Data {
                    from: Some(turn.member),
                    to,
                    re: self.group.asks_in(&turn.id).map(|ask| ask.row).max(),
                    turn: Some(turn.id.clone()),
                    cut: reply.cut,
                    files: reply.files,
                    ..Data::default()
                },
            });
        }
        Ok(rows)
    }

    /// Whom a text of `from` names. A name is first whose it was `then`, as its prompt said, and
    /// then whose it is now. One of those who left asks nobody: "@Backend API" is not Backend.
    fn named(&self, from: No, then: &[(No, String)], text: &str) -> Vec<No> {
        let then = then.iter().map(|(no, name)| (name.as_str(), *no));
        let agents = self.group.agents().map(|one| (one.name.as_str(), one.no));
        let people = self.group.people().map(|one| (one.name.as_str(), one.no));
        let now = agents.chain(people);
        let left = self.group.members.iter().filter(|one| !one.is_in());
        let left = left.map(|one| (one.name.as_str(), one.no));
        let gone = self.group.people.iter().filter(|one| one.left);
        let left = left.chain(gone.map(|one| (one.name.as_str(), one.no)));
        let owner = names::RESERVED[..2].iter().map(|name| (*name, OWNER));
        let names: Vec<(&str, No)> = then.chain(now).chain(left).chain(owner).collect();
        let mut found = vendetta_group_names::find(text, &names);
        found.retain(|no| *no != from && self.is_there(*no));
        found
    }

    fn name(&self, no: No) -> Result<String, Refused> {
        let name = self.group.name_of(no).filter(|_| self.is_there(no));
        Ok(name.ok_or(Refused::NotIn)?.to_owned())
    }

    fn free_name(&self, no: No, name: &str) -> String {
        let agents = self.group.agents().map(|one| (one.no, one.name.as_str()));
        let people = self.group.people().map(|one| (one.no, one.name.as_str()));
        let others = agents.chain(people).filter(|(other, _)| *other != no);
        let taken: Vec<&str> = others.map(|(_, name)| name).collect();
        names::unique(name, &taken)
    }

    /// Appends a notice and takes in what it changes.
    fn tell(&mut self, host: &mut impl Host, what: Was, who: Option<Who>) -> Result<(), Refused> {
        let row = notice(host, what, who);
        host.append(&row)?;
        Ok(self.change(host, |_| ())?)
    }

    /// One step, and then the calls that the group and the answers ask for now.
    fn step<H: Host, T>(&mut self, host: &mut H, step: impl FnOnce(&mut Self, &mut H) -> T) -> T {
        let came = step(self, host);
        self.calls(host);
        came
    }

    /// The one way the group changes: the rows behind the last one taken, then `change`, then the
    /// turns that follow. It is so once it is saved.
    fn change(
        &mut self,
        host: &mut impl Host,
        change: impl FnOnce(&mut Group),
    ) -> Result<(), Failed> {
        let mut next = self.group.clone();
        loop {
            let rows = host.rows(next.taken, next.taken + ROWS)?;
            rows.iter().for_each(|row| next.take(row));
            if rows.len() < usize::try_from(ROWS).unwrap_or(usize::MAX) {
                break;
            }
        }
        change(&mut next);
        self.make_turns(host, &mut next)?;
        if next != self.group {
            next.trim();
            host.save(&next.file())?;
            let since = self.group.taken;
            self.group = next;
            let turns = &self.group.turns;
            let live = &mut self.live.turns;
            live.retain(|id, _| turns.iter().any(|turn| turn.id == *id && !turn.closed));
            host.changed(&self.group, since);
        }
        Ok(())
    }

    /// Makes a turn of all that waits for a member that has none open. One that waits and should
    /// say something else is taken back first.
    fn make_turns(&self, host: &mut impl Host, group: &mut Group) -> Result<(), Failed> {
        let agents: Vec<No> = group.agents().map(|member| member.no).collect();
        let people = group
            .people()
            .map(|person| (person.no, person.name.clone()));
        let names: Vec<(No, String)> = (group.agents())
            .map(|member| (member.no, member.name.clone()))
            .chain(people)
            .collect();
        for no in &agents {
            let waits = |ask: &&crate::Ask| ask.member == *no && ask.state == AskState::Waiting;
            let any_waits = group.asks.iter().any(|ask| waits(&ask));
            let Some(member) = group.member(*no).cloned() else {
                continue;
            };
            if let Some(turn) = group.open_turn(*no) {
                if turn.is != TurnIs::Made || turn.recalled || turn.stopped {
                    continue;
                }
                let recalled = group.asks_in(&turn.id).any(|ask| ask.dropped)
                    // Made for the conversation before: what this one read is told by a new one.
                    || turn.upto < member.cleared_n
                    || match self.live.turns.get(&turn.id).and_then(|live| live.waits) {
                        Some(TurnWait::Cleared) => true,
                        Some(TurnWait::Exited) => group.starts(&turn.id) == Starts::No,
                        _ => false,
                    }
                    || any_waits && {
                        let asks: Vec<i64> = group.asks_in(&turn.id).map(|ask| ask.row).collect();
                        let chosen = prompt::choose(host, group, &member, &names, Some(turn))?;
                        chosen.rows != asks
                    };
                let id = turn.id.clone();
                if let Some(turn) = group.turn_mut(&id) {
                    turn.recalled = recalled;
                }
            } else if any_waits {
                let chosen = prompt::choose(host, group, &member, &names, None)?;
                for row in chosen.lost {
                    if let Some(ask) = group.ask_mut(row, *no) {
                        ask.state = AskState::Cancelled(Cancelled::Lost);
                    }
                }
                if chosen.rows.is_empty() {
                    continue;
                }
                let id = host.new_id();
                for row in chosen.rows {
                    if let Some(ask) = group.ask_mut(row, *no) {
                        ask.state = AskState::InTurn;
                        ask.turn = Some(id.clone());
                    }
                }
                group.turns.push(Turn {
                    id,
                    member: *no,
                    is: TurnIs::Made,
                    upto: group.taken,
                    names: names.clone(),
                    why: None,
                    answered: false,
                    own_chat: false,
                    stopped: false,
                    recalled: false,
                    closed: false,
                });
            }
        }
        Ok(())
    }

    /// Makes the calls that the group's state asks for and that are not on their way.
    fn calls(&mut self, host: &mut impl Host) {
        let group = &self.group;
        for member in &group.members {
            let no = member.no;
            let live = self.live.members.entry(no).or_default();
            if live.away {
                continue;
            }
            let of_member = match member.is {
                // An agent is one member of a group: the one it was leaves first.
                MemberIs::Joining => {
                    let leaves = |other: &crate::Member| {
                        other.agent == member.agent && other.is == MemberIs::Leaving
                    };
                    (!group.members.iter().any(leaves)).then(|| What::Join {
                        place: group.place.clone(),
                    })
                }
                MemberIs::Leaving => Some(What::Leave),
                MemberIs::Left => None,
                MemberIs::In => {
                    let its = |turn: &&Turn| turn.member == no && !turn.closed;
                    for turn in group.turns.iter().filter(its) {
                        let live = self.live.turns.entry(turn.id.clone()).or_default();
                        let Some(want) = live.wants(turn) else {
                            continue;
                        };
                        let turn_id = turn.id.clone();
                        let what = match want {
                            Want::Turn => match prompt::write(host, group, member, turn) {
                                Ok(asks) => What::Turn {
                                    asks,
                                    starts: group.starts(&turn.id),
                                    turn: turn_id,
                                },
                                Err(Failed) => {
                                    self.live.members.entry(no).or_default().away = true;
                                    break;
                                }
                            },
                            Want::Read => What::Read {
                                turn: turn_id,
                                have: live.have.clone(),
                            },
                            Want::Stop { only_waiting } => What::Stop {
                                turn: turn_id,
                                only_waiting,
                            },
                        };
                        live.asked |= !matches!(want, Want::Stop { .. });
                        live.stop_asked |= want
                            == Want::Stop {
                                only_waiting: false,
                            };
                        let flights = &mut self.live.flights;
                        let id = goes(host, flights, member, Some(&turn.id), what);
                        live.flight = Some(id);
                    }
                    None
                }
            };
            let live = self.live.members.entry(no).or_default();
            if let Some(what) = of_member
                && live.flight.is_none()
            {
                let id = goes(host, &mut self.live.flights, member, None, what);
                live.flight = Some(id);
            }
        }
    }
}

/// Makes one call.
fn goes(
    host: &mut impl Host,
    flights: &mut HashMap<u64, Flight>,
    member: &crate::Member,
    turn: Option<&String>,
    what: What,
) -> u64 {
    let id = CALLS.fetch_add(1, Ordering::Relaxed);
    flights.insert(
        id,
        Flight {
            id,
            no: member.no,
            agent: member.agent.clone(),
            turn: turn.cloned(),
            leaves: what == What::Leave,
            gives: matches!(what, What::Turn { .. }),
        },
    );
    host.call(Call {
        id,
        no: member.no,
        agent: member.agent.clone(),
        what,
    });
    id
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Want {
    Turn,
    Read,
    Stop { only_waiting: bool },
}

impl LiveMember {
    /// Its worker has it otherwise than the group: what was asked of its membership until now says
    /// nothing any more. False when that happened too often, and it is left until the next look.
    fn starts_anew(&mut self) -> bool {
        self.since = CALLS.load(Ordering::Relaxed);
        self.setbacks += 1;
        self.away = self.setbacks > SETBACKS;
        !self.away
    }
}

impl LiveTurn {
    /// What is to be asked of a turn now.
    fn wants(&self, turn: &Turn) -> Option<Want> {
        let open = turn.is.is_open();
        // The owner's Stop waits for no other answer. One that was heard is made again only when a
        // read says that the turn is still open: a stop may use up what tells that it is over.
        let still_open = self.asked && self.flight.is_none();
        if open && turn.stopped && !self.stop_asked && (!self.stop_heard || still_open) {
            return Some(Want::Stop {
                only_waiting: false,
            });
        }
        if self.flight.is_some() {
            return None;
        }
        if open && turn.recalled {
            return Some(Want::Stop { only_waiting: true });
        }
        if turn.is == TurnIs::Made && self.waits.is_none() {
            return Some(Want::Turn);
        }
        (!self.asked).then_some(Want::Read)
    }
}
