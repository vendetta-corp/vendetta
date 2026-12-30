//! Which of this worker's chats live at another of the owner's computers, as the coordinator last
//! told it (`coordinator::homes`): a copy in `chat-homes.json`, so that it holds while the
//! coordinator is away too. Such a chat is given nothing and started by nobody here.
//!
//! What was told counts from memory: a file that can't be written changes nothing until the next
//! start. One that can't be read then says nothing of any chat, and all wait for the coordinator.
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
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, Condvar, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use vendetta_base::enrollment::worker_id;
use vendetta_protocol::{
    rpc::homes::{CHAT_MOVED, ChatHome, HomeState, note_early},
    worker_identity, worker_key,
};

const WORD: Duration = Duration::from_secs(60);
/// The least sleep of the computer after which that word is awaited again.
const SLEPT_MS: i64 = 30_000;

vendetta_instance::instance_local! {
    static HOMES: Store<Vec<ChatHome>> = Store::new(
        "chat-homes.json",
        "chat-homes.lock",
        "chats that were moved",
    )
    .max_bytes(8 * 1024 * 1024);
}
vendetta_instance::instance_local! {
    /// What the coordinator told since this worker started.
    static TOLD: Mutex<Option<Arc<Vec<ChatHome>>>> = Mutex::new(None);
}

fn told() -> MutexGuard<'static, Option<Arc<Vec<ChatHome>>>> {
    TOLD.lock().unwrap_or_else(|poison| poison.into_inner())
}

/// The chats that were moved, or why that can't be told.
fn known() -> Result<Arc<Vec<ChatHome>>, String> {
    let told = told().clone();
    told.map_or_else(|| HOMES.checked(), Ok)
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
vendetta_instance::instance_local! {
    /// The clock that stands still while the computer sleeps, and the one that does not, as last seen.
    static CLOCKS: Mutex<Option<(Instant, i64)>> = Mutex::new(None);
}

fn awaited() -> MutexGuard<'static, Option<Awaited>> {
    let mut awaited = AWAITED.lock().unwrap_or_else(|poison| poison.into_inner());
    let now = (Instant::now(), chrono::Utc::now().timestamp_millis());
    let mut clocks = CLOCKS.lock().unwrap_or_else(|poison| poison.into_inner());
    // A chat may have moved meanwhile, and the link may not know yet that it is gone.
    if clocks.replace(now).is_some_and(|last| slept(last, now)) {
        *awaited = Some(Awaited::now());
    }
    awaited
}

/// Whether the computer slept between two looks at both clocks.
fn slept(last: (Instant, i64), now: (Instant, i64)) -> bool {
    let awake = i64::try_from((now.0 - last.0).as_millis()).unwrap_or(i64::MAX);
    now.1.saturating_sub(last.1).saturating_sub(awake) >= SLEPT_MS
}

/// The worker starts: it waits from now on, not from its first message on.
pub fn started() {
    drop(awaited());
    if worker_id().is_some()
        && let Err(error) = known()
    {
        eprintln!("Every chat waits for the coordinator to say where it lives: {error}");
    }
}

/// It linked, to a coordinator that `tells` where the chats live, or is too old to.
pub fn linked(tells: bool) {
    *awaited() = tells.then(Awaited::now);
    inbox::changed();
}

/// The coordinator's word, of all chats that this worker has or had.
pub(super) fn received(mut homes: Vec<ChatHome>) {
    if let (Some(own), Ok(before)) = (worker_id(), known()) {
        keep(&mut homes, &before, &own);
    }
    let homes = Arc::new(homes);
    *told() = Some(homes.clone());
    // Keep `Waiting` in memory only: never written to disk so an older worker can still read its
    // file and an older coordinator that forgot a wait does not lock the chat.
    let saved: Vec<ChatHome> = homes
        .iter()
        .filter(|home| home.state != HomeState::Waiting)
        .cloned()
        .collect();
    // What it said is not known here after a restart, but is asked for then.
    if let Err(error) = HOMES.replace(&saved) {
        eprintln!("Coordinator link: saving where the chats live: {error:#}");
    }
    *awaited() = None;
    sweep_soon();
    word_came();
    inbox::changed();
}

