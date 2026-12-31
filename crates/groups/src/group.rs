//! A group as its file has it: who is in it, whom each message asks, and the turns made of that.
//! No words of anybody's are in it, only the numbers of their rows.

use crate::{
    call::{Starts, TurnEnd, TurnRead, TurnState},
    keeper::{AGENT_ASKS, PERSON_ASKS, PERSON_MINUTE},
    row::{Data, Row, Was, Who, is_default},
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// A member's or a person's number in its group, never given again.
pub type No = u32;
pub const OWNER: No = 0;

const VERSION: u32 = 1;
/// That of a group that has, or had, people: a build that knows none leaves it alone.
const WITH_PEOPLE: u32 = 2;
/// How many asks and turns are kept beside those that are open.
const KEPT: usize = 500;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Group {
    version: u32,
    pub id: String,
    pub place: Place,
    pub title: String,
    pub created_ms: i64,
    /// The owner is alerted of nothing in it.
    #[serde(default, skip_serializing_if = "is_default")]
    pub muted: bool,
    /// The last row whose asks were made and whose change was.
    pub taken: i64,
    /// How often agents asked agents since the owner last wrote.
    pub agent_asks: u32,
    /// Also those who left: what they said stays.
    pub members: Vec<Member>,
    /// Also those who left.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub people: Vec<Person>,
    pub asks: Vec<Ask>,
    pub turns: Vec<Turn>,
}

/// Where a group's members work, all of them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Place {
    /// The owner's own computers, outside every sandbox.
    Own {},
    /// One sandbox: made again under its name it is another.
    Sandbox {
        worker: String,
        name: String,
        created_ms: i64,
    },
    /// A host Vendetta made.
    Host { worker: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Member {
    pub no: No,
    pub is: MemberIs,
    /// Its conversation, by its key.
    pub agent: String,
    pub harness: String,
    pub name: String,
    /// The last row its conversation was told of.
    #[serde(default, skip_serializing_if = "is_default")]
    pub read_n: i64,
    /// The last row before its conversation began: until there it has not read its own either.
    #[serde(default, skip_serializing_if = "is_default")]
    pub cleared_n: i64,
}

/// Who a person is, by the word of the worker whose link they come over. One removed there and made
/// again under the same name is another.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PersonIs {
    /// The worker whose person it is, as the keeper names it.
    pub worker: String,
    /// Their name there, which no two have.
    pub name: String,
    pub created_ms: i64,
}

/// A person who reads and writes in the group.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Person {
    pub no: No,
    pub is: PersonIs,
    /// What the group calls them.
    pub name: String,
    /// They read the rows behind this one, and know of no other.
    pub from_n: i64,
    /// How often they asked a member since the owner last wrote.
    pub asks: u32,
    /// When they wrote their newest messages, as many as a minute takes.
    pub sent_ms: Vec<i64>,
    #[serde(default, skip_serializing_if = "is_default")]
    pub left: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemberIs {
    /// Its worker is still to say that it is one.
    Joining,
    In,
    /// Out of the group; its worker is still to hear of it.
    Leaving,
    Left,
}

/// One message asking one member.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ask {
    pub row: i64,
    /// Who wrote it.
    pub from: No,
    pub member: No,
    pub state: AskState,
    /// The turn it is in, or was in last: what became of that became of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<String>,
    /// The owner let it go or asked again: it is their word now.
    #[serde(default, skip_serializing_if = "is_default")]
    pub released: bool,
    /// It is taken back out of a turn that waits: by the owner, or with `by_author` by the person
    /// who wrote it.
    #[serde(default, skip_serializing_if = "is_default")]
    pub dropped: bool,
    #[serde(default, skip_serializing_if = "is_default")]
    pub by_author: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AskState {
    Waiting,
    /// An agent's or a person's, until the owner lets it go.
    Held,
    InTurn,
    Cancelled(Cancelled),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cancelled {
    Owner,
    /// The person who wrote it took it back, or left.
    Author,
    Stopped,
    /// The owner wrote while it was held.
    Outdated,
    MemberLeft,
    /// Its row is gone from the log.
    Lost,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Turn {
    pub id: String,
    pub member: No,
    pub is: TurnIs,
    /// The last row its prompt may tell of.
    pub upto: i64,
    /// The agents and people in the group as it was made, as its prompt calls them.
    pub names: Vec<(No, String)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<TurnEnd>,
    #[serde(default, skip_serializing_if = "is_default")]
    pub answered: bool,
    /// It answered in its own chat.
    #[serde(default, skip_serializing_if = "is_default")]
    pub own_chat: bool,
    /// The owner stopped it: nothing it says asks anybody.
    #[serde(default, skip_serializing_if = "is_default")]
    pub stopped: bool,
    /// It is taken back, if it was not given yet, to be made anew.
    #[serde(default, skip_serializing_if = "is_default")]
    pub recalled: bool,
    /// Nothing more can come of it.
    #[serde(default, skip_serializing_if = "is_default")]
    pub closed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnIs {
    /// On its way, or waiting at the member's worker.
    Made,
    /// Its agent has it.
    Given,
    Over,
    Cancelled,
    Refused,
    /// Nobody can say whether its agent has it. It is given to nobody again.
    MayHaveArrived,
}

impl TurnIs {
    /// Nothing else is given to its member meanwhile.
    pub fn is_open(self) -> bool {
        matches!(self, Self::Made | Self::Given)
    }
}

/// Why a group's file is out of use. It never says what is in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unreadable {
    /// Of a later build.
    Newer(u32),
    Damaged {
        line: usize,
        column: usize,
    },
}

impl Group {
    pub(crate) fn new(id: String, place: Place, title: String, created_ms: i64) -> Self {
        Self {
            version: VERSION,
            id,
            place,
            title,
            created_ms,
            muted: false,
            taken: 0,
            agent_asks: 0,
            members: Vec::new(),
            people: Vec::new(),
            asks: Vec::new(),
            turns: Vec::new(),
        }
    }

    pub fn read(file: &[u8]) -> Result<Self, Unreadable> {
        #[derive(Deserialize)]
        struct Version {
            version: u32,
        }
        let damaged = |error: serde_json::Error| Unreadable::Damaged {
            line: error.line(),
            column: error.column(),
        };
        let Version { version } = serde_json::from_slice(file).map_err(damaged)?;
        if version > WITH_PEOPLE {
            return Err(Unreadable::Newer(version));
        }
        serde_json::from_slice(file).map_err(damaged)
    }

    /// What [`Self::read`] reads.
    pub fn file(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("a group is plain JSON")
    }

    /// The agents in the group.
    pub fn agents(&self) -> impl Iterator<Item = &Member> {
        self.members.iter().filter(|member| member.is_in())
    }

    pub fn member(&self, no: No) -> Option<&Member> {
        self.members.iter().find(|member| member.no == no)
    }

    pub(crate) fn member_mut(&mut self, no: No) -> Option<&mut Member> {
        self.members.iter_mut().find(|member| member.no == no)
    }

    /// Has a member join where it is now.
    pub(crate) fn joins_again(&mut self, no: No) {
        if let Some(member) = self.member_mut(no).filter(|member| member.is_in()) {
            member.is = MemberIs::Joining;
        }
    }

    /// The people in the group.
    pub fn people(&self) -> impl Iterator<Item = &Person> {
        self.people.iter().filter(|person| !person.left)
    }

    pub fn person(&self, no: No) -> Option<&Person> {
        self.people.iter().find(|person| person.no == no)
    }

    /// The person `is` in the group.
    pub fn person_who(&self, is: &PersonIs) -> Option<&Person> {
        self.people().find(|person| person.is == *is)
    }

    /// Whether they are in the group.
    pub fn is_person(&self, no: No) -> bool {
        self.people().any(|person| person.no == no)
    }

    /// What the group calls an agent or a person, also one that left; none for the owner.
    pub fn name_of(&self, no: No) -> Option<&str> {
        let member = self.member(no).map(|member| member.name.as_str());
        member.or_else(|| self.person(no).map(|person| person.name.as_str()))
    }

    /// How many messages of `from` still wait to be given to somebody. What is held is not among
    /// them: it waits for the owner.
    pub fn waiting_of(&self, from: No) -> usize {
        let is_made = |ask: &Ask| {
            let turn = ask.turn.as_deref().and_then(|turn| self.turn(turn));
            ask.state == AskState::InTurn && turn.is_some_and(|turn| turn.is == TurnIs::Made)
        };
        let asks = self.asks.iter().filter(|ask| ask.from == from);
        let waiting = asks.filter(|ask| ask.state == AskState::Waiting || is_made(ask));
        waiting.map(|ask| ask.row).collect::<HashSet<_>>().len()
    }

    /// How many messages of `from` are held for the owner.
    pub fn held_of(&self, from: No) -> usize {
        let asks = self.asks.iter().filter(|ask| ask.from == from);
        let held = asks.filter(|ask| ask.state == AskState::Held);
        held.map(|ask| ask.row).collect::<HashSet<_>>().len()
    }

    pub fn is_agent(&self, no: No) -> bool {
        self.member(no).is_some_and(Member::is_in)
    }

    pub fn turn(&self, id: &str) -> Option<&Turn> {
        self.turns.iter().find(|turn| turn.id == id)
    }

    pub(crate) fn turn_mut(&mut self, id: &str) -> Option<&mut Turn> {
        self.turns.iter_mut().find(|turn| turn.id == id)
    }

    /// The member's one turn that is open.
    pub fn open_turn(&self, no: No) -> Option<&Turn> {
        let mut turns = self.turns.iter();
        turns.find(|turn| turn.member == no && turn.is.is_open())
    }

    /// Whether nothing of the group runs or waits to: what is held waits for the owner alone.
    pub fn is_at_rest(&self) -> bool {
        self.turns.iter().all(|turn| !turn.is.is_open())
            && self.asks.iter().all(|ask| ask.state != AskState::Waiting)
    }

    /// Whether something is still to come of what was asked of a member, or of its membership.
    pub fn waits_on(&self, no: No) -> bool {
        self.open_turn(no).is_some()
            || self
                .member(no)
                .is_some_and(|member| matches!(member.is, MemberIs::Joining | MemberIs::Leaving))
            || (self.asks.iter()).any(|ask| ask.member == no && ask.state == AskState::Waiting)
    }

    /// Whether what happens to a member can matter to the group: it waits on it, or more may come of
    /// a turn that is over.
    pub fn follows(&self, no: No) -> bool {
        self.waits_on(no)
            || self.is_agent(no)
                && (self.turns.iter()).any(|turn| turn.member == no && !turn.closed)
    }

    pub fn ask(&self, row: i64, member: No) -> Option<&Ask> {
        let mut asks = self.asks.iter();
        asks.find(|ask| ask.row == row && ask.member == member)
    }

    pub(crate) fn ask_mut(&mut self, row: i64, member: No) -> Option<&mut Ask> {
        let mut asks = self.asks.iter_mut();
        asks.find(|ask| ask.row == row && ask.member == member)
    }

    /// The asks that a turn has.
    pub fn asks_in<'a>(&'a self, turn: &'a str) -> impl Iterator<Item = &'a Ask> {
        self.asks
            .iter()
            .filter(move |ask| ask.state == AskState::InTurn && ask.turn.as_deref() == Some(turn))
    }

    /// Whether the turn may start an agent that has exited: by the owner's word, or a person's.
    pub(crate) fn starts(&self, turn: &str) -> Starts {
        if self.asks_in(turn).any(Ask::is_owners) {
            Starts::Always
        } else if (self.asks_in(turn)).any(|ask| self.person(ask.from).is_some()) {
            Starts::UnlessPaused
        } else {
            Starts::No
        }
    }

    /// Counts one more ask of an agent's or a person's, and says whether it goes on by itself.
    pub(crate) fn counted(&mut self, from: No) -> AskState {
        let person = self.people.iter_mut().find(|person| person.no == from);
        let (asks, most) = match person {
            Some(person) => (&mut person.asks, PERSON_ASKS),
            None => (&mut self.agent_asks, AGENT_ASKS),
        };
        if *asks >= most {
            return AskState::Held;
        }
        *asks += 1;
        AskState::Waiting
    }

    /// Takes in what the next row says: whom it asks, or what changed.
    pub(crate) fn take(&mut self, row: &Row) {
        self.taken = row.n;
        let data = &row.data;
        match (data.what, data.from) {
            (Some(what), _) => self.take_notice(what, data.who.as_ref(), row.n),
            (None, Some(from)) => self.take_asks(from, data, row),
            (None, None) => {}
        }
    }

    fn take_asks(&mut self, from: No, data: &Data, row: &Row) {
        let n = row.n;
        if from == OWNER {
            let agents: HashSet<No> = self.members.iter().map(|member| member.no).collect();
            self.cancel(Cancelled::Outdated, |ask| {
                ask.state == AskState::Held && agents.contains(&ask.from)
            });
            self.agent_asks = 0;
            for person in &mut self.people {
                person.asks = 0;
            }
        }
        if let Some(person) = self.people.iter_mut().find(|person| person.no == from) {
            person.sent_ms.push(row.at_ms);
            let old = person.sent_ms.len().saturating_sub(PERSON_MINUTE);
            person.sent_ms.drain(..old);
        }
        let turn = data.turn.as_deref().and_then(|turn| self.turn(turn));
        if turn.is_some_and(|turn| turn.stopped) {
            return;
        }
        for &member in &data.to {
            if !self.is_agent(member) || member == from || self.ask(n, member).is_some() {
                continue;
            }
            let state = if from == OWNER {
                AskState::Waiting
            } else {
                self.counted(from)
            };
            self.asks.push(Ask {
                row: n,
                from,
                member,
                state,
                turn: None,
                released: false,
                dropped: false,
                by_author: false,
            });
        }
    }

    fn take_notice(&mut self, what: Was, who: Option<&Who>, n: i64) {
        if what == Was::Stopped {
            self.stop(who.map(|who| who.no));
            return;
        }
        let Some(who) = who else { return };
        if who.person.is_some() || self.person(who.no).is_some() {
            return self.take_person(what, who, n);
        }
        if what == Was::Joined && self.member(who.no).is_none() {
            self.members.push(Member {
                no: who.no,
                is: MemberIs::Joining,
                agent: who.agent.clone(),
                harness: who.harness.clone(),
                name: who.name.clone(),
                read_n: 0,
                cleared_n: 0,
            });
        }
        let Some(member) = self.member_mut(who.no).filter(|member| member.is_in()) else {
            return;
        };
        match what {
            Was::Renamed => member.name.clone_from(&who.name),
            Was::Cleared => {
                member.agent.clone_from(&who.agent);
                member.read_n = 0;
                member.cleared_n = n;
            }
            Was::Left => {
                member.is = MemberIs::Leaving;
                self.cancel(Cancelled::MemberLeft, |ask| ask.member == who.no);
                for turn in self.turns.iter_mut().filter(|turn| turn.member == who.no) {
                    if turn.is.is_open() {
                        turn.is = TurnIs::Cancelled;
                    }
                    turn.closed = true;
                }
            }
            Was::Joined | Was::Stopped | Was::OwnChat => {}
        }
    }

    fn take_person(&mut self, what: Was, who: &Who, n: i64) {
        let Some(at) = self.people.iter().position(|person| person.no == who.no) else {
            if let (Was::Joined, Some(is)) = (what, &who.person) {
                self.version = WITH_PEOPLE;
                self.people.push(Person {
                    no: who.no,
                    is: is.clone(),
                    name: who.name.clone(),
                    from_n: if who.all { 0 } else { n - 1 },
                    asks: 0,
                    sent_ms: Vec::new(),
                    left: false,
                });
            }
            return;
        };
        match what {
            Was::Renamed => self.people[at].name.clone_from(&who.name),
            Was::Left => {
                self.people[at].left = true;
                self.cancel(Cancelled::Author, |ask| ask.from == who.no);
                let Self { asks, turns, .. } = self;
                for ask in asks.iter_mut().filter(|ask| ask.from == who.no) {
                    // What its member has goes on.
                    let its = |turn: &&Turn| ask.turn.as_ref() == Some(&turn.id);
                    let waits = turns.iter().find(its);
                    if ask.state == AskState::InTurn
                        && waits.is_some_and(|turn| turn.is == TurnIs::Made)
                    {
                        (ask.dropped, ask.by_author) = (true, true);
                    }
                }
            }
            Was::Joined | Was::Cleared | Was::Stopped | Was::OwnChat => {}
        }
    }

    /// Cancels of the asks that no turn has those that `which` names.
    fn cancel(&mut self, why: Cancelled, which: impl Fn(&Ask) -> bool) {
        for ask in &mut self.asks {
            if ask.is_waiting() && which(ask) {
                ask.state = AskState::Cancelled(why);
            }
        }
    }

    /// Ends all that waits and runs, or what one member has.
    fn stop(&mut self, no: Option<No>) {
        let its = |member: No| no.is_none_or(|no| no == member);
        self.cancel(Cancelled::Stopped, |ask| its(ask.member));
        for turn in &mut self.turns {
            turn.stopped |= its(turn.member) && !turn.closed;
        }
    }

    /// Whether a Stop has anything to end, be it only that a late reply asks somebody.
    pub(crate) fn stops(&self, no: Option<No>) -> bool {
        let its = |member: No| no.is_none_or(|no| no == member);
        let mut asks = self.asks.iter();
        let mut turns = self.turns.iter();
        asks.any(|ask| ask.is_waiting() && its(ask.member))
            || turns.any(|turn| !turn.closed && !turn.stopped && its(turn.member))
    }

    /// Whether a Stop ends something that the owner asked, or let be answered.
    pub(crate) fn stops_owners(&self, no: Option<No>) -> bool {
        self.asks.iter().any(|ask| {
            let turn = ask.turn.as_deref().and_then(|turn| self.turn(turn));
            let runs = turn.is_some_and(|turn| turn.is.is_open() && !turn.stopped);
            ask.is_owners()
                && no.is_none_or(|no| no == ask.member)
                && (ask.state == AskState::Waiting || ask.state == AskState::InTurn && runs)
        })
    }

    /// Takes in how a turn stands. `exited`: while it waited, its agent did not run.
    pub(crate) fn hear(&mut self, id: &str, read: &TurnRead, exited: bool) {
        let Some(turn) = self.turn_mut(id).filter(|turn| !turn.closed) else {
            return;
        };
        turn.answered |= !read.replies.is_empty();
        turn.own_chat |= read.own_chat;
        let is = match (turn.is, read.state) {
            (TurnIs::Made, TurnState::Unknown) | (_, TurnState::Waiting) => return,
            (TurnIs::Made, TurnState::Cancelled) => return self.take_back(id, read.why, exited),
            (TurnIs::Made, TurnState::Refused) => TurnIs::Refused,
            (TurnIs::Made | TurnIs::Given, TurnState::Given | TurnState::Running) => TurnIs::Given,
            // Its worker lost what it knew of one that it gave.
            (TurnIs::Given, TurnState::Unknown) => TurnIs::MayHaveArrived,
            (TurnIs::Made | TurnIs::Given, TurnState::MayHaveArrived) => TurnIs::MayHaveArrived,
            (_, TurnState::Over) => TurnIs::Over,
            (TurnIs::Given, TurnState::Cancelled | TurnState::Refused) => TurnIs::Over,
            (is, _) => is,
        };
        turn.is = is;
        turn.recalled = false;
        turn.why = read.why;
        // Of one that its worker knows nothing of nothing comes either.
        let ended = read.closed || is == TurnIs::Refused || read.state == TurnState::Unknown;
        turn.closed = ended && !read.more && !is.is_open();
        let (no, upto) = (turn.member, turn.upto);
        for ask in &mut self.asks {
            if ask.turn.as_deref() == Some(id) {
                (ask.dropped, ask.by_author) = (false, false);
            }
        }
        if is != TurnIs::Refused
            && let Some(member) = self.member_mut(no)
            // One that was made for the conversation before told this one nothing.
            && upto >= member.cleared_n
        {
            member.read_n = member.read_n.max(upto);
        }
    }

    /// A turn was cancelled before it was given: what it asks waits again, unless that was what the
    /// owner or the member's worker cancelled.
    pub(crate) fn take_back(&mut self, id: &str, why: Option<TurnEnd>, exited: bool) {
        let starts = self.starts(id) != Starts::No;
        let Some(turn) = self.turn_mut(id) else {
            return;
        };
        turn.is = TurnIs::Cancelled;
        turn.why = why;
        turn.closed = true;
        let (stopped, recalled) = (turn.stopped, turn.recalled);
        for ask in &mut self.asks {
            if ask.state != AskState::InTurn || ask.turn.as_deref() != Some(id) {
                continue;
            }
            ask.state = if stopped {
                AskState::Cancelled(Cancelled::Stopped)
            } else if ask.dropped && ask.by_author {
                AskState::Cancelled(Cancelled::Author)
            } else if ask.dropped {
                AskState::Cancelled(Cancelled::Owner)
            } else if !recalled {
                continue;
            } else if exited && !starts {
                AskState::Held
            } else {
                AskState::Waiting
            };
            (ask.dropped, ask.by_author) = (false, false);
            ask.turn = None;
        }
    }

    /// Forgets the oldest of what is over.
    pub(crate) fn trim(&mut self) {
        let old = self.asks.len().saturating_sub(KEPT);
        let turns = &self.turns;
        let mut at = 0;
        self.asks.retain(|ask| {
            at += 1;
            let of = |turn: &Turn| ask.turn.as_ref() == Some(&turn.id) && turn.is.is_open();
            at > old || ask.is_waiting() || turns.iter().any(of)
        });
        let old = self.turns.len().saturating_sub(KEPT);
        let of: HashSet<&str> = self
            .asks
            .iter()
            .filter_map(|ask| ask.turn.as_deref())
            .collect();
        let mut at = 0;
        self.turns.retain(|turn| {
            at += 1;
            at > old || turn.is.is_open() || of.contains(turn.id.as_str())
        });
    }
}

impl Member {
    pub fn is_in(&self) -> bool {
        matches!(self.is, MemberIs::Joining | MemberIs::In)
    }
}

impl Ask {
    /// No turn has it, and one may.
    pub fn is_waiting(&self) -> bool {
        matches!(self.state, AskState::Waiting | AskState::Held)
    }

    pub(crate) fn is_owners(&self) -> bool {
        self.from == OWNER || self.released
    }
}
