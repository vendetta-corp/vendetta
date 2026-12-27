//! The open group turns: how each ends, their persistence, and the typing indicator.

use super::{
    GroupTurn, PendingSend, PollConfig, RPC_TIMEOUT, WorkerClient,
    delivery::{ConversationTarget, DeliveryState, deliver_for_conversation},
    outbound::Files,
    prompts::OwnerNotes,
    worker_request,
};
use crate::{
    resolve::{BindingStatus, ResolvedBindings},
    state::{PersistedTurn, StateStore},
};
use anyhow::Result;
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    ops::Deref,
    time::{Duration, Instant},
};
use vendetta_protocol::{
    AgentInfo, State, now_ms,
    rpc::agents::{HistoryListing, ListHistory, ProcessGone},
};
use vendetta_protocol_rt::Heartbeat;
use vendetta_telegram_bot::api::BotClient;

/// The group turns still open, by conversation. A request given to an agent leaves in one of two
/// ways: [`Self::settle`], its answer posted or known to be none, or [`Self::give_up`], which the
/// owner hears of.
#[derive(Default)]
pub(super) struct OpenTurns {
    turns: HashMap<String, GroupTurn>,
    /// The conversation and chat of each request given up, until told.
    unposted: Vec<(String, i64)>,
}

impl Deref for OpenTurns {
    type Target = HashMap<String, GroupTurn>;

    fn deref(&self) -> &Self::Target {
        &self.turns
    }
}

impl OpenTurns {
    pub(super) fn open(&mut self, key: String, turn: GroupTurn) {
        self.leave(&key);
        self.turns.insert(key, turn);
    }

    pub(super) fn get_mut(&mut self, key: &str) -> Option<&mut GroupTurn> {
        self.turns.get_mut(key)
    }

    pub(super) fn settle(&mut self, key: &str) {
        self.turns.remove(key);
    }

    pub(super) fn give_up(&mut self, key: &str) {
        if let Some(turn) = self.turns.remove(key)
            && turn.submitted
        {
            self.unposted.push((key.to_owned(), turn.chat_id));
        }
    }

    /// Ends a request that is read no more: settled if its answer is out and nothing is known to
    /// be unread since, else given up.
    pub(super) fn leave(&mut self, key: &str) {
        match self.turns.get(key) {
            Some(turn) if turn.replied && turn.unsettled.is_none() => self.settle(key),
            _ => self.give_up(key),
        }
    }

    /// Drops the turns whose message never went to its agent.
    pub(super) fn forget_unsent(&mut self) {
        self.turns.retain(|_, turn| turn.submitted);
    }

    pub(super) fn leave_all(&mut self) {
        for key in self.turns.keys().cloned().collect::<Vec<_>>() {
            self.leave(&key);
        }
    }

    pub(super) fn take_unposted(&mut self) -> Vec<(String, i64)> {
        std::mem::take(&mut self.unposted)
    }
}

/// Every saved turn, however long ago it was saved: its answer may be there to read now.
pub(super) fn restore_persisted_turns(state: &StateStore) -> (OpenTurns, HashMap<String, String>) {
    let mut turns = OpenTurns::default();
    for (key, persisted) in &state.data.active_turns {
        turns.open(
            key.clone(),
            GroupTurn {
                chat_id: persisted.chat_id,
                thread_id: persisted.thread_id,
                reply_to_message_id: persisted.reply_to_message_id,
                idle_since: None,
                // What it did meanwhile is not known.
                worked: true,
                stopped: true,
                holds_since: None,
                held_until_ms: None,
                last_typing_at: None,
                submitted: true,
                replied: persisted.replied,
                started_ms: persisted.started_ms,
                prompt_hash: persisted.prompt_hash.clone(),
                prompt_before: persisted.prompt_before,
                listed: persisted.listed.clone(),
                process_key: persisted.process_key.clone(),
                unsettled: None,
            },
        );
    }
    (turns, state.data.turn_cursors.clone().into_iter().collect())
}

