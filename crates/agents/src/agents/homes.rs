//! Which of this worker's chats live at another of the owner's computers, as the coordinator last
//! told it (`coordinator::homes`): a copy in `chat-homes.json`, so that it holds while the
//! coordinator is away too. Such a chat is given nothing and started by nobody here.
//!
//! A worker that just started, or linked again, may have missed that one moved. What waited there
//! before waits on for the coordinator's word, for a minute at most.
//!
//! What moves here is fetched into a folder of its own below `moves`, which goes once the chat
//! lives here, and when it moves here no more: given up, or deleted.

use super::{
    kept::Store,
    message_log::{
        fetch::{self, Place},
        inbox,
    },
};
use anyhow::{Result, bail, ensure};
use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{Condvar, Mutex, MutexGuard},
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
pub(super) fn received(homes: Vec<ChatHome>) {
    match HOMES.replace(&homes) {
        Ok(()) => {
            *awaited() = None;
            sweep_soon();
            told();
        }
        // What it said is not known here after a restart, but is asked for then.
        Err(error) => eprintln!("Coordinator link: saving where the chats live: {error:#}"),
    }
    inbox::changed();
}

vendetta_instance::instance_local! {
    /// How often the coordinator told where the chats live, for whoever waits for that.
    static TOLD: (Mutex<u64>, Condvar) = (Mutex::new(0), Condvar::new());
}

fn told() {
    let (times, changed) = &*TOLD;
    *times.lock().unwrap_or_else(|poison| poison.into_inner()) += 1;
    changed.notify_all();
}

/// Waits until the coordinator says more than it had `seen` times, at most for `rests`; how often it
/// did by now.
pub fn rest(seen: u64, rests: Duration) -> u64 {
    let (times, changed) = &*TOLD;
    let times = times.lock().unwrap_or_else(|poison| poison.into_inner());
    let waited = changed.wait_timeout_while(times, rests, |times| *times == seen);
    *waited.unwrap_or_else(|poison| poison.into_inner()).0
}

/// The conversations that move here now.
pub fn coming() -> Vec<ChatHome> {
    let Some(own) = worker_id() else {
        return Vec::new();
    };
    let homes = HOMES.current();
    let coming = homes.iter().filter(|home| moves_here(home, &own));
    coming.cloned().collect()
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

vendetta_instance::instance_local! {
    /// Held while a folder is taken or removed, by what the coordinator said last.
    static PLACES: Mutex<()> = Mutex::new(());
}

fn places() -> MutexGuard<'static, ()> {
    PLACES.lock().unwrap_or_else(|poison| poison.into_inner())
}

fn below_moves() -> PathBuf {
    vendetta_protocol_rt::state_directory().join("moves")
}

/// What the folder of a conversation is called: its key names more than a file can.
fn folder_of(key: &str) -> String {
    vendetta_message_log::hash(key.as_bytes())
}

fn moves_here(home: &ChatHome, own: &str) -> bool {
    home.state == HomeState::Moving && home.home == own
}

/// Fetches the copy of the conversation `key`, which moves here, and says how whole it is. What came
/// before a break stays for the next time, as long as it moves here.
pub fn fetch(ask: fetch::Ask, key: &str) -> Result<(Place, vendetta_message_log::Whole)> {
    let place = {
        let _places = places();
        let own = worker_id();
        let homes = HOMES.current();
        let moves = homes.iter().any(|home| {
            home.conversation == key && own.as_ref().is_some_and(|own| moves_here(home, own))
        });
        ensure!(
            moves,
            "{CHAT_MOVED}: The chat is not moving to this computer"
        );
        Place::take(&below_moves().join(folder_of(key)))?
    };
    let fetched = fetch::fetch(ask, key, &place);
    match fetched {
        Ok(whole) => Ok((place, whole)),
        Err(error) => {
            // Its folder was not removed while this held it.
            drop(place);
            sweep();
            Err(error)
        }
    }
}

/// Not on the link's thread, which a large folder would hold up.
fn sweep_soon() {
    if below_moves().is_dir() {
        let spawned = vendetta_instance::Builder::new()
            .name("moved chats".into())
            .spawn(sweep);
        if let Err(error) = spawned {
            eprintln!("What was fetched of moved chats stays for now: {error}");
        }
    }
}

