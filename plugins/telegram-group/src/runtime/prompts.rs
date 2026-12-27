//! Group prompt queuing, album flushing, and busy-agent waiting management.

use super::{
    ActionJob, AlbumKey, GroupTurn, PendingAlbum, PendingSend, WorkerClient,
    find_binding_with_status,
    outbound::enqueue_plain,
    turns::{OpenTurns, agent_is_busy_or_waiting},
};
use crate::{
    config::{GroupBinding, Settings},
    resolve::{BindingStatus, ResolvedBindings, TargetAgent},
    state::{Listed, OwnerNote},
    telegram_io::{InboundMedia, format_group_prompt},
};
use anyhow::Result;
use serde_json::json;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};
use vendetta_protocol::{State, now_ms};
use vendetta_telegram_bot::api::{BotClient, RequestBody};

/// A member's message waiting for its agent, kept in memory only: prompts are never persisted,
/// so a stop asks for what still waits again (`say_unsent`).
#[derive(Clone, Debug)]
pub(super) struct GroupPrompt {
    pub(super) chat_id: i64,
    pub(super) thread_id: Option<i64>,
    pub(super) message_id: i64,
    pub(super) text: String,
    pub(super) media: InboundMedia,
    /// How often the worker refused it although the agent was listed ready.
    pub(super) refusals: u8,
}

/// Members' messages waiting per group while its agent is busy, and each one handed to the
/// actions thread until its outcome comes back, so a refusal puts it back in line.
#[derive(Default)]
pub(super) struct Waiting {
    pub(super) queues: HashMap<i64, VecDeque<GroupPrompt>>,
    pub(super) sent: HashMap<String, GroupPrompt>,
    /// Groups whose agent refused a message although listed ready: theirs wait for a fresh list.
    pub(super) held: HashSet<i64>,
}

const MAX_WAITING_PER_GROUP: usize = 20;
pub(super) const MAX_REFUSALS: u8 = 3;
const OWNER_NOTE_TIMEOUT: Duration = Duration::from_secs(2);
const NOTE_RETRY: Duration = Duration::from_secs(30);
const UNSENT: &str = "Vendetta restarted before this was sent. Please send it again.";
/// For all the replies of a stop together.
const SAY_UNSENT: Duration = Duration::from_millis(1500);
const CONFIRM: Duration = Duration::from_secs(1);

/// Tells the owner, never the group, about what kept a member's message from its agent: an alert
/// in the agent's chat when one is known, else the root chat. Whether the worker took it.
pub(super) fn tell_owner(feed: &dyn WorkerClient, agent: Option<&str>, note: &str) -> bool {
    eprintln!("vendetta-telegram-group: {note}");
    let mut text: String = note.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() > 300 {
        text = text.chars().take(299).collect::<String>() + "…";
    }
    let told = feed.call_timeout(
        "alert",
        json!({"text": text, "agent": agent}),
        OWNER_NOTE_TIMEOUT,
    );
    if let Err(err) = &told {
        eprintln!("vendetta-telegram-group: could not alert the owner: {err:#}");
    }
    told.is_ok()
}

/// What the owner is still to be told of requests and answers lost. Saved with the turns, so a
/// note the worker did not take is told at the next start.
#[derive(Clone, Default)]
pub(super) struct OwnerNotes {
    pub(super) waiting: Vec<OwnerNote>,
    retry_at: Option<Instant>,
}

impl OwnerNote {
    fn unposted(agent: Option<&str>, chat_id: i64) -> Self {
        Self {
            agent: agent.map(str::to_owned),
            text: format!(
                "Telegram group {chat_id}: an answer to a member's message may not have been posted."
            ),
        }
    }
}

impl OwnerNotes {
    pub(super) fn new(waiting: Vec<OwnerNote>) -> Self {
        Self {
            waiting,
            retry_at: None,
        }
    }

    fn add(&mut self, note: OwnerNote) {
        if !self.waiting.contains(&note) {
            self.waiting.push(note);
        }
    }

