//! Transcript baseline syncing, reply attribution, and conversation reply delivery.

use super::{
    GroupTurn, PendingSend, RPC_TIMEOUT, TURN_REPLY_TTL, WorkerClient,
    outbound::{enqueue_chunks, enqueue_reply_media},
    turns::agent_is_busy_or_waiting,
    worker_request,
};
use crate::{
    resolve::{BindingStatus, ResolvedBindings, TargetAgent},
    state::ListedBefore,
    state::PromptBefore,
};
use anyhow::Result;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::Path,
    time::Duration,
};
use vendetta_protocol::{
    AgentInfo,
    rpc::{
        conversation::{AgentMessage, HistoryMessage, ReadAgentHistory, ReadAgentMessages},
        plugins::{Delivery as PromptDelivery, ListPrompts, PromptState},
    },
};
use vendetta_protocol_rt::Heartbeat;
use vendetta_telegram_bot::render::render_markdown_default;

const MAX_TRANSCRIPT_PAGES: usize = 64;

pub(super) fn sync_baselines(
    feed: &dyn WorkerClient,
    agents: &[AgentInfo],
    resolved: &ResolvedBindings,
    in_flight_keys: &HashSet<String>,
    cursors: &mut HashMap<String, String>,
    heartbeat: &Heartbeat,
) {
    let mut baseline_targets: Vec<&AgentInfo> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();

    for status in &resolved.per_binding {
        if let BindingStatus::Exact(TargetAgent::Live(agent)) = status
            && !agent.conversation_key.is_empty()
            && seen.insert(agent.conversation_key.as_str())
        {
            baseline_targets.push(agent);
        }
    }
    for agent in agents {
        if !agent.conversation_key.is_empty()
            && resolved.conflicted_keys.contains(&agent.conversation_key)
            && seen.insert(agent.conversation_key.as_str())
        {
            baseline_targets.push(agent);
        }
    }

    for agent in baseline_targets {
        heartbeat.beat();
        let key = &agent.conversation_key;
        if !cursors.contains_key(key) && !in_flight_keys.contains(key) {
            match worker_request(
                feed,
                &ReadAgentMessages {
                    id: agent.id.clone(),
                    cursor: None,
                    since_start: false,
                    load_images: false,
                },
                RPC_TIMEOUT,
            ) {
                Ok(resp) if resp.supported => {
                    cursors.insert(key.clone(), resp.cursor);
                }
                Ok(_) => {}
                Err(err) => {
                    eprintln!("vendetta-telegram-group: baseline read_agent_messages: {err:#}");
                }
            }
        }
    }
}

pub(super) struct DeliveryState<'a> {
    pub(super) outbound_queue: &'a mut VecDeque<PendingSend>,
    pub(super) cursors: &'a mut HashMap<String, String>,
    pub(super) active_turns: &'a mut HashMap<String, GroupTurn>,
}

pub(super) struct ReplyFilter<'a> {
    pub(super) resync: bool,
    pub(super) transcript_processes: &'a HashSet<String>,
}

pub(super) struct ConversationTarget<'a> {
    pub(super) key: &'a str,
    pub(super) agent_id: &'a str,
    pub(super) agent_cwd: &'a Path,
    pub(super) is_sandboxed: bool,
    pub(super) is_busy_or_waiting: bool,
    pub(super) is_conflicted: bool,
}

