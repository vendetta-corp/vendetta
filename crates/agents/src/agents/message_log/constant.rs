//! The constant check: about once an hour, whether what is here is in the log, in the
//! coordinator's copy, and in the app. What it finds goes to [`super::findings`].
//!
//! The log is compared with each harness's history whenever a chat changes ([`Keeper::check`]);
//! here those found to differ, or not compared then, have their turn again. The copy is compared by
//! its copier, right after it caught up. Of the app this computer's own chats alone are found
//! wrong: a sandbox's or another computer's are theirs to check. What cannot be asked now is passed
//! over, and the daily line says so.

use super::{
    Keeper, copier,
    findings::{Findings, Kind, Look, STAYS},
    stamp,
};
use crate::agents::{harness_link, history};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    sync::{Mutex, atomic::AtomicBool},
    time::{Duration, Instant},
};
use vendetta_protocol::{
    conversation_identity, conversation_key,
    reference::conversation_hash,
    rpc::group_chats::HARNESS as GROUP,
    services::{APP_CHATS, AppChat, AppHistory},
};

/// After the start, when the chats are read in and the app has its histories.
const FIRST: Duration = Duration::from_secs(10 * 60);
const EVERY: Duration = Duration::from_secs(60 * 60);
const ASK: Duration = Duration::from_secs(10);

vendetta_instance::instance_local! {
    static FOUND: Mutex<Option<Findings>> = const { Mutex::new(None) };
}

/// Works on what was found, which outlives a log opened again.
pub(super) fn found<T>(work: impl FnOnce(&mut Findings) -> T) -> T {
    let mut found = FOUND.lock().unwrap_or_else(|poison| poison.into_inner());
    work(found.get_or_insert_with(|| {
        // A person's worker has nobody to tell: its log alone says it.
        let tells = vendetta_instance::var_os(vendetta_protocol::PERSON_ENV).is_none();
        Findings::open(super::directory().join("check.json"), now_ms(), tells)
    }))
}

pub(super) fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub(super) fn first(now: Instant) -> Instant {
    now + vendetta_protocol::timer("MESSAGE_LOG_CONSTANT", FIRST)
}

/// Looks once, says what stays, and answers when to look again.
pub(super) fn look(keeper: &mut Keeper, now: Instant) -> Instant {
    let not_kept = not_kept(keeper);
    let again = found(|found| {
        found.only_chats(&keeper.chats.values().map(|chat| chat.id.as_str()).collect());
        found.looked_at_all(Kind::NotKept, &not_kept, now);
        let mut again = found.of(Kind::History);
        again.append(&mut found.of(Kind::Words));
        again.append(&mut found.missed_of(Kind::History));
        again
    });
    for (key, chat) in &keeper.chats {
        if again.contains(&chat.id) {
            keeper.checks.entry(key.clone()).or_insert(now);
        }
    }
    copier::compare(now);
    // Without the app's plugin, or while that starts, the daily line says it was not compared.
    let _ = app(now);
    say();
    let waits = found(|found| found.waits(now_ms(), now));
    let next = if waits { STAYS } else { EVERY };
    Instant::now() + next
}

/// The listed conversations without a chat in the log whose transcript is there. Not a sandbox's:
/// what is copied out of it may be of any form.
fn not_kept(keeper: &Keeper) -> BTreeMap<String, Look> {
    let without = (keeper.targets.iter())
        .filter(|(key, _)| !keeper.chats.contains_key(*key) && !super::is_sandboxes(key));
    let mut found = BTreeMap::new();
    for (key, target) in without {
        let Some(there) = target.path.as_deref().and_then(stamp) else {
            continue;
        };
        // One deleted here stays out, though its transcript is there.
        let look = match keeper.log().was_deleted(&key.0, &key.1) {
            Ok(true) if !target.live => continue,
            Err(_) => Look::Unknown,
            // To be read yet, or its harness's plugin is not running.
            Ok(_) if keeper.queue.contains(key) || harness_link::link(&key.0).is_err() => {
                Look::Unknown
            }
            // Read to its end, it is not this conversation's: its harness says so.
            Ok(_) => Look::from(keeper.read.get(key) != Some(&there)),
        };
        found.insert(hash(key), look);
    }
    found
}

/// A conversation's name where it has no chat.
pub(super) fn hash((harness, session): &super::Key) -> String {
    conversation_hash(&conversation_key("", harness, 0, "", session))
}

