//! Runtime event loop for `vendetta-telegram-group`.
//!
//! Uses two control-socket connections (`feed` for subscriptions and reads,
//! `actions` for `resume_agent` and `plugin_prompt`), a background Telegram
//! `getUpdates` poller thread, a 120s `Heartbeat`, and `watch_termination`.

use crate::{
    PLUGIN,
    config::{GroupBinding, Settings, validate},
    resolve::{BindingStatus, ResolvedBindings, resolve_all_bindings},
    state::{Listed, PromptBefore, StateStore},
    telegram_io::{
        AlbumMember, InboundAction, InboundMedia, KnownMessages, RecentMessages, decode_update,
        get_updates_long_poll,
    },
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use vendetta_media::photo_cache::Cache as PhotoCache;
use vendetta_plugin_rt::{config_flag, plugin_table};
use vendetta_protocol::{
    AgentInfo, Event, Topic,
    rpc::{
        Request as RpcRequest,
        agents::{HistoryListing, ListAgents, ListHistory},
    },
};
use vendetta_protocol_rt::{Client, Heartbeat, terminating};
use vendetta_telegram_bot::api::{BotClient, BotIdentity};

const HEARTBEAT_LIMIT: Duration = Duration::from_secs(120);
const POLL_TIMEOUT_SECS: u64 = 25;
const POLL_ERROR_BACKOFF: Duration = Duration::from_secs(2);
const EVENT_WAIT: Duration = Duration::from_millis(150);
const TYPING_INTERVAL: Duration = Duration::from_secs(4);
const TURN_REPLY_TTL: Duration = Duration::from_secs(600);
const READ_RETRY: Duration = Duration::from_secs(2);
const FINISHING_TURN_GRACE: Duration = Duration::from_secs(8);
const RESUME_WAIT: Duration = Duration::from_secs(30);
const RESUME_POLL: Duration = Duration::from_millis(150);
const RPC_TIMEOUT: Duration = Duration::from_secs(30);
const HISTORY_LIMIT: usize = 200;
const ALBUM_QUIET: Duration = Duration::from_secs(2);
const ALBUM_DEADLINE: Duration = Duration::from_secs(10);
const MAX_PENDING_ALBUMS: usize = 128;

mod actions;
mod delivery;
mod outbound;
mod prompts;
mod service;
mod turns;

use actions::{SendGate, actions_worker};
use delivery::{deliver_for_conversation, deliver_new_replies, sync_baselines};
use outbound::{PendingSend, drain_outbound_queue_with_retry_bounds, enqueue_plain};
use prompts::{
    GroupPrompt, MAX_REFUSALS, Waiting, flush_pending_albums, release_waiting, say_unsent,
    submit_group_prompt, tell_owner, unsent,
};
use service::{handle_service_call, service_declaration};
use turns::{
    agent_is_busy_or_waiting, end_turns_busy_again, flush_finishing_turns, refresh_typing,
    restore_persisted_turns, sync_persisted_turns,
};

pub(crate) trait WorkerClient: Send + 'static {
    fn subscribe(&self, topics: &[Topic]) -> Result<()>;
    fn call(&self, method: &str, params: Value) -> Result<Value>;
    fn call_timeout(&self, method: &str, params: Value, timeout: Duration) -> Result<Value>;
    fn next_event(&self, timeout: Duration) -> Result<Option<Event>>;
    fn drain_events(&self) -> Result<Vec<Event>>;
    fn closed(&self) -> bool;
}

impl WorkerClient for Client {
    fn subscribe(&self, topics: &[Topic]) -> Result<()> {
        Client::subscribe(self, topics)
    }

    fn call(&self, method: &str, params: Value) -> Result<Value> {
        Client::call(self, method, params)
    }

    fn call_timeout(&self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        Client::call_timeout(self, method, params, timeout)
    }

    fn next_event(&self, timeout: Duration) -> Result<Option<Event>> {
        Client::next_event(self, timeout)
    }

    fn drain_events(&self) -> Result<Vec<Event>> {
        Client::drain_events(self)
    }

    fn closed(&self) -> bool {
        Client::closed(self)
    }
}

fn worker_request<R: RpcRequest>(
    client: &dyn WorkerClient,
    request: &R,
    timeout: Duration,
) -> Result<R::Reply> {
    let params = request.params()?;
    let reply = client.call_timeout(R::METHOD, params, timeout)?;
    Ok(serde_json::from_value(reply)?)
}

