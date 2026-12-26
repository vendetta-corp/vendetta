//! Transcript baseline syncing, reply attribution, and conversation reply delivery.

use super::{
    GroupTurn, PendingSend, RPC_TIMEOUT, WorkerClient,
    outbound::{Files, enqueue_chunks, enqueue_reply_media},
    turns::{OpenTurns, agent_is_busy_or_waiting},
    worker_request,
};
use crate::{
    resolve::{BindingStatus, ResolvedBindings, TargetAgent},
    state::ListedBefore,
    state::PromptBefore,
    telegram_io::ReplyTarget,
};
use anyhow::Result;
use std::{
    collections::{HashMap, HashSet, VecDeque},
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
    pub(super) active_turns: &'a mut OpenTurns,
}

pub(super) struct ReplyFilter<'a> {
    pub(super) resync: bool,
    pub(super) transcript_processes: &'a HashSet<String>,
}

pub(super) struct ConversationTarget<'a> {
    pub(super) key: &'a str,
    pub(super) agent_id: &'a str,
    pub(super) files: Files<'a>,
    pub(super) is_busy_or_waiting: bool,
    /// Conflicted, or no binding's any more: nothing of it is posted.
    pub(super) is_unbound: bool,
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
        let BindingStatus::Exact(TargetAgent::Live(agent)) = status else {
            continue;
        };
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
        // A transcript that can't be read while its agent writes is not read at each record.
        if agent_is_busy_or_waiting(agent)
            && state
                .active_turns
                .get(key)
                .is_some_and(|turn| !turn.read_due(read_retry))
        {
            continue;
        }
        deliver_for_conversation(
            feed,
            state,
            ConversationTarget {
                key,
                agent_id: &agent.id,
                files: Files::of_agent(agent),
                is_busy_or_waiting: agent_is_busy_or_waiting(agent),
                is_unbound: resolved.conflicted_keys.contains(key),
            },
            heartbeat,
        );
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
                files: Files::of_agent(agent),
                is_busy_or_waiting: agent_is_busy_or_waiting(agent),
                is_unbound: true,
            },
            heartbeat,
        );
    }
}

/// Reads what `target` wrote since its cursor and posts what of it answers the group's request.
/// The request ends here once its answer is posted, or won't be, or the transcript shows there is
/// none; otherwise it stays open.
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
        files,
        is_busy_or_waiting,
        is_unbound,
    } = target;
    if let Some(turn) = active_turns.get_mut(key) {
        // Its message has not reached the agent: what the transcript has now answers another. It
        // is read, and told apart, once the message is sent.
        if !turn.submitted {
            return;
        }
        turn.reading();
    }
    let Some(mut cursor) = cursors.get(key).cloned() else {
        eprintln!("vendetta-telegram-group: skipping reply delivery for {key}: no baseline cursor");
        return;
    };
    let mut collected = Vec::new();
    let mut local_root = None;
    let mut held_until_ms = None;
    for _ in 0..MAX_TRANSCRIPT_PAGES {
        heartbeat.beat();
        let resp = match worker_request(
            feed,
            &ReadAgentMessages {
                id: agent_id.to_owned(),
                cursor: Some(cursor.clone()),
                since_start: false,
                // Another computer's worker reads the images its agent names.
                load_images: matches!(files, Files::Away),
            },
            RPC_TIMEOUT,
        ) {
            Ok(resp) if resp.supported => resp,
            Ok(_) => return,
            Err(err) => {
                // From the same place again.
                eprintln!("vendetta-telegram-group: read_agent_messages error: {err:#}");
                return;
            }
        };
        cursor = resp.cursor;
        local_root = resp.local_root;
        held_until_ms = resp.held_until_ms;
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

    // Only post replies when the turn was started from a Telegram group.
    let Some(turn) = active_turns.get_mut(key) else {
        cursors.insert(key.to_owned(), cursor);
        if !collected.is_empty() {
            eprintln!(
                "vendetta-telegram-group: skipping {} reply message(s) for {key}: no active group turn",
                collected.len()
            );
        }
        return;
    };
    turn.held_until_ms = held_until_ms;
    if collected.is_empty() && (is_busy_or_waiting || turn.replied) {
        cursors.insert(key.to_owned(), cursor);
        turn.unsettled = None;
        if !is_busy_or_waiting {
            active_turns.settle(key);
        }
        return;
    }

    // Only the final replies the transcript shows between the group's prompt and the next are the
    // group's. Until it can say which these are, they stay unread and the turn reads them again.
    let records = final_records(&collected);
    let finals: HashSet<&String> = records.iter().flatten().collect();
    let Some(replies) = group_replies(feed, key, agent_id, turn, &finals, heartbeat) else {
        return;
    };
    let read = collected.len();
    let ours: Vec<AgentMessage> = collected
        .into_iter()
        .zip(&records)
        .filter(|(_, record)| record.as_ref().is_some_and(|id| replies.group.contains(id)))
        .map(|(message, _)| message)
        .collect();
    if ours.len() < read {
        eprintln!(
            "vendetta-telegram-group: not posting {} message(s) for {key}: they are no answer to the group's prompt",
            read - ours.len()
        );
    }
    cursors.insert(key.to_owned(), cursor);
    let unsettled = turn.unsettled.take();

    let mut lost = is_unbound && !ours.is_empty();
    for message in ours.iter().filter(|_| !is_unbound) {
        heartbeat.beat();
        let to = ReplyTarget {
            chat_id: turn.chat_id,
            thread_id: turn.thread_id,
            reply_to_message_id: turn.reply_to_message_id,
        };
        let chunks = render_markdown_default(&message.text);
        let has_chunks = chunks.iter().any(|chunk| !chunk.text.trim().is_empty());
        if has_chunks {
            enqueue_chunks(
                outbound_queue,
                to.chat_id,
                to.thread_id,
                to.reply_to_message_id,
                chunks,
            );
        }
        let has_media =
            enqueue_reply_media(outbound_queue, to, message, files, local_root.as_deref());
        if has_chunks || has_media {
            turn.reply_to_message_id = None;
            turn.replied = true;
        } else {
            lost = true;
        }
    }

    if lost {
        active_turns.give_up(key);
    } else if turn.replied {
        // Without a later prompt, the next read finds it done, or still writing.
        if replies.followed {
            active_turns.settle(key);
        }
    } else {
        match replies.first {
            // One step can be stopped, and the agent work on, until something else follows.
            Some(First::Interrupt { last }) if !(last && is_busy_or_waiting) => {
                active_turns.settle(key);
            }
            Some(First::Another) => active_turns.give_up(key),
            // Shown, yet the read went past it: a cursor reset skipped it.
            Some(First::Group) if replies.passed => active_turns.give_up(key),
            _ => turn.unsettled = unsettled,
        }
    }
}

