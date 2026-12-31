//! The native app transport. One in-process hub serves paired devices over the
//! authenticated WebSocket in `app_server`. Topic metadata and read markers are
//! private state; messages, media, and input stay in memory and reach devices
//! through a bounded, resumable event log.
use crate::{
    Destination, Format, HistoryCursor, InputOutcome, RenameOutcome, Rendered, StyledText,
    Transport,
    app_wire::{self as wire, Kind, Sender, TextFormat},
    inbox::Inbox,
    pages_directory,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
    fs,
    io::{Read, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, OnceLock,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};
use vendetta_media::{RemoteDocument, RemotePhoto, RemoteVoice};
use vendetta_protocol_rt::{Chime, Waker};

pub(crate) const CHANNEL: &str = "app";
pub(crate) const ACCOUNT: &str = "native";
pub(crate) const OWNER: &str = "owner";
const TOPICS_FILE: &str = "app-topics.json";
/// Replayable events kept for reconnecting devices.
const MAX_EVENTS: usize = 4000;
const MAX_EVENT_BYTES: usize = 24 * 1024 * 1024;
/// The newest events, which open connections read as they come, stay as
/// text; older ones, read only when a device catches up, are kept deflated.
const PLAIN_EVENTS: usize = 128;
use wire::SNAPSHOT_MESSAGES;
const MAX_TOPIC_MESSAGES: usize = 400;
/// Pages delivered with replies and the owner's documents and marked photos,
/// held for `fetch` and the router, the least recently read dropped first: a
/// page is read again from its file, the rest are gone.
const MAX_BLOB_BYTES: usize = 32 * 1024 * 1024;
/// One held blob: a document's 20 MiB with room to spare.
const MAX_BLOB: usize = 24 * 1024 * 1024;
/// How long the owner's input stays held, whatever the bound, until the router
/// reads it.
const BLOB_HOLD: Duration = Duration::from_secs(10 * 60);
/// A refused message's reason is at most this many characters.
const MAX_REASON_CHARS: usize = 2000;
/// A message chunk; Markdown fences stay whole within it.
const MAX_CHUNK_UNITS: usize = 32_000;
const PROGRESS_UNITS: usize = 8000;
const MAX_BUTTONS: usize = 64;
const MAX_TOPICS: usize = 4096;
/// How long a router send waits for the app state, well below the router's
/// 60 s step bound, and when it tries again after giving up.
#[cfg(not(test))]
const SEND_WAIT: Duration = Duration::from_secs(20);
#[cfg(test)]
const SEND_WAIT: Duration = Duration::from_millis(50);
const SEND_RETRY: Duration = Duration::from_secs(5);
#[cfg(not(test))]
const POLL_WAIT: Duration = Duration::from_millis(400);
#[cfg(test)]
const POLL_WAIT: Duration = Duration::from_millis(5);

#[cfg(test)]
use self::transport::{chunks, owner_text};
pub(crate) use self::{avatars::*, firsts::*, pins_pages::*, starting::*, state::*, submit::*};
use self::{media::*, reads::*, topics::*};
pub(crate) use crate::app_wire::{TopicState, parse_name};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TopicMeta {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    pub created_ms: i64,
    #[serde(default)]
    pub deleted: bool,
    /// The newest message the owner has read on any device.
    #[serde(default)]
    pub read: u64,
    /// The chat's picture; an image's bytes live in their own private file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<wire::Avatar>,
    /// Pages pinned to the chat, by file name without `.html`, in the order
    /// they were pinned.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pins: Vec<String>,
    /// A new agent's start, until it is ready.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<StartRecord>,
    /// Its permanent id, made at Create: its agent carries it, and the router
    /// binds the agent here by it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat: Option<String>,
    /// What Create started here, until the router bound it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch: Option<LaunchRecord>,
    /// The conversation it was last bound to, as every endpoint of the fleet
    /// names it: a router whose state was reset binds that conversation here again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fleet_key: Option<String>,
    /// The conversation the router had it made for, until it bound it here: one
    /// killed in between finds it by this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made_for: Option<String>,
    /// The worker it last named, kept so a chat whose worker the listings
    /// lack, or a restart while the coordinator is down, still names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<wire::TopicWorker>,
    /// The place in a team last shown, kept for while the listings lack the
    /// chat or a manager of it, as while that host is offline.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<Placement>,
    /// The picture last drawn for its conversation, a `gen-` blob, kept so
    /// a chat whose worker the listings lack, such as one unreachable, still shows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<String>,
    /// Its messages past `read` the badge counts, by ID, oldest first: messages
    /// live in memory, so the push badge counts what the apps hold after a restart.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unread: Vec<u64>,
    /// A listing marked it the Master's: kept, as the history lists no
    /// conversation that ended before its first message.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub master: bool,
    /// Its agent was muted when the router last listed it, kept so the first
    /// tick after a restart already knows: nothing it gets then counts unread.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub muted: bool,
    /// The owner snoozed it until then (`lifecycle.rs`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snoozed_until_ms: Option<i64>,
    /// The owner settled it, or it settled on its own, and why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled: Option<wire::Settled>,
    /// The pull request's number and state it last settled the chat for, so
    /// the same one never settles it again after a new event brought it back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr_settled: Option<String>,
    /// When the owner last woke it by hand (unsnoozed or unsettled), so its
    /// idle time counts from then, also after a restart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub woke_at_ms: Option<i64>,
    /// When the sweep last saw it do something, to within `ACTIVE_GRAIN_MS`,
    /// so a restart, which forgets its messages, still knows how long it sat idle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_active_ms: Option<i64>,
    /// The group this chat is (`groups.rs`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_chat: Option<groups::GroupRecord>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Persisted {
    /// Each group's project: its record's id, or a name.
    #[serde(default)]
    groups: BTreeMap<String, String>,
    /// The name of each group whose project is a record's id, as the router
    /// or `list_projects` last gave it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    group_names: BTreeMap<String, String>,
    #[serde(default)]
    topics: BTreeMap<String, TopicMeta>,
    #[serde(default)]
    root_read: u64,
    #[serde(default)]
    last_id: u64,
    /// The chat each page was last delivered or pinned in, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    page_chats: Vec<PageChat>,
    /// The commands devices sent, by their own IDs, and what became of them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    commands: Vec<ledger::Command>,
    /// When the newest command no longer among them came: of one from before, nothing is known.
    #[serde(default, skip_serializing_if = "never")]
    forgotten_ms: i64,
    /// The devices show the group chats: the switch was on when last heard of.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    groups_shown: bool,
    /// In the file alone: when it was written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    saved_ms: Option<i64>,
}

/// The file's content, as it is written now.
#[derive(Serialize)]
struct Written<'a> {
    #[serde(flatten)]
    persisted: &'a Persisted,
    saved_ms: i64,
}

