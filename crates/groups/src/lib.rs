//! What the keeper of a group chat decides (docs/dev/plans/groups.md): who is asked what, when, and
//! once. It does no IO of its own: whoever keeps groups, a worker or the coordinator, fills [`Host`].
//!
//! What is said and what happens is a row of the message log first, and only then changes the
//! group's file, by the same way at once and after a crash: every row behind [`Group::taken`] is
//! gone through ([`Group::take`]). The file is saved before anything it says is acted on. The calls
//! to the members follow from it and from what they answered last, so a restart asks again.

mod call;
mod group;
mod keeper;
mod names;
mod prompt;
mod row;

pub use call::{
    Answer, Asking, Call, NoMember, Starts, StopState, TurnEnd, TurnRead, TurnReply, TurnState,
    TurnWait, What,
};
pub use group::{
    Ask, AskState, Cancelled, Group, Member, MemberIs, No, OWNER, Person, PersonIs, Place, Turn,
    TurnIs, Unreadable,
};
pub use keeper::{
    AGENT_ASKS, Joining, JoiningPerson, Keeper, MAX_AGENTS, MAX_PEOPLE, PERSON_ASKS, PERSON_BYTES,
    PERSON_MINUTE, PERSON_WAITING, Refused, Send,
};
pub use names::RESERVED;
pub use row::{Data, Draft, Kind, Row, Source, Was, Who, Words};

/// Something could not be read or written. The host says what, to whom it may.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Failed;

/// What a keeper needs of the process it runs in, for one group.
///
/// Nothing is tried again by itself: the host calls [`Keeper::look`] when a member's listing
/// changed or its computer is back, some time after a call that got no answer, and after any
/// failure of its own, also one that no step returned.
pub trait Host {
    /// Appends a row to the group's log, on the disk when this returns, and gives its number: 1, 2,
    /// 3 and so on. One whose source is there already is that row.
    fn append(&mut self, row: &Draft) -> Result<i64, Failed>;
    fn find(&mut self, source: &Source) -> Result<Option<Row>, Failed>;
    /// The rows behind `after`, up to and with `upto`, in order.
    fn rows(&mut self, after: i64, upto: i64) -> Result<Vec<Row>, Failed>;
    /// Replaces the group's file, whole and on the disk when this returns.
    fn save(&mut self, file: &[u8]) -> Result<(), Failed>;
    /// Makes a call to the member's worker, and returns at once. What came of it goes to
    /// [`Keeper::answered`], once, and [`Answer::Nothing`] when nobody can say.
    fn call(&mut self, call: Call);
    /// The group changed. The rows behind `since` are new to it.
    fn changed(&mut self, group: &Group, since: i64);
    fn now_ms(&self) -> i64;
    /// 16 random lowercase hex digits.
    fn new_id(&mut self) -> String;
    /// A time as a prompt shows it, such as `14:05`.
    fn time(&self, at_ms: i64) -> String;
}