/// Removes what was fetched of conversations that move here no more, but for one still being
/// fetched, which the coordinator refuses the rest.
fn sweep() {
    let _places = places();
    let (Some(own), Ok(homes)) = (worker_id(), HOMES.checked()) else {
        return;
    };
    let moving = homes.iter().filter(|home| moves_here(home, &own));
    let moving: HashSet<String> = moving.map(|home| folder_of(&home.conversation)).collect();
    let folders = std::fs::read_dir(below_moves()).into_iter().flatten();
    for folder in folders.flatten() {
        if folder
            .file_name()
            .to_str()
            .is_some_and(|name| moving.contains(name))
        {
            continue;
        }
        if let Ok(place) = Place::take(&folder.path())
            && let Err(error) = place.remove()
        {
            eprintln!("What was fetched of a moved chat is still there: {error:#}");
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::relay::{Event, Kind, Relay};
    use vendetta_protocol::conversation_key;

    const OWN: &str = "00112233aabbccdd";
    const OTHER: &str = "ffeeddccbbaa9988";

    /// A worker of its own that joined a coordinator.
    fn desk(
        name: &str,
    ) -> (
        tempfile::TempDir,
        std::sync::Arc<vendetta_instance::Instance>,
    ) {
        let dir = vendetta_layers_testing::tempdir().unwrap();
        let instance = vendetta_instance::Instance::new(name);
        instance.set_var("XDG_STATE_HOME", dir.path());
        instance.run(|| {
            let folder = vendetta_base::enrollment::directory();
            std::fs::create_dir_all(&folder).unwrap();
            let joined = serde_json::json!({"worker_id": OWN, "token": "none"});
            std::fs::write(folder.join("enrollment.json"), joined.to_string()).unwrap();
        });
        (dir, instance)
    }

    fn key(session: &str) -> String {
        conversation_key("", "fixture", 0, "", session)
    }

    fn home(session: &str, home: &str, state: HomeState, past: &[&str]) -> ChatHome {
        ChatHome {
            conversation: key(session),
            home: home.into(),
            term: 2,
            state,
            past: past.iter().map(|id| (*id).to_owned()).collect(),
        }
    }

    #[test]
    fn only_what_lives_elsewhere_is_held_once_the_coordinator_said_so() {
        let (_dir, instance) = desk("homes-told");
        let _entered = instance.enter();
        started();
        let (before, later) = (0, i64::MAX);
        assert!(holds(&key("stays"), before).is_some());
        // It came after the worker was there: given as it comes.
        assert!(holds(&key("stays"), later).is_none());
        received(vec![
            home("left", OTHER, HomeState::Settled, &[OWN]),
            home("leaves", OTHER, HomeState::Moving, &[OWN]),
            home("comes", OWN, HomeState::Moving, &[OTHER]),
            home("came", OWN, HomeState::Settled, &[OTHER]),
        ]);
        assert!(awaits().is_none());
        for (session, here) in [
            ("stays", true),
            ("came", true),
            ("left", false),
            ("leaves", false),
            ("comes", false),
        ] {
            for at_ms in [before, later] {
                let held = holds(&key(session), at_ms).is_some();
                assert_eq!(held, !here, "{session}");
            }
            assert_eq!(ensure_here(&key(session)).is_ok(), here, "{session}");
        }
        // Linked again it may have missed something; an older coordinator tells nothing.
        linked(true);
        assert!(holds(&key("stays"), before).is_some());
        linked(false);
        assert!(holds(&key("stays"), before).is_none());
        assert!(holds(&key("left"), before).is_some());
    }

    #[test]
    fn a_worker_without_a_coordinator_waits_for_nothing() {
        let (_dir, instance) = desk("homes-alone");
        let _entered = instance.enter();
        std::fs::remove_dir_all(vendetta_base::enrollment::directory()).unwrap();
        started();
        assert!(holds(&key("stays"), 0).is_none() && awaits().is_none());
    }

    #[test]
    fn managers_hear_nothing_from_where_a_member_was() {
        let (dir, instance) = desk("homes-relay");
        let _entered = instance.enter();
        received(vec![home("left", OTHER, HomeState::Settled, &[OWN])]);
        let relay = Relay::start(dir.path().join("no-tmux")).unwrap();
        let ended = |session: &str| Event {
            managers: vec!["m".into()],
            member: key(session),
            process: session.into(),
            title: String::new(),
            provider: "fixture".into(),
            project: String::new(),
            kind: Kind::Finished,
            anchor: String::new(),
            text: "Done.".into(),
            at_ms: 0,
            change: None,
            background: 0,
            hold: false,
            superseded: 0,
            members_left: 0,
            fallback: Some(()),
        };
        // Given back at once: the relay took none.
        assert_eq!(relay.relay(ended("left")), Some(()));
        assert_eq!(relay.relay(ended("stays")), None);
    }
}