/// Runtime tuning parameters (overridable in loopback tests).
#[derive(Clone, Copy, Debug)]
pub(crate) struct PollConfig {
    pub poll_timeout_secs: u64,
    pub poll_error_backoff: Duration,
    pub event_wait: Duration,
    pub typing_interval: Duration,
    pub finishing_turn_grace: Duration,
    /// How soon replies a read could not yet tell the group's are read again.
    pub read_retry: Duration,
    pub album_quiet: Duration,
    pub album_deadline: Duration,
    pub resume_wait: Duration,
    pub resume_poll: Duration,
    pub retry_min: Duration,
    pub retry_max: Duration,
}

impl Default for PollConfig {
    fn default() -> Self {
        Self {
            poll_timeout_secs: POLL_TIMEOUT_SECS,
            poll_error_backoff: POLL_ERROR_BACKOFF,
            event_wait: EVENT_WAIT,
            typing_interval: TYPING_INTERVAL,
            finishing_turn_grace: FINISHING_TURN_GRACE,
            read_retry: READ_RETRY,
            album_quiet: ALBUM_QUIET,
            album_deadline: ALBUM_DEADLINE,
            resume_wait: RESUME_WAIT,
            resume_poll: RESUME_POLL,
            retry_min: Duration::from_secs(1),
            retry_max: Duration::from_secs(60),
        }
    }
}

#[derive(Clone, Debug)]
struct GroupTurn {
    chat_id: i64,
    thread_id: Option<i64>,
    reply_to_message_id: Option<i64>,
    idle_since: Option<Instant>,
    last_typing_at: Option<Instant>,
    submitted: bool,
    seen_busy: bool,
    replied: bool,
    started_ms: u64,
    /// `prompt_hash`es the group's prompt can show as in a transcript, once submitted.
    prompt_hashes: Vec<String>,
    /// The newest prompt the transcript showed just before the group's: none known, read by time.
    prompt_before: Option<PromptBefore>,
    /// The group's prompt's id in the worker's `prompts` listing, and the newest id listed
    /// just before it was sent.
    listed: Listed,
    /// While its replies can't be read, or told the group's: they are read again later.
    deferred: Option<Deferred>,
}

#[derive(Clone, Copy, Debug)]
struct Deferred {
    since: Instant,
    tried: Instant,
}

impl GroupTurn {
    /// Leaves its replies for a later read.
    fn defer(&mut self) {
        let tried = Instant::now();
        let since = self.deferred.map_or(tried, |deferred| deferred.since);
        self.deferred = Some(Deferred { since, tried });
    }
}

type AlbumKey = (i64, Option<i64>, i64, String);

struct PendingAlbum {
    first: Instant,
    last: Instant,
    first_message_id: i64,
    addressed_message_id: Option<i64>,
    message_ids: Vec<i64>,
    members: Vec<AlbumMember>,
}

enum ActionJob {
    DeliverPrompt {
        chat_id: i64,
        thread_id: Option<i64>,
        message_id: i64,
        binding: GroupBinding,
        prompt_text: String,
        media: InboundMedia,
        target_key: String,
        needs_resume: bool,
        already_baselined: bool,
    },
}

enum ActionOutcome {
    Submitted {
        chat_id: i64,
        thread_id: Option<i64>,
        message_id: i64,
        conversation_key: String,
        agent_id: String,
        baseline_cursor: Option<String>,
        prompt_hashes: Vec<String>,
        prompt_before: Option<PromptBefore>,
        listed: Listed,
    },
    Rejected {
        chat_id: i64,
        message_id: i64,
        conversation_key: String,
        reason: String,
    },
    Failed {
        chat_id: i64,
        message_id: i64,
        conversation_key: String,
        error: String,
        /// Whether the worker was asked to send it, so its agent may have it after all.
        offered: bool,
    },
    Uncertain {
        chat_id: i64,
        message_id: i64,
        conversation_key: String,
    },
}

/// Entry point invoked by `vendetta-telegram-group`.
pub fn run() -> Result<()> {
    let explicit = config_flag(
        "vendetta-telegram-group",
        env!("CARGO_PKG_VERSION"),
        "Telegram group bridge plugin; started by the notification worker",
    );
    vendetta_protocol_rt::supervise()?;
    let table = plugin_table::<Settings>(explicit.as_deref(), PLUGIN)?;
    let settings = table
        .settings
        .context("plugins.telegram-group is not configured")?;
    validate(&settings)?;

    let state = StateStore::open_default()?;
    let stop = Arc::new(AtomicBool::new(false));
    let token = settings.token.load(&stop)?;
    let bot = BotClient::new(token, stop.clone())?;
    let identity = bot.get_me()?;

    let feed = Client::from_env(PLUGIN)?;
    let actions = Client::from_env(PLUGIN)?;
    run_loop(
        settings,
        state,
        RuntimeClients {
            bot,
            identity,
            feed,
            actions,
        },
        stop,
        PollConfig::default(),
    )
}