fn never(ms: &i64) -> bool {
    *ms == 0
}

/// Where a page was last delivered or pinned: an agent chat, or the root chat.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PageChat {
    page: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    topic: Option<String>,
}

#[derive(Clone)]
pub(crate) struct Blob {
    pub bytes: Arc<Vec<u8>>,
    pub mime: String,
    /// Owner uploads are input; agent blobs may only be referenced by replies.
    pub owner: bool,
    pub topic: Option<String>,
    pub file_name: Option<String>,
    pub duration: Option<u32>,
}

/// Live, connection-addressed output that is never replayed.
#[derive(Clone, Debug)]
pub(crate) struct Direct {
    pub connection: u64,
    pub payload: Value,
}

/// A chat's state as the worker lists its agent, with its running turn's
/// start, so a chat shown running always says since when.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Live {
    pub(crate) state: TopicState,
    pub(crate) turn_started_ms: Option<i64>,
    /// Its harness's permission mode, where it reports one.
    pub(crate) permission_mode: Option<String>,
    /// When its model or effort last changed, where its harness says.
    pub(crate) choice_ms: Option<i64>,
    /// When the compaction its agent is in began.
    pub(crate) compacting_ms: Option<i64>,
    /// Its agent runs without a terminal.
    pub(crate) headless: bool,
    /// What its agent runs in the background now but its sub-agents.
    pub(crate) running_jobs: u32,
    /// The member its team waits for or works through, while it is idle.
    pub(crate) team_member: Option<vendetta_protocol::agent::TeamMember>,
}

