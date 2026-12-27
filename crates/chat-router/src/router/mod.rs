//! The messaging router core, coordinating transports, durable state checkpoints, and agent topics.

use super::{
    Destination, Format, HistoryCursor, Incoming, InputOutcome, RenameOutcome, Transport,
    questions::{Action, Draft},
};
use crate::backend::Backend;
use anyhow::{Context, Result, bail, ensure};
#[cfg(any(test, feature = "testing"))]
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
#[cfg(test)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::time::{Duration, Instant};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use vendetta_media::Image;
use vendetta_media::photo_cache::Cache;
use vendetta_protocol::{Capability, Deletion, DeletionState, ProviderId};

const MAX_STATE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_TOPICS: usize = 4096;
const MAX_PROJECTS: usize = 4096;
pub(crate) const TOPICS_PER_TICK: usize = 8;
const UPDATES_PER_TICK: usize = 16;
const PAGES_PER_TICK: usize = 4;
/// Prompts and final replies read for a new turn's prompts: its own and the
/// turns just before.
const PROMPT_HISTORY: usize = 6;
const CHUNKS_PER_DRAIN: usize = 16;
const MAX_QUESTION_MENUS: usize = 128;
/// How long `services` saying whether tasks are served is trusted.
const TASKS_RECHECK: Duration = Duration::from_secs(10);
const RENAME_RECHECK: Duration = Duration::from_secs(30);
// Helper handoffs and tool starts report Unknown for under a second.
pub(crate) const UNKNOWN_GRACE: Duration = Duration::from_secs(10);
/// How long a /delete waits for the stopped conversation to read exited in
/// the worker's history before deleting its topic alone.
#[cfg(not(any(test, feature = "testing")))]
const DELETE_HISTORY_WAIT: Duration = Duration::from_secs(5);
#[cfg(any(test, feature = "testing"))]
const DELETE_HISTORY_WAIT: Duration = Duration::ZERO;
// Matching the notification worker's no-follow state handling.
const NOFOLLOW: i32 = libc::O_NOFOLLOW;
const NONBLOCK: i32 = libc::O_NONBLOCK;
#[path = "../album.rs"]
mod album;
#[path = "../alerts.rs"]
mod alerts;
#[path = "../chats.rs"]
mod chats;
#[path = "../cursors.rs"]
mod cursors;
#[path = "../live.rs"]
mod live;
#[path = "../writes.rs"]
mod writes;
pub use alerts::{Origin, OriginKind, origin_name, shown_origin};
pub use live::{Listed as LiveListed, StatusAgent, StatusSource};
pub use pages::keep_page;
#[path = "../commands.rs"]
pub mod commands;
#[path = "../delivery_diagnostics.rs"]
mod delivery_diagnostics;

/// A control failure's safe category and caller, when the error holds one.
pub(crate) fn control_described(error: &anyhow::Error) -> Option<String> {
    error
        .chain()
        .find_map(|cause| cause.downcast_ref::<delivery_diagnostics::ControlFailure>())
        .map(delivery_diagnostics::ControlFailure::described)
}
#[path = "../notes.rs"]
mod notes;
#[path = "../person_notes.rs"]
mod person_notes;
#[cfg(feature = "testing")]
#[path = "../receipts.rs"]
pub mod receipts;
#[cfg(not(feature = "testing"))]
#[path = "../receipts.rs"]
pub(crate) mod receipts;
use delivery_diagnostics::{Event as DeliveryEvent, Refusal, emit as delivery_event};
pub use receipts::read_sender_line;
#[path = "../asking.rs"]
mod asking;
#[path = "../delivery_timeout.rs"]
mod delivery_timeout;
#[path = "../events.rs"]
mod events;
#[path = "../fence_expiry.rs"]
mod fence_expiry;
#[path = "../histories.rs"]
mod histories;
#[path = "../idle_timeout.rs"]
mod idle_timeout;
#[path = "../input/mod.rs"]
mod input;
#[path = "../late_exit.rs"]
mod late_exit;
#[path = "../missed.rs"]
mod missed;
#[path = "../names.rs"]
pub mod names;
#[path = "../owed.rs"]
mod owed;
#[path = "../pages.rs"]
mod pages;
#[path = "../progress.rs"]
pub mod progress;
#[path = "../recovery.rs"]
pub mod recovery;
#[path = "../regroup.rs"]
mod regroup;
#[path = "../reset.rs"]
mod reset;
#[path = "../running.rs"]
mod running;
#[path = "../sandboxes.rs"]
pub(crate) mod sandboxes;
#[path = "../secrets.rs"]
mod secrets;
#[path = "../session_wizard.rs"]
mod session_wizard;
#[path = "../shared.rs"]
mod shared;
#[path = "../silent.rs"]
mod silent;
#[path = "../staging.rs"]
mod staging;
#[path = "../status.rs"]
pub mod status;
#[path = "../targets.rs"]
pub(crate) mod targets;
#[path = "../topics.rs"]
pub(crate) mod topics;
#[path = "../unlisted.rs"]
mod unlisted;
#[path = "../unnamed.rs"]
mod unnamed;
#[path = "../usage.rs"]
mod usage;
#[path = "../voice.rs"]
mod voice;
#[path = "../waiting.rs"]
mod waiting;

mod personal;
mod reply_media;
mod state;
mod tick;
mod types;

#[cfg_attr(not(feature = "testing"), allow(unused_imports))]
pub(crate) use personal::personal_projection;
#[cfg(test)]
use personal::reminder_marker;
use personal::strip_reminder_marker;
#[cfg(test)]
use reply_media::distinct_names;
use reply_media::{fingerprint, reply_images};
use state::{Stamp, bounded, private_directory, private_file, valid_destination};
pub use state::{State, StateFile};
pub use types::{
    Agent, DashboardPage, Message, NoticeIntent, Pending, RenameIntent, StatusCache, StatusControl,
    StatusReceipt, Topic,
};
use types::{
    AgentState, ApprovalMenu, Batch, ClipKind, Commentary, DeleteConfirmation, DialogNotice,
    LiveText, MAX_VOICE_RETRIES, Progress, ProjectGroup, QuestionState, RETRY_AGENT_GONE, Resumed,
    RetiredInput, RunningMessage, SpokenReceipt, SpokenSend, Todos, UpdateClaim,
    VOICE_RETRY_LIFETIME, VoiceRetry, approval_text, identity,
};

