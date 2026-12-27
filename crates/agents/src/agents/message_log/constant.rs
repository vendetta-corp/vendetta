//! The constant check: about once an hour, whether what is here is in the log, in the
//! coordinator's copy, and in the app. What it finds goes to [`super::findings`].
//!
//! The log is compared with each harness's history whenever a chat changes ([`Keeper::check`]);
//! here those found to differ are compared again. The copy is compared by its copier, right after
//! it caught up. Of the app this computer's own chats are asked for alone: a sandbox's or another
//! computer's are theirs to check. What cannot be asked now is passed over, and the daily line's
//! numbers show it.

use super::{
    Keeper, copier,
    findings::{Findings, Kind, STAYS},
};
use crate::agents::history;
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    sync::{Mutex, atomic::AtomicBool},
    time::{Duration, Instant},
};
use vendetta_protocol::{
    conversation_identity,
    reference::conversation_hash,
    services::{APP_CHATS, AppChat},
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

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub(super) fn first(now: Instant) -> Instant {
    now + vendetta_protocol::timer("MESSAGE_LOG_CONSTANT", FIRST)
}

/// Looks once, says what stays, and answers when to look again.
pub(super) fn look(keeper: &mut Keeper, now: Instant) -> Instant {
    let differ = found(|found| {
        let mut differ = found.of(Kind::History);
        differ.append(&mut found.of(Kind::Words));
        differ
    });
    for (key, chat) in &keeper.chats {
        if differ.contains(&chat.id) {
            keeper.checks.entry(key.clone()).or_insert(now);
        }
    }
    copier::compare();
    // Without the app's plugin, or while that starts, there is nothing to compare.
    let _ = app(now);
    say();
    let waits = found(|found| found.waits(now_ms()));
    let next = if waits { STAYS } else { EVERY };
    Instant::now() + next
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
            Ok(()) => found(|found| found.told(said)),
            // The next look tells it.
            Err(error) => eprintln!("Message log check: the owner could not be told: {error:#}"),
        }
    }
    found(|found| found.save());
}

/// Compares the conversations of this computer with its app's chats, both ways.
fn app(now: Instant) -> Result<()> {
    let answer = vendetta_plugins::services::call_as_worker(
        "app",
        APP_CHATS,
        json!({}),
        None,
        Some(ASK),
        &AtomicBool::new(false),
    )?;
    let chats: Vec<AppChat> = serde_json::from_value(answer["chats"].clone())?;
    let client = vendetta_protocol_rt::Client::connect(
        &vendetta_protocol_rt::socket_path()?,
        "message-log",
    )?;
    let agents = client.call_timeout("list_agents", json!({}), ASK)?;
    client.close();
    let agents = agents["agents"].as_array().context("No agents listed")?;
    compare(&chats, agents, now);
    Ok(())
}

/// What `chats` and `agents` lack of each other, of this computer's own.
pub(super) fn compare(chats: &[AppChat], agents: &[Value], now: Instant) {
    let own = |key: &&str| conversation_identity(key).is_some();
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
    let no_chat: BTreeMap<String, bool> = live
        .iter()
        .map(|key| {
            let wrong = !shown.contains(key) && !deleted(key);
            (conversation_hash(key), wrong)
        })
        .collect();
    let loading = chats
        .iter()
        .map(|chat| (chat.topic.clone(), chat.loading))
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
            (chat.topic.clone(), wrong)
        })
        .collect();
    found(|found| {
        found.looked_at_all(Kind::NoChat, &no_chat, now);
        found.looked_at_all(Kind::Loading, &loading, now);
        // A journal that could not be read may have named them.
        if known {
            found.looked_at_all(Kind::NoConversation, &gone, now);
        }
    });
}