pub(crate) struct State {
    pub epoch: String,
    pub seq: u64,
    /// Every replayable event by seq, contiguous; the bounds count their text.
    events: VecDeque<(u64, Event)>,
    event_bytes: usize,
    persisted: Persisted,
    pub messages: HashMap<Option<String>, VecDeque<wire::Message>>,
    pub blobs: BTreeMap<String, Blob>,
    /// Held blob IDs, least recently read first.
    blob_order: VecDeque<String>,
    blob_bytes: usize,
    /// The owner's input the router has not read yet, by when it came.
    blob_held: HashMap<String, Instant>,
    pub incoming: VecDeque<crate::Incoming>,
    pub direct: Vec<Direct>,
    /// Connections still open; output for any other is dropped.
    pub open: HashSet<u64>,
    callbacks: HashMap<String, u64>,
    /// Foreground claims by connection ID: the topic being viewed (None for Home)
    /// and when the claim expires unless renewed.
    pub foreground: HashMap<u64, ForegroundClaim>,
    /// The connections in command mode, each with the agent it looks at.
    pub command: HashMap<u64, Option<String>>,
    /// Rung as `command` changed.
    pub(crate) command_changed: Arc<Chime>,
    /// The connections that turned live edits off.
    pub no_diffs: HashSet<u64>,
    /// The paired device behind each open connection.
    pub devices: HashMap<u64, String>,
    /// APNs and Web Push, each sent every notice.
    pub push: Vec<std::sync::mpsc::SyncSender<crate::apns::Notice>>,
    directory: PathBuf,
    saves: saves::Saves,
    /// What the lifecycle sweep saw of each chat last; never persisted.
    life: HashMap<String, lifecycle::Seen>,
    life_swept: Option<Instant>,
    put_away_changes: u64,
    /// The pages' thread, told of each.
    pub(crate) put_away_told: Waker,
    /// `[plugins.app] settle_after`; none settles nothing on its own.
    settle_after_ms: Option<i64>,
    /// Whether a chat's checkout has nothing uncommitted, where known; never persisted.
    clean: HashMap<String, bool>,
    clean_pending: HashSet<String>,
    /// Exited chats the owner read the last reply of, settled once their folder proves clean.
    read_pending: HashSet<String>,
    /// Each chat's change totals and pull request from the `diff` plugin; never persisted.
    git: HashMap<String, wire::TopicGit>,
    /// Each running chat's tool calls in flight; never persisted.
    tools: HashMap<String, Vec<wire::ToolCall>>,
    /// Each chat's working subagents, whatever its state; never persisted.
    subagents: HashMap<String, Vec<wire::Subagent>>,
    /// Each chat's Progress, as the router last showed it; never persisted.
    progress: HashMap<String, wire::Progress>,
    /// Where agents write pages.
    pub pages: PathBuf,
    /// Pages as their files were last read, by name.
    page_cache: RefCell<HashMap<String, PageInfo>>,
    /// Connections that sent a still-running command again, by device and ID.
    command_waiters: HashMap<(String, String), Vec<u64>>,
    /// The chats drawn from the message log. Never persisted.
    logs: live_log::LiveLogs,
    /// This person's display name, as the worker's `people` last said.
    pub(crate) me: Option<String>,
    /// Whether the router's first poll since the plugin started settled the
    /// sends it left waiting.
    sends_settled: bool,
    /// Counts the times sends were found lost in a restart, for connections
    /// to tell their device again.
    pub(crate) lost_sends: u64,
    /// The ID a send lost in a restart had, and the one it has since it went again: a device may
    /// still name the first in a reply.
    went_again: HashMap<String, String>,
    /// Owner messages that wait for their agent and are not in `messages`: from
    /// before a restart, or past what a chat keeps. The router follows them.
    followed: Vec<wire::MessageReceipt>,
    /// The pins each chat's last `topic` event showed.
    shown_pins: HashMap<String, Vec<wire::Pin>>,
    pins_checked: Option<Instant>,
    /// Each chat's place in a team, as the core's teams last read: whether
    /// it manages one, and its manager's chat. Never persisted.
    teams: HashMap<String, Placement>,
    /// Whether the teams were read since this endpoint started.
    teams_read: bool,
    /// Each bound chat's managers' conversations as the worker lists its
    /// agent: its place until `teams` has it. Never persisted.
    listed_managers: HashMap<String, Vec<String>>,
    /// Each bound chat by its conversation's key, as the router last
    /// reported them. Never persisted.
    chats: HashMap<String, String>,
    /// The bound chats each link's hash may name. Never persisted.
    links: HashMap<String, Vec<String>>,
    /// The hash a link names each bound chat by. Never persisted.
    conversations: HashMap<String, String>,
    /// What this process knows of each new agent's start, by chat.
    starts: HashMap<String, Run>,
    /// The chats whose agent is muted, as the router last reported them.
    muted: HashSet<String>,
    /// The chats whose conversation is kept from auto-delete, as the router
    /// last reported them.
    kept: HashSet<String>,
    /// The chats whose conversation goes once idle.
    ephemeral: HashSet<String>,
    /// The chats whose session reloads for the admin's new tools once idle.
    reloading: HashSet<String>,
    /// When each chat's Claude Mod last reported, while it reports no more.
    stale: HashMap<String, i64>,
    /// Limited chats' reset times, by topic.
    limits: HashMap<String, i64>,
    /// Background work keeping chats' ended turns running, by topic.
    backgrounds: HashMap<String, vendetta_protocol::agent::BackgroundWork>,
    /// When each running chat's turn began, by topic.
    turns: HashMap<String, i64>,
    /// When the owner's Stop reached each chat's agent, while it runs on.
    stopping: HashMap<String, i64>,
    /// Each chat's agent on an older build of its harness.
    stale_builds: HashMap<String, vendetta_protocol::StaleBuild>,
    /// The chats the owner deleted while their computers were off.
    waiting_deletions: HashMap<String, wire::TopicDeletion>,
    /// Each chat's harness provider ID (`claude`, `codex`, `omp`, …).
    providers: HashMap<String, String>,
    /// The owner's manual agent order, as canonical conversation keys.
    order_keys: Vec<String>,
    /// The mapped topic-ID order last emitted in an `order` event.
    shown_order: Vec<String>,
    /// The owner's pins, agents as canonical conversation keys.
    owner_pins: vendetta_protocol::rpc::teams::Pins,
    /// The mapped pins last emitted in a `pinned` event.
    shown_owner_pins: wire::Pinned,
    /// The chat list last sent (`list.rs`).
    list: wire::ChatList,
    /// A hash of what the list was computed from: computed again only when
    /// that changes.
    list_inputs: u64,
    /// The list's inputs may have changed since it was computed.
    list_dirty: bool,
    /// Calls changing many chats at once, during which the list waits.
    list_hold: u32,
    /// Projects home lists with no chats that the worker knows of.
    known_projects: list::KnownProjects,
    /// The picture drawn for each chat's conversation, a `gen-` blob.
    pictures: HashMap<String, String>,
    /// Why each chat whose exited conversation can't continue can't.
    ended: HashMap<String, String>,
    histories: histories::Histories,
    /// When auto-delete will remove each chat's stopped conversation, as the
    /// router last reported it.
    deletes: HashMap<String, i64>,
    /// The project sandbox of each chat whose agent runs in one.
    sandboxes: HashMap<String, wire::AgentSandbox>,
    /// Each chat's worker, when another worker of the coordinator runs it.
    topic_workers: HashMap<String, wire::TopicWorker>,
    /// The worker id each chat's conversation key names: a chat keeps it after
    /// its agent leaves the listings.
    key_workers: HashMap<String, String>,
    /// On the coordinator's own app, the worker it is relayed through, whose
    /// own projects and sandboxes name no worker.
    own_worker: Option<wire::TopicWorker>,
    /// Whose names pages start with (`vendetta_protocol::PageNames`): the
    /// sandboxes of each worker that ever answered, by its id, none for this
    /// app's; and the other people, none until read.
    page_sandboxes: HashMap<Option<String>, BTreeSet<String>>,
    page_people: Option<Vec<String>>,
    /// On a worker's own app with a coordinator, this worker: its own chats name it.
    self_worker: Option<wire::TopicWorker>,
    /// The bound chats listed with no worker's name: this endpoint's worker's own.
    locals: HashSet<String>,
    /// Which chats have their agent (`connected.rs`).
    connections: connected::Connections,
    /// Each bound chat's conversation key, as the router last reported it.
    /// Never persisted.
    conversation_keys: HashMap<String, String>,
    /// The keys links name each bound chat's conversation by
    /// (`vendetta_protocol::reference::link_keys`).
    link_keys: HashMap<String, Vec<String>>,
    /// Each bound chat's state and turn start as the worker last listed its
    /// agent, shown before the router's saved name catches up
    /// (`watch_states`). Never persisted.
    live_states: HashMap<String, Live>,
    /// Topics whose live listed agent runs headless, including while its state
    /// is Unknown (which `live_states` leaves to the router).
    live_headless: HashSet<String>,
    /// Each listed conversation's process, as last read.
    processes: HashMap<String, String>,
    /// Chats whose agent a Stop here ended, with that process: exited until
    /// another runs their conversation.
    stopped: HashMap<String, String>,
    /// On a worker's own app, its id in its coordinator's fleet, while it has one.
    pub(crate) worker_id: Option<String>,
    /// Whether `worker_id` was read since this app started: `None` then says
    /// this worker has joined no coordinator.
    pub(crate) worker_read: bool,
    /// Each project record's name by id, as `list_projects` last gave it.
    project_names: HashMap<String, String>,
    /// The checkout of each chat whose agent works in one.
    checkouts: HashMap<String, wire::TopicCheckout>,
    declared: HashMap<String, wire::Declared>,
    /// Each chat another person shares with this one.
    shared: HashMap<String, wire::SharedFrom>,
    /// Who shares each received project (`PERSON` and project, as
    /// `shared_project` names it) and whether they answer, while the share
    /// lasts, for its group.
    received: HashMap<String, wire::SharedFrom>,
    /// Who sees each chat this person shares.
    shares: HashMap<String, Vec<wire::ShareTo>>,
    /// The anchor of the final reply each chat is being sent, until the next
    /// running turn or owner message: its photos and videos follow its text.
    pub reply_anchor: HashMap<Option<String>, String>,
    /// `[master.start]` is set: a chat can be the Master's.
    pub has_master: bool,
    /// The chats the worker marks the Master's, by topic.
    pub masters: HashSet<String>,
    /// Agents' and plugins' Live Activities, as the router last listed them.
    pub live: Vec<live::AgentLive>,
    /// The Overview's live lanes, as the router last read them.
    pub lanes: Option<live::Lanes>,
    /// A notice went out since the Live Activity thread last looked.
    pub notice_sent: bool,
    /// Each open connection's session, woken when output is queued.
    pub wakers: Arc<Wakers>,
    /// The worker's harnesses, as devices get them.
    pub harnesses: Vec<wire::Harness>,
    /// Harness logos read from the worker, by blob ID.
    pub logos: HashMap<String, Arc<Vec<u8>>>,
    /// This worker is linked to a coordinator, whose own app pushes for the
    /// fleet: this one sends no push (`app_server/coordinator.rs`).
    pub quiet: bool,
    /// The coordinator's workers and their app endpoints, for snapshots and
    /// welcomes; empty on a worker.
    pub workers: Vec<wire::WorkerAddress>,
    /// Every worker's name, on the coordinator's own app: a project's places
    /// are named by them.
    pub worker_names: Vec<String>,
    /// Every enrolled worker's id, on the coordinator's own app: a chat of
    /// any other is no longer the fleet's.
    pub worker_ids: Vec<String>,
    /// This is a worker's own app, which shows that worker's agents alone.
    pub own_alone: bool,
    /// The chats of other workers' agents, which such an app hides: from the
    /// router's saved bindings at the start ([`State::show_own_alone`]), then as it reports them.
    elsewhere: HashSet<String>,
    /// The web app's address at the coordinator, as this worker last heard it.
    pub(crate) coordinator_web: Option<String>,
    /// The coordinator's own app, `wss://…/v1`, as this worker last heard it.
    pub(crate) coordinator_app: Option<String>,
    /// Where this server's web links open.
    pub(crate) web: Option<vendetta_protocol::WebClient>,
    pub(crate) groups: groups::Groups,
}

