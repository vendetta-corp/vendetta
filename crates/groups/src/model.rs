//! A group as its keeper saves it: ids, order, times, numbers and names, never
//! a text (docs/dev/plans/groups.md, "Model").

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use vendetta_protocol::FinalReference;
use vendetta_protocol::rpc::groups::{Place, Resume, Why};

/// Who is in a group: a member's or a person's number, never used again in it.
pub type No = u32;
/// The group's owner.
pub const OWNER: No = 0;

/// The most agents of a group.
pub const MAX_MEMBERS: usize = 8;
/// The most people of a group beside its owner.
pub const MAX_PEOPLE: usize = 32;
/// The newest entries a group keeps.
pub const MAX_ENTRIES: usize = 500;
/// The newest notes a group keeps of one author.
pub const MAX_NOTES: usize = 200;
/// The most characters of a note.
pub const NOTE_CHARACTERS: usize = 4000;
/// The asks of agents that are taken after one message of the owner's.
pub const AGENT_ASKS: u32 = 6;
/// The asks of one person that are taken after one message of the owner's.
pub const PERSON_ASKS: u32 = 20;
/// The messages one person may send in a minute.
pub const PERSON_MINUTE: usize = 10;
/// The messages of one person that may wait at once.
pub const PERSON_WAITING: usize = 8;
/// The most files of a message.
pub const MAX_FILES: usize = 10;

/// Whether a field has nothing to save.
fn none<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

/// Where someone is reached: an agent's own key on its worker, or a person on
/// theirs, as their worker names them (for a person the name and when they
/// were made, so a new one of the same name is another).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Address {
    /// None for the keeper's own.
    #[serde(default, skip_serializing_if = "none")]
    pub worker: Option<String>,
    pub key: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub id: String,
    pub place: Place,
    pub title: String,
    pub created_ms: i64,
    /// The owner's name, as the people of the group know them.
    pub owner: String,
    /// The last number given, also one whose agent never joined.
    pub last_no: No,
    /// The asks of agents taken since the owner last wrote.
    #[serde(default, skip_serializing_if = "none")]
    pub agent_asks: u32,
    pub members: Vec<Member>,
    #[serde(default, skip_serializing_if = "none")]
    pub people: Vec<Person>,
    /// In order: `at_ms` always rises.
    pub entries: Vec<Entry>,
    #[serde(default, skip_serializing_if = "none")]
    pub turns: Vec<Turn>,
    /// The transcripts that replies and prompts stand in.
    #[serde(default, skip_serializing_if = "none")]
    pub transcripts: Vec<Transcript>,
}

/// One transcript, kept once however many records of it the group has.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Transcript {
    pub no: u32,
    /// What the references into it say alike. What each says of its own
    /// record is empty here ([`Record`]).
    pub of: FinalReference,
}

/// Where one record stands: [`Group::reference`] makes it whole.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    /// The number of its [`Transcript`].
    pub transcript: u32,
    pub id: String,
    pub digest: String,
    pub offset: u64,
}

/// An agent of the group.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Member {
    pub no: No,
    pub address: Address,
    /// Its harness, by its provider ID: what it acts on in quoted text is
    /// marked in its prompts.
    pub harness: String,
    pub name: String,
    /// The conversation it is read in, and up to where: from its start
    /// without a cursor.
    pub conversation: String,
    #[serde(default, skip_serializing_if = "none")]
    pub cursor: Option<String>,
    /// The time up to which this conversation has what was said here: 0 for a
    /// new or a cleared one.
    #[serde(default, skip_serializing_if = "none")]
    pub read_ms: i64,
    /// Its last Stop: a turn begun before ends, and what it still says asks
    /// nobody.
    #[serde(default, skip_serializing_if = "none")]
    pub stopped_ms: i64,
    #[serde(default, skip_serializing_if = "none")]
    pub left: bool,
}

/// Someone the owner added.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Person {
    pub no: No,
    pub address: Address,
    pub name: String,
    /// They read what was said from here on, all of it from 0.
    #[serde(default, skip_serializing_if = "none")]
    pub from_ms: i64,
    /// Their asks taken since the owner last wrote.
    #[serde(default, skip_serializing_if = "none")]
    pub asks: u32,
    /// When they sent what they sent in the last minute.
    #[serde(default, skip_serializing_if = "none")]
    pub sent_ms: Vec<i64>,
    #[serde(default, skip_serializing_if = "none")]
    pub left: bool,
}

