//! What the log holds and says: chats, rows, changes, and errors. `Debug` and `Display` give ids,
//! counts and sizes, never what somebody wrote.

use serde::{Deserialize, Serialize};
use std::fmt;

/// Names an enum's values as they are stored.
macro_rules! named {
    ($(#[$doc:meta])* $name:ident { $($(#[$of:meta])* $value:ident = $text:literal,)* }) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum $name { $($(#[$of])* $value,)* }

        impl $name {
            pub const ALL: &[Self] = &[$(Self::$value,)*];

            pub fn as_str(self) -> &'static str {
                match self { $(Self::$value => $text,)* }
            }

            pub fn parse(text: &str) -> Option<Self> {
                match text { $($text => Some(Self::$value),)* _ => None }
            }
        }

        impl Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, to: S) -> std::result::Result<S::Ok, S::Error> {
                to.serialize_str(self.as_str())
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(from: D) -> std::result::Result<Self, D::Error> {
                let text = String::deserialize(from)?;
                Self::parse(&text).ok_or_else(|| serde::de::Error::custom("not one of the log's"))
            }
        }
    };
}

named! {
    /// What a row is.
    Kind {
        Message = "message",
        Reply = "reply",
        Thinking = "thinking",
        Tool = "tool",
        Question = "question",
        Approval = "approval",
        Answer = "answer",
        File = "file",
        Notice = "notice",
        Place = "place",
    }
}

named! {
    /// How far a message to the agent has come.
    State {
        /// Accepted, and not given to the agent yet.
        Waiting = "waiting",
        /// Handed to the harness, which has not stored it yet.
        Given = "given",
        /// In the harness's own session: the agent has it.
        Read = "read",
        Cancelled = "cancelled",
        Refused = "refused",
        /// Handed over, and nobody can say what became of it. Never sent again.
        MayHaveArrived = "may_have_arrived",
    }
}

impl State {
    /// Whether a message in this state has a place in the chat, and is no longer drawn below it.
    pub fn numbered(self) -> bool {
        !matches!(self, Self::Waiting | Self::Given)
    }

    /// Whether [`crate::Log::settle`] may go from here to `next`. Whoever cancels a given message
    /// has the harness's word that it withdrew it; without that it may have arrived. `Read` comes from the session
    /// alone ([`crate::Log::append`]), and from any state: the harness has the last word.
    pub(crate) fn may_become(self, next: Self) -> bool {
        use State::*;
        match self {
            Waiting => matches!(next, Waiting | Given | Cancelled | Refused),
            Given => matches!(next, Waiting | Cancelled | Refused | MayHaveArrived),
            Read | Cancelled | Refused | MayHaveArrived => false,
        }
    }
}

/// One chat, as its home last described it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chat {
    /// Random, naming no computer: it stays when the chat moves.
    pub id: String,
    /// The computer that writes it, and the how-manieth home that is.
    pub home: String,
    pub term: i64,
    pub harness: String,
    /// The harness's own id of the conversation.
    pub conversation: Option<String>,
    pub project: Option<String>,
    pub title: Option<String>,
    pub created_ms: i64,
    /// The owner has read up to this number.
    pub read_n: i64,
    pub muted: bool,
    /// The chat this one parted from.
    pub moved_from: Option<String>,
}

impl fmt::Debug for Chat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Chat")
            .field("id", &self.id)
            .field("term", &self.term)
            .field("harness", &self.harness)
            .field("read_n", &self.read_n)
            .finish_non_exhaustive()
    }
}

/// The harness's own name of a row: the id of what it stored, and which part of that. A row the
/// home writes itself names itself too, so that writing it twice adds nothing.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Source {
    pub id: String,
    pub part: i64,
}

/// A stored picture, voice note or document.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct File {
    /// SHA-256, in hex.
    pub hash: String,
    pub size: i64,
    pub media_type: String,
}

/// A file to store with a row.
#[derive(Clone)]
pub struct NewFile {
    pub bytes: Vec<u8>,
    pub media_type: String,
}

/// What a row says, whoever writes it.
#[derive(Clone, Default)]
pub struct Content {
    pub sender: Option<String>,
    pub at_ms: i64,
    /// The key of the row it replies to or answers.
    pub about: Option<i64>,
    pub text: String,
    /// What else its kind needs, as JSON. The log does not look into it.
    pub data: Option<String>,
    pub files: Vec<NewFile>,
}