/// One of the router's bound chats, as it reports them to the hub.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct BoundChat {
    pub topic: String,
    pub conversation_key: String,
    /// The process keys the conversation was listed by before it had a
    /// session: links made then open it.
    pub early_keys: Vec<String>,
    /// Its process key named another conversation first: links by it don't
    /// open this one.
    pub process_key_spent: bool,
    pub muted: bool,
    pub kept: bool,
    pub ephemeral: bool,
    pub deletes_ms: Option<i64>,
    /// The picture drawn for its conversation, a `gen-` blob.
    pub picture: Option<String>,
    pub sandbox: Option<wire::AgentSandbox>,
    pub worker: Option<wire::TopicWorker>,
    /// The worker the app is relayed through lists it as its own.
    pub local: bool,
    pub checkout: Option<wire::TopicCheckout>,
    pub declared: Option<wire::Declared>,
    pub shared: Option<wire::SharedFrom>,
    pub shares: Vec<wire::ShareTo>,
    pub reload_pending: bool,
    pub stale_ms: Option<i64>,
    /// While it is at its usage limit: when that resets, where known.
    pub limit_resets_ms: Option<i64>,
    /// While it reads running only for background work its ended turn left.
    pub background: Option<vendetta_protocol::agent::BackgroundWork>,
    /// While it runs a turn: when the turn began.
    pub turn_started_ms: Option<i64>,
    pub stopping_ms: Option<i64>,
    pub stale_build: Option<vendetta_protocol::StaleBuild>,
    /// The owner deleted it while its computer was off.
    pub deletion: Option<wire::TopicDeletion>,
    /// The worker marks its agent the Master.
    pub master: bool,
    /// Its managers' conversations, oldest first, as the worker lists them.
    pub managers: Vec<String>,
    /// Why its exited conversation can't continue.
    pub ended: Option<String>,
    /// Its harness provider ID (`claude`, `codex`, `omp`, …).
    pub provider: Option<String>,
}

