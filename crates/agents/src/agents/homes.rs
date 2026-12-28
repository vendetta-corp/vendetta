//! Which of this worker's chats live at another of the owner's computers, as the coordinator last
//! told it (`coordinator::homes`): a copy in `chat-homes.json`, so that it holds while the
//! coordinator is away too. Such a chat is given nothing and started by nobody here.
//!
//! A worker that just started, or linked again, may have missed that one moved. What waited there
//! before waits on for the coordinator's word, for a minute at most.

use super::{kept::Store, message_log::inbox};
use anyhow::{Result, bail};
use std::{
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant},
};
use vendetta_base::enrollment::worker_id;
use vendetta_protocol::rpc::homes::{CHAT_MOVED, ChatHome, HomeState};

const WORD: Duration = Duration::from_secs(60);

vendetta_instance::instance_local! {
    static HOMES: Store<Vec<ChatHome>> = Store::new(
        "chat-homes.json",
        "chat-homes.lock",
        "chats that were moved",
    );
}

/// Since when the coordinator's word is awaited; none once it came, or none will.
struct Awaited {
    since: Instant,
    since_ms: i64,
}

impl Awaited {
    fn now() -> Self {
        Self {
            since: Instant::now(),
            since_ms: chrono::Utc::now().timestamp_millis(),
        }
    }
}

vendetta_instance::instance_local! {
    static AWAITED: Mutex<Option<Awaited>> = Mutex::new(Some(Awaited::now()));
}

fn awaited() -> MutexGuard<'static, Option<Awaited>> {
    AWAITED.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// The worker starts: it waits from now on, not from its first message on.
pub fn started() {
    drop(awaited());
}

/// It linked, to a coordinator that `tells` where the chats live, or is too old to.
pub fn linked(tells: bool) {
    *awaited() = tells.then(Awaited::now);
    inbox::changed();
}

/// The coordinator's word, of all chats that this worker has or had.
pub(super) fn received(told: Vec<ChatHome>) {
    match HOMES.replace(&told) {
        Ok(()) => *awaited() = None,
        // What it said is not known here after a restart, but is asked for then.
        Err(error) => eprintln!("Coordinator link: saving where the chats live: {error:#}"),
    }
    inbox::changed();
}

/// Where the conversation `key`, one of this worker's own, lives, if not here.
pub fn elsewhere(key: &str) -> Option<ChatHome> {
    let own = worker_id()?;
    let homes = HOMES.current();
    let mut homes = homes.iter();
    homes
        .find(|home| home.conversation == key && home.is_not_at(&own))
        .cloned()
}

/// Refuses to go on with a conversation here that lives elsewhere.
pub fn ensure_here(key: &str) -> Result<()> {
    match elsewhere(key).map(|home| home.state) {
        None => Ok(()),
        Some(HomeState::Moving) => {
            bail!("{CHAT_MOVED}: This chat is moving to another computer")
        }
        Some(HomeState::Settled) => {
            bail!("{CHAT_MOVED}: This chat goes on on another computer")
        }
    }
}

/// How long the coordinator's word is still awaited.
pub fn awaits() -> Option<Duration> {
    let word = vendetta_protocol::deadline("CHAT_HOMES_WORD", WORD);
    let mut awaited = awaited();
    let left = word.saturating_sub(awaited.as_ref()?.since.elapsed());
    if left.is_zero() || worker_id().is_none() {
        *awaited = None;
        return None;
    }
    Some(left)
}

/// How long a message for `key` that came at `at_ms` still waits, whatever its agent does.
pub fn holds(key: &str, at_ms: i64) -> Option<Duration> {
    // It is looked at again as soon as the coordinator says more.
    if elsewhere(key).is_some() {
        return Some(WORD);
    }
    let left = awaits()?;
    (at_ms < awaited().as_ref()?.since_ms).then_some(left)
}
