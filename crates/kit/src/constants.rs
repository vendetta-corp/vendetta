//! Words and limits both apps show as they are, from one place.

/// The voice a recording, or a marked send's recordings together, may take
/// before the server says its own limit, in seconds.
pub const VOICE_SECONDS: i64 = 300;
pub use crate::files::{CHANGED_MESSAGE, TRUST_NOTE};
pub use crate::pages::NO_REPLY;
pub use crate::providers::UPDATE_NOTE;
pub use crate::sharing::{ONLY_CONTAINERS, SHARE_SUMMARY};
/// The built-in project's name, which lists show right below the Master.
pub use vendetta_app_wire::CHATS;