/// Saves the open turns, and what the owner is owed should this process end now: `notes`, and
/// one for each message on its way to an agent or to Telegram.
pub(super) fn sync_persisted_turns(
    state: &mut StateStore,
    active_turns: &OpenTurns,
    cursors: &HashMap<String, String>,
    outbound_queue: &VecDeque<PendingSend>,
    notes: &OwnerNotes,
) -> Result<()> {
    let mut next_turns = BTreeMap::new();
    let mut next_cursors = BTreeMap::new();
    let mut owed = notes.clone();

    for (key, turn) in active_turns.iter() {
        if !turn.submitted {
            owed.undelivered(key, turn.chat_id);
            continue;
        }
        next_turns.insert(
            key.clone(),
            PersistedTurn {
                chat_id: turn.chat_id,
                thread_id: turn.thread_id,
                reply_to_message_id: turn.reply_to_message_id,
                replied: turn.replied,
                started_ms: turn.started_ms,
                prompt_hash: turn.prompt_hash.clone(),
                prompt_before: turn.prompt_before,
                listed: turn.listed.clone(),
                process_key: turn.process_key.clone(),
            },
        );
        if let Some(cursor) = cursors.get(key) {
            next_cursors.insert(key.clone(), cursor.clone());
        }
    }
    for (key, chat_id) in &active_turns.unposted {
        owed.unposted(Some(key), *chat_id);
    }
    for send in outbound_queue {
        owed.unposted(None, send.chat_id);
    }

    state.data.active_turns = next_turns;
    state.data.turn_cursors = next_cursors;
    state.data.owed_notes = owed.waiting;
    state.save_if_changed()
}

/// What the worker has of the conversation of an agent no longer listed.
enum Left {
    Entry(Box<HistoryListing>),
    /// It was deleted, or its worker removed.
    Deleted,
    /// Neither: the worker may only fail to list it.
    Unlisted,
}

fn left_behind(feed: &dyn WorkerClient, key: &str) -> Result<Left> {
    let listed = worker_request(
        feed,
        &ListHistory {
            limit: None,
            conversation_key: Some(key.to_owned()),
            conversation_keys: Vec::new(),
        },
        RPC_TIMEOUT,
    )?;
    let mut entries = listed.entries.into_iter();
    if let Some(entry) = entries.find(|entry| entry.conversation_key == key) {
        return Ok(Left::Entry(Box::new(entry)));
    }
    let mut deleted = listed.deleted.iter();
    Ok(match deleted.any(|named| named.conversation_key == key) {
        true => Left::Deleted,
        false => Left::Unlisted,
    })
}

/// Whether the owner took a conversation listed nowhere from its agent: its process runs another
/// now, as after a clear, or its project was removed.
fn was_left(feed: &dyn WorkerClient, agents: &[AgentInfo], process_key: &str) -> Result<bool> {
    // An agent whose conversation is not known goes by its process.
    let runs_another = |agent: &AgentInfo| {
        agent.process_key == process_key
            && !agent.conversation_key.is_empty()
            && agent.conversation_key != process_key
    };
    if agents.iter().any(runs_another) {
        return Ok(true);
    }
    let process_key = process_key.to_owned();
    let gone = worker_request(feed, &ProcessGone { process_key }, RPC_TIMEOUT)?;
    Ok(gone.project_removed)
}