vendetta_instance::instance_local! {
    /// How often the coordinator told where the chats live (or an agent changed), plus a wake flag
    /// that interrupts `rest` without advancing [`seen`].
    static CAME: (Mutex<(u64, bool)>, Condvar) = (Mutex::new((0, false)), Condvar::new());
}

fn word_came() {
    let (state, changed) = &*CAME;
    state.lock().unwrap_or_else(|poison| poison.into_inner()).0 += 1;
    changed.notify_all();
}

/// How many times the coordinator has told where the chats live (or an agent changed).
pub fn seen() -> u64 {
    CAME.0.lock().unwrap_or_else(|poison| poison.into_inner()).0
}

/// Wakes the moving-chats loop immediately without advancing [`seen`].
pub fn wake() {
    let (state, changed) = &*CAME;
    state.lock().unwrap_or_else(|poison| poison.into_inner()).1 = true;
    changed.notify_all();
}

/// Waits until the coordinator says more than it had `seen` times or [`wake`] was called, at most
/// for `rests`; returns how often real words came by now.
pub fn rest(seen: u64, rests: Duration) -> u64 {
    let (state, changed) = &*CAME;
    let state = state.lock().unwrap_or_else(|poison| poison.into_inner());
    let mut waited = changed
        .wait_timeout_while(state, rests, |state| state.0 == seen && !state.1)
        .unwrap_or_else(|poison| poison.into_inner())
        .0;
    waited.1 = false;
    waited.0
}

/// The conversations that move here now.
pub fn coming() -> Vec<ChatHome> {
    let Some(own) = worker_id() else {
        return Vec::new();
    };
    let homes = known().unwrap_or_default();
    let coming = homes.iter().filter(|home| moves_here(home, &own));
    coming.cloned().collect()
}

/// The conversations waiting here for their turn or background work to end before moving elsewhere.
pub fn leaving() -> Vec<ChatHome> {
    let Some(own) = worker_id() else {
        return Vec::new();
    };
    let homes = known().unwrap_or_default();
    homes
        .iter()
        .filter(|home| home.state == HomeState::Waiting && home.place() == own)
        .cloned()
        .collect()
}

/// The conversations that left here and do not live anywhere else yet.
pub fn left() -> Vec<ChatHome> {
    let Some(own) = worker_id() else {
        return Vec::new();
    };
    let homes = known().unwrap_or_default();
    let left = |home: &&ChatHome| home.state == HomeState::Moving && home.place() == own;
    homes.iter().filter(left).cloned().collect()
}

/// Wakes the moving-chats loop when an agent's state changed here and at least one chat is
/// waiting to leave.
pub fn agent_changed() {
    if !leaving().is_empty() {
        word_came();
    }
}

/// Keeps `before`'s word that a chat is not here where the coordinator says less: it never forgets a
/// chat that moved, nor goes back a term, unless its own file was lost or is an older one.
fn keep(homes: &mut Vec<ChatHome>, before: &[ChatHome], own: &str) {
    let mut kept = 0;
    let left =
        |home: &&ChatHome| home.state != HomeState::Waiting && home.is_not_at(own) && !home.deleted;
    for home in before.iter().filter(left) {
        let at = (homes.iter()).position(|told| told.conversation == home.conversation);
        match at {
            Some(at) if homes[at].term >= home.term => continue,
            Some(at) => homes[at] = home.clone(),
            None => homes.push(home.clone()),
        }
        kept += 1;
    }
    if kept > 0 {
        eprintln!(
            "Coordinator link: it no longer knows that {kept} chats were moved from here; \
             they stay with the computer they moved to"
        );
    }
}

/// Where the conversation `key`, one of this worker's own, lives, if not here.
pub fn elsewhere(key: &str) -> Option<ChatHome> {
    let own = worker_id()?;
    let homes = known().ok()?;
    let mut homes = homes.iter();
    homes
        .find(|home| home.conversation == key && home.is_not_at(&own))
        .cloned()
}