pub(super) fn deliver_new_replies(
    feed: &dyn WorkerClient,
    state: &mut DeliveryState<'_>,
    agents: &[AgentInfo],
    resolved: &ResolvedBindings,
    filter: ReplyFilter<'_>,
    heartbeat: &Heartbeat,
    read_retry: Duration,
) {
    let mut processed_keys: HashSet<String> = HashSet::new();

    for status in &resolved.per_binding {
        heartbeat.beat();
        match status {
            BindingStatus::Exact(TargetAgent::Live(agent)) => {
                if !filter.resync && !filter.transcript_processes.contains(&agent.process_key) {
                    continue;
                }
                let key = &agent.conversation_key;
                if key.is_empty() {
                    eprintln!(
                        "vendetta-telegram-group: skipping transcript event for agent {} (process {}): empty conversation_key",
                        agent.id, agent.process_key
                    );
                    continue;
                }
                if !processed_keys.insert(key.clone()) {
                    continue;
                }
                // A turn waiting to read again does so on its own schedule.
                if state
                    .active_turns
                    .get(key)
                    .and_then(|turn| turn.deferred)
                    .is_some_and(|deferred| deferred.tried.elapsed() < read_retry)
                {
                    continue;
                }
                deliver_for_conversation(
                    feed,
                    state,
                    ConversationTarget {
                        key,
                        agent_id: &agent.id,
                        agent_cwd: Path::new(&agent.cwd),
                        is_sandboxed: agent.sandbox.is_some(),
                        is_busy_or_waiting: agent_is_busy_or_waiting(agent),
                        is_conflicted: resolved.conflicted_keys.contains(key),
                    },
                    heartbeat,
                );
            }
            BindingStatus::Exact(TargetAgent::History(entry)) if filter.resync => {
                let key = &entry.conversation_key;
                if key.is_empty()
                    || !state.active_turns.contains_key(key)
                    || !processed_keys.insert(key.clone())
                {
                    continue;
                }
                deliver_for_conversation(
                    feed,
                    state,
                    ConversationTarget {
                        key,
                        agent_id: &entry.id,
                        agent_cwd: Path::new(&entry.entry.cwd),
                        is_sandboxed: entry.sandbox.is_some(),
                        is_busy_or_waiting: false,
                        is_conflicted: resolved.conflicted_keys.contains(key),
                    },
                    heartbeat,
                );
            }
            _ => {}
        }
    }

    for agent in agents {
        heartbeat.beat();
        let key = &agent.conversation_key;
        if key.is_empty() || !resolved.conflicted_keys.contains(key) {
            continue;
        }
        if !filter.resync && !filter.transcript_processes.contains(&agent.process_key) {
            continue;
        }
        if !processed_keys.insert(key.clone()) {
            continue;
        }
        deliver_for_conversation(
            feed,
            state,
            ConversationTarget {
                key,
                agent_id: &agent.id,
                agent_cwd: Path::new(&agent.cwd),
                is_sandboxed: agent.sandbox.is_some(),
                is_busy_or_waiting: agent_is_busy_or_waiting(agent),
                is_conflicted: true,
            },
            heartbeat,
        );
    }
}