pub(crate) struct RuntimeClients<F, A> {
    pub(crate) bot: BotClient,
    pub(crate) identity: BotIdentity,
    pub(crate) feed: F,
    pub(crate) actions: A,
}

pub(crate) fn run_loop<F: WorkerClient, A: WorkerClient>(
    settings: Settings,
    mut state: StateStore,
    clients: RuntimeClients<F, A>,
    stop: Arc<AtomicBool>,
    config: PollConfig,
) -> Result<()> {
    let RuntimeClients {
        bot,
        identity,
        feed,
        actions,
    } = clients;
    feed.subscribe(&[
        Topic::Agents,
        Topic::Transcripts,
        Topic::History,
        Topic::ServiceCalls,
        Topic::Resync,
    ])?;
    feed.call("set_services", json!({ "services": service_declaration() }))?;
    feed.call("report_health", json!({"state": "running"}))?;

    let heartbeat = Heartbeat::new("telegram-group", HEARTBEAT_LIMIT);
    let mut tracker = RecentMessages::default();
    state
        .data
        .addressed
        .retain_chats(|chat_id| find_binding(&settings, chat_id).is_some());

    let mut agents = fetch_agents(&feed)?;
    let mut history = fetch_history(&feed, &settings, &heartbeat)?;
    let (mut active_turns, mut cursors) =
        restore_persisted_turns(&state, config.finishing_turn_grace);
    let mut in_flight_keys: HashSet<String> = HashSet::new();
    let mut outbound_queue: VecDeque<PendingSend> = VecDeque::new();
    let mut pending_albums: HashMap<AlbumKey, PendingAlbum> = HashMap::new();
    let mut waiting = Waiting::default();

    let mut resolved = resolve_current(&settings, &agents, &history);

    // Baseline existing bound conversations at startup so historical messages are never replayed,
    // while keeping persisted pre-turn cursors for turns that were active across a restart.
    sync_baselines(
        &feed,
        &agents,
        &resolved,
        &in_flight_keys,
        &mut cursors,
        &heartbeat,
    );
    if !active_turns.is_empty() {
        deliver_new_replies(
            &feed,
            &mut delivery::DeliveryState {
                outbound_queue: &mut outbound_queue,
                cursors: &mut cursors,
                active_turns: &mut active_turns,
            },
            &agents,
            &resolved,
            delivery::ReplyFilter {
                resync: true,
                transcript_processes: &HashSet::new(),
            },
            &heartbeat,
            config.read_retry,
        );
        drain_outbound_queue_with_retry_bounds(
            &bot,
            &mut tracker,
            &mut outbound_queue,
            &heartbeat,
            config.retry_min,
            config.retry_max,
        );
    }
    sync_persisted_turns(&mut state, &active_turns, &cursors, &outbound_queue)?;

    let (ask_tx, ask_rx) = mpsc::channel::<Option<i64>>();
    let (poll_tx, poll_rx) = mpsc::channel::<Vec<Value>>();
    let poll_bot = bot.clone_client()?;
    // Whether Telegram has yet to answer a poll from the newest offset, which confirms what is
    // below it.
    let unconfirmed = Arc::new(AtomicBool::new(true));
    let poll_unconfirmed = unconfirmed.clone();
    let _ = ask_tx.send(state.next_offset());
    let poll_stop = stop.clone();
    let poll_timeout = config.poll_timeout_secs;
    let poll_backoff = config.poll_error_backoff;
    // Never joined: it sits in a long poll. What that still brings is not confirmed, so the next
    // run gets it.
    thread::Builder::new()
        .name("telegram-group-poll".into())
        .spawn(move || {
            poll_updates_loop(
                poll_bot,
                poll_timeout,
                poll_backoff,
                ask_rx,
                &poll_unconfirmed,
                poll_tx,
                poll_stop,
            );
        })
        .context("Start Telegram poll thread")?;

    let (action_tx, action_rx) = mpsc::channel::<ActionJob>();
    let (outcome_tx, outcome_rx) = mpsc::channel::<ActionOutcome>();
    let gate = Arc::new(SendGate::new(stop.clone()));
    let action_gate = gate.clone();
    let action_bot = bot.clone_client()?;
    let media_cache = PhotoCache::new(state.media_dir())?;
    let action_typing_interval = config.typing_interval;
    let action_resume_wait = config.resume_wait;
    let action_resume_poll = config.resume_poll;
    let action_handle = thread::Builder::new()
        .name("telegram-group-actions".into())
        .spawn(move || {
            actions_worker(
                actions,
                action_bot,
                media_cache,
                action_rx,
                outcome_tx,
                actions::ActionTimings {
                    typing_interval: action_typing_interval,
                    resume_wait: action_resume_wait,
                    resume_poll: action_resume_poll,
                },
                &action_gate,
            );
        })
        .context("Start Telegram group actions thread")?;

    let result = (|| -> Result<()> {
        while !gate.stopping() {
            heartbeat.beat();
            ensure!(!feed.closed(), "Control connection closed");

            // 1. Process inbound Telegram updates from the poller thread.
            while let Ok(updates) = poll_rx.try_recv() {
                unconfirmed.store(true, Ordering::Release);
                for update in updates {
                    if gate.stopping() {
                        // The rest is not confirmed: the next run gets it.
                        break;
                    }
                    heartbeat.beat();
                    let decoded = decode_update(
                        &update,
                        &identity,
                        |chat_id| find_binding(&settings, chat_id),
                        &settings.allowed_user_ids,
                        KnownMessages {
                            bot: &tracker,
                            addressed: &state.data.addressed,
                        },
                    );
                    let decoded = match decoded {
                        Ok(decoded) => decoded,
                        Err(err) => {
                            eprintln!("vendetta-telegram-group: ignore malformed update: {err:#}");
                            continue;
                        }
                    };
                    state.set_last_update_id(decoded.update_id)?;
                    let Some(inbound) = decoded.inbound else {
                        continue;
                    };
                    let Some((binding, status)) =
                        find_binding_with_status(&settings, &resolved, inbound.chat_id)
                    else {
                        continue;
                    };
                    if !matches!(inbound.action, InboundAction::AlbumMember(_)) {
                        state
                            .data
                            .addressed
                            .record(inbound.chat_id, inbound.message_id);
                    }
                    match inbound.action {
                        InboundAction::Help => {
                            let uname = identity.username.as_deref().unwrap_or("bot");
                            let text = format!(
                                "To prompt the bound agent, mention @{uname}, or reply to one of my messages or to your own message that was addressed to me.\nCommands: /status, /help"
                            );
                            enqueue_plain(
                                &mut outbound_queue,
                                inbound.chat_id,
                                inbound.thread_id,
                                Some(inbound.message_id),
                                &text,
                            );
                        }
                        InboundAction::Status => {
                            let msg = format_status_message(status, inbound.chat_id);
                            enqueue_plain(
                                &mut outbound_queue,
                                inbound.chat_id,
                                inbound.thread_id,
                                Some(inbound.message_id),
                                &msg,
                            );
                        }
                        InboundAction::Prompt { text, media } => {
                            submit_group_prompt(
                                &mut prompts::PromptDispatch {
                                    feed: &feed,
                                    bot: &bot,
                                    resolved: &resolved,
                                    in_flight_keys: &mut in_flight_keys,
                                    active_turns: &mut active_turns,
                                    waiting: &mut waiting,
                                    action_tx: &action_tx,
                                },
                                binding,
                                status,
                                &cursors,
                                GroupPrompt {
                                    chat_id: inbound.chat_id,
                                    thread_id: inbound.thread_id,
                                    message_id: inbound.message_id,
                                    text,
                                    media,
                                    refusals: 0,
                                },
                            );
                        }
                        InboundAction::AlbumMember(member) => {
                            let key = (
                                inbound.chat_id,
                                inbound.thread_id,
                                inbound.user_id,
                                member.media_group_id.clone(),
                            );
                            let now = Instant::now();
                            if !pending_albums.contains_key(&key)
                                && pending_albums.len() >= MAX_PENDING_ALBUMS
                                && let Some(oldest) = pending_albums
                                    .iter()
                                    .min_by_key(|(_, a)| a.first)
                                    .map(|(k, _)| k.clone())
                            {
                                pending_albums.remove(&oldest);
                            }
                            let entry = pending_albums.entry(key).or_insert_with(|| PendingAlbum {
                                first: now,
                                last: now,
                                first_message_id: inbound.message_id,
                                addressed_message_id: None,
                                message_ids: Vec::new(),
                                members: Vec::new(),
                            });
                            entry.last = now;
                            if member.addressed && entry.addressed_message_id.is_none() {
                                entry.addressed_message_id = Some(inbound.message_id);
                            }
                            entry.members.push(*member);
                            entry.message_ids.push(inbound.message_id);
                            // A reply to an album names any one of its messages, the mention
                            // being in another's caption.
                            if entry.addressed_message_id.is_some() {
                                for id in &entry.message_ids {
                                    state.data.addressed.record(inbound.chat_id, *id);
                                }
                            }
                        }
                    }
                }
                // Asking confirms what the batch brought: all of it is taken and saved.
                let _ = ask_tx.send(state.next_offset());
            }

            // 1b. Flush completed albums whose quiet window or max deadline has elapsed.
            flush_pending_albums(
                &mut prompts::PromptDispatch {
                    feed: &feed,
                    bot: &bot,
                    resolved: &resolved,
                    in_flight_keys: &mut in_flight_keys,
                    active_turns: &mut active_turns,
                    waiting: &mut waiting,
                    action_tx: &action_tx,
                },
                &settings,
                &cursors,
                &mut pending_albums,
                &mut outbound_queue,
                prompts::AlbumWindow {
                    quiet: config.album_quiet,
                    deadline: config.album_deadline,
                    now: Instant::now(),
                },
            );

            // 2. Process completed prompt/resume actions.
            while let Ok(outcome) = outcome_rx.try_recv() {
                match outcome {
                    ActionOutcome::Submitted {
                        chat_id,
                        thread_id,
                        message_id,
                        conversation_key,
                        agent_id,
                        baseline_cursor,
                        prompt_hashes,
                        prompt_before,
                        listed,
                    } => {
                        in_flight_keys.remove(&conversation_key);
                        waiting.sent.remove(&conversation_key);
                        if let Some(cursor) = baseline_cursor {
                            cursors.entry(conversation_key.clone()).or_insert(cursor);
                        }
                        let _ = bot.set_message_reaction(chat_id, message_id, "👍", false);
                        let _ = bot.send_chat_action(chat_id, thread_id, "typing");
                        // Refresh agents so `is_busy` / `seen_busy` reflects the post-submit state
                        // (and newly resumed agents appear immediately for `deliver_for_conversation`).
                        if let Ok(fresh_agents) = fetch_agents(&feed) {
                            agents = fresh_agents;
                            resolved = resolve_current(&settings, &agents, &history);
                            end_turns_busy_again(&resolved, &mut active_turns);
                        }
                        let live_agent = agents
                            .iter()
                            .find(|a| a.conversation_key == conversation_key);
                        let read_agent_id = live_agent.map_or(agent_id.clone(), |a| a.id.clone());
                        let agent_cwd =
                            live_agent.map_or_else(std::path::PathBuf::new, |a| a.cwd.clone());
                        let is_sandboxed = live_agent.is_some_and(|a| a.sandbox.is_some());
                        let is_busy = live_agent.is_some_and(agent_is_busy_or_waiting);
                        let is_conflicted = resolved.conflicted_keys.contains(&conversation_key)
                            || resolved.conflicted_chats.contains(&chat_id);
                        if let Some(turn) = active_turns.get_mut(&conversation_key) {
                            turn.last_typing_at = Some(Instant::now());
                            turn.idle_since = None;
                            turn.submitted = true;
                            turn.prompt_hashes = prompt_hashes;
                            turn.prompt_before = prompt_before;
                            turn.listed = listed;
                            if is_busy {
                                turn.seen_busy = true;
                            }
                            // Keep the turn through this read: the agent list predates it, so
                            // an idle agent here may already be running and still replying.
                            deliver_for_conversation(
                                &feed,
                                &mut delivery::DeliveryState {
                                    outbound_queue: &mut outbound_queue,
                                    cursors: &mut cursors,
                                    active_turns: &mut active_turns,
                                },
                                delivery::ConversationTarget {
                                    key: &conversation_key,
                                    agent_id: &read_agent_id,
                                    agent_cwd: &agent_cwd,
                                    is_sandboxed,
                                    is_busy_or_waiting: true,
                                    is_conflicted,
                                },
                                &heartbeat,
                            );
                            if !is_busy
                                && active_turns
                                    .get(&conversation_key)
                                    .is_some_and(|turn| turn.replied)
                            {
                                // A reply came in after that list: list again to tell a turn that
                                // has finished from one still writing its later replies.
                                if let Ok(fresh_agents) = fetch_agents(&feed) {
                                    agents = fresh_agents;
                                    resolved = resolve_current(&settings, &agents, &history);
                                }
                                let busy_now = agents
                                    .iter()
                                    .find(|a| a.conversation_key == conversation_key)
                                    .is_some_and(agent_is_busy_or_waiting);
                                if busy_now {
                                    if let Some(turn) = active_turns.get_mut(&conversation_key) {
                                        turn.seen_busy = true;
                                    }
                                } else {
                                    // Done: read once more for what it wrote between the two.
                                    deliver_for_conversation(
                                        &feed,
                                        &mut delivery::DeliveryState {
                                            outbound_queue: &mut outbound_queue,
                                            cursors: &mut cursors,
                                            active_turns: &mut active_turns,
                                        },
                                        delivery::ConversationTarget {
                                            key: &conversation_key,
                                            agent_id: &read_agent_id,
                                            agent_cwd: &agent_cwd,
                                            is_sandboxed,
                                            is_busy_or_waiting: false,
                                            is_conflicted,
                                        },
                                        &heartbeat,
                                    );
                                    if active_turns
                                        .get(&conversation_key)
                                        .is_some_and(|turn| turn.deferred.is_none())
                                    {
                                        active_turns.remove(&conversation_key);
                                    }
                                }
                            }
                        }
                    }
                    ActionOutcome::Rejected {
                        chat_id,
                        message_id,
                        conversation_key,
                        reason,
                        ..
                    } => {
                        in_flight_keys.remove(&conversation_key);
                        active_turns.remove(&conversation_key);
                        match waiting.sent.remove(&conversation_key) {
                            // Listed ready but refused: it turned busy first; wait for it again.
                            Some(mut prompt) if prompt.refusals < MAX_REFUSALS => {
                                eprintln!(
                                    "vendetta-telegram-group: prompt for chat {chat_id} ({conversation_key}) refused ({reason}); waiting for the agent"
                                );
                                prompt.refusals += 1;
                                let _ = bot.set_message_reaction(chat_id, message_id, "👀", false);
                                waiting.held.insert(chat_id);
                                waiting
                                    .queues
                                    .entry(chat_id)
                                    .or_default()
                                    .push_front(prompt);
                            }
                            _ => {
                                let _ = bot.set_message_reaction(chat_id, message_id, "👎", false);
                                tell_owner(
                                    &feed,
                                    Some(&conversation_key),
                                    &format!(
                                        "Telegram group {chat_id}: the agent refused a member's message ({reason})."
                                    ),
                                );
                            }
                        }
                    }
                    ActionOutcome::Failed {
                        chat_id,
                        message_id,
                        conversation_key,
                        error,
                        ..
                    } => {
                        in_flight_keys.remove(&conversation_key);
                        active_turns.remove(&conversation_key);
                        waiting.sent.remove(&conversation_key);
                        let _ = bot.set_message_reaction(chat_id, message_id, "👎", false);
                        tell_owner(
                            &feed,
                            Some(&conversation_key),
                            &format!(
                                "Telegram group {chat_id}: a member's message did not reach the agent: {error}"
                            ),
                        );
                    }
                    ActionOutcome::Uncertain {
                        chat_id,
                        message_id,
                        conversation_key,
                    } => {
                        in_flight_keys.remove(&conversation_key);
                        active_turns.remove(&conversation_key);
                        waiting.sent.remove(&conversation_key);
                        let _ = bot.set_message_reaction(chat_id, message_id, "🤷", false);
                        tell_owner(
                            &feed,
                            Some(&conversation_key),
                            &format!(
                                "Telegram group {chat_id}: a member's message may not have reached the agent; it was not sent again."
                            ),
                        );
                    }
                }
            }

            // Flush any immediate responses before waiting on control-socket events.
            drain_outbound_queue_with_retry_bounds(
                &bot,
                &mut tracker,
                &mut outbound_queue,
                &heartbeat,
                config.retry_min,
                config.retry_max,
            );
            sync_persisted_turns(&mut state, &active_turns, &cursors, &outbound_queue)?;

            // 3. Wait for and drain control-socket events.
            let mut events = Vec::new();
            if let Some(first) = feed.next_event(config.event_wait)? {
                events.push(first);
                events.extend(feed.drain_events()?);
            }

            let mut refresh_agents = false;
            let mut refresh_history = false;
            let mut resync = false;
            let mut transcript_processes: HashSet<String> = HashSet::new();
            let mut service_calls: Vec<u64> = Vec::new();

            for event in events {
                match event {
                    Event::Agents => refresh_agents = true,
                    Event::History => refresh_history = true,
                    Event::Transcript { process_key } => {
                        transcript_processes.insert(process_key);
                    }
                    Event::ServiceCall { call, service } if service == PLUGIN => {
                        service_calls.push(call);
                    }
                    Event::ServiceCancelled { .. } => {}
                    Event::Resync => {
                        resync = true;
                        refresh_agents = true;
                        refresh_history = true;
                    }
                    _ => {}
                }
            }

            if refresh_agents {
                agents = fetch_agents(&feed)?;
                waiting.held.clear();
            }
            if refresh_history {
                history = fetch_history(&feed, &settings, &heartbeat)?;
            }

            if refresh_agents || refresh_history {
                resolved = resolve_current(&settings, &agents, &history);
            }
            if refresh_agents {
                end_turns_busy_again(&resolved, &mut active_turns);
            }

            for call in service_calls {
                heartbeat.beat();
                handle_service_call(
                    &feed,
                    &bot,
                    &mut tracker,
                    &settings,
                    &resolved,
                    call,
                    &heartbeat,
                );
            }

            // Baseline any newly bound or newly started live conversations (excluding in-flight resumes).
            sync_baselines(
                &feed,
                &agents,
                &resolved,
                &in_flight_keys,
                &mut cursors,
                &heartbeat,
            );

            // Read and deliver completed replies for bound agents whose transcript grew (or on resync).
            if resync || !transcript_processes.is_empty() {
                deliver_new_replies(
                    &feed,
                    &mut delivery::DeliveryState {
                        outbound_queue: &mut outbound_queue,
                        cursors: &mut cursors,
                        active_turns: &mut active_turns,
                    },
                    &agents,
                    &resolved,
                    delivery::ReplyFilter {
                        resync,
                        transcript_processes: &transcript_processes,
                    },
                    &heartbeat,
                    config.read_retry,
                );
            }

            // If a submitted turn that was seen busy has returned to idle without replying yet,
            // read its transcript once before retiring so replies written at turn end aren't missed.
            flush_finishing_turns(
                &feed,
                &mut outbound_queue,
                &resolved,
                &mut cursors,
                &mut active_turns,
                &heartbeat,
                config.read_retry,
            );

            // Keep typing indicator alive while a group-triggered turn is running,
            // and retire completed turns (`replied`, `seen_busy -> idle` after grace, else TTL).
            refresh_typing(
                &bot,
                &resolved,
                &mut active_turns,
                config.typing_interval,
                config.finishing_turn_grace,
            );

            // Hand each group's oldest waiting message to its agent once the agent is free.
            release_waiting(
                &mut prompts::PromptDispatch {
                    feed: &feed,
                    bot: &bot,
                    resolved: &resolved,
                    in_flight_keys: &mut in_flight_keys,
                    active_turns: &mut active_turns,
                    waiting: &mut waiting,
                    action_tx: &action_tx,
                },
                &settings,
                &mut cursors,
            );

            // Drain outbound queue each loop tick (handling 429 retry_after backoff).
            drain_outbound_queue_with_retry_bounds(
                &bot,
                &mut tracker,
                &mut outbound_queue,
                &heartbeat,
                config.retry_min,
                config.retry_max,
            );
            sync_persisted_turns(&mut state, &active_turns, &cursors, &outbound_queue)?;
        }
        Ok(())
    })();

    stop.store(true, Ordering::Release);
    drop(action_tx);
    // Only a prompt being sent is waited for, to know its outcome. A download or a resume before
    // it is not: past the gate its prompt never goes.
    if gate.close() {
        let _ = action_handle.join();
    }
    for outcome in outcome_rx.try_iter() {
        match outcome {
            ActionOutcome::Submitted {
                conversation_key,
                baseline_cursor,
                prompt_hashes,
                prompt_before,
                listed,
                ..
            } => {
                waiting.sent.remove(&conversation_key);
                if let Some(cursor) = baseline_cursor {
                    cursors.entry(conversation_key.clone()).or_insert(cursor);
                }
                if let Some(turn) = active_turns.get_mut(&conversation_key) {
                    turn.idle_since = None;
                    turn.submitted = true;
                    turn.prompt_hashes = prompt_hashes;
                    turn.prompt_before = prompt_before;
                    turn.listed = listed;
                }
            }
            // Its agent may have it: asked for again, it could be sent twice.
            ActionOutcome::Uncertain {
                conversation_key, ..
            }
            | ActionOutcome::Failed {
                conversation_key,
                offered: true,
                ..
            } => {
                waiting.sent.remove(&conversation_key);
            }
            ActionOutcome::Rejected { .. } | ActionOutcome::Failed { .. } => {}
        }
    }
    let _ = sync_persisted_turns(&mut state, &active_turns, &cursors, &outbound_queue);
    // Another worker taking the lease, which has not this one's state, would get what is not
    // confirmed again. A crash still leaves that.
    let confirm = state
        .next_offset()
        .filter(|_| unconfirmed.load(Ordering::Acquire));
    if let Err(err) = say_unsent(&bot, &unsent(&waiting, &pending_albums), confirm) {
        eprintln!("vendetta-telegram-group: could not say what was not sent: {err:#}");
    }
    result
}