pub struct Router {
    /// Where sandbox agents' pages are copied to, the app's pages folder.
    pages: PathBuf,
    #[cfg(feature = "testing")]
    pub store: StateFile,
    #[cfg(not(feature = "testing"))]
    pub(crate) store: StateFile,
    #[cfg(feature = "testing")]
    pub state: State,
    #[cfg(not(feature = "testing"))]
    pub(crate) state: State,
    #[cfg(feature = "testing")]
    pub control: Backend,
    #[cfg(not(feature = "testing"))]
    pub(crate) control: Backend,
    #[cfg(feature = "testing")]
    pub transport: crate::Effects,
    #[cfg(not(feature = "testing"))]
    pub(crate) transport: crate::Effects,
    /// The state changed since it was last written: [`Router::commit`]
    /// writes it before the next effect, and each tick ends with it.
    unsaved: bool,
    /// A send or rename ran: the next save is its result, written at once.
    settle: bool,
    /// Shared with the threads that transcribe a marked send's recordings.
    #[cfg(feature = "testing")]
    pub transcriber: Option<Arc<dyn vendetta_transcription::Transcriber>>,
    #[cfg(not(feature = "testing"))]
    pub(crate) transcriber: Option<Arc<dyn vendetta_transcription::Transcriber>>,
    /// Marked sends whose recordings are being transcribed, one per chat.
    spoken: Vec<SpokenSend>,
    /// Prompts whose `send_message` call is running off the router thread, one per chat.
    sending: Vec<input::InFlightSend>,
    /// How long the router thread waits on a spawned `send_message` before
    /// parking it in `sending`.
    #[cfg(feature = "testing")]
    pub send_inline_wait: Duration,
    #[cfg(not(feature = "testing"))]
    pub(crate) send_inline_wait: Duration,
    /// Timeout for an off-thread `send_message` call before settling uncertain.
    #[cfg(feature = "testing")]
    pub send_timeout: Duration,
    #[cfg(not(feature = "testing"))]
    pub(crate) send_timeout: Duration,
    /// Two recordings transcribed at once across all of them.
    spoken_places: crate::spoken::Places,
    #[cfg(feature = "testing")]
    pub spoken_deadline: Duration,
    #[cfg(not(feature = "testing"))]
    pub(crate) spoken_deadline: Duration,
    /// How long a tick sends input that waited behind settled spoken sends.
    spoken_flush_budget: Duration,
    /// The plugin's `voice.max_seconds`: a longer voice note is cut there.
    voice_max_seconds: u32,
    /// The owner has a Master (`[master.start]` is set). Which agent it is
    /// the worker says, by its `master` flag.
    #[cfg(feature = "testing")]
    pub has_master: bool,
    #[cfg(not(feature = "testing"))]
    pub(crate) has_master: bool,
    /// The worker can start the Master (`[master.start]` is set).
    master_start: bool,
    master_start_timeout: Duration,
    #[cfg(feature = "testing")]
    pub stop: Arc<AtomicBool>,
    #[cfg(not(feature = "testing"))]
    pub(crate) stop: Arc<AtomicBool>,
    handles: HashMap<String, Agent>,
    /// The conversations the last reconcile found listed.
    listed: HashSet<String>,
    /// Those gone from the listing since, until the history records their
    /// exit: since when, and when it was last asked.
    left: HashMap<String, (Instant, Option<Instant>)>,
    /// How often it is asked again while it does not.
    pub(crate) left_retry: std::time::Duration,
    /// The title each chat's agent had when its chat was last synced, by
    /// conversation key: one that changed since is synced first.
    synced_titles: HashMap<String, String>,
    /// The owner name each exited chat was last archived under, by
    /// conversation key: one that changed since is archived first.
    archived_names: HashMap<String, String>,
    /// When the worker last gave no proof that a conversation a process left
    /// was never saved; asked again after [`SAVED_RECHECK`], as it also
    /// answers so while it can't tell.
    saved: HashMap<String, Instant>,
    /// Conversations whose chat the platform would not delete: since when.
    undeletable: HashMap<String, Instant>,
    /// Chats told after a restart of input that was lost: kept while this
    /// process runs, so the notice is read.
    recovered: Vec<Destination>,
    /// Conversations whose transcript history this process already showed, or reads now.
    history_shown: HashSet<String>,
    histories: histories::Histories,
    missed: missed::Missed,
    unnamed: unnamed::Unnamed,
    /// The worker's harnesses, and whether they are current: an event says
    /// they changed.
    harnesses: vendetta_protocol::Harnesses,
    harnesses_read: bool,
    #[cfg(feature = "testing")]
    pub next_topic: usize,
    #[cfg(not(feature = "testing"))]
    pub(crate) next_topic: usize,
    next_agent: usize,
    /// Other places that leave the tick's reads unanswered.
    silent: silent::Silent,
    /// The groups and the Master's conversation put in place this run, by
    /// id: each is arranged once, never retried until the next run.
    arranged: HashSet<String>,
    /// Conversations that could not reconcile, by key, with why: each is said once when
    /// its reason changes and once when it reconciles again. One conversation never marks
    /// all messaging unavailable; each keeps its own guards.
    #[cfg(feature = "testing")]
    pub troubled: HashMap<String, String>,
    #[cfg(not(feature = "testing"))]
    troubled: HashMap<String, String>,
    /// Conversations whose last read of their replies failed: troubled until one succeeds.
    unread: HashSet<String>,
    /// Conversations holding an uncertain operation, each with what it is: said once
    /// when it starts and once when it settles. Only that chat waits; messaging
    /// stays available.
    unconfirmed: HashSet<(String, &'static str)>,
    /// Whether what an earlier process left in delivery was looked at.
    earlier_settled: bool,
    questions: HashMap<String, Draft>,
    /// The dialog each conversation's terminal shows that the owner answers
    /// here as its question, by conversation key.
    dialogs: HashMap<String, vendetta_protocol::Dialog>,
    /// Dialogs the owner chose to leave open, by conversation: no card until
    /// their next message finds the agent's terminal still held.
    left_dialogs: HashMap<String, String>,
    /// Conversations whose terminal held a message with a dialog only its
    /// screen shows (Codex): looked at each tick until it closes.
    screen_held: HashSet<String>,
    /// Those of them no card can show, and why: a draft half written in the
    /// message box, or a screen its harness does not know.
    uncarded: HashMap<String, vendetta_protocol::InputBlockReason>,
    /// The message each conversation last tried again after it waited, and how
    /// often in a row since a terminal refused it that then read as free.
    retried: HashMap<String, (i64, u32)>,
    /// How the message being tried again waited, by conversation, for when it
    /// has to wait on.
    waited: Option<(String, waiting::Wait)>,
    /// The pause after the first try that an agent refused though it read as
    /// ready; it doubles with each.
    pub(crate) retry_after: std::time::Duration,
    /// The message that last restored each conversation whose agent had exited
    /// by itself while it waited.
    restored: HashMap<String, i64>,
    /// When each terminal was last read for its card or for what waits on it.
    terminal_read: HashMap<String, std::time::Instant>,
    /// How often that is while nothing waits behind a card, and while a
    /// message waits that no card can show for.
    pub(crate) card_every: std::time::Duration,
    pub(crate) uncarded_every: std::time::Duration,
    /// Conversations with messages waiting on a terminal's dialog that cannot
    /// be checked: since when, `None` once the chat was told of that card.
    unread_held: HashMap<String, Option<std::time::Instant>>,
    /// How long that lasts before the chat is told.
    pub(crate) unread_wait: std::time::Duration,
    /// How long input waits, for what no card tells of, before a chat that
    /// marks no message says so.
    pub(crate) passing_wait: std::time::Duration,
    /// Each `/stop` sent while its agent's state was not known, by
    /// conversation: carried out once it is (`waiting.rs`).
    held_stops: HashMap<String, waiting::HeldStop>,
    untaken: std::collections::BTreeMap<i64, unlisted::Left>,
    /// How long that is waited for.
    pub(crate) stop_wait: std::time::Duration,
    /// How long held input waits for an agent nothing lists or proves gone.
    pub(crate) lost_wait: std::time::Duration,
    /// Processes that outlived a stop, listed as such lately (`waiting.rs`).
    outlived: HashSet<String>,
    /// The conversation of the Master listed last.
    last_master: Option<String>,
    /// Since when the new process of each restarted one is missed; none once it
    /// was waited for in vain.
    restarts: HashMap<String, Option<Instant>>,
    /// Dialogs no card can show yet, by conversation: their id and when
    /// first seen, looked at each tick until drawn or told.
    young_dialogs: HashMap<String, (String, std::time::Instant)>,
    /// How long a dialog in a tmux pane may take to be drawn before the chat
    /// is told of it as one only the terminal answers.
    pub(crate) dialog_drawn_wait: std::time::Duration,
    /// Unlisted agents elsewhere of which neither a handle nor the history has
    /// anything, by conversation: since when.
    absent: HashMap<String, std::time::Instant>,
    /// How long that lasts before their chat ends: a share's listings are read
    /// one after another, and as the worker starts it has yet to reach its
    /// sandboxes and shares, so the history may name the agent a little later.
    pub(crate) absent_wait: std::time::Duration,
    /// The owner message this step just refused, where the transport shows
    /// why on the message itself: notices to its chat become that reason.
    refused: Option<(Destination, String)>,
    /// Conversations whose native question this router answered, until the
    /// agent's own status stops saying a question is open.
    answered: HashSet<String>,
    /// Conversations whose open question a step outside the chat's sync saw
    /// first, as owner input does: their chat has yet to show its card.
    unannounced: HashSet<String>,
    live_text: HashMap<String, LiveText>,
    /// Each conversation's Progress as its chat shows it; memory only.
    progress: HashMap<String, progress::Shown>,
    /// Conversations whose list this router has read: a list first seen on
    /// one is shown on the strip without a card.
    progress_seen: HashSet<String>,
    /// The last plan id or revision given; they follow the clock.
    progress_number: u64,
    progress_content: vendetta_protocol::ProgressContent,
    media: Cache,
    next_media_cleanup: Instant,
    #[cfg(feature = "testing")]
    pub status_cache: HashMap<String, StatusCache>,
    #[cfg(not(feature = "testing"))]
    pub(crate) status_cache: HashMap<String, StatusCache>,
    next_card: usize,
    #[cfg(feature = "testing")]
    pub next_dashboard: usize,
    #[cfg(not(feature = "testing"))]
    pub(crate) next_dashboard: usize,
    last_status_observed_ms: i64,
    delete_confirmations: HashMap<String, DeleteConfirmation>,
    /// Retry buttons on voice failures, in memory only, newest last.
    voice_retries: Vec<VoiceRetry>,
    local_deletions: HashSet<String>,
    deletions_cache: std::sync::Mutex<Option<(u64, Vec<vendetta_protocol::Deletion>)>>,
    /// The service its plugin declares `bound_topics` under
    /// (`service::name`): only deletions of chats that service named are its.
    service: String,
    sessions: vendetta_protocol::SessionSettings,
    /// The harness new sessions start with, when the worker names one.
    default_provider: Option<ProviderId>,
    /// What the session wizard offers; the worker's `launch_options` says.
    launch_providers: Vec<ProviderId>,
    /// The router thread's watch, beaten before each bounded operation.
    heartbeat: Option<Arc<vendetta_protocol_rt::Heartbeat>>,
    #[cfg(feature = "testing")]
    pub session_wizard: Option<session_wizard::Wizard>,
    #[cfg(not(feature = "testing"))]
    pub(crate) session_wizard: Option<session_wizard::Wizard>,
    initial_sessions: Vec<session_wizard::Initial>,
    #[cfg(feature = "testing")]
    pub albums: Vec<album::Collection>,
    #[cfg(not(feature = "testing"))]
    pub(crate) albums: Vec<album::Collection>,
    deferred_inputs: Vec<album::Deferred>,
    /// Whether a plugin serves tasks, and when `services` last said so.
    tasks_served: std::cell::Cell<Option<(Instant, bool)>>,
    personal_master: Option<(String, String)>,
    /// The last listing was of a worker that just started, and may lack agents that run.
    partial_listing: bool,
    /// This endpoint's worker in its coordinator's fleet, as `coordinator_status`
    /// last said: links name its own agents by it. None in the coordinator's
    /// app, where every key says its computer.
    fleet_id: Option<String>,
    // Immutable per-final projection across drain budgets; never persisted as task text.
    personal_finals: HashMap<(String, String), super::StyledText>,
    /// Each final reply's text as this transport shows it, with references
    /// resolved once, so a delivery resumed later renders the same; memory only.
    outbound_finals: HashMap<(String, String), String>,
    /// Rate-limited reply sends, by conversation; nothing was delivered.
    reply_retry: HashMap<String, Instant>,
    idle_timeout: super::IdleTimeoutSettings,
    /// When each live process was first seen in the Unknown state.
    #[cfg(feature = "testing")]
    pub unknown_since: HashMap<String, Instant>,
    #[cfg(not(feature = "testing"))]
    pub(crate) unknown_since: HashMap<String, Instant>,
    /// Processes whose permission dialog the owner answered from the app: the
    /// approval is over, whatever they report next; memory only.
    answered_approvals: HashSet<String>,
    /// When each computer was last asked for what the process before left on its way.
    owed_asked: HashMap<String, Instant>,
    /// What each of them asked now is to answer.
    owed_answers: HashMap<String, std::sync::mpsc::Receiver<owed::Answer>>,
    held_prompts: HashMap<String, idle_timeout::HeldPrompt>,
    observed: events::Observed,
    /// When each uncertain fence or notice intent was first seen.
    fence_seen: HashMap<String, Instant>,
    alerts: alerts::Alerts,
    secrets: secrets::Secrets,
    live: live::Live,
    notes: notes::Notes,
    person_notes: person_notes::PersonNotes,
    #[cfg(feature = "testing")]
    pub receipts: receipts::Receipts,
    #[cfg(not(feature = "testing"))]
    pub(crate) receipts: receipts::Receipts,
    /// Chats other people share with this one, and shares that ended.
    shared: shared::Shared,
    /// While the worker holds agents' alerts until this transport shows their
    /// chat, the newest listing of each conversation reported shown.
    shown: Option<HashMap<String, i64>>,
    chats: chats::Chats,
    /// Where web links to the app endpoint open, for references and changes.
    web: Option<vendetta_protocol::WebClient>,
}

impl Router {
    pub(crate) fn open(
        path: PathBuf,
        control: Backend,
        transport: Box<dyn Transport>,
        has_master: bool,
        stop: Arc<AtomicBool>,
        transcriber: Option<Box<dyn vendetta_transcription::Transcriber>>,
    ) -> Result<Self> {
        ensure!(!stop.load(Ordering::Acquire), "Messaging router stopped");
        let media_path = vendetta_protocol::media_folder(&path);
        let (store, loaded) = StateFile::open(path)?;
        let media = Cache::new(media_path)?;
        let missed = missed::Missed::of(&store, loaded.is_some());
        let state = loaded.unwrap_or_else(|| State {
            version: 1,
            platform: transport.platform().into(),
            account: transport.account().into(),
            owner: transport.owner().into(),
            offset: None,
            history: Vec::new(),
            update: None,
            notices: Vec::new(),
            topics: Vec::new(),
            projects: Vec::new(),
            dashboard: Vec::new(),
            session_launches: Vec::new(),
            session_receipts: Vec::new(),
            session_draft: None,
            albums: Vec::new(),
            idle_stops: Vec::new(),
            held_inputs: Vec::new(),
            owed: Vec::new(),
            spoken: Vec::new(),
            idle_observations: BTreeMap::new(),
            secret_cards: Vec::new(),
            waiting: Vec::new(),
            generation: 0,
        });
        let state = state.repaired(transport.as_ref())?;
        let mut state = state;
        state.reclaim();
        // What an agent waits on whose card or notice the transport no longer
        // shows, as the app's after a restart, is shown again: its message is
        // forgotten, so the next look at it finds it new. Its answer, if any
        // came, stands.
        for topic in &mut state.topics {
            let Some(destination) = &topic.destination else {
                continue;
            };
            let lost = |id: &String| transport.shows_message(destination, id) == Some(false);
            if topic.question_id.is_some()
                && !topic.question_menus.is_empty()
                && topic.question_menus.iter().all(lost)
            {
                topic.question_id = None;
                topic.question_menus.clear();
            }
            topic.approvals.retain(|menu| !lost(&menu.message));
            topic
                .dialog
                .take_if(|told| told.message.as_ref().is_some_and(lost));
            // An approval no card shows is told as the state it is.
            if topic.state == Some(AgentState::Approval)
                && topic.approvals.is_empty()
                && transport.shows_any(destination) == Some(false)
            {
                topic.state = None;
            }
        }
        let mut transport = transport;
        transport.offer_transcription(transcriber.is_some());
        let service = transport.platform().to_owned();
        let receipts = receipts::Receipts::restored(&state);
        Ok(Self {
            store,
            state,
            control,
            transport: crate::Effects::new(transport),
            unsaved: false,
            settle: false,
            transcriber: transcriber.map(Arc::from),
            spoken: Vec::new(),
            sending: Vec::new(),
            owed_asked: HashMap::new(),
            owed_answers: HashMap::new(),
            #[cfg(any(test, feature = "testing"))]
            send_inline_wait: Duration::from_millis(500),
            #[cfg(not(any(test, feature = "testing")))]
            send_inline_wait: Duration::from_millis(50),
            send_timeout: input::OFF_THREAD_SEND_TIMEOUT,
            spoken_places: crate::spoken::Places::default(),
            spoken_deadline: crate::spoken::DEADLINE,
            spoken_flush_budget: Duration::from_secs(2),
            voice_max_seconds: crate::VoiceSettings::default().max_seconds,
            has_master,
            master_start: false,
            master_start_timeout: Duration::from_secs(30),
            stop,
            handles: HashMap::new(),
            listed: HashSet::new(),
            left: HashMap::new(),
            left_retry: std::time::Duration::from_secs(1),
            synced_titles: HashMap::new(),
            archived_names: HashMap::new(),
            saved: HashMap::new(),
            undeletable: HashMap::new(),
            recovered: Vec::new(),
            history_shown: HashSet::new(),
            histories: histories::Histories::default(),
            missed,
            unnamed: unnamed::Unnamed::default(),
            harnesses: Default::default(),
            harnesses_read: false,
            next_topic: 0,
            arranged: HashSet::new(),
            next_agent: 0,
            silent: silent::Silent::default(),
            troubled: HashMap::new(),
            unconfirmed: HashSet::new(),
            earlier_settled: false,
            unread: HashSet::new(),
            questions: HashMap::new(),
            dialogs: HashMap::new(),
            left_dialogs: HashMap::new(),
            screen_held: HashSet::new(),
            uncarded: HashMap::new(),
            retried: HashMap::new(),
            waited: None,
            retry_after: std::time::Duration::from_secs(1),
            restored: HashMap::new(),
            terminal_read: HashMap::new(),
            card_every: std::time::Duration::from_secs(5),
            uncarded_every: std::time::Duration::from_secs(1),
            unread_held: HashMap::new(),
            unread_wait: std::time::Duration::from_secs(15),
            passing_wait: std::time::Duration::from_secs(5),
            held_stops: HashMap::new(),
            untaken: Default::default(),
            stop_wait: std::time::Duration::from_secs(30),
            lost_wait: waiting::LOST_WAIT,
            outlived: HashSet::new(),
            last_master: None,
            restarts: HashMap::new(),
            young_dialogs: HashMap::new(),
            dialog_drawn_wait: std::time::Duration::from_secs(3),
            absent: HashMap::new(),
            absent_wait: std::time::Duration::from_secs(60),
            answered: HashSet::new(),
            unannounced: HashSet::new(),
            refused: None,
            live_text: HashMap::new(),
            progress: HashMap::new(),
            progress_seen: HashSet::new(),
            progress_number: 0,
            progress_content: vendetta_protocol::ProgressContent::default(),
            media,
            next_media_cleanup: Instant::now() + Duration::from_secs(60),
            status_cache: HashMap::new(),
            next_card: 0,
            next_dashboard: 0,
            last_status_observed_ms: 0,
            delete_confirmations: HashMap::new(),
            voice_retries: Vec::new(),
            local_deletions: HashSet::new(),
            deletions_cache: std::sync::Mutex::new(None),
            service,
            sessions: vendetta_protocol::SessionSettings::default(),
            default_provider: None,
            launch_providers: Vec::new(),
            heartbeat: None,
            session_wizard: None,
            initial_sessions: Vec::new(),
            albums: Vec::new(),
            deferred_inputs: Vec::new(),
            tasks_served: std::cell::Cell::new(None),
            personal_master: None,
            partial_listing: false,
            fleet_id: None,
            personal_finals: HashMap::new(),
            outbound_finals: HashMap::new(),
            pages: crate::pages_directory(),
            reply_retry: HashMap::new(),
            idle_timeout: super::IdleTimeoutSettings::default(),
            unknown_since: HashMap::new(),
            answered_approvals: HashSet::new(),
            observed: events::Observed::default(),
            fence_seen: HashMap::new(),
            held_prompts: HashMap::new(),
            alerts: alerts::Alerts::default(),
            secrets: secrets::Secrets::default(),
            live: live::Live::default(),
            notes: notes::Notes::default(),
            person_notes: person_notes::PersonNotes::default(),
            receipts,
            shared: shared::Shared::new(),
            shown: None,
            chats: chats::Chats::default(),
            web: None,
        })
    }