/// A message to the agent, as a device sent it.
#[derive(Clone)]
pub struct Message {
    /// Made by the device when Send was pressed: the same one again adds nothing.
    pub request: String,
    /// Why it waits.
    pub why: Option<String>,
    pub content: Content,
}

/// A row read from the harness's session, or written by the home itself.
#[derive(Clone)]
pub struct Entry {
    pub source: Source,
    pub kind: Kind,
    /// The accepted message this is, when it is one: that row takes this place, and keeps its own
    /// words.
    pub request: Option<String>,
    pub content: Content,
}

/// How far a session file was read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReadTo {
    pub offset: i64,
    /// What its reader knows the file by before `offset`. The log does not look into it.
    pub mark: i64,
}

/// One row, whole, as it is now.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Row {
    pub chat: String,
    /// Its name within the chat, from the moment it is stored.
    pub key: i64,
    /// Its place in the chat: 1, 2, 3 without holes, given once and never changed. None while a
    /// message waits; those are drawn below, by key.
    pub n: Option<i64>,
    pub rev: i64,
    pub kind: Kind,
    /// Messages have one, other rows none.
    pub state: Option<State>,
    pub why: Option<String>,
    pub sender: Option<String>,
    pub at_ms: i64,
    pub about: Option<i64>,
    pub source: Option<Source>,
    pub request: Option<String>,
    /// What it said was deleted; the empty row keeps its place.
    pub erased: bool,
    pub text: String,
    pub data: Option<String>,
    pub files: Vec<File>,
}

impl fmt::Debug for Row {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Row")
            .field("chat", &self.chat)
            .field("key", &self.key)
            .field("n", &self.n)
            .field("rev", &self.rev)
            .field("kind", &self.kind)
            .field("state", &self.state)
            .field("source", &self.source)
            .field("request", &self.request)
            .field("erased", &self.erased)
            .field("text_bytes", &self.text.len())
            .field("files", &self.files.len())
            .finish_non_exhaustive()
    }
}

/// A place in a log's changes: the newest one, and the opening of the database that had it. Both
/// tell a log apart from an older copy of it that went on by itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Position {
    pub epoch: String,
    pub rev: i64,
    /// The newest change when this was read. A follower on its way to that has passed over what
    /// changed again meanwhile, so only a log that came as far still holds all it lacks.
    pub seen: i64,
    /// The openings before that one, the latest first, each with the newest change before the next
    /// began: how a copy that is only behind is told from one of another log.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub before: Vec<(String, i64)>,
}

/// A chat in the list, with its newest row's place and time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kept {
    pub chat: Chat,
    pub n: i64,
    /// When its newest row was said, or it was made.
    pub at_ms: i64,
}

/// What a reader who stood at a position is told.
#[derive(Clone, Debug)]
pub enum News {
    After(After),
    /// This copy has not come as far: keep what is there, and ask again when it has more.
    Behind,
    /// The position is not one of this log, or too long ago: read anew.
    Anew,
}

/// What changed after a position, of the chats a reader has open whole and of the others in short.
#[derive(Clone, Debug)]
pub struct After {
    pub rows: Vec<Row>,
    /// Every chat described anew or with new rows.
    pub chats: Vec<Kept>,
    /// The deleted chats.
    pub gone: Vec<Gone>,
    pub at: Position,
    pub more: bool,
}

/// Rows of a chat, oldest first.
#[derive(Clone, Debug)]
pub struct Page {
    pub rows: Vec<Row>,
    /// Messages without a place yet, in the order sent. On the newest page only.
    pub waiting: Vec<Row>,
    /// Whether there are older rows.
    pub more: bool,
    /// Follow from here to stay up to date.
    pub at: Position,
}

/// A deleted chat, by its ids alone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gone {
    pub rev: i64,
    pub chat: String,
    pub harness: Option<String>,
    pub conversation: Option<String>,
}

/// One thing that is new or different, whole, as it is now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    Chat {
        rev: i64,
        chat: Chat,
    },
    Row(Row),
    /// The chat was deleted: drop all of it, and never take it back.
    Gone(Gone),
}

impl Change {
    pub fn rev(&self) -> i64 {
        match self {
            Self::Chat { rev, .. } => *rev,
            Self::Row(row) => row.rev,
            Self::Gone(gone) => gone.rev,
        }
    }
}