/// A chat's place in a team.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub(crate) struct Placement {
    pub manager: bool,
    /// Its managers' chats, oldest first.
    pub managers: Vec<String>,
    /// A manager's effective Manager updates setting.
    pub team_updates: Option<bool>,
}

/// A page as its file was when last read.
#[derive(Clone)]
struct PageInfo {
    stamp: (u64, i64, i64, u64),
    blob: String,
    title: String,
}

pub(crate) struct Hub {
    state: Mutex<State>,
    /// Where and when `state` was last taken: named when a send gives up waiting.
    taken: Mutex<Option<(&'static std::panic::Location<'static>, Instant)>>,
    /// Pinned photos and videos; taken after `state` when both are held.
    media: Mutex<crate::media_store::Store>,
    /// Replies read from the log that link files no message brought: the router's tick copies them.
    linked: Mutex<VecDeque<(String, crate::HistoryEntry)>>,
    /// Signalled on any new event, direct output, or input.
    pub changed: Condvar,
    /// The router's wakeup: input wakes it between its polls too.
    router: Mutex<Option<Arc<Inbox>>>,
    /// The router can transcribe voice, which spoken marks need.
    pub transcription: AtomicBool,
    /// The devices show the group chats.
    pub groups: AtomicBool,
    /// `[plugins.app.voice] max_seconds`: one note, or one send's voice together.
    pub voice_max_seconds: AtomicU32,
}