pub(super) fn deliver_for_conversation(
    feed: &dyn WorkerClient,
    state: &mut DeliveryState<'_>,
    target: ConversationTarget<'_>,
    heartbeat: &Heartbeat,
) {
    let DeliveryState {
        outbound_queue,
        cursors,
        active_turns,
    } = state;
    let ConversationTarget {
        key,
        agent_id,
        agent_cwd,
        is_sandboxed,
        is_busy_or_waiting,
        is_conflicted,
    } = target;
    let Some(mut cursor) = cursors.get(key).cloned() else {
        eprintln!("vendetta-telegram-group: skipping reply delivery for {key}: no baseline cursor");
        return;
    };
    let mut collected = Vec::new();
    let mut failed = false;
    for _ in 0..MAX_TRANSCRIPT_PAGES {
        heartbeat.beat();
        let resp = match worker_request(
            feed,
            &ReadAgentMessages {
                id: agent_id.to_owned(),
                cursor: Some(cursor.clone()),
                since_start: false,
                load_images: false,
            },
            RPC_TIMEOUT,
        ) {
            Ok(resp) => resp,
            Err(err) => {
                eprintln!("vendetta-telegram-group: read_agent_messages error: {err:#}");
                failed = true;
                break;
            }
        };
        if !resp.supported {
            break;
        }
        cursor = resp.cursor;
        if resp.reset {
            // Cursor reset to transcript end; do not replay old entries.
            eprintln!(
                "vendetta-telegram-group: transcript cursor reset for {key}; skipping replay of older messages"
            );
            break;
        }
        collected.extend(resp.messages);
        if !resp.has_more {
            break;
        }
    }
    if is_conflicted {
        cursors.insert(key.to_owned(), cursor);
        if !collected.is_empty() || active_turns.contains_key(key) {
            eprintln!(
                "vendetta-telegram-group: dropping {} reply message(s) for {key}: group binding is conflicted",
                collected.len()
            );
        }
        active_turns.remove(key);
        return;
    }

    // Replies past a later prompt answer that prompt, not the group. Until the transcript says
    // which these are, they stay unread and the turn reads them again. One that could not be
    // read for as long as a turn waits holds them no longer.
    let group_replies = match active_turns.get_mut(key) {
        Some(turn) if !collected.is_empty() && !turn.prompt_hashes.is_empty() => {
            // Only final replies name a place in history; a tool's images don't.
            let finals: Vec<String> = reply_anchors_of(&collected)
                .into_iter()
                .filter_map(|(anchor, is_final)| is_final.then_some(anchor))
                .collect();
            let found = group_replies(feed, key, agent_id, turn, &finals, heartbeat);
            let waited = turn
                .deferred
                .is_some_and(|deferred| deferred.since.elapsed() >= TURN_REPLY_TTL);
            match found {
                GroupReplies::Known { only, earlier } => Some((only, earlier)),
                GroupReplies::Unreadable if waited => {
                    eprintln!(
                        "vendetta-telegram-group: posting {} reply message(s) for {key} though its history could not be read",
                        collected.len()
                    );
                    None
                }
                GroupReplies::Unknown if waited && !is_busy_or_waiting => {
                    eprintln!(
                        "vendetta-telegram-group: retiring active group turn for {key} (chat {}): its replies could not be told apart",
                        turn.chat_id
                    );
                    active_turns.remove(key);
                    cursors.insert(key.to_owned(), cursor);
                    return;
                }
                GroupReplies::Unreadable | GroupReplies::Unknown => {
                    turn.defer();
                    return;
                }
            }
        }
        Some(turn) if collected.is_empty() => {
            if failed {
                // What it could not read may be the group's: its turn waits for it.
                turn.defer();
            } else {
                turn.deferred = None;
            }
            None
        }
        _ => None,
    };
    // Always advance the cursor so non-group owner turns or conflicted-period
    // messages do not sit unread.
    cursors.insert(key.to_owned(), cursor);

    if collected.is_empty() {
        return;
    }

    // Only enqueue/send replies when the turn was started from a Telegram group.
    let Some(turn) = active_turns.get_mut(key) else {
        eprintln!(
            "vendetta-telegram-group: skipping {} reply message(s) for {key}: no active group turn",
            collected.len()
        );
        return;
    };

    turn.deferred = None;
    let anchors = reply_anchors_of(&collected);
    let mut held_back = 0;
    for (msg, (anchor, _)) in collected.into_iter().zip(anchors) {
        heartbeat.beat();
        if let Some((only, earlier)) = &group_replies
            && (earlier.contains(&anchor)
                || only.as_ref().is_some_and(|only| !only.contains(&anchor)))
        {
            held_back += 1;
            continue;
        }
        let msg_id = msg.id;
        let body = msg.text;
        if body.trim().is_empty() {
            eprintln!("vendetta-telegram-group: skipping empty reply message {msg_id} for {key}");
            continue;
        }
        let reply_anchor = turn.reply_to_message_id;
        let chunks = render_markdown_default(&body);
        let mut sent_any = false;
        if chunks.iter().any(|c| !c.text.trim().is_empty()) {
            enqueue_chunks(
                outbound_queue,
                turn.chat_id,
                turn.thread_id,
                reply_anchor,
                chunks,
            );
            turn.reply_to_message_id = None;
            turn.replied = true;
            sent_any = true;
        }
        if enqueue_reply_media(
            outbound_queue,
            turn.chat_id,
            turn.thread_id,
            reply_anchor,
            &body,
            agent_cwd,
            is_sandboxed,
        ) {
            turn.reply_to_message_id = None;
            turn.replied = true;
            sent_any = true;
        }
        if !sent_any {
            eprintln!(
                "vendetta-telegram-group: skipping reply message {msg_id} for {key}: rendered to empty text and no media"
            );
        }
    }

    if held_back > 0 {
        eprintln!(
            "vendetta-telegram-group: not posting {held_back} reply message(s) for {key}: they answer another prompt"
        );
    }
    // A prompt after the group's ends its turn, as a finished reply does.
    let later_prompt = group_replies.is_some_and(|(only, _)| only.is_some());
    if later_prompt || !is_busy_or_waiting && turn.replied && !failed {
        active_turns.remove(key);
    } else if failed {
        turn.defer();
    }
}