fn say() {
    let said = found(|found| found.say(now_ms()));
    for line in &said.lines {
        eprintln!("{line}");
    }
    if let Some(alert) = &said.alert {
        let name = vendetta_protocol_rt::programs::host_name();
        let text = format!(
            "Chats on {name} may not be whole everywhere. For over 30 minutes: {alert}. \
             {name}'s worker log names them."
        );
        match super::alert(&text) {
            Ok(()) => found(|found| found.told(said, now_ms())),
            // The next look tells it.
            Err(error) => eprintln!("Message log check: the owner could not be told: {error:#}"),
        }
    }
    found(|found| found.save());
}

/// The chats this computer's app lists that have a conversation, whatever their age.
pub fn app_chats() -> Result<Vec<AppChat>> {
    let answer = vendetta_plugins::services::call_as_worker(
        "app",
        APP_CHATS,
        json!({}),
        None,
        Some(ASK),
        &AtomicBool::new(false),
    )?;
    Ok(serde_json::from_value(answer["chats"].clone())?)
}

/// Compares the conversations of this computer with its app's chats, both ways.
fn app(now: Instant) -> Result<()> {
    let chats = app_chats()?;
    let client = vendetta_protocol_rt::Client::connect(
        &vendetta_protocol_rt::socket_path()?,
        "message-log",
    )?;
    let agents = client.call_timeout("list_agents", json!({}), ASK)?;
    client.close();
    let agents = agents["agents"].as_array().context("No agents listed")?;
    compare(&chats, agents, now);
    found(|found| found.app_compared(now_ms()));
    Ok(())
}

/// What `chats` and `agents` lack of each other, of this computer's own.
pub(super) fn compare(chats: &[AppChat], agents: &[Value], now: Instant) {
    // Of all computers: the app reads them in one row.
    let waiting: BTreeSet<String> = (chats.iter())
        .filter(|chat| chat.history == AppHistory::Waits)
        .map(|chat| chat.topic.clone())
        .collect();
    let waited = found(|found| std::mem::replace(&mut found.waited, waiting.clone()));
    let row_moves = !waited.is_subset(&waiting);
    // Nor a group, which is no agent's.
    let own = |key: &&str| conversation_identity(key).is_some_and(|(harness, _)| harness != GROUP);
    let chats: Vec<&AppChat> = chats
        .iter()
        .filter(|chat| own(&chat.conversation_key.as_str()))
        .collect();
    let shown: HashSet<&str> = chats
        .iter()
        .map(|chat| chat.conversation_key.as_str())
        .collect();
    let live: HashSet<&str> = agents
        .iter()
        .filter_map(|agent| agent["conversation_key"].as_str())
        .filter(own)
        .collect();
    let deleted = |key: &str| {
        conversation_identity(key).is_none_or(|(harness, session)| {
            history::conversation_deleted(harness, session).unwrap_or(true)
        })
    };
    let no_chat: BTreeMap<String, Look> = live
        .iter()
        .map(|key| {
            let wrong = !shown.contains(key) && !deleted(key);
            (conversation_hash(key), Look::from(wrong))
        })
        .collect();
    // The app cannot read those of a harness whose plugin is switched off or not running.
    let mut served: BTreeMap<&str, bool> = BTreeMap::new();
    let mut is_served = |key| {
        conversation_identity(key).is_some_and(|(harness, _)| {
            *(served.entry(harness)).or_insert_with(|| harness_link::link(harness).is_ok())
        })
    };
    let loading = chats
        .iter()
        .map(|chat| {
            let look = match chat.history {
                AppHistory::Shown => Look::Right,
                _ if !is_served(&chat.conversation_key) => Look::Unknown,
                AppHistory::Lacks => Look::Wrong,
                // It has its turn, as long as any of those that waited had it.
                AppHistory::Waits if row_moves || !waited.contains(&chat.topic) => Look::Unknown,
                AppHistory::Waits => Look::Wrong,
            };
            (chat.topic.clone(), look)
        })
        .collect();
    let ended: Vec<&str> = shown.difference(&live).copied().collect();
    let unread = history::unread();
    let recorded: HashSet<String> = history::recorded_of(&ended).into_iter().collect();
    let known = history::unread() == unread;
    let gone = chats
        .iter()
        .map(|chat| {
            let key = chat.conversation_key.as_str();
            let wrong = !live.contains(key) && !recorded.contains(key);
            // A journal that could not be read may have named it.
            let look = match wrong && !known {
                true => Look::Unknown,
                false => Look::from(wrong),
            };
            (chat.topic.clone(), look)
        })
        .collect();
    found(|found| {
        found.looked_at_all(Kind::NoChat, &no_chat, now);
        found.looked_at_all(Kind::Loading, &loading, now);
        found.looked_at_all(Kind::NoConversation, &gone, now);
    });
}