/// What `key`, as this worker names agents, is of the computer that has its conversation now, as far
/// as this one was told; none where it names that one.
pub fn present(key: &str) -> Option<String> {
    let own = worker_id()?;
    let homes = known().ok()?;
    let conversation = worker_identity(key).map_or(key, |(_, conversation)| conversation);
    let home = homes
        .iter()
        .find(|home| home.conversation == conversation)?;
    let now = match worker_identity(key) {
        Some(_) => home.present(key)?,
        None => home.present(&worker_key(&own, key)?)?,
    };
    let here = worker_identity(&now).filter(|(worker, _)| *worker == own);
    Some(here.map_or_else(|| now.clone(), |(_, key)| key.to_owned()))
}

/// Leaves a chat that another computer has out of this worker's own list, unless each was `named`, and
/// names those here by the keys they had elsewhere too.
pub fn arrange(entries: &mut Vec<Value>, named: bool) {
    let (Some(own), Ok(homes)) = (worker_id(), known()) else {
        return;
    };
    let homes: HashMap<&str, &ChatHome> = homes
        .iter()
        .map(|home| (home.conversation.as_str(), home))
        .collect();
    entries.retain_mut(|entry| {
        let key = entry["conversation_key"].as_str().unwrap_or_default();
        let Some(home) = homes.get(key) else {
            return true;
        };
        if home.place() != own {
            return named;
        }
        note_early(entry, home.earlier());
        true
    });
}

/// Whether this worker can't tell of any chat where it lives, until the coordinator says it.
fn unknown() -> bool {
    worker_id().is_some() && known().is_err()
}

/// Refuses to go on with a conversation here that lives elsewhere, or may.
pub fn ensure_here(key: &str) -> Result<()> {
    ensure!(
        !unknown(),
        "{CHAT_MOVED}: Whether this chat was moved can't be read; the coordinator has to say it"
    );
    match elsewhere(key).map(|home| home.state) {
        None => Ok(()),
        Some(HomeState::Waiting) => {
            bail!("{CHAT_MOVED}: This chat moves to another computer when this turn ends")
        }
        Some(HomeState::Moving) => {
            bail!("{CHAT_MOVED}: This chat is moving to another computer")
        }
        Some(HomeState::Settled) => {
            bail!("{CHAT_MOVED}: This chat goes on on another computer")
        }
    }
}

