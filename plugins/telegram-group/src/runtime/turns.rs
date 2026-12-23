//! Active group turn persistence, finishing-turn flushing, and typing indicator lifecycle.

use super::{
    GroupTurn, PendingSend, TURN_REPLY_TTL, WorkerClient, delivery::deliver_for_conversation,
};
use crate::{
    resolve::{BindingStatus, ResolvedBindings, TargetAgent},
    state::{PersistedTurn, StateStore},
};
use anyhow::Result;
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    path::Path,
    time::{Duration, Instant},
};
use vendetta_protocol::{AgentInfo, State, now_ms};
use vendetta_protocol_rt::Heartbeat;
use vendetta_telegram_bot::api::BotClient;

pub(super) fn restore_persisted_turns(
    state: &StateStore,
    finishing_turn_grace: Duration,
) -> (HashMap<String, GroupTurn>, HashMap<String, String>) {
    let mut turns = HashMap::new();
    let mut cursors = HashMap::new();
    let current_ms = now_ms();
    let now = Instant::now();

    for (key, persisted) in &state.data.active_turns {
        if persisted.replied {
            continue;
        }
        let idle_since = if let Some(idle_ms) = persisted.idle_since_ms {
            let elapsed = Duration::from_millis(current_ms.saturating_sub(idle_ms));
            let limit = if persisted.seen_busy {
                finishing_turn_grace
            } else {
                TURN_REPLY_TTL
            };
            if elapsed >= limit {
                continue;
            }
            Some(now.checked_sub(elapsed).unwrap_or(now))
        } else {
            None
        };

        turns.insert(
            key.clone(),
            GroupTurn {
                chat_id: persisted.chat_id,
                thread_id: persisted.thread_id,
                reply_to_message_id: persisted.reply_to_message_id,
                idle_since,
                last_typing_at: None,
                submitted: true,
                seen_busy: persisted.seen_busy,
                replied: false,
                started_ms: persisted.started_ms,
                prompt_hashes: persisted.prompt_hashes.clone(),
                prompt_before: persisted.prompt_before,
                listed: persisted.listed.clone(),
                deferred: None,
            },
        );
        if let Some(cursor) = state.data.turn_cursors.get(key) {
            cursors.insert(key.clone(), cursor.clone());
        }
    }
    (turns, cursors)
}

pub(super) fn sync_persisted_turns(
    state: &mut StateStore,
    active_turns: &HashMap<String, GroupTurn>,
    cursors: &HashMap<String, String>,
    _outbound_queue: &VecDeque<PendingSend>,
) -> Result<()> {
    let current_ms = now_ms();
    let now = Instant::now();
    let mut next_turns = BTreeMap::new();
    let mut next_cursors = BTreeMap::new();

    for (key, turn) in active_turns {
        if !turn.submitted || turn.replied || key.is_empty() {
            continue;
        }
        let idle_since_ms = turn.idle_since.map(|since| {
            let elapsed = now
                .saturating_duration_since(since)
                .as_millis()
                .try_into()
                .unwrap_or(u64::MAX);
            current_ms.saturating_sub(elapsed)
        });
        next_turns.insert(
            key.clone(),
            PersistedTurn {
                chat_id: turn.chat_id,
                thread_id: turn.thread_id,
                reply_to_message_id: turn.reply_to_message_id,
                seen_busy: turn.seen_busy,
                replied: false,
                started_ms: turn.started_ms,
                idle_since_ms,
                prompt_hashes: turn.prompt_hashes.clone(),
                prompt_before: turn.prompt_before,
                listed: turn.listed.clone(),
            },
        );
        if let Some(cursor) = cursors.get(key) {
            next_cursors.insert(key.clone(), cursor.clone());
        }
    }

    state.data.active_turns = next_turns;
    state.data.turn_cursors = next_cursors;
    state.save_if_changed()
}

pub(super) fn flush_finishing_turns(
    feed: &dyn WorkerClient,
    outbound_queue: &mut VecDeque<PendingSend>,
    resolved: &ResolvedBindings,
    cursors: &mut HashMap<String, String>,
    active_turns: &mut HashMap<String, GroupTurn>,
    heartbeat: &Heartbeat,
    read_retry: Duration,
) {
    let candidates: Vec<(String, String, std::path::PathBuf, bool, bool, bool)> = resolved
        .per_binding
        .iter()
        .filter_map(|status| {
            let BindingStatus::Exact(target) = status else {
                return None;
            };
            let (id, cwd, sandboxed, busy) = match target {
                TargetAgent::Live(agent) => (
                    &agent.id,
                    agent.cwd.as_path(),
                    agent.sandbox.is_some(),
                    agent_is_busy_or_waiting(agent),
                ),
                TargetAgent::History(entry) => (
                    &entry.id,
                    Path::new(&entry.entry.cwd),
                    entry.sandbox.is_some(),
                    false,
                ),
            };
            let live = matches!(target, TargetAgent::Live(_));
            let key = target.conversation_key();
            let turn = active_turns.get(key)?;
            let due = match turn.deferred {
                Some(deferred) => deferred.tried.elapsed() >= read_retry,
                None => live && turn.submitted && (turn.seen_busy || turn.replied) && !busy,
            };
            due.then(|| {
                (
                    key.to_owned(),
                    id.clone(),
                    cwd.to_owned(),
                    sandboxed,
                    busy,
                    resolved.conflicted_keys.contains(key),
                )
            })
        })
        .collect();

    let mut state = super::delivery::DeliveryState {
        outbound_queue,
        cursors,
        active_turns,
    };
    for (key, agent_id, cwd, is_sandboxed, is_busy_or_waiting, is_conflicted) in candidates {
        deliver_for_conversation(
            feed,
            &mut state,
            super::delivery::ConversationTarget {
                key: &key,
                agent_id: &agent_id,
                agent_cwd: &cwd,
                is_sandboxed,
                is_busy_or_waiting,
                is_conflicted,
            },
            heartbeat,
        );
    }
}