/// Names one run of the chats' events: with another, a device takes them all anew.
fn new_epoch() -> Result<String> {
    let bytes = crate::random_bytes::<8>()?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

impl Hub {
    /// A device's input was queued: whoever waits on the hub, and the
    /// router between its polls, hear it at once.
    pub(crate) fn input_queued(&self) {
        self.changed.notify_all();
        if let Some(router) = self.router.lock().unwrap().as_ref() {
            router.notify();
        }
    }

    /// The router that polls this hub now wakes on its input.
    pub(crate) fn set_router(&self, inbox: Arc<Inbox>) {
        *self.router.lock().unwrap() = Some(inbox);
    }

    pub(crate) fn open(directory: PathBuf) -> Result<Self> {
        let mut persisted = read_persisted(&directory)?;
        starting::misplaced_starts(&mut persisted);
        ledger::restarted(&mut persisted.commands);
        sweep_avatars(&directory, &persisted);
        let media = crate::media_store::Store::open(directory.join("media"))?;
        let epoch = new_epoch()?;
        let muted: HashSet<String> = persisted
            .topics
            .values()
            .filter(|topic| topic.muted && !topic.deleted)
            .map(|topic| topic.id.clone())
            .collect();
        let histories = histories::Histories::restarted(&persisted.topics);
        let groups_shown = persisted.groups_shown;
        Ok(Self {
            taken: Mutex::new(None),
            linked: Mutex::default(),
            state: Mutex::new(State {
                epoch,
                seq: 0,
                events: VecDeque::new(),
                event_bytes: 0,
                persisted,
                messages: HashMap::new(),
                blobs: BTreeMap::new(),
                blob_order: VecDeque::new(),
                blob_bytes: 0,
                blob_held: HashMap::new(),
                incoming: VecDeque::new(),
                direct: Vec::new(),
                open: HashSet::new(),
                life: HashMap::new(),
                life_swept: None,
                put_away_changes: 0,
                put_away_told: Waker::default(),
                settle_after_ms: None,
                logs: live_log::LiveLogs::default(),
                me: None,
                clean: HashMap::new(),
                clean_pending: HashSet::new(),
                read_pending: HashSet::new(),
                git: HashMap::new(),
                tools: HashMap::new(),
                subagents: HashMap::new(),
                progress: HashMap::new(),
                callbacks: HashMap::new(),
                foreground: HashMap::new(),
                command: HashMap::new(),
                command_changed: Arc::default(),
                no_diffs: HashSet::new(),
                devices: HashMap::new(),
                push: Vec::new(),
                saves: saves::Saves::new(directory.join(TOPICS_FILE)),
                directory,
                pages: pages_directory(),
                page_cache: RefCell::default(),
                command_waiters: HashMap::new(),
                sends_settled: false,
                followed: Vec::new(),
                lost_sends: 0,
                went_again: HashMap::new(),
                shown_pins: HashMap::new(),
                pins_checked: None,
                teams: HashMap::new(),
                teams_read: false,
                listed_managers: HashMap::new(),
                chats: HashMap::new(),
                links: HashMap::new(),
                conversations: HashMap::new(),
                starts: HashMap::new(),
                muted,
                kept: HashSet::new(),
                ephemeral: HashSet::new(),
                reloading: HashSet::new(),
                stale: HashMap::new(),
                limits: HashMap::new(),
                backgrounds: HashMap::new(),
                turns: HashMap::new(),
                stopping: HashMap::new(),
                stale_builds: HashMap::new(),
                waiting_deletions: HashMap::new(),
                providers: HashMap::new(),
                order_keys: Vec::new(),
                shown_order: Vec::new(),
                owner_pins: Default::default(),
                shown_owner_pins: wire::Pinned::default(),
                list: wire::ChatList::default(),
                list_inputs: 0,
                list_dirty: true,
                list_hold: 0,
                known_projects: Default::default(),
                pictures: HashMap::new(),
                ended: HashMap::new(),
                histories,
                deletes: HashMap::new(),
                sandboxes: HashMap::new(),
                topic_workers: HashMap::new(),
                key_workers: HashMap::new(),
                own_worker: None,
                page_sandboxes: HashMap::new(),
                page_people: None,
                self_worker: None,
                locals: HashSet::new(),
                connections: Default::default(),
                conversation_keys: HashMap::new(),
                link_keys: HashMap::new(),
                live_states: HashMap::new(),
                live_headless: HashSet::new(),
                processes: HashMap::new(),
                stopped: HashMap::new(),
                worker_id: None,
                worker_read: false,
                checkouts: HashMap::new(),
                project_names: HashMap::new(),
                shared: HashMap::new(),
                received: HashMap::new(),
                shares: HashMap::new(),
                declared: HashMap::new(),
                reply_anchor: HashMap::new(),
                has_master: true,
                masters: HashSet::new(),
                live: Vec::new(),
                lanes: None,
                notice_sent: false,
                wakers: Arc::default(),
                harnesses: Vec::new(),
                logos: HashMap::new(),
                quiet: false,
                workers: Vec::new(),
                worker_names: Vec::new(),
                worker_ids: Vec::new(),
                own_alone: false,
                elsewhere: HashSet::new(),
                coordinator_web: None,
                coordinator_app: None,
                web: None,
                groups: Default::default(),
            }),
            media: Mutex::new(media),
            changed: Condvar::new(),
            router: Mutex::new(None),
            transcription: AtomicBool::new(false),
            groups: AtomicBool::new(groups_shown),
            voice_max_seconds: AtomicU32::new(crate::VoiceSettings::default().max_seconds),
        })
    }

    pub(crate) fn media(&self) -> MutexGuard<'_, crate::media_store::Store> {
        self.media
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[track_caller]
    pub(crate) fn lock(&self) -> MutexGuard<'_, State> {
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        self.taken_here();
        state
    }

    /// The state for a router send, or a refusal once `limit` passes with it held
    /// elsewhere: the send started nothing, so the router sends it again later
    /// instead of hanging past its watch and leaving its reply uncertain.
    #[track_caller]
    pub(crate) fn lock_within(&self, limit: Duration) -> Result<MutexGuard<'_, State>> {
        let deadline = Instant::now() + limit;
        loop {
            match self.state.try_lock() {
                Ok(state) => {
                    self.taken_here();
                    return Ok(state);
                }
                Err(std::sync::TryLockError::Poisoned(poison)) => {
                    self.taken_here();
                    return Ok(poison.into_inner());
                }
                Err(std::sync::TryLockError::WouldBlock) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(std::sync::TryLockError::WouldBlock) => {
                    let taken = *self
                        .taken
                        .lock()
                        .unwrap_or_else(|poison| poison.into_inner());
                    let held = taken.map_or_else(
                        || "an unknown caller".to_owned(),
                        |(at, since)| format!("{at}, {}s ago", since.elapsed().as_secs()),
                    );
                    eprintln!(
                        "App send waited {}s for the app state, last taken at {held}; it goes later",
                        limit.as_secs()
                    );
                    return Err(crate::Refused {
                        retry_after: Some(SEND_RETRY),
                    }
                    .into());
                }
            }
        }
    }

    #[track_caller]
    fn taken_here(&self) {
        *self
            .taken
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) =
            Some((std::panic::Location::caller(), Instant::now()));
    }
}