/// Answers each offset `asked` with the next updates from it. Asking confirms every update below
/// the offset, which Telegram then forgets, so nothing is polled past what was asked. Its answer
/// clears `unconfirmed`.
fn poll_updates_loop(
    bot: BotClient,
    timeout_secs: u64,
    error_backoff: Duration,
    asked: mpsc::Receiver<Option<i64>>,
    unconfirmed: &AtomicBool,
    tx: mpsc::Sender<Vec<Value>>,
    stop: Arc<AtomicBool>,
) {
    while let Ok(offset) = asked.recv() {
        let updates = loop {
            if stop.load(Ordering::Relaxed) || terminating() {
                return;
            }
            let polled = get_updates_long_poll(&bot, offset, timeout_secs);
            if polled.is_ok() {
                unconfirmed.store(false, Ordering::Release);
            }
            match polled {
                Ok(updates) if updates.is_empty() => {}
                Ok(updates) => break updates,
                Err(err) => {
                    if stop.load(Ordering::Relaxed) || terminating() {
                        return;
                    }
                    eprintln!("vendetta-telegram-group: getUpdates error: {err:#}");
                    if vendetta_telegram_bot::api::wait_until(Instant::now() + error_backoff, &stop)
                        .is_err()
                    {
                        return;
                    }
                }
            }
        };
        if tx.send(updates).is_err() {
            return;
        }
    }
}