/// The `prompt_hash` of the group's prompt as its agent got it: what the worker lists under
/// `id`, else of `prompt` as the worker writes a plugin's.
pub(super) fn sent_hash(
    client: &dyn WorkerClient,
    key: &str,
    id: Option<&str>,
    prompt: &str,
) -> String {
    use vendetta_protocol::{
        prompt_lines::written,
        rpc::conversation::{Origin, OriginKind},
    };
    id.and_then(|id| {
        let listed = worker_request(
            client,
            &ListPrompts {
                conversation_key: Some(key.to_owned()),
                prompts: None,
            },
            RPC_TIMEOUT,
        )
        .ok()?;
        (listed.prompts.into_iter())
            .find(|prompt| prompt.prompt == id)
            .map(|prompt| prompt.text_hash)
    })
    .unwrap_or_else(|| {
        let plugin = Origin::of(OriginKind::Plugin, None);
        vendetta_protocol::reference::prompt_hash(&written(&plugin, prompt))
    })
}

/// Which replies a group turn's transcript gives the group, by their records.
struct GroupReplies {
    /// The replies to the group's prompt alone, up to the next.
    group: HashSet<String>,
    /// A prompt came after the group's.
    followed: bool,
    /// The read brought a reply to a later prompt.
    passed: bool,
    first: Option<First>,
}

/// What the transcript shows first after the group's prompt, other prompts and errors aside.
#[derive(Clone, Copy)]
enum First {
    /// A reply to it.
    Group,
    /// A reply to another prompt, which may answer the group's too, or the owner stopping one
    /// given once the group's turn was over.
    Another,
    /// The owner stopping the agent at work on it: the `last` thing shown?
    Interrupt { last: bool },
}

/// History entries read first; a group prompt further back reads the most there are.
const HISTORY_READS: [usize; 2] = [8, 60];

fn is_prompt(entry: &HistoryMessage) -> bool {
    entry.owner && !entry.response && !entry.thinking
}

fn records_of(entries: &[HistoryMessage]) -> HashSet<String> {
    entries
        .iter()
        .filter(|entry| !entry.error)
        .filter_map(|entry| entry.record.clone())
        .collect()
}