/// One line of the timeline.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub id: String,
    pub at_ms: i64,
    /// Who wrote it, or did it.
    pub from: No,
    pub kind: Kind,
    /// Whom it is for or names, or whom it was done to.
    #[serde(default, skip_serializing_if = "none")]
    pub to: Vec<No>,
    /// The sender's ID for it.
    #[serde(default, skip_serializing_if = "none")]
    pub send: Option<String>,
    /// The entry it replies to.
    #[serde(default, skip_serializing_if = "none")]
    pub re: Option<String>,
    /// The bytes its text takes quoted in a prompt.
    #[serde(default, skip_serializing_if = "none")]
    pub size: usize,
    #[serde(default, skip_serializing_if = "none")]
    pub files: Vec<File>,
    /// Who was asked, in order; a member's last is what holds of it.
    #[serde(default, skip_serializing_if = "none")]
    pub asks: Vec<Ask>,
    /// Whom it still has to alert.
    #[serde(default, skip_serializing_if = "none")]
    pub tell: Vec<Tell>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Kind {
    /// The owner's or a person's, for agents.
    Message,
    /// Between people alone: no agent gets it.
    Note,
    /// An agent's final reply.
    Reply(Record),
    /// A reply that also answered a prompt from elsewhere: in the agent's own
    /// chat only.
    Elsewhere(Record),
    Joined,
    /// Removed by `from`, or gone by itself.
    Left {
        #[serde(default, skip_serializing_if = "none")]
        why: Option<Why>,
        /// Where its agent runs now.
        #[serde(default, skip_serializing_if = "none")]
        to: Option<Place>,
    },
    /// The old name counts for the turns begun under it.
    Renamed {
        was: String,
        name: String,
    },
    /// The member's conversation was cleared: it reads the group anew.
    Cleared,
    Stopped,
}

/// A file that came with a message, in the keeper's `group-files/`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct File {
    pub id: String,
    pub name: String,
    pub bytes: u64,
}

/// An entry waiting for one member's answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ask {
    pub member: No,
    pub state: AskState,
    /// When the owner let it through or sent it again: then it is their word.
    #[serde(default, skip_serializing_if = "none")]
    pub released_ms: Option<i64>,
    /// Its turn carries only the start of the text.
    #[serde(default, skip_serializing_if = "none")]
    pub cut: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum AskState {
    /// For the member, which is why it waits ([`crate::State`]).
    Waiting,
    /// For the owner.
    Held(Held),
    /// The `nth` asked message of a turn's prompt, from 0.
    InTurn {
        turn: String,
        nth: usize,
    },
    Dropped(Dropped),
}

/// Why an ask is held.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Held {
    /// Agents asked each other [`AGENT_ASKS`] times.
    Agents,
    /// The person asked [`PERSON_ASKS`] times.
    Person,
    /// An agent asked one that has exited.
    Exited,
}

/// Why an ask was dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Dropped {
    Stopped,
    Cancelled,
    /// The member, or who asked it, left.
    Left,
    /// The owner removed the member, or who asked it.
    Removed,
    /// It was held, and the owner wrote again.
    Newer,
    /// Its text can no longer be read.
    Gone,
}

/// One prompt a member got from the group, and the replies it gave.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Turn {
    pub id: String,
    pub member: No,
    /// When it was written: it says what was said before.
    pub at_ms: i64,
    pub state: TurnState,
    /// A reply came, here or in its own chat.
    #[serde(default, skip_serializing_if = "none")]
    pub replied: bool,
    /// Its prompt in the member's transcript, where the messages it asked are
    /// read from. None once that can no longer be read.
    #[serde(default, skip_serializing_if = "none")]
    pub prompt: Option<Record>,
}

/// A turn that was rejected is none: its asks wait again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnState {
    /// Its start has no answer yet.
    Sending,
    Running,
    /// It may have been sent: nobody saw it taken.
    NotConfirmed,
    /// At rest again, or ended by something else.
    Over(Option<Ended>),
}