/// What changed after a position, in order.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Changes {
    /// The position asked after.
    pub from: Option<Position>,
    /// The chats of the rows in it, as they are now, with their change numbers: one described
    /// again since comes later among the changes than its rows.
    pub chats: Vec<(i64, Chat)>,
    pub changes: Vec<Change>,
    /// Ask after this next. Keep it together with the changes.
    pub to: Position,
    pub more: bool,
}

impl Changes {
    /// Leaves out what is of `harness`. The places stay, so whoever takes them goes on as with all.
    pub fn leave_out(&mut self, harness: &str) {
        let mut out = std::collections::BTreeSet::new();
        self.chats.retain(|(_, chat)| {
            let stays = chat.harness != harness;
            if !stays {
                out.insert(chat.id.clone());
            }
            stays
        });
        self.changes.retain(|change| match change {
            Change::Chat { chat, .. } => chat.harness != harness,
            Change::Row(row) => !out.contains(&row.chat),
            Change::Gone(gone) => gone.harness.as_deref() != Some(harness),
        });
    }
}

#[derive(Debug)]
pub enum Error {
    /// No such chat here.
    NoChat,
    /// The chat was deleted, for good.
    Gone,
    /// No such row, or it is not a message.
    NoRow,
    /// The message is past what was asked: it is in this state.
    Settled(State),
    /// The session's row and the accepted message each belong to another already.
    Tied,
    /// Too little room. Nothing was written.
    DiskFull,
    /// Another process has the log open.
    InUse,
    /// The database is damaged.
    Damaged,
    /// The database was made by a later Vendetta, with this format.
    Newer(i64),
    /// The position is not one of this log, which stands here: what was copied is to be replaced.
    Elsewhere(Position),
    /// The changes do not follow on what this copy has: ask where it stands.
    NotNext,
    Sql(rusqlite::Error),
    Io(std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoChat => write!(f, "the message log has no such chat"),
            Self::Gone => write!(f, "the chat was deleted"),
            Self::NoRow => write!(f, "the message log has no such message"),
            Self::Settled(state) => write!(f, "the message is already: {}", state.as_str()),
            Self::Tied => write!(f, "the message belongs to another row of the session"),
            Self::DiskFull => write!(f, "the disk is full"),
            Self::InUse => write!(f, "another process has the message log open"),
            Self::Damaged => write!(f, "the message log is damaged"),
            Self::Newer(format) => {
                write!(f, "a later Vendetta made the message log (format {format})")
            }
            Self::NotNext => write!(f, "the changes do not follow on what the copy has"),
            Self::Elsewhere(at) => write!(f, "not a position of this log, at {}", at.rev),
            Self::Sql(error) => write!(f, "message log: {error}"),
            Self::Io(error) => write!(f, "message log: {error}"),
        }
    }
}

impl std::error::Error for Error {}

impl Error {
    /// Whether what was written of one chat is the cause: the log itself, and every other chat, is
    /// well.
    pub fn is_of_a_chat(&self) -> bool {
        match self {
            Self::NoRow | Self::Settled(_) | Self::Tied => true,
            Self::Sql(error) => {
                error.sqlite_error_code() == Some(rusqlite::ErrorCode::ConstraintViolation)
            }
            _ => false,
        }
    }

    /// Whether a full disk can be the cause. SQLite says so only of writes: a log it cannot make,
    /// lengthen or cut is another error, by file system.
    pub(crate) fn may_be_full(&self) -> bool {
        use rusqlite::ErrorCode::{CannotOpen, SystemIoFailure};
        match self {
            Self::DiskFull | Self::Io(_) => true,
            Self::Sql(error) => {
                matches!(
                    error.sqlite_error_code(),
                    Some(CannotOpen | SystemIoFailure)
                )
            }
            _ => false,
        }
    }
}

impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        use rusqlite::ErrorCode::*;
        match error.sqlite_error_code() {
            Some(DiskFull) => Self::DiskFull,
            Some(DatabaseBusy | DatabaseLocked) => Self::InUse,
            Some(DatabaseCorrupt | NotADatabase) => Self::Damaged,
            _ => Self::Sql(error),
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        match error.kind() {
            std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded => Self::DiskFull,
            _ => Self::Io(error),
        }
    }
}

/// How the row a given message was read as is known ([`Log::join`](crate::Log::join)).
#[derive(Clone, Copy, Debug)]
pub enum Read<'a> {
    /// The harness names it.
    As(&'a Source),
    /// By its words alone, among what was said from this time on: the same words may have been typed
    /// before it was given.
    Since(i64),
}