/// The `prompt_hash`es a prompt can show as in a transcript: as sent, and with lines that
/// could pass for a sender line quoted, as a sandbox's agent gets it.
pub(super) fn prompt_hashes(prompt: &str) -> Vec<String> {
    let mut hashes = vec![vendetta_protocol::reference::prompt_hash(prompt)];
    let escaped = vendetta_protocol::reference::prompt_hash(
        &vendetta_protocol::sharing::escape_sender_lines(prompt),
    );
    if escaped != hashes[0] {
        hashes.push(escaped);
    }
    hashes
}

/// Which replies a group turn's transcript gives the group.
enum GroupReplies {
    Known {
        /// With a prompt after the group's, the anchors of the replies between the two, the
        /// only ones that are the group's; none while nothing follows it.
        only: Option<HashSet<String>>,
        /// Anchors of replies to prompts before the group's.
        earlier: HashSet<String>,
    },
    /// The transcript can't say yet: the group's prompt is not in it, or another prompt is
    /// known whose replies may be among these.
    Unknown,
    /// The history or the worker's prompts can't be read, and no other prompt is known.
    Unreadable,
}

/// History entries read first; a group prompt further back reads the most there are.
const HISTORY_READS: [usize; 2] = [8, 60];

fn is_prompt(entry: &HistoryMessage) -> bool {
    entry.owner && !entry.response && !entry.thinking
}

fn reply_anchors(entries: &[HistoryMessage]) -> HashSet<String> {
    entries
        .iter()
        .filter(|entry| !entry.owner && !entry.response)
        .filter_map(|entry| entry.anchor.clone())
        .collect()
}

/// The newest prompt the transcript shows, read just before the group's prompt is sent.
pub(super) fn prompt_before(client: &dyn WorkerClient, agent_id: &str) -> Option<PromptBefore> {
    let history = worker_request(
        client,
        &ReadAgentHistory {
            id: agent_id.to_owned(),
            limit: Some(HISTORY_READS[0]),
            responses: false,
            reasoning: false,
            hidden: true,
        },
        RPC_TIMEOUT,
    )
    .ok()
    .filter(|history| history.supported)?;
    match history.messages.iter().rev().find(|entry| is_prompt(entry)) {
        Some(entry) => Some(PromptBefore::Key(entry.key)),
        None if history.messages.len() < HISTORY_READS[0] => Some(PromptBefore::None),
        None => None,
    }
}

/// The `prompt_hash` of a prompt as a transcript shows it, without a shared chat's sender line.
fn shown_hash(entry: &HistoryMessage) -> String {
    let text = vendetta_protocol::sharing::read_sender(&entry.text)
        .map_or(entry.text.as_str(), |(_, rest)| rest);
    vendetta_protocol::reference::prompt_hash(text)
}

/// A `prompts` id's place in the order the worker took prompts: its start, then its count.
fn listed_order(id: &str) -> Option<(u64, u64)> {
    let (epoch, count) = id.split_once('-')?;
    Some((u64::from_str_radix(epoch, 16).ok()?, count.parse().ok()?))
}