/// What ended a turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ended {
    Stopped,
    Exited,
    Cleared,
    /// Its conversation is gone.
    Gone,
    /// The member left the group.
    Left,
}

/// An alert for one reader.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tell {
    pub to: No,
    pub why: Told,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Told {
    /// An answer to their message.
    Answer,
    /// It names them.
    Named,
    /// Nothing else runs after it.
    Last,
    /// An ask of it waits for them.
    Held,
}

impl Turn {
    /// The member is on it, as far as is known.
    pub fn open(&self) -> bool {
        matches!(self.state, TurnState::Sending | TurnState::Running)
    }
}

impl Ask {
    /// Not in a turn yet, and may still be.
    pub fn waits(&self) -> bool {
        matches!(self.state, AskState::Waiting | AskState::Held(_))
    }

    pub fn dropped(&self) -> bool {
        matches!(self.state, AskState::Dropped(_))
    }

    pub fn turn(&self) -> Option<&str> {
        match &self.state {
            AskState::InTurn { turn, .. } => Some(turn),
            _ => None,
        }
    }
}

impl Entry {
    /// What holds of its ask of member `no`.
    pub fn ask(&self, no: No) -> Option<&Ask> {
        self.asks.iter().rev().find(|ask| ask.member == no)
    }

    /// Whether agents may read it: something said to them, unless it was
    /// stopped or dropped before any took it.
    pub fn readable(&self) -> bool {
        match self.kind {
            Kind::Message => self.asks.iter().any(|ask| !ask.dropped()),
            Kind::Reply(_) => true,
            _ => false,
        }
    }

    /// Where an agent's answer stands.
    pub fn record(&self) -> Option<&Record> {
        match &self.kind {
            Kind::Reply(record) | Kind::Elsewhere(record) => Some(record),
            _ => None,
        }
    }
}

impl Group {
    /// The member with this number, also one that left.
    pub fn member(&self, no: No) -> Option<&Member> {
        self.members.iter().find(|member| member.no == no)
    }

    /// The person with this number, also one who left.
    pub fn person(&self, no: No) -> Option<&Person> {
        self.people.iter().find(|person| person.no == no)
    }

    pub fn entry(&self, id: &str) -> Option<&Entry> {
        self.entries.iter().rev().find(|entry| entry.id == id)
    }

    pub fn turn(&self, id: &str) -> Option<&Turn> {
        self.turns.iter().rev().find(|turn| turn.id == id)
    }

    /// The agents in it now, in the order they joined.
    pub fn agents(&self) -> impl Iterator<Item = &Member> {
        self.members.iter().filter(|member| !member.left)
    }

    /// The people in it now, beside the owner.
    pub fn readers(&self) -> impl Iterator<Item = &Person> {
        self.people.iter().filter(|person| !person.left)
    }

    pub fn is_agent(&self, no: No) -> bool {
        self.agents().any(|member| member.no == no)
    }

    /// The owner, or a person in the group now.
    pub fn is_reader(&self, no: No) -> bool {
        no == OWNER || self.readers().any(|person| person.no == no)
    }

    /// Whether reader `no` may see `entry`: a person what was said since they
    /// were added.
    pub fn sees(&self, no: No, entry: &Entry) -> bool {
        no == OWNER
            || self
                .readers()
                .any(|person| person.no == no && entry.at_ms >= person.from_ms)
    }

    /// The turn member `no` is on.
    pub fn open_turn(&self, no: No) -> Option<&Turn> {
        self.turns
            .iter()
            .rev()
            .find(|turn| turn.member == no && turn.open())
    }

    /// Whether `turn` began before its member's last Stop.
    pub fn stopped(&self, turn: &Turn) -> bool {
        self.member(turn.member)
            .is_some_and(|member| turn.at_ms < member.stopped_ms)
    }

    /// Whether an ask of `entry` waits, or is on its way and may wait again.
    pub(crate) fn waits(&self, entry: &Entry) -> bool {
        let sending = |turn: &str| {
            let turn = self.turn(turn);
            turn.is_some_and(|turn| turn.state == TurnState::Sending)
        };
        let mut asks = entry.asks.iter();
        asks.any(|ask| ask.waits() || ask.turn().is_some_and(sending))
    }