/// Reads each request whose agent is not at work on it, until it is settled. One that isn't by
/// `turn_reply_ttl`, or once it alone kept a later message waiting for `finishing_turn_grace`, is
/// given up. `held_back` are the conversations such messages could go to.
pub(super) fn settle_turns(
    feed: &dyn WorkerClient,
    state: &mut DeliveryState<'_>,
    agents: &[AgentInfo],
    resolved: &ResolvedBindings,
    held_back: &HashSet<String>,
    heartbeat: &Heartbeat,
    config: &PollConfig,
) {
    let keys: Vec<String> = state.active_turns.keys().cloned().collect();
    for key in keys {
        let live = agents.iter().find(|agent| agent.conversation_key == key);
        let Some(turn) = state.active_turns.get_mut(&key) else {
            continue;
        };
        if let Some(agent) = live {
            turn.process_key.clone_from(&agent.process_key);
        }
        let busy = live.is_some_and(agent_is_busy_or_waiting);
        turn.note_stop();
        if busy == turn.idle_since.is_some()
            && let Some((_, reads)) = &mut turn.unsettled
        {
            // It stopped, or went on: what it wrote since is read soon again.
            *reads = 0;
        }
        if !turn.submitted || busy {
            turn.worked |= busy && turn.submitted;
            turn.idle_since = None;
            // At work, only a read that failed is tried again.
            if !turn.submitted || turn.unsettled.is_none() || !turn.read_due(config.read_retry) {
                continue;
            }
        } else if turn.idle_since.is_none() && turn.replied {
            // It may be at work by now: the loop lists it again first.
            turn.idle_since = Some(Instant::now());
            continue;
        }
        let idle = if busy {
            Duration::ZERO
        } else {
            turn.idle_since.get_or_insert_with(Instant::now).elapsed()
        };
        let holds = held_back.contains(&key)
            && turn
                .held_until_ms
                .is_none_or(|until| until <= now_ms() as i64);
        let held = if holds {
            turn.holds_since.get_or_insert_with(Instant::now).elapsed()
        } else {
            turn.holds_since = None;
            Duration::ZERO
        };
        let over = holds && held >= config.finishing_turn_grace || idle >= config.turn_reply_ttl;
        if !over && !turn.read_due(config.read_retry) {
            continue;
        }
        let mut exited = None;
        if live.is_none() {
            let left = left_behind(feed, &key).and_then(|left| match left {
                Left::Entry(entry) => {
                    exited = Some(entry);
                    Ok(false)
                }
                Left::Deleted => Ok(true),
                Left::Unlisted => was_left(feed, agents, &turn.process_key),
            });
            match left {
                Ok(true) => {
                    state.active_turns.settle(&key);
                    continue;
                }
                Ok(false) => {}
                Err(err) => {
                    eprintln!("vendetta-telegram-group: {key} can't be asked for: {err:#}");
                }
            }
        }
        let found = match (live, &exited) {
            (Some(agent), _) => Some((&agent.id, Files::of_agent(agent))),
            (None, Some(entry)) => Some((&entry.id, Files::of_listing(entry))),
            (None, None) => None,
        };
        if let Some((agent_id, files)) = found {
            let bound = resolved.per_binding.iter().any(|status| {
                matches!(status, BindingStatus::Exact(target) if target.conversation_key() == key)
            });
            deliver_for_conversation(
                feed,
                state,
                ConversationTarget {
                    key: &key,
                    agent_id,
                    files,
                    is_busy_or_waiting: busy,
                    is_unbound: !bound || resolved.conflicted_keys.contains(&key),
                },
                heartbeat,
            );
        } else {
            turn.reading();
        }
        if over {
            state.active_turns.leave(&key);
        }
    }
}

pub(super) fn agent_is_busy_or_waiting(agent: &AgentInfo) -> bool {
    agent.state == State::Running || agent.state == State::Approval || agent.question_pending
}

/// Keeps the typing indicator alive in each group whose agent works on its request.
pub(super) fn refresh_typing(
    bot: &BotClient,
    agents: &[AgentInfo],
    active_turns: &mut OpenTurns,
    typing_interval: Duration,
) {
    for agent in agents.iter().filter(|agent| agent.state == State::Running) {
        if let Some(turn) = active_turns.get_mut(&agent.conversation_key)
            && turn
                .last_typing_at
                .is_none_or(|last| last.elapsed() >= typing_interval)
        {
            let _ = bot.send_chat_action(turn.chat_id, turn.thread_id, "typing");
            turn.last_typing_at = Some(Instant::now());
        }
    }
}