    /// An answer the group did not get, or may not have: `agent`'s, or one Telegram did not take.
    pub(super) fn unposted(&mut self, agent: Option<&str>, chat_id: i64) {
        self.add(OwnerNote::unposted(agent, chat_id));
    }

    /// An answer a stop left unsent, whole or in part. Takes the place of a note of the same chat
    /// that it may be.
    pub(super) fn not_posted(&mut self, chat_id: i64) {
        let unsure = OwnerNote::unposted(None, chat_id);
        self.waiting.retain(|note| *note != unsure);
        self.add(OwnerNote {
            agent: None,
            text: format!(
                "Telegram group {chat_id}: an answer to a member's message was not posted, or only in part."
            ),
        });
    }

    /// A member's message `agent` did not take, or may not have.
    pub(super) fn undelivered(&mut self, agent: &str, chat_id: i64) {
        self.add(OwnerNote {
            agent: Some(agent.to_owned()),
            text: format!(
                "Telegram group {chat_id}: a member's message may not have reached the agent; it was not sent again."
            ),
        });
    }

    /// Tells why a message did not reach `agent`. Should the worker not take it, a note waits
    /// without the reason, whose words are not ours to save.
    pub(super) fn tell_now(
        &mut self,
        feed: &dyn WorkerClient,
        agent: &str,
        chat_id: i64,
        why: &str,
    ) {
        if !tell_owner(feed, Some(agent), why) {
            self.undelivered(agent, chat_id);
        }
    }

    /// Tells what waits, up to the first note the worker does not take.
    pub(super) fn tell(&mut self, feed: &dyn WorkerClient) {
        if self.retry_at.is_some_and(|at| Instant::now() < at) {
            return;
        }
        self.retry_at = None;
        while let Some(note) = self.waiting.first() {
            if !tell_owner(feed, note.agent.as_deref(), &note.text) {
                self.retry_at = Some(Instant::now() + NOTE_RETRY);
                return;
            }
            self.waiting.remove(0);
        }
    }
}

/// Whether a new message to this binding must wait: its agent is working, waiting on the owner or
/// a usage limit's reset, in a state not yet known, or still on a group turn that has not finished.
pub(super) fn binding_busy(
    status: &BindingStatus,
    resolved: &ResolvedBindings,
    active_turns: &OpenTurns,
) -> bool {
    let BindingStatus::Exact(target) = status else {
        return false;
    };
    if resolved.conflicted_keys.contains(target.conversation_key()) {
        return false;
    }
    // A turn stays open until its answer is read: another in its place would lose that answer.
    takes_none(target) || active_turns.contains_key(target.conversation_key())
}

/// Whether the agent takes no message now, whatever group turn is open.
fn takes_none(target: &TargetAgent) -> bool {
    match target {
        TargetAgent::Live(agent) => {
            agent_is_busy_or_waiting(agent)
                || matches!(agent.state, State::Limited | State::Unknown)
        }
        TargetAgent::History(_) => false,
    }
}

/// The conversations a waiting message could go to now, were no request of theirs still open.
pub(super) fn held_back(
    settings: &Settings,
    resolved: &ResolvedBindings,
    waiting: &Waiting,
) -> HashSet<String> {
    let queues = waiting.queues.iter().filter(|(_, queue)| !queue.is_empty());
    queues
        .filter(|(chat_id, _)| !waiting.held.contains(chat_id))
        .filter_map(|(chat_id, _)| find_binding_with_status(settings, resolved, *chat_id))
        .filter_map(|(_, status)| match status {
            BindingStatus::Exact(target) if !takes_none(target) => Some(target.conversation_key()),
            _ => None,
        })
        .filter(|key| !resolved.conflicted_keys.contains(*key))
        .map(str::to_owned)
        .collect()
}

pub(super) struct PromptDispatch<'a> {
    pub(super) feed: &'a dyn WorkerClient,
    pub(super) bot: &'a BotClient,
    pub(super) resolved: &'a ResolvedBindings,
    pub(super) in_flight_keys: &'a mut HashSet<String>,
    pub(super) active_turns: &'a mut OpenTurns,
    pub(super) waiting: &'a mut Waiting,
    pub(super) action_tx: &'a mpsc::Sender<ActionJob>,
}