    /// Where the app endpoint's web links open: references that open nowhere else
    /// link to the web client there.
    pub(crate) fn configure_web_links(&mut self, web: Option<vendetta_protocol::WebClient>) {
        self.web = web;
    }

    /// The worker holds agents' alerts until this transport reports their chat
    /// shown, so a push never arrives before what it announces.
    pub(crate) fn configure_alert_hold(&mut self, held: bool) {
        self.shown = held.then(HashMap::new);
    }

    /// Tell the worker this chat shows the agent as listed: its replies,
    /// question, or approval. Best effort: without the report, its alert goes
    /// out when the worker's wait ends.
    fn report_shown(&mut self, agent: &Agent) {
        let Some(shown) = self.shown.as_mut() else {
            return;
        };
        if shown
            .get(&agent.conversation_key)
            .is_some_and(|reported| *reported >= agent.updated_ms)
        {
            return;
        }
        if shown.len() >= 1024 {
            shown.clear();
        }
        shown.insert(agent.conversation_key.clone(), agent.updated_ms);
        let _ = self.call(
            "report_shown",
            json!({"conversation_key": agent.conversation_key, "updated_ms": agent.updated_ms}),
        );
    }

    pub(crate) fn configure_master_start(&mut self, startable: bool) {
        self.master_start = startable;
    }