/// The newest prompt the transcript shows, read just before the group's prompt is sent.
pub(super) fn prompt_before(client: &dyn WorkerClient, agent_id: &str) -> Option<PromptBefore> {
    let history = worker_request(
        client,
        &ReadAgentHistory {
            before_ms: None,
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

/// A `prompts` id's place in the order the worker took prompts: its start, then its count. Another
/// worker's or a sandbox's names it before its own; one conversation's are all of one.
pub(super) fn listed_order(id: &str) -> Option<(u64, u64)> {
    let own = id.rsplit(['/', ':']).next()?;
    let (epoch, count) = own.split_once('-')?;
    Some((u64::from_str_radix(epoch, 16).ok()?, count.parse().ok()?))
}

/// The newest id the worker's `prompts` listing has for the conversation, read just before the
/// group's prompt is sent.
pub(super) fn listed_before(client: &dyn WorkerClient, key: &str) -> Option<ListedBefore> {
    let listed = worker_request(
        client,
        &ListPrompts {
            conversation_key: Some(key.to_owned()),
            prompts: None,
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
            prompts: None,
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
            && turn.prompt_hash.as_ref() == Some(&prompt.text_hash)
        {
            copies += 1;
        }
    }
    Ok((copies, later))
}

/// The record of the final reply each collected message is, or is a piece of: one too long for
/// one read comes in several, and only the last names it. None for a tool's images, an error, or
/// a note of the harness.
fn final_records(collected: &[AgentMessage]) -> Vec<Option<String>> {
    let part = |message: &AgentMessage| {
        let rest = message.id.strip_prefix("vendetta-part:")?;
        rest.rsplit_once(':').map(|(whole, _)| whole.to_owned())
    };
    let record = |at: usize| {
        let whole = part(&collected[at]);
        let last = collected[at..]
            .iter()
            .take_while(|message| whole.is_some() && part(message) == whole)
            .last()
            .unwrap_or(&collected[at]);
        let reference = last.final_reference.as_ref().filter(|_| !last.error)?;
        Some(reference.record_id.clone())
    };
    (0..collected.len()).map(record).collect()
}

/// What the transcript says of the replies to the group's prompt: the first prompt with
/// its hash after the prompt before it (by the turn's start when that isn't known), up to the
/// next prompt of any kind. `finals` are the records of the replies read: one the first read
/// doesn't place reads the most there are. None while the transcript can't say: unreadable, or the
/// group's prompt not in it.
fn group_replies(
    feed: &dyn WorkerClient,
    key: &str,
    agent_id: &str,
    turn: &GroupTurn,
    finals: &HashSet<&String>,
    heartbeat: &Heartbeat,
) -> Option<GroupReplies> {
    // Who sent what, in the order the worker took them: prompts sent after the group's, and
    // ones with its words sent between the read before it and it.
    let (copies_before, mut later_hashes) = match listed_around(feed, key, turn) {
        Ok(around) => around,
        Err(err) => {
            eprintln!("vendetta-telegram-group: prompts error: {err:#}");
            return None;
        }
    };
    // A shared chat's prompt is listed with its sender line, or hashed here without.
    let ours = |entry: &HistoryMessage| {
        turn.prompt_hash.as_ref().is_some_and(|hash| {
            *hash == shown_hash(entry)
                || *hash == vendetta_protocol::reference::prompt_hash(&entry.text)
        })
    };
    let mut another_since = false;
    for (round, limit) in HISTORY_READS.into_iter().enumerate() {
        heartbeat.beat();
        let last = round + 1 == HISTORY_READS.len();
        let history = match worker_request(
            feed,
            &ReadAgentHistory {
                before_ms: None,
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
                return None;
            }
        };
        if !history.supported {
            return None;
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
                return None;
            }
            continue;
        }
        let shown = records_of(entries);
        if !whole && !last && !finals.iter().all(|record| shown.contains(*record)) {
            continue;
        }
        let (group, later) = after.split_at(end.unwrap_or(after.len()));
        let later = records_of(later);
        // Given into a turn of another prompt's: what comes next may answer that one.
        let joined = entries[start].joined;
        let stopped = turn.stopped || group.iter().any(|entry| entry.error);
        let first = after.iter().enumerate().find_map(|(at, entry)| {
            let is_later = end.is_some_and(|end| at > end);
            if entry.interrupted && !(is_later && stopped) {
                Some(First::Interrupt {
                    last: at + 1 == after.len(),
                })
            } else if entry.interrupted {
                Some(First::Another)
            } else if entry.owner || entry.response || entry.error {
                None
            } else if is_later || joined {
                Some(First::Another)
            } else {
                Some(First::Group)
            }
        });
        return Some(GroupReplies {
            group: if joined {
                HashSet::new()
            } else {
                records_of(group)
            },
            followed: end.is_some(),
            passed: finals.iter().any(|record| later.contains(*record)),
            first,
        });
    }
    if another_since {
        // Another prompt came since the group's was sent, and the group's isn't to be found.
        Some(GroupReplies {
            group: HashSet::new(),
            followed: true,
            passed: false,
            first: Some(First::Another),
        })
    } else {
        eprintln!(
            "vendetta-telegram-group: the group's prompt is not yet in {agent_id}'s transcript"
        );
        None
    }
}
