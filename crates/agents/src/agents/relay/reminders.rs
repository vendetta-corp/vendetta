//! Manager reminders, idle-waiting members, `[teams]` timing configuration,
//! and action settling.

use super::{Event, Kind, stands_still};
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{
        Mutex,
        atomic::{AtomicI64, Ordering},
    },
};
use vendetta_base::settings::teams::{Settings, remind_after_ms};

pub(super) const DEFAULT_REMIND_MS: i64 = 15 * 60_000;
vendetta_instance::instance_local! {
    pub(super) static REMIND_AFTER_MS: AtomicI64 = AtomicI64::new(DEFAULT_REMIND_MS);
}
vendetta_instance::instance_local! {
    static HOLD_MS: AtomicI64 = AtomicI64::new(30 * 60_000);
}

/// How long a turn that ended with background work running is held; 0: never.
pub fn hold_ms() -> i64 {
    HOLD_MS.load(Ordering::Relaxed)
}

/// Applies `[teams]` at start and on each config reload.
pub fn configure(settings: &Settings) {
    if let Ok(ms) = remind_after_ms(&settings.remind_after) {
        REMIND_AFTER_MS.store(ms, Ordering::Relaxed);
    }
    if let Ok(ms) = remind_after_ms(&settings.hold_background) {
        HOLD_MS.store(ms, Ordering::Relaxed);
    }
    if let Ok(ms) = remind_after_ms(&settings.idle_after) {
        crate::agents::idle_members::configure(ms);
    }
}

/// A member's event a manager was told of in a team update, waiting for it to
/// act: reminded once, the period in force ([`remind_ms`]) after `told_ms`, unless
/// it acts first.
struct Reminder {
    manager: String,
    event: Event<()>,
    told_ms: i64,
}

vendetta_instance::instance_local! {
    static REMINDERS: Mutex<Vec<Reminder>> = Mutex::new(Vec::new());
}
vendetta_instance::instance_local! {
    /// Members' events each manager was told of and has not acted on since, as
    /// `(manager, event)`, whether or not reminders are on: later team updates
    /// list them while the member stays idle.
    pub(super) static WAITING: Mutex<Vec<(String, Event<()>)>> = Mutex::new(Vec::new());
}
/// The most reminders kept; the oldest go first.
const REMINDERS_MAX: usize = 1024;

fn reminders<R>(change: impl FnOnce(&mut Vec<Reminder>) -> R) -> R {
    change(
        &mut REMINDERS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()),
    )
}

/// Waits for `manager` to act on the members whose events it was told of
/// at `told_ms`: their finished turns, questions, and errors, a newer one replacing an
/// older one of the same member.
pub(super) fn arm(manager: &str, events: &[Event<()>], told_ms: i64) {
    {
        let mut waiting = WAITING
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for event in events
            .iter()
            .filter(|event| matches!(event.kind, Kind::Finished | Kind::Question | Kind::Error))
        {
            waiting.retain(|(m, told)| !(m == manager && told.member == event.member));
            waiting.push((manager.to_owned(), event.later()));
        }
        let excess = waiting.len().saturating_sub(REMINDERS_MAX);
        waiting.drain(..excess);
    }
    reminders(|list| {
        for event in events
            .iter()
            .filter(|event| matches!(event.kind, Kind::Finished | Kind::Question | Kind::Error))
        {
            list.retain(|reminder| {
                !(reminder.manager == manager && reminder.event.member == event.member)
            });
            list.push(Reminder {
                manager: manager.to_owned(),
                event: event.later(),
                told_ms,
            });
        }
        let excess = list.len().saturating_sub(REMINDERS_MAX);
        list.drain(..excess);
    });
}

/// A manager (`Some`) acted on these members, or the owner (`None`) did:
/// their reminders to it, or to every manager, are settled.
pub fn acted(manager: Option<&str>, members: &[String]) {
    let settled = |to: &str, event: &Event<()>| {
        manager.is_none_or(|manager| manager == to)
            && members
                .iter()
                .any(|key| *key == event.member || *key == event.process)
    };
    crate::agents::idle_members::acted(manager, members);
    reminders(|list| list.retain(|reminder| !settled(&reminder.manager, &reminder.event)));
    WAITING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .retain(|(to, event)| !settled(to, event));
}

/// Whether a reminder to `manager`, due or waiting, names `key` as its member.
pub fn names(manager: &str, key: &str) -> bool {
    let named = |to: &str, event: &Event<()>| {
        to == manager && (event.member == key || event.process == key)
    };
    reminders(|list| {
        list.iter()
            .any(|reminder| named(&reminder.manager, &reminder.event))
    }) || WAITING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .iter()
        .any(|(to, event)| named(to, event))
}

/// What `manager` was told of and has not acted on, oldest first: members
/// still in its team and idle now, as `agents` lists them, but those in `shown`,
/// whose news the notice carries, and a question that is over.
pub(super) fn waiting(manager: &str, agents: &[Value], shown: &[Event<()>]) -> Vec<Event<()>> {
    let teams = crate::agents::teams::current();
    let is_idle = |key: &str| {
        agents.iter().any(|agent| {
            agent["conversation_key"] == key
                && agent["state"] == "idle"
                && agent["team_member"].is_null()
        })
    };
    WAITING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .iter()
        .filter(|(to, event)| {
            to == manager
                && is_idle(&event.member)
                && !is_answered(event, agents)
                && teams.manages(manager, &event.member)
                && !shown.iter().any(|news| news.member == event.member)
        })
        .map(|(_, event)| event.copy())
        .collect()
}

/// Whether `event` is a question that its member no longer stands at.
pub(super) fn is_answered(event: &Event<()>, agents: &[Value]) -> bool {
    event.kind == Kind::Question && !stands_still(event, agents)
}

/// How long after a team update its member's news reminds the manager in
/// `project`: its workflows' `remind_after`, else `[teams]`'s; 0 when off.
fn remind_ms(project: &str) -> i64 {
    crate::agents::above::above()
        .team_settings(project)
        .remind_after
        .and_then(|origin| remind_after_ms(&origin.value).ok())
        .unwrap_or_else(|| REMIND_AFTER_MS.load(Ordering::Relaxed))
}

/// The reminders due by `now_ms`, by manager, taken: each is sent once.
/// None while reminders are off for its project, which drops those waiting.
pub(super) fn take_due(now_ms: i64) -> Vec<(String, Vec<Event<()>>)> {
    reminders(|list| {
        let mut periods: HashMap<String, i64> = HashMap::new();
        let mut period = |reminder: &Reminder| {
            *periods
                .entry(reminder.event.project.clone())
                .or_insert_with(|| remind_ms(&reminder.event.project))
        };
        list.retain(|reminder| period(reminder) > 0);
        let (due, waiting): (Vec<Reminder>, Vec<Reminder>) = std::mem::take(list)
            .into_iter()
            .partition(|reminder| reminder.told_ms.saturating_add(period(reminder)) <= now_ms);
        *list = waiting;
        let mut by_manager: Vec<(String, Vec<Event<()>>)> = Vec::new();
        for reminder in due {
            match by_manager
                .iter_mut()
                .find(|(manager, _)| *manager == reminder.manager)
            {
                Some((_, events)) => events.push(reminder.event),
                None => by_manager.push((reminder.manager, vec![reminder.event])),
            }
        }
        by_manager
    })
}