    pub(crate) fn configure_default_provider(&mut self, provider: Option<ProviderId>) {
        self.default_provider = provider;
    }

    pub(crate) fn configure_progress(&mut self, content: vendetta_protocol::ProgressContent) {
        self.progress_content = content;
    }

    /// The service its plugin declares `bound_topics` under, when not its
    /// platform's: the coordinator's own plugin's (`service::name`).
    pub fn configure_service(&mut self, service: String) {
        self.service = service;
    }

    /// Whether secret requests' approval cards show here.
    pub fn configure_secret_approvals(&mut self, on: bool) {
        self.secrets.enabled = on;
    }

    pub(crate) fn configure_voice(&mut self, settings: crate::VoiceSettings) {
        self.voice_max_seconds = settings.max_seconds;
    }

    fn valid_incoming_destination(&self, destination: &Destination) -> bool {
        valid_destination(destination)
            && if self.transport.capabilities().groups_projects && destination.thread.is_some() {
                destination.group.is_some()
                    && self
                        .state
                        .topics
                        .iter()
                        .any(|topic| topic.destination.as_ref() == Some(destination))
            } else {
                destination.group.is_none()
            }
    }

    fn record_history(&mut self, cursor: &HistoryCursor) -> Result<bool> {
        ensure!(
            cursor.message_id > 0
                && self.valid_incoming_destination(&cursor.destination)
                && (cursor.destination.thread.is_none()
                    || self
                        .state
                        .topics
                        .iter()
                        .any(|topic| topic.destination.as_ref() == Some(&cursor.destination))),
            "Invalid incoming history cursor"
        );
        if let Some(previous) = self
            .state
            .history
            .iter_mut()
            .find(|previous| previous.destination == cursor.destination)
        {
            if cursor.message_id <= previous.message_id {
                return Ok(false);
            }
            previous.message_id = cursor.message_id;
        } else {
            ensure!(
                self.state.history.len() < MAX_TOPICS + 1,
                "Too many history cursors"
            );
            ensure!(
                cursor.destination.thread.is_some()
                    || !self
                        .state
                        .history
                        .iter()
                        .any(|previous| previous.destination.thread.is_none()),
                "History root changed"
            );
            self.state.history.push(cursor.clone());
        }
        Ok(true)
    }