fn all_bindings(settings: &Settings) -> Vec<&GroupBinding> {
    settings.groups.iter().collect()
}

fn resolve_current(
    settings: &Settings,
    agents: &[AgentInfo],
    history: &[HistoryListing],
) -> ResolvedBindings {
    let bindings = all_bindings(settings);
    resolve_all_bindings(&bindings, agents, history)
}

fn find_binding(settings: &Settings, chat_id: i64) -> Option<&GroupBinding> {
    all_bindings(settings)
        .into_iter()
        .find(|b| b.chat_id == chat_id)
}

fn find_binding_with_status<'a>(
    settings: &'a Settings,
    resolved: &'a ResolvedBindings,
    chat_id: i64,
) -> Option<(&'a GroupBinding, &'a BindingStatus)> {
    all_bindings(settings)
        .into_iter()
        .zip(resolved.per_binding.iter())
        .find(|(b, _)| b.chat_id == chat_id)
}

fn fetch_agents(client: &dyn WorkerClient) -> Result<Vec<AgentInfo>> {
    Ok(worker_request(client, &ListAgents {}, RPC_TIMEOUT)?.agents)
}

fn fetch_history(
    client: &dyn WorkerClient,
    settings: &Settings,
    heartbeat: &Heartbeat,
) -> Result<Vec<HistoryListing>> {
    heartbeat.beat();
    let mut entries = worker_request(
        client,
        &ListHistory {
            limit: Some(HISTORY_LIMIT),
            conversation_key: None,
            conversation_keys: Vec::new(),
        },
        RPC_TIMEOUT,
    )?
    .entries;

    let mut seen: HashSet<String> = entries.iter().map(|e| e.conversation_key.clone()).collect();
    let missing_keys: Vec<String> = all_bindings(settings)
        .into_iter()
        .filter(|b| b.auto_resume)
        .filter_map(|b| b.id.as_deref())
        .filter(|id| id.starts_with("vendetta:") && !seen.contains(*id))
        .map(str::to_owned)
        .collect();

    if !missing_keys.is_empty() {
        heartbeat.beat();
        let extra = worker_request(
            client,
            &ListHistory {
                limit: None,
                conversation_key: None,
                conversation_keys: missing_keys,
            },
            RPC_TIMEOUT,
        )?
        .entries;
        for entry in extra {
            heartbeat.beat();
            if seen.insert(entry.conversation_key.clone()) {
                entries.push(entry);
            }
        }
    }
    Ok(entries)
}

fn format_status_message(status: &BindingStatus, chat_id: i64) -> String {
    match status {
        BindingStatus::Exact(target) => {
            let title = if target.title().trim().is_empty() {
                target.conversation_key()
            } else {
                target.title()
            };
            let project = target.project_label();
            if project.is_empty() {
                format!("{title}: {}", target.state_summary())
            } else {
                format!("{title} ({project}): {}", target.state_summary())
            }
        }
        BindingStatus::None => "No matching agent found for this group binding.".to_owned(),
        BindingStatus::Ambiguous(n) => {
            format!("Binding is ambiguous ({n} matching agents); narrow the title or id.")
        }
        BindingStatus::Conflicted(why) => {
            eprintln!(
                "vendetta-telegram-group: conflicting group binding for chat {chat_id}: {why}"
            );
            "Group binding conflicts with another binding; fix the groups in config.toml."
                .to_owned()
        }
        BindingStatus::Invalid(err) => {
            eprintln!("vendetta-telegram-group: invalid group binding for chat {chat_id}: {err}");
            "Invalid group binding; fix the groups in config.toml.".to_owned()
        }
    }
}

#[cfg(test)]
mod tests;