pub(super) fn agent_is_busy_or_waiting(agent: &AgentInfo) -> bool {
    agent.state == State::Running || agent.state == State::Approval || agent.question_pending
}

/// Ends each group turn whose agent went busy again after finishing it: that work answers a
/// later prompt. Runs as soon as the agent list changes, before any reply is read.
pub(super) fn end_turns_busy_again(
    resolved: &ResolvedBindings,
    active_turns: &mut HashMap<String, GroupTurn>,
) {
    let busy: HashSet<&str> = resolved
        .per_binding
        .iter()
        .filter_map(|status| match status {
            BindingStatus::Exact(TargetAgent::Live(agent)) if agent_is_busy_or_waiting(agent) => {
                Some(agent.conversation_key.as_str())
            }
            _ => None,
        })
        .collect();
    active_turns.retain(|key, turn| {
        let again = busy.contains(key.as_str())
            && turn.submitted
            && turn.seen_busy
            && turn.idle_since.is_some();
        if again {
            eprintln!(
                "vendetta-telegram-group: retiring active group turn for {key} (chat {}): agent started a new busy turn during idle grace",
                turn.chat_id
            );
        }
        !again
    });
}

pub(super) fn refresh_typing(
    bot: &BotClient,
    resolved: &ResolvedBindings,
    active_turns: &mut HashMap<String, GroupTurn>,
    typing_interval: Duration,
    finishing_turn_grace: Duration,
) {
    refresh_typing_at(
        bot,
        resolved,
        active_turns,
        typing_interval,
        finishing_turn_grace,
        Instant::now(),
    );
}

pub(super) fn refresh_typing_at(
    bot: &BotClient,
    resolved: &ResolvedBindings,
    active_turns: &mut HashMap<String, GroupTurn>,
    typing_interval: Duration,
    finishing_turn_grace: Duration,
    now: Instant,
) {
    let mut live_running: HashSet<String> = HashSet::new();
    let mut live_busy_or_waiting: HashSet<String> = HashSet::new();
    for status in &resolved.per_binding {
        if let BindingStatus::Exact(TargetAgent::Live(agent)) = status {
            if agent.state == State::Running {
                live_running.insert(agent.conversation_key.clone());
            }
            if agent_is_busy_or_waiting(agent) {
                live_busy_or_waiting.insert(agent.conversation_key.clone());
            }
        }
    }

    end_turns_busy_again(resolved, active_turns);
    active_turns.retain(|key, turn| {
        if live_busy_or_waiting.contains(key) {
            if turn.submitted {
                turn.seen_busy = true;
            }
            turn.idle_since = None;
            return true;
        }
        if let Some(deferred) = turn.deferred {
            // The read past the TTL ends the wait itself: this is for when none comes.
            let last_read = Duration::from_secs(60);
            let waited = now.saturating_duration_since(deferred.since);
            let keep = waited < TURN_REPLY_TTL + last_read;
            if !keep {
                eprintln!(
                    "vendetta-telegram-group: retiring active group turn for {key} (chat {}): its replies could not be read or told apart",
                    turn.chat_id
                );
            }
            return keep;
        }
        if turn.replied {
            return false;
        }
        if turn.submitted && turn.seen_busy {
            let since = *turn.idle_since.get_or_insert(now);
            let keep = now.saturating_duration_since(since) < finishing_turn_grace;
            if !keep {
                eprintln!(
                    "vendetta-telegram-group: retiring active group turn for {key} (chat {}): idle grace expired without a reply",
                    turn.chat_id
                );
            }
            return keep;
        }
        let since = *turn.idle_since.get_or_insert(now);
        let keep = now.saturating_duration_since(since) < TURN_REPLY_TTL;
        if !keep {
            eprintln!(
                "vendetta-telegram-group: retiring active group turn for {key} (chat {}): reply TTL expired without a reply",
                turn.chat_id
            );
        }
        keep
    });

    for (key, turn) in active_turns.iter_mut() {
        if !live_running.contains(key) {
            continue;
        }
        let due = turn
            .last_typing_at
            .is_none_or(|prev| now.saturating_duration_since(prev) >= typing_interval);
        if due {
            let _ = bot.send_chat_action(turn.chat_id, turn.thread_id, "typing");
            turn.last_typing_at = Some(now);
        }
    }
}