    /// The router thread is making progress; it next waits on one bounded
    /// operation.
    pub(crate) fn configure_heartbeat(&mut self, heartbeat: Arc<vendetta_protocol_rt::Heartbeat>) {
        self.control.watch(heartbeat.clone());
        self.heartbeat = Some(heartbeat);
    }

    fn beat(&self) {
        if let Some(heartbeat) = &self.heartbeat {
            heartbeat.beat();
        }
    }

    fn active(&self) -> Result<()> {
        self.beat();
        ensure!(
            !self.stop.load(Ordering::Acquire),
            "Messaging router stopped"
        );
        ensure!(
            !self.store.broken,
            "Messaging state persistence failed; routing is disabled"
        );
        Ok(())
    }

    /// Records that the state changed. It is written once, by [`commit`],
    /// before the next effect (a transport change or a worker call that
    /// changes something) and at each tick's start and end: what an effect
    /// depends on is always on disk before it, and saves between two effects
    /// are one write.
    ///
    /// [`commit`]: Router::commit
    #[track_caller]
    pub(crate) fn save(&mut self) -> Result<()> {
        crate::trace::counted("save", std::panic::Location::caller());
        self.unsaved = true;
        if std::mem::take(&mut self.settle) {
            return self.commit();
        }
        Ok(())
    }