/// The newest id the worker's `prompts` listing has for the conversation, read just before the
/// group's prompt is sent.
pub(super) fn listed_before(client: &dyn WorkerClient, key: &str) -> Option<ListedBefore> {
    let listed = worker_request(
        client,
        &ListPrompts {
            conversation_key: Some(key.to_owned()),
        },
        RPC_TIMEOUT,
    )
    .ok()?;
    Some(
        listed
            .prompts
            .iter()
            .filter_map(|prompt| listed_order(&prompt.prompt).map(|order| (order, &prompt.prompt)))
            .max()
            .map_or(ListedBefore::None, |(_, id)| ListedBefore::Id(id.clone())),
    )
}

/// From the worker's `prompts` listing: how many prompts with the group's words were sent after
/// the read before the group's and before it, and the hashes of prompts sent after it that the
/// agent took or may have.
fn listed_around(
    feed: &dyn WorkerClient,
    key: &str,
    turn: &GroupTurn,
) -> Result<(usize, HashSet<String>)> {
    let Some(ours) = turn.listed.id.as_deref().and_then(listed_order) else {
        return Ok((0, HashSet::new()));
    };
    let listed = worker_request(
        feed,
        &ListPrompts {
            conversation_key: Some(key.to_owned()),
        },
        RPC_TIMEOUT,
    )?;
    let before = match &turn.listed.before {
        Some(ListedBefore::Id(id)) => listed_order(id),
        Some(ListedBefore::None) => Some((0, 0)),
        None => None,
    };
    // A later prompt still waiting may be taken any moment; a copy counts once the agent took it.
    let taken = |prompt: &PromptState| matches!(prompt.delivery, None | Some(PromptDelivery::Read));
    let mut copies = 0;
    let mut later = HashSet::new();
    for prompt in &listed.prompts {
        let Some(order) = listed_order(&prompt.prompt) else {
            continue;
        };
        let waiting = matches!(prompt.delivery, Some(PromptDelivery::Waiting));
        if order > ours && (taken(prompt) || waiting) {
            later.insert(prompt.text_hash.clone());
        } else if order < ours
            && taken(prompt)
            && before.is_some_and(|before| order > before)
            && turn.prompt_hashes.contains(&prompt.text_hash)
        {
            copies += 1;
        }
    }
    Ok((copies, later))
}

/// Each collected message's reply anchor, and whether it is a final reply. A reply too long
/// for one read comes in pieces: they share the anchor of their whole text.
fn reply_anchors_of(collected: &[AgentMessage]) -> Vec<(String, bool)> {
    let record = |msg: &AgentMessage| {
        let rest = msg.id.strip_prefix("vendetta-part:")?;
        rest.rsplit_once(':').map(|(record, _)| record.to_owned())
    };
    let mut anchors = Vec::with_capacity(collected.len());
    let mut at = 0;
    while at < collected.len() {
        let Some(id) = record(&collected[at]) else {
            let msg = &collected[at];
            anchors.push((
                vendetta_protocol::reference::reply_anchor(&msg.text),
                msg.final_reference.is_some(),
            ));
            at += 1;
            continue;
        };
        let pieces = collected[at..]
            .iter()
            .take_while(|msg| record(msg).as_deref() == Some(id.as_str()))
            .count();
        let whole: String = collected[at..at + pieces]
            .iter()
            .map(|msg| msg.text.as_str())
            .collect();
        let is_final = collected[at + pieces - 1].final_reference.is_some();
        let anchor = vendetta_protocol::reference::reply_anchor(&whole);
        anchors.extend(std::iter::repeat_n((anchor, is_final), pieces));
        at += pieces;
    }
    anchors
}