/// Whether a message for `key` may be saved here: also for one that is waiting or leaving, which
/// waits, and goes along with it, or is given here when it stays after all.
pub fn ensure_takes(key: &str) -> Result<()> {
    let leaves = |home: ChatHome| {
        matches!(home.state, HomeState::Waiting | HomeState::Moving)
            && worker_id().is_some_and(|own| home.place() == own)
    };
    match !unknown() && elsewhere(key).is_some_and(leaves) {
        true => Ok(()),
        false => ensure_here(key),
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
        let homes = known().unwrap_or_default();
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
    let (Some(own), Ok(homes)) = (worker_id(), known()) else {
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
    // First: once the word came, what it said is known below.
    let left = awaits();
    let since_ms = awaited().as_ref().map(|awaited| awaited.since_ms);
    // It is looked at again as soon as the coordinator says more.
    if unknown() || elsewhere(key).is_some() {
        return Some(WORD);
    }
    left.filter(|_| since_ms.is_some_and(|since| at_ms < since))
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
            deleted: false,
            now: false,
            for_manager: false,
            conversation: key(session),
            home: home.into(),
            term: 2,
            state,
            past: past.iter().map(|id| (*id).to_owned()).collect(),
        }
    }

    #[test]
    fn the_word_is_awaited_again_after_a_sleep_alone() {
        let last = (Instant::now(), 1_000_000);
        let after = |awake: u64, passed: i64| {
            slept(
                last,
                (last.0 + Duration::from_secs(awake), last.1 + passed * 1000),
            )
        };
        assert!(after(1, 60) && after(3600, 3700));
        assert!(!after(3600, 3600) && !after(1, 20) && !after(10, -500));
        *awaited() = None;
        *CLOCKS.lock().unwrap() = Some((Instant::now(), last.1));
        assert!(awaited().is_some());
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

    fn state(file: &str) -> PathBuf {
        vendetta_protocol_rt::state_directory().join(file)
    }

    #[test]
    fn a_file_that_cannot_be_read_never_says_that_none_moved() {
        let (_dir, instance) = desk("homes-damaged");
        let _entered = instance.enter();
        std::fs::create_dir_all(state("")).unwrap();
        std::fs::write(state("chat-homes.json"), "[{").unwrap();
        started();
        linked(false);
        // Nobody will say it, so not one is known to be here.
        assert!(holds(&key("stays"), i64::MAX).is_some());
        assert!(ensure_here(&key("stays")).is_err());
        for term in [2, 3] {
            let mut left = home("left", OTHER, HomeState::Settled, &[OWN]);
            left.term = term;
            received(vec![left.clone()]);
            assert_eq!(elsewhere(&key("left")), Some(left.clone()));
            assert!(ensure_here(&key("stays")).is_ok());
            assert_eq!(*HOMES.checked().unwrap(), [left], "it is whole again");
        }
    }

    #[test]
    fn what_was_told_holds_though_it_cannot_be_saved() {
        let (_dir, instance) = desk("homes-unsaved");
        let _entered = instance.enter();
        // Nothing can be put in a folder's place.
        std::fs::create_dir_all(state("chat-homes.json").join("full")).unwrap();
        started();
        for _ in 0..2 {
            received(vec![home("left", OTHER, HomeState::Settled, &[OWN])]);
            assert!(HOMES.checked().is_err());
            assert!(elsewhere(&key("left")).is_some());
            assert!(holds(&key("left"), i64::MAX).is_some());
            assert!(ensure_here(&key("stays")).is_ok() && awaits().is_none());
        }
    }

    #[test]
    fn a_coordinator_that_forgot_a_move_brings_no_chat_back() {
        let (_dir, instance) = desk("homes-forgot");
        let _entered = instance.enter();
        let term = |term, home: ChatHome| ChatHome { term, ..home };
        let left = term(4, home("left", OTHER, HomeState::Settled, &[OWN]));
        let came = term(4, home("came", OWN, HomeState::Settled, &[OTHER]));
        received(vec![left.clone(), came.clone()]);
        let here = |session: &str| ensure_here(&key(session)).is_ok();
        for older in [
            vec![],
            vec![term(3, home("left", OWN, HomeState::Settled, &[OTHER]))],
        ] {
            received(older);
            assert_eq!(elsewhere(&key("left")), Some(left.clone()));
            // Only that it is not here stays.
            assert!(here("came"));
            // Also after a restart, from the file.
            *told() = None;
            assert_eq!(elsewhere(&key("left")), Some(left.clone()));
        }
        // The same term, or a later one, is the coordinator's word again.
        let moving = term(4, home("left", OTHER, HomeState::Moving, &[OWN]));
        received(vec![moving.clone()]);
        assert_eq!(elsewhere(&key("left")), Some(moving));
        received(vec![term(
            5,
            home("left", OWN, HomeState::Settled, &[OTHER]),
        )]);
        assert!(here("left"));
    }

    #[test]
    fn waiting_moves_stay_in_memory_only() {
        let (_dir, instance) = desk("homes-waiting-memory");
        let _entered = instance.enter();
        let wait = home("wait", OTHER, HomeState::Waiting, &[OWN]);
        let left = home("left", OTHER, HomeState::Settled, &[OWN]);
        received(vec![wait.clone(), left.clone()]);
        assert_eq!(elsewhere(&key("wait")), Some(wait));
        // Disk file omits `Waiting` so an older worker can always read it.
        assert_eq!(*HOMES.checked().unwrap(), std::slice::from_ref(&left));
        // An older coordinator that forgot `Waiting` does not lock the chat via `keep()`.
        received(vec![left.clone()]);
        assert_eq!(elsewhere(&key("wait")), None);
        assert!(ensure_here(&key("wait")).is_ok());
        // After a worker restart (memory cleared), `Waiting` is gone until told again.
        received(vec![
            home("wait", OTHER, HomeState::Waiting, &[OWN]),
            left.clone(),
        ]);
        *told() = None;
        assert_eq!(elsewhere(&key("wait")), None);
        assert_eq!(elsewhere(&key("left")), Some(left));
    }

    #[test]
    fn wake_interrupts_rest_without_advancing_seen() {
        let (_dir, instance) = desk("homes-wake-flag");
        let _entered = instance.enter();
        let before = seen();
        wake();
        assert_eq!(seen(), before);
        assert_eq!(rest(before, Duration::from_secs(5)), before);
        assert_eq!(seen(), before);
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