    /// A test's state, written now.
    #[cfg(test)]
    pub(crate) fn persist(&mut self) -> Result<()> {
        self.save()?;
        self.commit()
    }

    /// Writes the state if it changed since it was last written: synced soon
    /// after where what the transport shows lives in memory (`writes.rs`),
    /// else before it returns.
    #[track_caller]
    pub(crate) fn commit(&mut self) -> Result<()> {
        let durable = !self.transport.capabilities().shows_from_memory;
        self.commit_as(durable, std::panic::Location::caller())
    }

    /// [`Router::commit`] synced before it returns, after every sync before
    /// it: for an effect on the worker, which keeps what it is told.
    #[track_caller]
    pub(crate) fn commit_durable(&mut self) -> Result<()> {
        self.commit_as(true, std::panic::Location::caller())
    }

    fn commit_as(
        &mut self,
        durable: bool,
        at: &'static std::panic::Location<'static>,
    ) -> Result<()> {
        if !self.unsaved {
            return if durable { self.store.flush() } else { Ok(()) };
        }
        // Shutdown stops new work, not durable acknowledgment of a completed mutation.
        crate::trace::timed_at("commit", at, || self.store.save(&mut self.state, durable))?;
        self.unsaved = false;
        self.settle = false;
        Ok(())
    }

    /// Commits for an effect whose caller has no error to return: false,
    /// said once, when the state could not be written, and the effect must
    /// not run.
    #[track_caller]
    pub(crate) fn commit_or_skip(&mut self) -> bool {
        match self.commit() {
            Ok(()) => true,
            Err(error) => {
                eprintln!(
                    "Messaging state could not be written; a change waits: {}",
                    crate::diagnostic(&error)
                );
                false
            }
        }
    }

    /// [`Router::effect`] for a caller with no error to return: `None`, and
    /// the effect skipped, when the state could not be written.
    #[track_caller]
    pub(crate) fn effect_or_skip(&mut self) -> Option<&mut dyn Transport> {
        self.commit_or_skip().then(|| self.transport.unrecorded())
    }

    /// [`Router::effect`] for a send or a rename, whose result is written
    /// as soon as it is saved: a crash leaves no more of them uncertain than
    /// one write after each would.
    #[track_caller]
    pub(crate) fn delivery(&mut self) -> Result<&mut dyn Transport> {
        self.commit()?;
        self.settle = true;
        Ok(self.transport.unrecorded())
    }

    /// The transport to change, once what the change depends on is written.
    #[track_caller]
    pub(crate) fn effect(&mut self) -> Result<&mut dyn Transport> {
        self.commit()?;
        Ok(self.transport.unrecorded())
    }

    /// The worker's harnesses as it listed them on connect.
    pub(crate) fn configure_harnesses(&mut self, harnesses: vendetta_protocol::Harnesses) {
        self.harnesses = harnesses;
        self.harnesses_read = true;
    }

    /// Whether `provider`'s harness has `capability`; one the worker does not
    /// list has none.
    pub(crate) fn has(&mut self, provider: &str, capability: Capability) -> bool {
        self.harnesses().has(provider, capability)
    }

    /// The worker's harnesses, read again after it says they changed; the
    /// last list while a read fails. An id it does not know has no capability
    /// and shows as itself.
    pub(crate) fn harnesses(&mut self) -> &vendetta_protocol::Harnesses {
        if !self.harnesses_read
            && let Ok(reply) = self.control.call("harnesses", json!({}))
            && let Ok(harnesses) = serde_json::from_value(reply["harnesses"].clone())
        {
            self.harnesses = harnesses;
            self.harnesses_read = true;
        }
        &self.harnesses
    }

    #[track_caller]
    pub(crate) fn call(&mut self, name: &str, args: Value) -> Result<Value> {
        if let Some(refused) = self.unnamed_target(name, &args) {
            return Err(refused);
        }
        self.asked(name, |router| {
            router.heard(name, args, crate::backend::CALL)
        })
    }