pub(super) struct AlbumWindow {
    pub(super) quiet: Duration,
    pub(super) deadline: Duration,
    pub(super) now: Instant,
}

/// Sends a member's message to the group's agent, or puts it in line behind the ones waiting
/// while the agent is busy: the group sees only a reaction, never why.
pub(super) fn submit_group_prompt(
    dispatch: &mut PromptDispatch<'_>,
    binding: &GroupBinding,
    status: &BindingStatus,
    cursors: &HashMap<String, String>,
    prompt: GroupPrompt,
) {
    let queued = dispatch
        .waiting
        .queues
        .get(&prompt.chat_id)
        .map_or(0, VecDeque::len);
    if queued == 0 && !binding_busy(status, dispatch.resolved, dispatch.active_turns) {
        start_group_prompt(dispatch, binding, status, cursors, prompt);
        return;
    }
    if queued >= MAX_WAITING_PER_GROUP {
        let _ = dispatch
            .bot
            .set_message_reaction(prompt.chat_id, prompt.message_id, "👎", false);
        let agent = match status {
            BindingStatus::Exact(target) => Some(target.conversation_key()),
            _ => None,
        };
        tell_owner(
            dispatch.feed,
            agent,
            &format!(
                "Telegram group {}: {MAX_WAITING_PER_GROUP} messages already wait for the busy agent; a member's message was dropped.",
                prompt.chat_id
            ),
        );
        return;
    }
    let _ = dispatch
        .bot
        .set_message_reaction(prompt.chat_id, prompt.message_id, "👀", false);
    dispatch
        .waiting
        .queues
        .entry(prompt.chat_id)
        .or_default()
        .push_back(prompt);
}

/// Hands each group's oldest waiting message to its agent once the agent is free: not listed
/// busy, and no group turn of its own still open. Its transcript is read afresh just before the
/// message goes, so what the agent wrote for the owner meanwhile never counts as the group's reply.
pub(super) fn release_waiting(
    dispatch: &mut PromptDispatch<'_>,
    settings: &Settings,
    cursors: &mut HashMap<String, String>,
) {
    let chats: Vec<i64> = dispatch.waiting.queues.keys().copied().collect();
    for chat_id in chats {
        let Some((binding, status)) =
            find_binding_with_status(settings, dispatch.resolved, chat_id)
        else {
            dispatch.waiting.queues.remove(&chat_id);
            continue;
        };
        // A binding matching no agent, several, or a conflicting one: wait until it is one again.
        let BindingStatus::Exact(target) = status else {
            continue;
        };
        let key = target.conversation_key();
        if dispatch.waiting.held.contains(&chat_id)
            || dispatch.resolved.conflicted_keys.contains(key)
            || binding_busy(status, dispatch.resolved, dispatch.active_turns)
            || dispatch.in_flight_keys.contains(key)
        {
            continue;
        }
        if dispatch
            .waiting
            .queues
            .get(&chat_id)
            .is_some_and(|q| !q.is_empty())
        {
            cursors.remove(key);
        }
        let Some(queue) = dispatch.waiting.queues.get_mut(&chat_id) else {
            continue;
        };
        let Some(prompt) = queue.pop_front() else {
            dispatch.waiting.queues.remove(&chat_id);
            continue;
        };
        if queue.is_empty() {
            dispatch.waiting.queues.remove(&chat_id);
        }
        start_group_prompt(dispatch, binding, status, cursors, prompt);
    }
}