/// What the transcript says of the replies to the group's prompt: the first prompt with one of
/// its hashes after the prompt before it (by the turn's start when that isn't known), up to the
/// next prompt of any kind. `collected` are the anchors about to be posted: one the first read
/// doesn't place reads the most there are.
fn group_replies(
    feed: &dyn WorkerClient,
    key: &str,
    agent_id: &str,
    turn: &GroupTurn,
    collected: &[String],
    heartbeat: &Heartbeat,
) -> GroupReplies {
    // Who sent what, in the order the worker took them: prompts sent after the group's, and
    // ones with its words sent between the read before it and it.
    let (copies_before, mut later_hashes) = match listed_around(feed, key, turn) {
        Ok(around) => around,
        Err(err) => {
            eprintln!("vendetta-telegram-group: prompts error: {err:#}");
            return GroupReplies::Unreadable;
        }
    };
    let later_known = !later_hashes.is_empty();
    let ours = |entry: &HistoryMessage| turn.prompt_hashes.contains(&shown_hash(entry));
    let mut another_since = false;
    for (round, limit) in HISTORY_READS.into_iter().enumerate() {
        heartbeat.beat();
        let last = round + 1 == HISTORY_READS.len();
        let history = match worker_request(
            feed,
            &ReadAgentHistory {
                id: agent_id.to_owned(),
                limit: Some(limit),
                responses: false,
                reasoning: false,
                hidden: true,
            },
            RPC_TIMEOUT,
        ) {
            Ok(history) => history,
            Err(err) => {
                eprintln!("vendetta-telegram-group: read_agent_history error: {err:#}");
                return if later_known || another_since {
                    GroupReplies::Unknown
                } else {
                    GroupReplies::Unreadable
                };
            }
        };
        if !history.supported {
            return GroupReplies::Known {
                only: None,
                earlier: HashSet::new(),
            };
        }
        let entries = &history.messages;
        let whole = entries.len() < limit;
        let first_since = match turn.prompt_before {
            Some(PromptBefore::None) => Some(0),
            Some(PromptBefore::Key(key)) => {
                match entries.iter().position(|entry| entry.key == key) {
                    Some(at) => Some(at + 1),
                    None if !whole && !last => continue,
                    None => None,
                }
            }
            None => None,
        };
        // Without the prompt before it, by the agent's clock; an entry without a time counts.
        let since = |at: usize, entry: &HistoryMessage| match first_since {
            Some(first) => at >= first,
            None => entry.ts_ms <= 0 || entry.ts_ms as u64 >= turn.started_ms,
        };
        // The group's is the one after the copies of its words sent before it.
        let Some(start) = entries
            .iter()
            .enumerate()
            .filter(|(at, entry)| is_prompt(entry) && since(*at, entry) && ours(entry))
            .map(|(at, _)| at)
            .nth(copies_before)
        else {
            another_since = entries
                .iter()
                .enumerate()
                .any(|(at, entry)| is_prompt(entry) && since(at, entry));
            if whole {
                break;
            }
            continue;
        };
        let after = &entries[start + 1..];
        let end = after.iter().position(is_prompt);
        // A prompt sent after the group's that this transcript doesn't show after it: where its
        // replies begin is unknown until it does.
        for entry in after.iter().filter(|entry| is_prompt(entry)) {
            later_hashes.remove(&shown_hash(entry));
        }
        if !later_hashes.is_empty() && end.is_none() {
            if last || whole {
                eprintln!(
                    "vendetta-telegram-group: a prompt sent after the group's is not yet in {agent_id}'s transcript"
                );
                return GroupReplies::Unknown;
            }
            continue;
        }
        let group = reply_anchors(&after[..end.unwrap_or(after.len())]);
        let earlier: HashSet<String> = reply_anchors(&entries[..start])
            .difference(&group)
            .cloned()
            .collect();
        let later = end.map_or_else(HashSet::new, |end| reply_anchors(&after[end..]));
        let placed = |anchor: &String| {
            group.contains(anchor) || earlier.contains(anchor) || later.contains(anchor)
        };
        if !whole && !last && !collected.iter().all(placed) {
            continue;
        }
        return GroupReplies::Known {
            only: end.map(|_| group),
            earlier,
        };
    }
    if another_since {
        // Another prompt came since the group's was sent, and the group's isn't to be found.
        GroupReplies::Known {
            only: Some(HashSet::new()),
            earlier: HashSet::new(),
        }
    } else {
        eprintln!(
            "vendetta-telegram-group: the group's prompt is not yet in {agent_id}'s transcript"
        );
        GroupReplies::Unknown
    }
}