    /// The call `name`, which `ask` makes.
    #[track_caller]
    fn asked(&mut self, name: &str, ask: impl FnOnce(&mut Self) -> Result<Value>) -> Result<Value> {
        self.active()?;
        // A call that may change the worker is an effect: what led to it is
        // written first. Reads skip the write, as does settling the Master's
        // start, which nothing written leads to.
        if !is_observation(name) && name != "confirm_master_start" {
            self.commit_durable()?;
        }
        match ask(self) {
            Ok(value) => Ok(value),
            // A refusal reached nothing: the owner reads why.
            Err(error) => Err(match sandboxes::SandboxRefused::from_error(&error) {
                Some(refused) => {
                    if let Some(line) = refused.log_line(self.transport.platform(), name) {
                        eprintln!("{line}");
                    }
                    refused.into()
                }
                None => delivery_diagnostics::ControlFailure::new(&error).into(),
            }),
        }
    }

    /// A read of the worker that gives up after `timeout`.
    pub(crate) fn read_within(
        &mut self,
        name: &str,
        args: Value,
        timeout: std::time::Duration,
    ) -> Result<Value> {
        debug_assert!(is_observation(name));
        self.active()?;
        self.heard(name, args, timeout)
    }

    fn notice_pending(&self, destination: &Destination) -> bool {
        self.state
            .notices
            .iter()
            .any(|notice| &notice.destination == destination)
    }

    /// `send` of `agent`'s approval, which only the owner answers: a team
    /// member's sounds even in its muted chat (owner, 2026-11-18). An agent
    /// the owner muted alone stays silent.
    fn approval_send<T>(
        &mut self,
        agent: &Agent,
        send: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let alerting = !agent.managers.is_empty();
        self.transport.unrecorded().set_alerting(alerting);
        let result = send(self);
        self.transport.unrecorded().set_alerting(false);
        result
    }

    fn notice(&mut self, destination: &Destination, text: &str) -> Result<()> {
        if let Some((refused, message_id)) = &self.refused
            && refused == destination
        {
            let message_id = message_id.clone();
            self.active()?;
            // Best effort, as the outcome it explains: never a notice instead.
            let _ = self
                .effect()?
                .explain_rejection(destination, &message_id, text);
            return Ok(());
        }
        let parts = self.transport.render(text, Format::Plain)?;
        self.notice_parts(destination, &parts)
    }

    /// A notice that only reports the agent's state, left out where the
    /// client shows that state itself.
    fn status_notice(&mut self, destination: &Destination, text: &str) -> Result<()> {
        if !self.transport.capabilities().shows_status_notices {
            return Ok(());
        }
        self.notice(destination, text)
    }

    fn notice_parts(&mut self, destination: &Destination, parts: &[super::Rendered]) -> Result<()> {
        let footer = self
            .lists_tasks(destination)
            .then(|| self.personal_footer());
        let extra = footer
            .as_ref()
            .map(|footer| self.transport.render_styled(footer))
            .transpose()?
            .unwrap_or_default();
        ensure!(
            !self.notice_pending(destination) && self.state.notices.len() <= MAX_TOPICS,
            "An earlier notice for this destination has an uncertain outcome; it will not be replayed"
        );
        for (chunk, part) in parts.iter().chain(&extra).enumerate() {
            let menu_topic = if part.payload.get("reply_markup").is_some() {
                let index = self
                    .state
                    .topics
                    .iter()
                    .position(|topic| topic.destination.as_ref() == Some(destination))
                    .context("Question menu destination is unbound")?;
                ensure!(
                    self.state.topics[index].question_menus.len() < MAX_QUESTION_MENUS,
                    "Too many outstanding question menus"
                );
                Some(index)
            } else {
                None
            };
            self.active()?;
            self.state.notices.push(NoticeIntent {
                destination: destination.clone(),
                chunk,
            });
            self.save()?;
            self.active()?;
            if let Some(index) = menu_topic {
                let id = self
                    .delivery()?
                    .send_tracked(destination, part)
                    .map_err(|_| anyhow::anyhow!("Question menu send outcome is uncertain"))?;
                ensure!(bounded(&id, 256), "Invalid question menu receipt");
                self.state.topics[index].question_menus.push(id);
            } else {
                self.delivery()?.send(destination, part).map_err(|_| {
                    anyhow::anyhow!(
                        "Messaging notice outcome is uncertain; it will not be replayed"
                    )
                })?;
            }
            self.state.notices.pop();
            self.save()?;
        }
        Ok(())
    }
}

fn unique(agents: &[Agent], agent: &Agent) -> bool {
    agents
        .iter()
        .filter(|other| other.conversation_key == agent.conversation_key)
        .count()
        == 1
        && agents
            .iter()
            .filter(|other| other.process_key == agent.process_key)
            .count()
            == 1
        && agents.iter().filter(|other| other.id == agent.id).count() == 1
}

/// The project part of a chat's title: its record's name (a terminal
/// session's differs between two sessions of one project), a shared one's
/// with its sharer, else its provider.
fn topic_project(agent: &Agent) -> std::borrow::Cow<'_, str> {
    let project = if agent.shared.is_some() {
        agent.project.as_str()
    } else {
        crate::project_title(agent)
    };
    if project.is_empty() {
        agent.provider.as_str().into()
    } else {
        crate::project_label(project)
    }
}

pub(crate) fn stable_topic_name(agent: &Agent, master: bool) -> String {
    if master {
        return "Master".into();
    }
    bounded_topic_name(&format!(
        "{} / {}",
        topic_project(agent),
        if agent.title.is_empty() {
            agent.provider.as_str()
        } else {
            &agent.title
        }
    ))
}

fn status_symbol(agent: &Agent) -> &'static str {
    match agent.state {
        AgentState::Approval => "⚠",
        _ if agent.question_pending => "?",
        AgentState::Running => "▶",
        AgentState::Limited => "◑",
        AgentState::Idle | AgentState::Input if agent.team_working => "▷",
        AgentState::Idle | AgentState::Input => "✓",
        AgentState::Unknown if agent.starting => "◌",
        AgentState::Unknown => "○",
    }
}

/// The status symbol a chat's name takes for `agent` as listed, while its
/// state is known; an unknown one keeps the router's grace, as its topic does.
pub fn live_symbol(agent: &Agent) -> Option<&'static str> {
    (agent.state != AgentState::Unknown).then(|| status_symbol(agent))
}