    /// The entries `turn` asks, in the prompt's order.
    pub fn asked<'a>(&'a self, turn: &'a str) -> impl DoubleEndedIterator<Item = &'a Entry> {
        self.entries
            .iter()
            .filter(move |entry| entry.asks.iter().any(|ask| ask.turn() == Some(turn)))
    }

    /// Where the text of the message `entry` is read: the prompts that carried
    /// it, and which of the messages they asked it is. None while no agent is
    /// known to have taken it: then only whoever sent it and the keeper's
    /// memory have it.
    pub fn prompts<'a>(&'a self, entry: &'a Entry) -> impl Iterator<Item = (&'a Record, usize)> {
        entry.asks.iter().filter_map(|ask| match &ask.state {
            AskState::InTurn { turn, nth } => {
                let prompt = self.turn(turn)?.prompt.as_ref()?;
                Some((prompt, *nth))
            }
            _ => None,
        })
    }

    /// Every record the group points to.
    pub(crate) fn records(&self) -> impl Iterator<Item = &Record> {
        let prompts = self.turns.iter().filter_map(|turn| turn.prompt.as_ref());
        self.entries.iter().filter_map(Entry::record).chain(prompts)
    }

    /// The whole of where a record of this group stands, as its reader takes
    /// it. None for another group's.
    pub fn reference(&self, record: &Record) -> Option<FinalReference> {
        let mut transcripts = self.transcripts.iter();
        let transcript = transcripts.find(|one| one.no == record.transcript)?;
        Some(FinalReference {
            record_id: record.id.clone(),
            digest: record.digest.clone(),
            offset: record.offset,
            ..transcript.of.clone()
        })
    }

    /// What is kept of a reference: the record, and its transcript once.
    pub(crate) fn record(&mut self, mut reference: FinalReference) -> Record {
        let id = std::mem::take(&mut reference.record_id);
        let digest = std::mem::take(&mut reference.digest);
        let offset = std::mem::take(&mut reference.offset);
        let known = self.transcripts.iter().find(|one| one.of == reference);
        let transcript = known.map(|one| one.no).unwrap_or_else(|| {
            let numbers: HashSet<u32> = self.transcripts.iter().map(|one| one.no).collect();
            let no = (1..).find(|no| !numbers.contains(no)).unwrap_or_default();
            self.transcripts.push(Transcript { no, of: reference });
            no
        });
        Record {
            transcript,
            id,
            digest,
            offset,
        }
    }

    /// Whose word an ask is: the owner's or a person's, none for an agent's.
    pub fn word(&self, entry: &Entry, ask: &Ask) -> Option<Resume> {
        if entry.from == OWNER || ask.released_ms.is_some() {
            Some(Resume::Owner)
        } else {
            self.person(entry.from).map(|_| Resume::Person)
        }
    }

    /// Why what `no` asked is dropped; none while they are here.
    pub(crate) fn left(&self, no: No) -> Option<Dropped> {
        if self.is_agent(no) || self.is_reader(no) {
            return None;
        }
        let left = |entry: &&Entry| matches!(entry.kind, Kind::Left { .. }) && entry.to == [no];
        let left = self.entries.iter().rev().find(left);
        Some(match left {
            Some(entry) if entry.from != no => Dropped::Removed,
            _ => Dropped::Left,
        })
    }

    /// When member `no` last began to read the group anew.
    pub(crate) fn cleared_ms(&self, no: No) -> i64 {
        self.entries
            .iter()
            .rev()
            .find(|entry| entry.from == no && entry.kind == Kind::Cleared)
            .map_or(0, |entry| entry.at_ms)
    }

    pub(crate) fn entry_mut(&mut self, id: &str) -> Option<&mut Entry> {
        self.entries.iter_mut().rev().find(|entry| entry.id == id)
    }

    pub(crate) fn turn_mut(&mut self, id: &str) -> Option<&mut Turn> {
        self.turns.iter_mut().rev().find(|turn| turn.id == id)
    }

    pub(crate) fn member_mut(&mut self, no: No) -> Option<&mut Member> {
        self.members.iter_mut().find(|member| member.no == no)
    }

    pub(crate) fn person_mut(&mut self, no: No) -> Option<&mut Person> {
        self.people.iter_mut().find(|person| person.no == no)
    }
}