/// The messages taken that never went to their agent, by chat, each with its topic: still with the
/// actions thread, waiting for a busy agent, or albums still being collected.
pub(super) fn unsent(
    waiting: &Waiting,
    albums: &HashMap<AlbumKey, PendingAlbum>,
) -> HashMap<i64, Vec<(Option<i64>, i64)>> {
    let mut unsent: HashMap<i64, Vec<(Option<i64>, i64)>> = HashMap::new();
    for prompt in waiting
        .sent
        .values()
        .chain(waiting.queues.values().flatten())
    {
        unsent
            .entry(prompt.chat_id)
            .or_default()
            .push((prompt.thread_id, prompt.message_id));
    }
    for ((chat_id, thread_id, ..), album) in albums {
        if let Some(message_id) = album.addressed_message_id {
            unsent
                .entry(*chat_id)
                .or_default()
                .push((*thread_id, message_id));
        }
    }
    unsent
}

/// A stop's last requests, side by side and best effort: asks for each of `unsent` again, and
/// confirms to Telegram the updates below `confirm`.
pub(super) fn say_unsent(
    bot: &BotClient,
    unsent: &HashMap<i64, Vec<(Option<i64>, i64)>>,
    confirm: Option<i64>,
) -> Result<()> {
    // The loop's own client refuses requests once it stops.
    let bot = bot.clone_with_stop(Arc::default())?;
    let deadline = Instant::now() + SAY_UNSENT;
    thread::scope(|scope| {
        if let Some(offset) = confirm {
            let until = Instant::now() + CONFIRM;
            let bot = &bot;
            scope.spawn(move || {
                let _ = bot.get_updates_with_deadline(Some(offset), 0, 1, &["message"], until);
            });
        }
        for (chat_id, messages) in unsent {
            let bot = &bot;
            scope.spawn(move || {
                for (thread_id, message_id) in messages {
                    let mut reply = json!({
                        "chat_id": chat_id, "text": UNSENT, "reply_to_message_id": message_id
                    });
                    if let Some(thread_id) = thread_id {
                        reply["message_thread_id"] = json!(thread_id);
                    }
                    let _ = bot.request_body("sendMessage", RequestBody::Json(&reply), deadline);
                }
            });
        }
    });
    Ok(())
}

fn start_group_prompt(
    dispatch: &mut PromptDispatch<'_>,
    binding: &GroupBinding,
    status: &BindingStatus,
    cursors: &HashMap<String, String>,
    prompt: GroupPrompt,
) {
    let PromptDispatch {
        feed,
        bot,
        resolved,
        in_flight_keys,
        active_turns,
        waiting,
        action_tx,
    } = dispatch;
    let chat_id = prompt.chat_id;
    let problem = match status {
        BindingStatus::Exact(target)
            if !resolved.conflicted_keys.contains(target.conversation_key()) =>
        {
            let target_key = target.conversation_key().to_owned();
            let needs_resume = !target.is_live();
            let already_baselined = cursors.contains_key(&target_key);
            in_flight_keys.insert(target_key.clone());
            active_turns.open(
                target_key.clone(),
                GroupTurn {
                    chat_id,
                    thread_id: prompt.thread_id,
                    reply_to_message_id: Some(prompt.message_id),
                    idle_since: None,
                    worked: false,
                    stopped: false,
                    holds_since: None,
                    held_until_ms: None,
                    last_typing_at: None,
                    submitted: false,
                    replied: false,
                    started_ms: now_ms(),
                    prompt_hash: None,
                    prompt_before: None,
                    listed: Listed::default(),
                    process_key: String::new(),
                    unsettled: None,
                },
            );
            waiting.sent.insert(target_key.clone(), prompt.clone());
            let _ = action_tx.send(ActionJob::DeliverPrompt {
                chat_id,
                thread_id: prompt.thread_id,
                message_id: prompt.message_id,
                binding: binding.clone(),
                prompt_text: prompt.text,
                media: prompt.media,
                target_key,
                needs_resume,
                already_baselined,
            });
            return;
        }
        BindingStatus::Exact(_) | BindingStatus::Conflicted(_) => {
            "its binding conflicts with another group's; resolve the conflict in config.toml"
                .to_owned()
        }
        BindingStatus::None => "no agent matches its binding".to_owned(),
        BindingStatus::Ambiguous(count) => {
            format!("its binding matches {count} agents; narrow the title or id")
        }
        BindingStatus::Invalid(err) => format!("its binding is invalid: {err}"),
    };
    let _ = bot.set_message_reaction(chat_id, prompt.message_id, "👎", false);
    tell_owner(
        *feed,
        None,
        &format!("Telegram group {chat_id}: a member's message reached no agent, as {problem}."),
    );
}