pub(crate) fn topic_name(agent: &Agent, master: bool) -> String {
    let symbol = status_symbol(agent);
    if master {
        return format!("{symbol} Master");
    }
    let name = format!(
        "{symbol} {} / {}",
        topic_project(agent),
        if agent.title.is_empty() {
            agent.provider.as_str()
        } else {
            &agent.title
        }
    );
    bounded_topic_name(&name)
}

/// A topic name's leading status symbol, when it has one.
fn topic_symbol(name: &str) -> Option<&str> {
    name.split_once(' ')
        .map(|(prefix, _)| prefix)
        .filter(|prefix| is_status_symbol(prefix))
}

/// An ended chat's name with `project` as its project part, or `None` when it
/// already has it or names none (the Master's).
pub(crate) fn retitled_topic_name(name: &str, project: &str) -> Option<String> {
    let (current, title) = topic_body(name).split_once(" / ")?;
    (current != project).then(|| {
        let symbol = topic_symbol(name).map_or(String::new(), |symbol| format!("{symbol} "));
        bounded_topic_name(&format!("{symbol}{project} / {title}"))
    })
}

/// A topic name without its leading status symbol.
fn topic_body(name: &str) -> &str {
    name.split_once(' ')
        .filter(|(prefix, _)| is_status_symbol(prefix))
        .map_or(name, |(_, body)| body)
}

/// An exited topic's name under the name its owner gave the conversation, or
/// `None` when it already has it. Master's topic, without a project, keeps its own.
fn named_topic_name(topic: &Topic, title: &str) -> Option<String> {
    let (project, current) = topic_body(&topic.name).split_once(" / ")?;
    (current != title).then(|| bounded_topic_name(&format!("■ {project} / {title}")))
}

fn inactive_topic_name(topic: &Topic, symbol: &str) -> String {
    bounded_topic_name(&format!("{symbol} {}", topic_body(&topic.name)))
}

fn bounded_topic_name(name: &str) -> String {
    let mut units = 0;
    name.chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .take_while(|ch| {
            units += ch.len_utf16();
            units <= 128
        })
        .collect()
}

/// Whether a topic name's first word is a status symbol it leads with.
pub(crate) fn is_status_symbol(word: &str) -> bool {
    matches!(word, "▶" | "▷" | "✓" | "?" | "⚠" | "◌" | "○" | "■")
}

/// An agent's state as `/agents` lists it: a manager whose team still works
/// says so, though its own state stays idle.
fn agent_state_label(agent: &Agent) -> &'static str {
    if agent.team_working && matches!(agent.state, AgentState::Idle | AgentState::Input) {
        "team working"
    } else {
        state_label(agent.state)
    }
}

/// An agent's status text: a manager whose team still works says so, though
/// it takes messages as an idle one does.
pub fn agent_status(agent: &Agent) -> &'static str {
    if agent.team_working && matches!(agent.state, AgentState::Idle | AgentState::Input) {
        "Team working: its team is still at work. Reply in its topic to send a message."
    } else {
        status(agent.state)
    }
}

fn state_label(state: AgentState) -> &'static str {
    match state {
        AgentState::Running => "running",
        AgentState::Input => "waiting for input",
        AgentState::Approval => "approval required",
        AgentState::Limited => "at its usage limit",
        AgentState::Idle => "idle",
        AgentState::Unknown => "unknown",
    }
}

pub fn status(state: AgentState) -> &'static str {
    match state {
        AgentState::Approval => {
            "Agent needs approval. Review and approve only in its provider terminal; messaging cannot approve or bypass it."
        }
        AgentState::Unknown => {
            "What the agent is doing is not known this moment. Messages and /stop wait until it is."
        }
        AgentState::Running => "Agent is running.",
        AgentState::Input => "Agent is waiting for input. Reply in its topic to send a message.",
        AgentState::Limited => {
            "Agent hit its provider's usage limit and waits for it to reset. A message sent now reaches it, but its provider may refuse it until then."
        }
        AgentState::Idle => "Agent is idle. Reply in its topic to send a message.",
    }
}

/// At most this many characters of a replied-to message are quoted.
const MAX_QUOTE_CHARS: usize = 2000;

/// A replied-to message's text as quoted context, without its control
/// characters other than newlines and tabs. A longer text keeps its start, cut
/// at a nearby line, else word, boundary before an ellipsis.
fn quote_excerpt(text: &str) -> String {
    let text: String = text
        .chars()
        .filter(|ch| !ch.is_control() || matches!(ch, '\n' | '\t'))
        .collect();
    let text = text.trim();
    if text.chars().nth(MAX_QUOTE_CHARS).is_none() {
        return text.to_owned();
    }
    // Leave room for the ellipsis within the bound.
    let (end, _) = text.char_indices().nth(MAX_QUOTE_CHARS - 1).unwrap();
    let head = &text[..end];
    let line = head.ceil_char_boundary(head.len().saturating_sub(1024));
    let word = head.ceil_char_boundary(head.len().saturating_sub(128));
    let cut = head[line..]
        .rfind('\n')
        .map(|at| line + at)
        .or_else(|| head[word..].rfind(char::is_whitespace).map(|at| word + at))
        .unwrap_or(head.len());
    format!("{}…", head[..cut].trim_end())
}

/// The router's test harness: a scripted worker and a fake transport, for
/// this crate's tests and, with the `testing` feature, the platforms' own.
#[cfg(any(test, feature = "testing"))]
pub mod harness;

#[cfg(test)]
mod tests;

/// Worker methods that change nothing the router's state records: reads, and
/// `report_shown`, redone from memory. Any other call commits saves first.
pub(crate) fn is_observation(method: &str) -> bool {
    method.starts_with("read_")
        || method.starts_with("list_")
        || matches!(
            method,
            "agent_info"
                | "agent_notes"
                | "alerts"
                | "conversation_unsaved"
                | "coordinator_status"
                | "harnesses"
                | "idle_agent_status"
                | "live"
                | "overview"
                | "people"
                | "process_gone"
                | "project_colors"
                | "prompts"
                | "report_shown"
        )
}

/// What the owner reads of a Stop the worker refused: nothing was sent.
pub(crate) fn not_interrupted(why: vendetta_protocol::InputBlockReason) -> String {
    format!("Not interrupted: {}", why.stop_message())
}