fn read_persisted(directory: &std::path::Path) -> Result<Persisted> {
    vendetta_protocol_rt::private_state_directory(directory)?;
    let file = match vendetta_protocol_rt::open_state_file(directory, TOPICS_FILE, false) {
        Ok(file) => file,
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
        {
            return Ok(Persisted {
                forgotten_ms: crate::app_devices::now_ms(),
                ..Persisted::default()
            });
        }
        Err(error) => return Err(error),
    };
    let placed_ms = file.metadata()?.ctime().saturating_mul(1000);
    let mut raw = Vec::new();
    file.take(8 * 1024 * 1024).read_to_end(&mut raw)?;
    let mut persisted: Persisted =
        serde_json::from_slice(&raw).context("Invalid app topic state")?;
    // An older one put back lacks the sends since.
    if let Some(saved_ms) = persisted.saved_ms.take()
        && placed_ms > saved_ms + ledger::CLOCK_MS
    {
        persisted.forgotten_ms = crate::app_devices::now_ms();
    }
    // A page whose name opens nothing is forgotten.
    for topic in persisted.topics.values_mut() {
        topic.pins.retain(|page| valid_page_name(page));
    }
    persisted
        .page_chats
        .retain(|chat| valid_page_name(&chat.page));
    ensure!(
        persisted.topics.len() <= MAX_TOPICS
            && persisted.topics.iter().all(|(id, topic)| {
                *id == topic.id
                    && valid_id(id)
                    && topic.avatar.as_ref().is_none_or(valid_avatar)
                    && topic.pins.len() <= MAX_PINS
                    && topic.unread.len() <= MAX_TOPIC_MESSAGES
            })
            && ledger::valid(&persisted.commands)
            && persisted.page_chats.len() <= MAX_PAGE_CHATS
            && persisted
                .page_chats
                .iter()
                .all(|chat| chat.topic.as_deref().is_none_or(valid_id)),
        "Invalid app topic state"
    );
    Ok(persisted)
}