pub(super) fn flush_pending_albums(
    dispatch: &mut PromptDispatch<'_>,
    settings: &Settings,
    cursors: &HashMap<String, String>,
    pending_albums: &mut HashMap<AlbumKey, PendingAlbum>,
    outbound_queue: &mut VecDeque<PendingSend>,
    window: AlbumWindow,
) {
    let AlbumWindow {
        quiet: album_quiet,
        deadline: album_deadline,
        now,
    } = window;
    let ready_keys: Vec<AlbumKey> = pending_albums
        .iter()
        .filter(|(_, album)| {
            now.duration_since(album.last) >= album_quiet
                || now.duration_since(album.first) >= album_deadline
        })
        .map(|(k, _)| k.clone())
        .collect();

    for key in ready_keys {
        let Some(album) = pending_albums.remove(&key) else {
            continue;
        };
        let Some(message_id) = album.addressed_message_id else {
            // Unaddressed album in the group: discard without downloading.
            continue;
        };
        let (chat_id, thread_id, _, _) = key;
        let Some((binding, status)) =
            find_binding_with_status(settings, dispatch.resolved, chat_id)
        else {
            continue;
        };
        if album.members.len() > 10 {
            let _ = dispatch
                .bot
                .set_message_reaction(chat_id, message_id, "👎", false);
            enqueue_plain(
                outbound_queue,
                chat_id,
                thread_id,
                Some(message_id),
                "The album exceeds ten items; nothing was submitted.",
            );
            continue;
        }
        let sender = album
            .members
            .first()
            .map(|m| m.sender.as_str())
            .unwrap_or("user");
        let captions: Vec<&str> = album
            .members
            .iter()
            .map(|m| m.caption.as_str())
            .filter(|c| !c.is_empty())
            .collect();
        let combined_caption = captions.join("\n");
        let quoted = album.members.iter().find_map(|m| m.quoted_reply.as_deref());

        let mut media = InboundMedia::default();
        if let Some(rp) = album.members.iter().find_map(|m| m.reply_photo.clone()) {
            media.photos.push(rp);
        }
        if let Some(rd) = album.members.iter().find_map(|m| m.reply_document.clone()) {
            let reply_caption = album.members.iter().find_map(|m| m.reply_caption.clone());
            media.documents.push(crate::telegram_io::GroupDocument {
                label: "Quoted document".into(),
                document: rd,
                caption: reply_caption,
            });
        }
        for (idx, member) in album.members.iter().enumerate() {
            if let Some(photo) = &member.photo {
                media.photos.push(photo.clone());
            }
            if let Some(doc) = &member.document {
                media.documents.push(crate::telegram_io::GroupDocument {
                    label: format!("Album member {} document", idx + 1),
                    document: doc.clone(),
                    caption: (!member.caption.is_empty()).then(|| member.caption.clone()),
                });
            }
        }
        if media.photos.len() > 10 || media.documents.len() > 10 {
            let _ = dispatch
                .bot
                .set_message_reaction(chat_id, message_id, "👎", false);
            enqueue_plain(
                outbound_queue,
                chat_id,
                thread_id,
                Some(message_id),
                "The album and references exceed ten attachments; nothing was submitted.",
            );
            continue;
        }
        let prompt_text = format_group_prompt(sender, &combined_caption, quoted, !media.is_empty());
        let msg_id = if message_id > 0 {
            message_id
        } else {
            album.first_message_id
        };
        submit_group_prompt(
            dispatch,
            binding,
            status,
            cursors,
            GroupPrompt {
                chat_id,
                thread_id,
                message_id: msg_id,
                text: prompt_text,
                media,
                refusals: 0,
            },
        );
    }
}
