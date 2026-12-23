//! A group chat's keeper (docs/dev/plans/groups.md): who is asked what, when,
//! and once. It holds one group and decides; it opens no socket or file,
//! starts no thread, reads no clock and draws no random number.
//!
//! [`Keeper::step`] takes one thing that happened. What it says to save is on
//! disk before [`Step::commit`] gives what to do; a step that is not committed
//! never was. A restart is [`Keeper::open`] with what was saved: what was
//! open is asked about again as its members' states are told.
//!
//! A message's text never gets in here. The caller keeps it, gives its size,
//! and reads it by its entry's ID as a prompt is written ([`Start::write`]).

mod act;
mod event;
mod hear;
mod keeper;
mod model;
mod names;
mod prompt;
mod saved;
mod shown;

pub use event::{
    Call, Done, Effect, Event, Found, Inviting, Joining, Now, Position, Read, Refused, Size, State,
    Unread,
};
pub use keeper::{Keeper, New, Step};
pub use model::*;
pub use prompt::{Carried, Reply, Start, Written};
pub use saved::Unreadable;
pub use shown::{AskShown, Changed, Row, Section, Shown, Sign, Stand, Wait, Waits, Word};
