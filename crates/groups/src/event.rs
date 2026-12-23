//! What a keeper is told, and what it gives back to do.

use crate::model::{Address, Ended, File, No, Told};
use vendetta_protocol::FinalReference;
use vendetta_protocol::group_prompt::{MAX_ASKED, clean, cut_to, quoted_len};
use vendetta_protocol::rpc::groups::{MemberState, Place, TurnStarted, Why};

/// When a step is taken, and where its new ids come from: random numbers.
pub struct Now<'a> {
    pub ms: i64,
    pub ids: &'a mut dyn FnMut() -> u64,
}

/// What of a message's text its limits need.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Size {
    /// The bytes it takes quoted in a prompt.
    pub quoted: usize,
    pub characters: usize,
    /// The characters past the most a message to agents may have.
    pub over: usize,
}

impl Size {
    pub fn of(text: &str) -> Self {
        let text = clean(text);
        let characters = text.chars().count();
        let (fits, cut) = cut_to(&text, MAX_ASKED);
        Self {
            quoted: quoted_len(&text),
            characters,
            over: if cut {
                characters - fits.chars().count()
            } else {
                0
            },
        }
    }
}

/// An agent that joins, its membership set on its worker.
#[derive(Clone, Debug)]
pub struct Joining {
    /// From [`Event::Number`]; in a new group from 1, in order.
    pub no: No,
    pub address: Address,
    /// Its name here; its title when that is empty.
    pub name: String,
    /// What its worker answered.
    pub state: MemberState,
}

/// A person the owner adds.
#[derive(Clone, Debug)]
pub struct Inviting {
    pub address: Address,
    pub name: String,
    /// They read what was said before, too.
    pub before: bool,
}

/// What happened.
///
/// An event without `by` is the owner's own, or what the keeper's worker
/// learned: who may call for it is for that worker to check.
#[derive(Clone, Debug)]
pub enum Event {
    /// The owner or a person sends a message, and its text is here now. The
    /// same `send` of the same author is the same entry.
    Send {
        by: No,
        send: String,
        to: Vec<No>,
        re: Option<String>,
        size: Size,
        files: Vec<File>,
    },
    /// Asks again those of an entry's members, or one of them, that ended
    /// without an answer.
    Resend {
        by: No,
        entry: String,
        member: Option<No>,
    },
    /// Drops what of an entry waits or is held, for all or for one member.
    Cancel {
        by: No,
        entry: String,
        member: Option<No>,
    },
    /// **Let it answer**: an entry's held asks go on.
    Release {
        entry: String,
    },
    /// Stops everything, or the turn one member is on.
    Stop {
        by: No,
        member: Option<No>,
    },
    /// Gives a number for an agent that will join ([`Done::Number`]).
    Number,
    Join(Box<Joining>),
    Invite(Inviting),
    /// The owner removes an agent or a person, or a person leaves.
    Remove {
        by: No,
        no: No,
    },
    /// A new name for an agent, a person, or the owner.
    Rename {
        no: No,
        name: String,
    },
    Title(String),
    /// Hosts that were away are here again: what could not be read may be now.
    /// Also now and then, as a backstop.
    Linked,

    /// How a member stands. Told once it is known after a start or a lost
    /// link, whenever it changes, and again after a [`Event::NoAnswer`]:
    /// nothing is asked of a member before. Also now and then while something
    /// waits for it: a start may be rejected for what its listing never shows.
    /// One that could not be started is tried again when it stands otherwise.
    State {
        no: No,
        state: State,
    },
    /// A member's transcript has more.
    More {
        no: No,
    },
    /// A member is no longer one: its chat is deleted, it runs elsewhere, its
    /// worker does not know it.
    Gone {
        no: No,
        why: Why,
        to: Option<Place>,
    },

    /// The answer to a [`Effect::Start`] or [`Effect::Ask`].
    Started {
        turn: String,
        answer: TurnStarted,
    },
    /// A start was not sent: the texts of these that it asks could not be read,
    /// as [`crate::Start::write`] says.
    Unwritten {
        turn: String,
        entries: Vec<(String, Unread)>,
    },
    /// The answer to an [`Effect::Stop`]: it is over, or ends once it can.
    Stopped {
        turn: String,
        over: bool,
    },
    /// The answer to an [`Effect::Read`].
    Read(Box<Read>),
    /// A call has no answer, or an error that says nothing of the turn. It is
    /// given again once the member's state is told.
    NoAnswer(Call),
    /// An [`Effect::Tell`] was carried out.
    Told {
        entry: String,
        to: No,
        why: Told,
    },
}