/// One hub and server per plugin process, kept across router reconnects so
/// devices keep their in-memory history.
pub(crate) struct Service {
    pub hub: Arc<Hub>,
}

static SERVICE: OnceLock<Arc<Service>> = OnceLock::new();

pub(crate) struct App {
    hub: Arc<Hub>,
    /// The state's `own_alone`, which never changes while it runs.
    own_alone: bool,
    stop: Arc<AtomicBool>,
    inbox: Option<Arc<Inbox>>,
    /// Where pages a reply links must live to travel with it.
    pages: PathBuf,
    /// Where the endpoint's web links open; those to pages attach them too.
    web: Option<vendetta_protocol::WebClient>,
    /// What is delivered now belongs to a quiet turn: no push.
    quiet: bool,
    /// What is delivered now answers a team update: its final reply is routine.
    routine: bool,
    /// What is sent is a reply its agent flagged: its push rings.
    flagged: bool,
    /// What is delivered now is an approval: it pushes even in a muted chat.
    alerting: bool,
    /// What is delivered now is a worker's note: a quiet message, never unread.
    note: bool,
    /// The transcript record of the reply delivered next.
    record: Option<vendetta_protocol::relayed::Record>,
    /// What history backfills copied into the store this router tick.
    backfilled: Backfilled,
    /// Each reply video decided in this process, by chat, reply, and file.
    videos: HashMap<
        (Option<String>, String, PathBuf),
        std::result::Result<wire::BlobRef, vendetta_media::video::Refusal>,
    >,
    /// Each reply subtitle file decided in this process, by chat, reply, and
    /// file: kept, or the line saying why not.
    tracks: HashMap<(Option<String>, String, PathBuf), Option<String>>,
}

impl Drop for App {
    /// A planned stop, or the router connecting afresh, leaves the chats'
    /// file synced.
    fn drop(&mut self) {
        let synced = self.hub.lock().synced();
        synced.wait();
    }
}

mod avatars;
/// How long a client's foreground presence claim stays valid without renewal.
pub(crate) const FOREGROUND_TTL: Duration = Duration::from_secs(90);

/// One connection's foreground claim.
#[derive(Clone, Debug)]
pub struct ForegroundClaim {
    pub topic: Option<String>,
    pub expires_at: Instant,
}

impl State {
    pub(crate) fn set_foreground(
        &mut self,
        connection: u64,
        foreground: bool,
        topic: Option<String>,
    ) {
        self.set_foreground_at(connection, foreground, topic, Instant::now());
    }

    pub(crate) fn set_foreground_at(
        &mut self,
        connection: u64,
        foreground: bool,
        topic: Option<String>,
        now: Instant,
    ) {
        if foreground {
            self.foreground.insert(
                connection,
                ForegroundClaim {
                    topic,
                    expires_at: now + FOREGROUND_TTL,
                },
            );
        } else {
            self.foreground.remove(&connection);
        }
    }

    pub(crate) fn prune_foreground(&mut self, now: Instant) {
        self.foreground.retain(|_, claim| claim.expires_at > now);
    }
}

mod command;
mod connected;
mod convert;
pub(crate) use command::{is_hash, without_alert, without_marker};
mod firsts;
pub(crate) mod groups;
mod histories;
mod live_diffs;
pub(crate) mod live_log;
mod log;
pub(crate) use live_diffs::without_edits;
pub(crate) use log::{
    LogOf, in_group, is_shared as log_is_shared, log_anchor, log_of, request_of, sent_as,
};
pub(crate) mod ledger;
pub(crate) mod lifecycle;
pub(crate) mod list;
pub(crate) mod live;
mod media;
mod names;
mod pins_pages;
mod queue;
mod reads;
mod saves;
mod sent_rows;
mod starting;
mod state;
mod submit;
mod topics;
mod transport;
mod voice;
mod wakers;
pub(crate) use wakers::{Wakers, drain as drain_waker};

#[cfg(test)]
mod tests;

#[cfg(test)]
mod fixtures;