/// Why a text could not be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unread {
    /// Its host or sandbox is away.
    Now,
    Gone,
}

/// How a member stands: what a turn would wait for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// It takes a turn.
    Rest,
    Not {
        why: Why,
        /// With a limit: when it resets.
        resets_ms: Option<i64>,
        /// Since when, where its worker knows.
        since_ms: Option<i64>,
    },
    /// Its host or sandbox is out of reach.
    Away,
}

impl State {
    /// Why it takes no turn, while its host is within reach.
    pub(crate) fn why(self) -> Option<Why> {
        match self {
            Self::Not { why, .. } => Some(why),
            Self::Rest | Self::Away => None,
        }
    }

    /// Why it would have to be started first.
    pub(crate) fn down(self) -> Option<Why> {
        self.why()
            .filter(|why| matches!(why, Why::Exited | Why::Paused))
    }

    pub const fn not(why: Why) -> Self {
        Self::Not {
            why,
            resets_ms: None,
            since_ms: None,
        }
    }
}

/// A call to a member's worker, which has one answer or none.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Call {
    Turn(String),
    Stop(String),
    Read(No),
}

/// Up to where a member's transcript is read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Position {
    pub conversation: String,
    /// None at the conversation's start.
    pub cursor: Option<String>,
}

/// What came after a position in a member's transcript.
#[derive(Clone, Debug)]
pub struct Read {
    pub no: No,
    /// The one it was asked from: an answer that comes twice counts once.
    pub from: Position,
    /// In the transcript's order.
    pub found: Vec<Found>,
    pub next: Position,
    /// There is more to read now.
    pub more: bool,
}

#[derive(Clone, Debug)]
pub enum Found {
    /// A turn's prompt stands in the transcript.
    Prompt {
        turn: String,
        reference: Box<FinalReference>,
    },
    /// A final reply that is the group's. `named` is [`Group::named`] of its
    /// text, `size` its [`quoted_len`].
    ///
    /// [`Group::named`]: crate::Group::named
    Reply {
        turn: String,
        reference: Box<FinalReference>,
        size: usize,
        named: Vec<No>,
    },
    /// One that also answers a prompt from elsewhere.
    Elsewhere {
        turn: String,
        reference: Box<FinalReference>,
    },
    /// A turn is over: the agent is at rest, or something ended it.
    Over { turn: String, why: Option<Ended> },
    /// The conversation ends here: the agent goes on in this one. The next
    /// position is in it.
    Cleared { key: String, conversation: String },
}

/// What to do. Calls may be made in any order; each is answered by its event
/// or by [`Event::NoAnswer`].
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Write a turn's prompt and start it: `group_turn_start` with its text.
    /// Given once for a turn, ever.
    Start(Box<crate::Start>),
    /// What became of a turn: `group_turn_start` without a text. One its
    /// worker never saw is refused for good.
    Ask {
        no: No,
        turn: String,
    },
    Stop {
        no: No,
        turn: String,
    },
    /// Read on in a member's transcript.
    Read {
        no: No,
        from: Position,
    },
    /// End a membership. Given once: the list of those kept, sent whenever a
    /// link comes up, ends one this did not reach.
    Leave {
        no: No,
    },
    /// Alert a reader to an entry, once in a step. One that comes twice has
    /// the same entry, reader and reason.
    Tell {
        entry: String,
        to: No,
        why: Told,
    },
}

/// What a step answers whoever asked for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Done {
    Yes,
    /// The entry it made or found.
    Entry(String),
    Number(No),
}

/// Why nothing was done.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    /// The message is for nobody.
    Nobody,
    /// It has neither text nor files.
    Empty,
    /// Whoever asks, or whom it is about, is not in the group.
    NotHere,
    /// No such entry, for whoever asks.
    NoEntry,
    /// Too long by this many characters.
    TooLong(usize),
    /// [`crate::PERSON_MINUTE`] messages in a minute.
    TooFast,
    /// [`crate::PERSON_WAITING`] messages wait already.
    TooMany,
    /// The group has as many agents, or people, as it may.
    Full,
    /// It is in the group already.
    Already,
    /// The agent cannot join.
    Cannot(Why),
    /// Nothing of it can be resent, cancelled or let through.
    Nothing,
    /// Its text is not here: send it again under its ID.
    NoText,
    /// An ID, or a file's name, that none is, or too many files.
    Form,
    /// The group cannot be written down as it would be: it stays as it was,
    /// and the same again would do no better.
    Unsaved,
}
