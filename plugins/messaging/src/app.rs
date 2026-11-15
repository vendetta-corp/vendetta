//! The native app transport. One in-process hub serves paired devices over the
//! authenticated WebSocket in `app_server`. Topic metadata and read markers are
//! private state; messages, media, and input stay in memory and reach devices
//! through a bounded, resumable event log.
use crate::{
    Destination, Format, HistoryCursor, InputOutcome, RemoteDocument, RemotePhoto, RemoteVoice,
    RenameOutcome, Rendered, StyledText, Transport,
    app_wire::{self as wire, Kind, Sender, TextFormat},
    inbox::Inbox,
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, OnceLock,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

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
/// Recent messages per topic included in a full snapshot.
const SNAPSHOT_MESSAGES: usize = 200;
const MAX_TOPIC_MESSAGES: usize = 400;
const MAX_BLOB_BYTES: usize = 192 * 1024 * 1024;
/// A refused message's reason is at most this many characters.
const MAX_REASON_CHARS: usize = 2000;
/// A message chunk; Markdown fences stay whole within it.
const MAX_CHUNK_UNITS: usize = 32_000;
const PROGRESS_UNITS: usize = 8000;
const MAX_BUTTONS: usize = 64;
const MAX_TOPICS: usize = 4096;
/// Chat pictures, one private file per image named by its SHA-256.
const AVATARS: &str = "app-avatars";
const AVATAR_PREFIX: &str = "avatar-";
pub(crate) const MAX_AVATAR_BYTES: usize = 512 * 1024;
const MAX_AVATAR_SIDE: usize = 1024;
const MAX_EMOJI_BYTES: usize = 32;
#[cfg(not(test))]
const POLL_WAIT: Duration = Duration::from_millis(400);
#[cfg(test)]
const POLL_WAIT: Duration = Duration::from_millis(5);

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
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Persisted {
    #[serde(default)]
    groups: BTreeMap<String, String>,
    #[serde(default)]
    topics: BTreeMap<String, TopicMeta>,
    #[serde(default)]
    root_read: u64,
    #[serde(default)]
    last_id: u64,
    /// The chat each page was last delivered or pinned in, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    page_chats: Vec<PageChat>,
}

/// Where a page was last delivered or pinned: an agent chat, or the root chat.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PageChat {
    page: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    topic: Option<String>,
}

/// Pages whose chat is remembered; the oldest go first.
const MAX_PAGE_CHATS: usize = 500;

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

/// A message the owner queued for after the agent's turn. Held in memory
/// only: prompt text never enters persisted state.
#[derive(Clone, Debug)]
pub(crate) struct Queued {
    pub id: u64,
    pub text: String,
}

/// The queued message most recently handed to the agent.
#[derive(Debug)]
struct Flight {
    item: u64,
    message: Option<String>,
    dispatched: Instant,
    ran: bool,
}

/// Messages per chat queue.
pub(crate) const MAX_QUEUED: usize = 50;
/// How long an agent must stay idle before the next queued message goes,
/// so a message the owner just sent directly starts first.
#[cfg(not(test))]
const QUEUE_SETTLE: Duration = Duration::from_secs(3);
#[cfg(test)]
const QUEUE_SETTLE: Duration = Duration::ZERO;
/// A turn too quick to be seen running ends the flight once the agent is
/// not running this long after the message went.
#[cfg(not(test))]
const QUEUE_FLIGHT_LIMIT: Duration = Duration::from_secs(20);
#[cfg(test)]
const QUEUE_FLIGHT_LIMIT: Duration = Duration::from_millis(50);

/// A replayable event's text, deflated once it is no longer among the newest.
enum Event {
    Plain(Arc<String>),
    Packed { bytes: Box<[u8]>, len: usize },
}

impl Event {
    fn len(&self) -> usize {
        match self {
            Self::Plain(text) => text.len(),
            Self::Packed { len, .. } => *len,
        }
    }

    fn pack(&mut self) {
        let Self::Plain(text) = self else {
            return;
        };
        let mut encoder =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
        if encoder.write_all(text.as_bytes()).is_err() {
            return;
        }
        let Ok(bytes) = encoder.finish() else {
            return;
        };
        *self = Self::Packed {
            bytes: bytes.into_boxed_slice(),
            len: text.len(),
        };
    }

    fn text(&self) -> Arc<String> {
        match self {
            Self::Plain(text) => text.clone(),
            Self::Packed { bytes, len } => {
                let mut text = String::with_capacity(*len);
                // Deflated here from valid text, so it inflates to that text.
                flate2::read::DeflateDecoder::new(&bytes[..])
                    .read_to_string(&mut text)
                    .expect("a packed event inflates");
                Arc::new(text)
            }
        }
    }
}

/// Live, connection-addressed output that is never replayed.
#[derive(Clone, Debug)]
pub(crate) struct Direct {
    pub connection: u64,
    pub payload: Value,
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
    blob_order: VecDeque<String>,
    blob_bytes: usize,
    pub incoming: VecDeque<crate::Incoming>,
    pub direct: Vec<Direct>,
    /// Connections still open; output for any other is dropped.
    pub open: HashSet<u64>,
    callbacks: HashMap<String, u64>,
    pub foreground: HashMap<u64, Option<String>>,
    /// The paired device behind each open connection.
    pub devices: HashMap<u64, String>,
    /// APNs and Web Push, each sent every notice.
    pub push: Vec<std::sync::mpsc::SyncSender<crate::apns::Notice>>,
    directory: PathBuf,
    queues: HashMap<String, VecDeque<Queued>>,
    flights: HashMap<String, Flight>,
    /// Queues stopped by a refused or failed send, until the owner resumes them.
    paused: std::collections::HashSet<String>,
    idle_since: HashMap<String, Instant>,
    /// Each running chat's tool calls in flight; never persisted.
    tools: HashMap<String, Vec<wire::ToolCall>>,
    /// Where agents write pages.
    pub pages: PathBuf,
    /// Pinned pages as their files last read, by page name.
    page_cache: RefCell<HashMap<String, PageInfo>>,
    /// The pins each chat's last `topic` event showed.
    shown_pins: HashMap<String, Vec<wire::Pin>>,
    pins_checked: Option<Instant>,
    /// Each chat's place in a team, as the core's teams last read: whether
    /// it manages one, and its manager's chat. Never persisted.
    teams: HashMap<String, Placement>,
    /// Each bound chat by its conversation's reference hash, as the router
    /// last reported them. Never persisted.
    chats: HashMap<String, String>,
    /// New agents' first messages, by conversation, until their chats appear.
    first_messages: HashMap<String, FirstMessage>,
    /// The chats whose agent is muted, as the router last reported them.
    muted: HashSet<String>,
    /// The chats whose conversation is kept from auto-delete, as the router
    /// last reported them.
    kept: HashSet<String>,
    /// The chats whose conversation goes once idle.
    ephemeral: HashSet<String>,
    /// The chats whose session reloads for the admin's new tools once idle.
    reloading: HashSet<String>,
    /// When auto-delete will remove each chat's stopped conversation, as the
    /// router last reported it.
    deletes: HashMap<String, i64>,
    /// The project machine of each chat whose agent runs in one.
    machines: HashMap<String, wire::AgentMachine>,
    declared: HashMap<String, wire::Declared>,
    /// Each chat another person shares with this one.
    shared: HashMap<String, wire::SharedFrom>,
    /// Who shares each received project (`PERSON` and project, as
    /// `shared_project` names it) while the share lasts, for its group.
    received: HashMap<String, String>,
    /// Who sees each chat this person shares.
    shares: HashMap<String, Vec<wire::ShareTo>>,
    /// The anchor of the final reply each chat is being sent, until the next
    /// running turn or owner message: its photos and videos follow its text.
    pub reply_anchor: HashMap<Option<String>, String>,
    /// `[master] project` names one: a chat can be the Master's.
    pub has_master: bool,
    /// `[master] kept`: the project kept for a Master that is off, whose
    /// chats devices never get; their conversations stay in the history.
    pub kept_master: String,
    /// Agents' and plugins' Live Activities, as the router last listed them.
    pub live: Vec<live::AgentLive>,
    /// The Overview's live lanes, as the router last read them.
    pub lanes: Option<live::Lanes>,
    /// A notice went out since the Live Activity thread last looked.
    pub notice_sent: bool,
}

/// One of the router's bound chats, as it reports them to the hub.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct BoundChat {
    pub topic: String,
    pub conversation_key: String,
    pub muted: bool,
    pub kept: bool,
    pub ephemeral: bool,
    pub deletes_ms: Option<i64>,
    pub machine: Option<wire::AgentMachine>,
    pub declared: Option<wire::Declared>,
    pub shared: Option<wire::SharedFrom>,
    /// The sharer's own conversation key: their reference links name it.
    pub shared_key: Option<String>,
    pub shares: Vec<wire::ShareTo>,
    pub reload_pending: bool,
}

/// A chat's place in a team.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Placement {
    pub manager: bool,
    /// Its managers' chats, oldest first.
    pub managers: Vec<String>,
}

/// A pinned page as its file was when last read.
#[derive(Clone)]
struct PageInfo {
    stamp: (u64, i64, i64, u64),
    blob: String,
    title: String,
}

/// The most pages one chat pins.
pub(crate) const MAX_PINS: usize = 10;
/// The largest state a page saves, serialized.
pub(crate) const MAX_PAGE_STATE: usize = 256 * 1024;
/// How often pinned pages are checked for a rewrite.
#[cfg(not(test))]
const PIN_CHECK: Duration = Duration::from_secs(2);
#[cfg(test)]
const PIN_CHECK: Duration = Duration::ZERO;

pub(crate) struct Hub {
    state: Mutex<State>,
    /// Pinned photos and videos; taken after `state` when both are held.
    media: Mutex<crate::media_store::Store>,
    /// Signalled on any new event, direct output, or input.
    pub changed: Condvar,
    /// The router can transcribe voice, which spoken marks need.
    pub transcription: AtomicBool,
    /// `[plugins.messaging.voice] max_seconds`: one note, or one send's voice together.
    pub voice_max_seconds: AtomicU32,
}

impl Hub {
    pub(crate) fn open(directory: PathBuf) -> Result<Self> {
        let persisted = read_persisted(&directory)?;
        sweep_avatars(&directory, &persisted);
        let media = crate::media_store::Store::open(directory.join("media"))?;
        let epoch = crate::app_devices::random_bytes::<8>()?
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        Ok(Self {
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
                incoming: VecDeque::new(),
                direct: Vec::new(),
                open: HashSet::new(),
                queues: HashMap::new(),
                flights: HashMap::new(),
                paused: Default::default(),
                idle_since: HashMap::new(),
                tools: HashMap::new(),
                callbacks: HashMap::new(),
                foreground: HashMap::new(),
                devices: HashMap::new(),
                push: Vec::new(),
                directory,
                pages: pages_directory(),
                page_cache: RefCell::default(),
                shown_pins: HashMap::new(),
                pins_checked: None,
                teams: HashMap::new(),
                chats: HashMap::new(),
                first_messages: HashMap::new(),
                muted: HashSet::new(),
                kept: HashSet::new(),
                ephemeral: HashSet::new(),
                reloading: HashSet::new(),
                deletes: HashMap::new(),
                machines: HashMap::new(),
                shared: HashMap::new(),
                received: HashMap::new(),
                shares: HashMap::new(),
                declared: HashMap::new(),
                reply_anchor: HashMap::new(),
                has_master: true,
                kept_master: String::new(),
                live: Vec::new(),
                lanes: None,
                notice_sent: false,
            }),
            media: Mutex::new(media),
            changed: Condvar::new(),
            transcription: AtomicBool::new(false),
            voice_max_seconds: AtomicU32::new(crate::VoiceSettings::default().max_seconds),
        })
    }

    pub(crate) fn media(&self) -> MutexGuard<'_, crate::media_store::Store> {
        self.media
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }
}

fn read_persisted(directory: &std::path::Path) -> Result<Persisted> {
    muxscope_protocol::private_state_directory(directory)?;
    let file = match muxscope_protocol::open_state_file(directory, TOPICS_FILE, false) {
        Ok(file) => file,
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) =>
        {
            return Ok(Persisted::default());
        }
        Err(error) => return Err(error),
    };
    let mut raw = Vec::new();
    file.take(8 * 1024 * 1024).read_to_end(&mut raw)?;
    let persisted: Persisted = serde_json::from_slice(&raw).context("Invalid app topic state")?;
    ensure!(
        persisted.topics.len() <= MAX_TOPICS
            && persisted.topics.iter().all(|(id, topic)| {
                *id == topic.id
                    && valid_id(id)
                    && topic.avatar.as_ref().is_none_or(valid_avatar)
                    && topic.pins.len() <= MAX_PINS
                    && topic.pins.iter().all(|page| valid_page_name(page))
            })
            && persisted.page_chats.len() <= MAX_PAGE_CHATS
            && persisted.page_chats.iter().all(|chat| {
                valid_page_name(&chat.page) && chat.topic.as_deref().is_none_or(valid_id)
            }),
        "Invalid app topic state"
    );
    Ok(persisted)
}

/// A picture the owner chose for a chat, already validated.
pub(crate) enum Picture {
    Emoji(String),
    Image(muxscope_media::Image),
}

/// An emoji for a chat's picture: trimmed, 1 to 32 bytes, without whitespace
/// or control characters.
pub(crate) fn avatar_emoji(text: &str) -> Result<String> {
    let emoji = text.trim();
    ensure!(
        !emoji.is_empty()
            && emoji.len() <= MAX_EMOJI_BYTES
            && !emoji
                .chars()
                .any(|ch| ch.is_whitespace() || ch.is_control()),
        "A chat picture's emoji must be 1 to 32 bytes without spaces"
    );
    Ok(emoji.to_owned())
}

/// An image for a chat's picture: a JPEG, PNG, or WebP of the given type, at
/// most 512 KiB and 1024 pixels a side.
pub(crate) fn avatar_image(mime: &str, bytes: Vec<u8>) -> Result<muxscope_media::Image> {
    ensure!(
        bytes.len() <= MAX_AVATAR_BYTES,
        "A chat picture must be at most 512 KiB"
    );
    let image = muxscope_media::Image::from_bytes(bytes)
        .context("A chat picture must be a JPEG, PNG, or WebP image")?;
    ensure!(
        image.mime() == mime,
        "The picture's type does not match its contents"
    );
    let size = imagesize::blob_size(image.bytes()).context("Invalid picture")?;
    ensure!(
        size.width <= MAX_AVATAR_SIDE && size.height <= MAX_AVATAR_SIDE,
        "A chat picture must be at most 1024 pixels a side"
    );
    Ok(image)
}

/// The file name behind a picture's blob ID: 64 lowercase hex digits.
fn avatar_file(id: &str) -> Option<&str> {
    id.strip_prefix(AVATAR_PREFIX).filter(|hash| {
        hash.len() == 64
            && hash
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    })
}

fn valid_avatar(avatar: &wire::Avatar) -> bool {
    match (&avatar.emoji, &avatar.image) {
        (Some(emoji), None) => avatar_emoji(emoji).is_ok_and(|valid| valid == *emoji),
        (None, Some(image)) => avatar_file(image).is_some(),
        _ => false,
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Keeps an image as a private file named by its content hash, written
/// atomically; the same image for another chat shares the file. Returns its
/// blob ID.
fn store_avatar(directory: &Path, bytes: &[u8]) -> Result<String> {
    use sha2::Digest;
    let hash = hex(&sha2::Sha256::digest(bytes));
    let folder = directory.join(AVATARS);
    muxscope_protocol::private_state_directory(&folder)?;
    let temporary = folder.join(format!(".{hash}-{}.tmp", std::process::id()));
    let _ = fs::remove_file(&temporary);
    let result = (|| -> Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&temporary, folder.join(&hash))?;
        File::open(&folder)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result.map(|()| format!("{AVATAR_PREFIX}{hash}"))
}

/// Removes picture files no chat shows, left by a failed save or an
/// interrupted write.
fn sweep_avatars(directory: &Path, persisted: &Persisted) {
    let shown: HashSet<&str> = persisted
        .topics
        .values()
        .filter(|topic| !topic.deleted)
        .filter_map(|topic| topic.avatar.as_ref()?.image.as_deref())
        .filter_map(avatar_file)
        .collect();
    let folder = directory.join(AVATARS);
    for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let stale = if name.starts_with('.') {
            name.ends_with(".tmp")
        } else {
            avatar_file(&format!("{AVATAR_PREFIX}{name}")).is_some() && !shown.contains(name)
        };
        if stale {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Several events as one `events` frame, which a client applies in one pass.
/// An event a later one replaces is left out: a message, topic, group, queue,
/// read marker, or task list keeps its first event's place, `type`, and `seq`
/// with its last content, so a new message stays new.
/// A `progress` event comes as the full copy in `copies` (see
/// [`State::copies`]), or not at all when the hub no longer holds it; one
/// `copies` leaves out stays a delta.
pub(crate) fn batch(
    events: &[Arc<String>],
    seq: u64,
    copies: &HashMap<String, Option<Value>>,
) -> Value {
    let mut batch: Vec<Value> = Vec::with_capacity(events.len());
    let mut places = HashMap::new();
    for text in events {
        let Ok(mut event) = serde_json::from_str::<Value>(text) else {
            continue;
        };
        let Some(subject) = subject(&event) else {
            batch.push(event);
            continue;
        };
        if event["type"] == "progress" {
            match copies.get(&subject) {
                Some(Some(copy)) => {
                    let seq = event["seq"].take();
                    event = copy.clone();
                    event["seq"] = seq;
                }
                Some(None) => continue,
                None => {}
            }
        }
        match places.get(&subject) {
            Some(&place) => {
                let first: &mut Value = &mut batch[place];
                event["type"] = first["type"].take();
                event["seq"] = first["seq"].take();
                *first = event;
            }
            None => {
                places.insert(subject, batch.len());
                batch.push(event);
            }
        }
    }
    json!({"type": "events", "seq": seq, "events": batch})
}

/// The `progress` event taking a running turn from `before`, the copy
/// clients hold, to `after`: when only its responses from some index on, its
/// thinking, plan, footer, links, and references changed, and a response
/// before that index is kept.
fn progress_delta(before: &wire::Message, after: &wire::Message) -> Option<wire::ProgressDelta> {
    if before.format != TextFormat::Progress
        || after.format != TextFormat::Progress
        || after.same.len() != after.responses.len()
    {
        return None;
    }
    let rest = |message: &wire::Message| {
        let mut message = message.clone();
        message.responses.clear();
        message.same.clear();
        message.thinking.clear();
        message.plan = None;
        message.footer = None;
        message.links.clear();
        message.refs.clear();
        message.edited = None;
        message.rev = 0;
        message
    };
    if rest(before) != rest(after) {
        return None;
    }
    let from = before
        .responses
        .iter()
        .zip(&after.responses)
        .take_while(|(old, new)| old == new)
        .count();
    if from == 0 && !before.responses.is_empty() {
        return None;
    }
    let plan_unchanged = before.plan == after.plan && before.footer == after.footer;
    Some(wire::ProgressDelta {
        topic: after.topic.clone(),
        id: after.id.clone(),
        base: before.rev,
        rev: after.rev,
        from: u32::try_from(from).ok()?,
        responses: after.responses[from..].to_vec(),
        same: after.same[from..].to_vec(),
        thinking: after.thinking.clone(),
        plan_unchanged,
        plan: (!plan_unchanged).then(|| after.plan.clone()).flatten(),
        footer: (!plan_unchanged).then(|| after.footer.clone()).flatten(),
        links: after.links.clone(),
        refs: after.refs.clone(),
        edited: after.edited.unwrap_or_default(),
    })
}

/// What an event carries whole, so a later event about it replaces it.
fn subject(event: &Value) -> Option<String> {
    let (family, id) = match event["type"].as_str()? {
        "message" | "edit" => ("message", &event["message"]["id"]),
        "progress" => ("message", &event["id"]),
        "topic" => ("topic", &event["topic"]["id"]),
        "group" => ("group", &event["group"]["id"]),
        "queue" => ("queue", &event["topic"]),
        "read" => ("read", &event["topic"]),
        "tasks" => return Some("tasks".into()),
        "project_files" => return Some("project_files".into()),
        _ => return None,
    };
    Some(format!("{family} {id}"))
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 32 && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

impl State {
    /// Whether a connection is still open.
    pub(crate) fn is_open(&self, connection: u64) -> bool {
        self.open.contains(&connection)
    }

    /// Queues output for one connection; false once it closed.
    pub(crate) fn reply(&mut self, connection: u64, payload: Value) -> bool {
        if !self.open.contains(&connection) {
            return false;
        }
        self.direct.push(Direct {
            connection,
            payload,
        });
        true
    }

    /// A strictly increasing identifier that survives restarts with the clock.
    pub(crate) fn next_id(&mut self) -> u64 {
        let now = (crate::app_devices::now_ms().max(0) as u64).saturating_mul(1000);
        self.persisted.last_id = now.max(self.persisted.last_id + 1);
        self.persisted.last_id
    }

    fn save(&self) -> Result<()> {
        let raw = serde_json::to_vec(&self.persisted)?;
        let temporary = self.directory.join(format!(
            ".app-topics-{}-{}.tmp",
            std::process::id(),
            self.persisted.last_id
        ));
        let result = (|| {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&temporary)?;
            file.write_all(&raw)?;
            file.sync_all()?;
            fs::rename(&temporary, self.directory.join(TOPICS_FILE))?;
            File::open(&self.directory)?.sync_all()?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result
    }

    pub(crate) fn emit(&mut self, event: Value) {
        self.seq += 1;
        let mut event = event;
        event["seq"] = json!(self.seq);
        let text = Arc::new(event.to_string());
        self.event_bytes += text.len();
        self.events.push_back((self.seq, Event::Plain(text)));
        if let Some(index) = self.events.len().checked_sub(PLAIN_EVENTS + 1) {
            self.events[index].1.pack();
        }
        while self.events.len() > MAX_EVENTS || self.event_bytes > MAX_EVENT_BYTES {
            let Some((_, old)) = self.events.pop_front() else {
                break;
            };
            self.event_bytes -= old.len();
        }
    }

    /// Events after `cursor`, or `None` when the device must resynchronize.
    pub(crate) fn events_after(&self, epoch: &str, cursor: u64) -> Option<Vec<Arc<String>>> {
        if epoch != self.epoch || cursor > self.seq {
            return None;
        }
        let oldest = self.events.front().map_or(self.seq + 1, |(seq, _)| *seq);
        if cursor + 1 < oldest {
            return None;
        }
        // Seqs are contiguous: the first event after `cursor` is at a known place.
        let first = usize::try_from(cursor + 1 - oldest).unwrap_or(usize::MAX);
        Some(
            self.events
                .range(first.min(self.events.len())..)
                .map(|(_, event)| event.text())
                .collect(),
        )
    }

    /// The text bytes of the events up to and including `seq`.
    #[cfg(test)]
    pub(crate) fn events_bytes_before(&self, seq: u64) -> usize {
        self.events
            .iter()
            .filter(|(at, _)| *at <= seq)
            .map(|(_, event)| event.len())
            .sum()
    }

    /// Every replayable event by seq, as sent.
    #[cfg(test)]
    pub(crate) fn recorded(&self) -> Vec<(u64, Arc<String>)> {
        self.events
            .iter()
            .map(|(seq, event)| (*seq, event.text()))
            .collect()
    }

    pub(crate) fn wire_topic(&self, topic: &TopicMeta) -> wire::Topic {
        let (state, name) = parse_name(&topic.name);
        let project = topic
            .group
            .as_ref()
            .and_then(|group| self.persisted.groups.get(group))
            .map(|project| crate::project_label(project));
        wire::Topic {
            id: topic.id.clone(),
            title: wire::clean_title(name, project.as_deref()),
            state,
            group: topic.group.clone(),
            // Without a Master, the chat that was its keeps its name and nothing more.
            master: self.has_master && name == "Master",
            manager: self.teams.get(&topic.id).is_some_and(|place| place.manager),
            managers: self
                .teams
                .get(&topic.id)
                .map(|place| {
                    place
                        .managers
                        .iter()
                        .filter(|manager| self.persisted.topics.contains_key(*manager))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default(),
            read: topic.read.to_string(),
            created_ms: topic.created_ms,
            avatar: topic.avatar.clone(),
            tools: if state == TopicState::Running {
                self.tools.get(&topic.id).cloned().unwrap_or_default()
            } else {
                Vec::new()
            },
            pins: self.pins(topic),
            muted: self.muted.contains(&topic.id),
            kept: self.kept.contains(&topic.id),
            ephemeral: self.ephemeral.contains(&topic.id),
            reload_pending: self.reloading.contains(&topic.id),
            deletes_ms: self.deletes.get(&topic.id).copied(),
            machine: self.machines.get(&topic.id).cloned(),
            declared: self.declared.get(&topic.id).cloned(),
            shared: self.shared.get(&topic.id).cloned(),
            shares: self.shares.get(&topic.id).cloned().unwrap_or_default(),
        }
    }

    /// A project group as clients get it: a received shared project is its
    /// own group, named by its project, with its sharer's display name, and
    /// a container project carries its machine, as its chats report them.
    pub(crate) fn wire_group(&self, id: &str, project: &str) -> wire::Group {
        let shared = crate::split_shared_project(project);
        let chats: Vec<&String> = self
            .persisted
            .topics
            .values()
            .filter(|topic| !topic.deleted && topic.group.as_deref() == Some(id))
            .map(|topic| &topic.id)
            .collect();
        let shared_by = shared.and_then(|_| {
            chats
                .iter()
                .find_map(|topic| self.shared.get(*topic))
                .map(|shared| shared.by.clone())
                // A received project with no chats yet: its share says who.
                .or_else(|| self.received.get(project).cloned())
        });
        let name = shared.map_or(project, |(name, _)| name);
        let machine = chats
            .iter()
            .filter_map(|topic| self.machines.get(*topic))
            .find(|machine| machine.name == name)
            .cloned();
        wire::Group {
            id: id.to_owned(),
            name: name.to_owned(),
            shared_by,
            machine,
        }
    }

    fn wire_groups(&self) -> Vec<wire::Group> {
        self.persisted
            .groups
            .iter()
            .map(|(id, project)| self.wire_group(id, project))
            .collect()
    }

    /// The router's bound chats: references resolve to them, and every
    /// device gets the `topic` event of each chat whose muted or kept flag,
    /// or auto-delete time, changed.
    pub(crate) fn set_chats(&mut self, chats: Vec<BoundChat>) {
        self.chats.clear();
        let mut muted = HashSet::new();
        let mut kept = HashSet::new();
        let mut ephemeral = HashSet::new();
        let mut reloading = HashSet::new();
        let mut deletes = HashMap::new();
        let mut machines = HashMap::new();
        let mut declared = HashMap::new();
        let mut shared = HashMap::new();
        let mut shares = HashMap::new();
        let groups_before = self.wire_groups();
        for chat in chats {
            self.chats.insert(
                muxscope_protocol::reference::conversation_hash(&chat.conversation_key),
                chat.topic.clone(),
            );
            if let Some(key) = chat.shared_key.as_ref().filter(|key| !key.is_empty()) {
                self.chats.insert(
                    muxscope_protocol::reference::conversation_hash(key),
                    chat.topic.clone(),
                );
            }
            if chat.muted {
                muted.insert(chat.topic.clone());
            }
            if chat.kept {
                kept.insert(chat.topic.clone());
            }
            if chat.ephemeral {
                ephemeral.insert(chat.topic.clone());
            }
            if chat.reload_pending {
                reloading.insert(chat.topic.clone());
            }
            if let Some(machine) = chat.machine {
                machines.insert(chat.topic.clone(), machine);
            }
            if let Some(file) = chat.declared {
                declared.insert(chat.topic.clone(), file);
            }
            if let Some(from) = chat.shared {
                shared.insert(chat.topic.clone(), from);
            }
            if !chat.shares.is_empty() {
                shares.insert(chat.topic.clone(), chat.shares);
            }
            if let Some(at) = chat.deletes_ms {
                deletes.insert(chat.topic, at);
            }
        }
        let mut changed: HashSet<String> = self
            .muted
            .symmetric_difference(&muted)
            .chain(self.kept.symmetric_difference(&kept))
            .chain(self.ephemeral.symmetric_difference(&ephemeral))
            .chain(self.reloading.symmetric_difference(&reloading))
            .cloned()
            .collect();
        changed.extend(
            self.deletes
                .keys()
                .chain(deletes.keys())
                .filter(|topic| self.deletes.get(*topic) != deletes.get(*topic))
                .cloned(),
        );
        changed.extend(
            self.machines
                .keys()
                .chain(machines.keys())
                .filter(|topic| self.machines.get(*topic) != machines.get(*topic))
                .cloned(),
        );
        changed.extend(
            self.declared
                .keys()
                .chain(declared.keys())
                .filter(|topic| self.declared.get(*topic) != declared.get(*topic))
                .cloned(),
        );
        self.muted = muted;
        self.kept = kept;
        self.ephemeral = ephemeral;
        self.reloading = reloading;
        self.deletes = deletes;
        changed.extend(
            self.shared
                .keys()
                .chain(shared.keys())
                .filter(|topic| self.shared.get(*topic) != shared.get(*topic))
                .cloned(),
        );
        changed.extend(
            self.shares
                .keys()
                .chain(shares.keys())
                .filter(|topic| self.shares.get(*topic) != shares.get(*topic))
                .cloned(),
        );
        self.machines = machines;
        self.declared = declared;
        self.shared = shared;
        self.shares = shares;
        // A group's sharer or machine follows its chats.
        for group in self.wire_groups() {
            if !groups_before.contains(&group) {
                self.emit(json!({"type": "group", "group": group}));
            }
        }
        let mut changed: Vec<String> = changed.into_iter().collect();
        changed.sort();
        for topic in changed {
            if let Some(meta) = self.persisted.topics.get(&topic).cloned()
                && !meta.deleted
            {
                self.emit_topic(&meta);
            }
        }
    }

    /// Who sent a prompt in the owner's place, with the sending agent's chat.
    fn wire_origin(&self, origin: &crate::PromptOrigin) -> wire::Origin {
        wire::Origin {
            kind: origin.kind,
            name: origin.name.as_ref().map(|name| match origin.kind {
                wire::OriginKind::Agent => wire::clean_title(name, None),
                _ => name.clone(),
            }),
            topic: origin.conversation_key.as_ref().and_then(|key| {
                self.chats
                    .get(&muxscope_protocol::reference::conversation_hash(key))
                    .cloned()
            }),
            via: origin.via.clone(),
        }
    }

    /// Points each reference at the app chat of its conversation.
    fn link_refs(&self, message: &mut wire::Message) {
        for reference in &mut message.refs {
            reference.topic = muxscope_protocol::reference::parse(&reference.link)
                .and_then(|parsed| self.chats.get(&parsed.hash))
                .cloned();
        }
    }

    /// Sets every chat's place in a team, and tells devices about each chat
    /// whose place changed.
    pub(crate) fn set_teams(&mut self, teams: HashMap<String, Placement>) {
        let changed: Vec<String> = self
            .teams
            .keys()
            .chain(teams.keys())
            .filter(|topic| self.teams.get(*topic) != teams.get(*topic))
            .cloned()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        self.teams = teams;
        for id in changed {
            if let Some(topic) = self.persisted.topics.get(&id).cloned()
                && !topic.deleted
            {
                self.emit_topic(&topic);
            }
        }
    }

    fn emit_topic(&mut self, topic: &TopicMeta) {
        if self.hidden(topic) {
            return;
        }
        let topic = self.wire_topic(topic);
        if topic.pins.is_empty() {
            self.shown_pins.remove(&topic.id);
        } else {
            self.shown_pins.insert(topic.id.clone(), topic.pins.clone());
        }
        self.emit(json!({"type": "topic", "topic": topic}));
    }

    /// A chat's pinned pages as their files now are; a page whose file is
    /// gone is left out.
    fn pins(&self, topic: &TopicMeta) -> Vec<wire::Pin> {
        topic
            .pins
            .iter()
            .filter_map(|page| {
                let info = self.page_info(page)?;
                Some(wire::Pin {
                    page: page.clone(),
                    title: info.title,
                    blob: info.blob,
                })
            })
            .collect()
    }

    /// A page's current blob ID and title, read again only when its file changed.
    fn page_info(&self, page: &str) -> Option<PageInfo> {
        let (_, path) = page_file(&self.pages, page).ok()?;
        let metadata = fs::metadata(&path).ok()?;
        let stamp = (
            metadata.len(),
            metadata.mtime(),
            metadata.mtime_nsec(),
            metadata.ino(),
        );
        if let Some(info) = self
            .page_cache
            .borrow()
            .get(page)
            .filter(|info| info.stamp == stamp)
        {
            return Some(info.clone());
        }
        let read = read_page(&path, &self.pages)?;
        let info = PageInfo {
            stamp,
            blob: page_blob_id(&read),
            title: page_title(&read.bytes, page),
        };
        // Only pinned pages stay cached, so the cache stays bounded.
        if self
            .persisted
            .topics
            .values()
            .any(|topic| !topic.deleted && topic.pins.iter().any(|pinned| pinned == page))
        {
            self.page_cache
                .borrow_mut()
                .insert(page.to_owned(), info.clone());
        }
        Some(info)
    }

    /// Remembers the chat a page was delivered or pinned in, for `open`.
    /// The caller saves.
    fn page_seen(&mut self, page: &str, topic: Option<&str>) {
        let chats = &mut self.persisted.page_chats;
        chats.retain(|chat| chat.page != page);
        chats.push(PageChat {
            page: page.to_owned(),
            topic: topic.map(str::to_owned),
        });
        let excess = chats.len().saturating_sub(MAX_PAGE_CHATS);
        chats.drain(..excess);
    }

    /// A page by name as the web client opens it: its current blob ID and
    /// title, and the chat it was last delivered or pinned in (`null` for
    /// the root chat or none).
    pub(crate) fn open_page(&self, page: &str) -> Result<Value> {
        ensure!(valid_page_name(page), "That is not a page");
        let info = self
            .page_info(page)
            .context("That page is no longer in the pages folder")?;
        let topic = self
            .persisted
            .page_chats
            .iter()
            .find(|chat| chat.page == page)
            .and_then(|chat| chat.topic.clone())
            .filter(|topic| self.topic(topic).is_some());
        Ok(json!({"blob": info.blob, "title": info.title, "topic": topic}))
    }

    /// Pins a page to a chat, after the chat's other pins; a page already
    /// pinned stays where it is. Every device gets the chat's `topic` event.
    pub(crate) fn pin_page(&mut self, topic: &str, blob: &str) -> Result<()> {
        let page = page_name(blob).context("That is not a page")?.to_owned();
        let meta = self
            .topic(topic)
            .context("Only agent chats have pinned pages")?
            .clone();
        self.page_info(&page)
            .context("That page is no longer in the pages folder")?;
        if !meta.pins.contains(&page) {
            // Pages whose files are gone make room first.
            let mut pins: Vec<String> = meta
                .pins
                .iter()
                .filter(|pinned| meta.pins.len() < MAX_PINS || self.page_info(pinned).is_some())
                .cloned()
                .collect();
            ensure!(
                pins.len() < MAX_PINS,
                "A chat pins at most ten pages; unpin one first"
            );
            pins.push(page.clone());
            self.set_pins(topic, pins)?;
        }
        self.page_seen(&page, Some(topic));
        let _ = self.save();
        let meta = self.topic(topic).expect("checked").clone();
        self.emit_topic(&meta);
        Ok(())
    }

    /// Unpins a page from a chat by its name; every device gets the chat's
    /// `topic` event.
    pub(crate) fn unpin_page(&mut self, topic: &str, page: &str) -> Result<()> {
        let meta = self
            .topic(topic)
            .context("Only agent chats have pinned pages")?
            .clone();
        if meta.pins.iter().any(|pinned| pinned == page) {
            let pins = meta
                .pins
                .iter()
                .filter(|pinned| *pinned != page)
                .cloned()
                .collect();
            self.set_pins(topic, pins)?;
        }
        let meta = self.topic(topic).expect("checked").clone();
        self.emit_topic(&meta);
        Ok(())
    }

    fn set_pins(&mut self, topic: &str, pins: Vec<String>) -> Result<()> {
        let meta = self.persisted.topics.get_mut(topic).expect("checked");
        let previous = std::mem::replace(&mut meta.pins, pins);
        if let Err(error) = self.save() {
            self.persisted.topics.get_mut(topic).expect("checked").pins = previous;
            return Err(error);
        }
        let pinned: HashSet<&String> = self
            .persisted
            .topics
            .values()
            .filter(|topic| !topic.deleted)
            .flat_map(|topic| &topic.pins)
            .collect();
        self.page_cache
            .borrow_mut()
            .retain(|page, _| pinned.contains(page));
        Ok(())
    }

    /// Tells every device about pinned pages that were rewritten, removed,
    /// or came back since the chat's last `topic` event. Bounded: a stat per
    /// pin, and a read of each changed page.
    fn watch_pins(&mut self) {
        if self
            .pins_checked
            .is_some_and(|checked| checked.elapsed() < PIN_CHECK)
        {
            return;
        }
        self.pins_checked = Some(Instant::now());
        let changed: Vec<TopicMeta> = self
            .persisted
            .topics
            .values()
            .filter(|topic| !topic.deleted)
            .filter(|topic| !topic.pins.is_empty() || self.shown_pins.contains_key(&topic.id))
            .filter(|topic| {
                self.pins(topic).as_slice()
                    != self
                        .shown_pins
                        .get(&topic.id)
                        .map_or(&[][..], Vec::as_slice)
            })
            .cloned()
            .collect();
        for topic in changed {
            self.emit_topic(&topic);
        }
    }

    /// Sets, replaces, or removes a chat's picture and tells every device.
    /// An image file no chat shows any more is removed.
    pub(crate) fn set_avatar(&mut self, topic: &str, picture: Option<Picture>) -> Result<()> {
        let previous = self
            .topic(topic)
            .context("Unknown or deleted app topic")?
            .avatar
            .clone();
        let avatar = match picture {
            None => None,
            Some(Picture::Emoji(emoji)) => Some(wire::Avatar {
                emoji: Some(emoji),
                image: None,
            }),
            Some(Picture::Image(image)) => Some(wire::Avatar {
                emoji: None,
                image: Some(store_avatar(&self.directory, image.bytes())?),
            }),
        };
        if avatar == previous {
            return Ok(());
        }
        let meta = self.persisted.topics.get_mut(topic).expect("checked");
        meta.avatar = avatar.clone();
        let meta = meta.clone();
        if let Err(error) = self.save() {
            // Nothing was published; the chat keeps its picture.
            self.persisted
                .topics
                .get_mut(topic)
                .expect("checked")
                .avatar = previous;
            self.forget_avatar(avatar.as_ref());
            return Err(error);
        }
        self.forget_avatar(previous.as_ref());
        self.emit_topic(&meta);
        Ok(())
    }

    /// Removes a picture's file once no chat shows it.
    fn forget_avatar(&self, avatar: Option<&wire::Avatar>) {
        let Some(id) = avatar.and_then(|avatar| avatar.image.as_deref()) else {
            return;
        };
        if let Some(name) = avatar_file(id)
            && !self.avatar_shown(id)
        {
            let _ = fs::remove_file(self.directory.join(AVATARS).join(name));
        }
    }

    fn avatar_shown(&self, id: &str) -> bool {
        self.persisted.topics.values().any(|topic| {
            !topic.deleted && topic.avatar.as_ref().and_then(|a| a.image.as_deref()) == Some(id)
        })
    }

    /// A chat picture by its blob ID, from its file, while a chat shows it
    /// and the file still holds the content its ID names.
    pub(crate) fn avatar(&self, id: &str) -> Option<Blob> {
        use sha2::Digest;
        let name = avatar_file(id)?;
        if !self.avatar_shown(id) {
            return None;
        }
        let file =
            muxscope_protocol::open_state_file(&self.directory.join(AVATARS), name, false).ok()?;
        let mut bytes = Vec::new();
        file.take(MAX_AVATAR_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() > MAX_AVATAR_BYTES || hex(&sha2::Sha256::digest(&bytes)) != name {
            return None;
        }
        let image = muxscope_media::Image::from_bytes(bytes).ok()?;
        Some(Blob {
            mime: image.mime().into(),
            bytes: Arc::new(image.bytes().to_vec()),
            owner: false,
            topic: None,
            file_name: None,
            duration: None,
        })
    }

    /// The full state for a device, without transcript history whose content
    /// it already `known`s by content key: it keeps its own copy.
    pub(crate) fn snapshot(
        &self,
        device: &str,
        features: wire::Features,
        known: &HashSet<String>,
    ) -> wire::Snapshot {
        wire::Snapshot {
            epoch: self.epoch.clone(),
            seq: self.seq,
            device: device.to_owned(),
            features,
            groups: self.wire_groups(),
            topics: self
                .persisted
                .topics
                .values()
                .filter(|topic| !topic.deleted && !self.hidden(topic))
                .map(|topic| self.wire_topic(topic))
                .collect(),
            messages: self
                .messages
                .values()
                .flat_map(|messages| {
                    messages
                        .iter()
                        .skip(messages.len().saturating_sub(SNAPSHOT_MESSAGES))
                        .filter(|message| {
                            !(message.history
                                && !message.same.is_empty()
                                && message.same.iter().all(|key| known.contains(key)))
                        })
                        .cloned()
                })
                .collect(),
            root_read: self.persisted.root_read.to_string(),
            queues: self.queues.keys().map(|topic| self.queue(topic)).collect(),
        }
    }

    #[cfg(test)]
    pub(crate) fn snapshot_json(&self) -> Value {
        wire::frame(
            "snapshot",
            &self.snapshot("device", wire::Features::default(), &HashSet::new()),
        )
    }

    #[cfg(test)]
    pub(crate) fn queue_json(&self, topic: &str) -> Value {
        wire::frame("queue", &self.queue(topic))
    }

    #[cfg(test)]
    pub(crate) fn message_json(&self, topic: &Option<String>, id: &str) -> Option<Value> {
        self.message(topic, id)
            .map(|message| serde_json::to_value(message).unwrap())
    }

    pub(crate) fn queue(&self, topic: &str) -> wire::Queue {
        wire::Queue {
            topic: topic.to_owned(),
            items: self
                .queues
                .get(topic)
                .into_iter()
                .flatten()
                .map(|item| wire::QueueItem {
                    id: item.id.to_string(),
                    text: item.text.clone(),
                })
                .collect(),
            sending: self
                .flights
                .get(topic)
                .map(|flight| flight.item.to_string()),
            paused: self.paused.contains(topic),
        }
    }

    fn emit_queue(&mut self, topic: &str) {
        let event = wire::frame("queue", &self.queue(topic));
        self.emit(event);
    }

    /// One owner edit to a chat's queue: `add`, `edit`, `remove`, `move`,
    /// `resume`, or `clear`. Returns the added item's ID.
    pub(crate) fn edit_queue(
        &mut self,
        topic: &str,
        action: &str,
        id: Option<u64>,
        text: Option<&str>,
        index: Option<usize>,
    ) -> Result<Option<u64>> {
        ensure!(self.topic(topic).is_some(), "Unknown or deleted app topic");
        let valid = |text: Option<&str>| -> Result<String> {
            let text = text.context("Missing message text")?;
            ensure!(
                !text.trim().is_empty() && text.len() <= 64 * 1024 && !text.contains('\0'),
                "Invalid message text"
            );
            Ok(text.to_owned())
        };
        let mut added = None;
        let queue = self.queues.entry(topic.to_owned()).or_default();
        let position = |queue: &VecDeque<Queued>| {
            id.and_then(|id| queue.iter().position(|item| item.id == id))
                .context("That queued message was already sent or removed")
        };
        match action {
            "add" => {
                ensure!(queue.len() < MAX_QUEUED, "The queue is full");
                let text = valid(text)?;
                let next = self.persisted.last_id.max(1);
                self.persisted.last_id = next + 1;
                let queue = self.queues.get_mut(topic).expect("created above");
                queue.push_back(Queued { id: next, text });
                added = Some(next);
            }
            "edit" => {
                let index = position(queue)?;
                queue[index].text = valid(text)?;
            }
            "remove" => {
                let index = position(queue)?;
                queue.remove(index);
            }
            "move" => {
                let from = position(queue)?;
                let item = queue.remove(from).expect("found");
                let to = index.unwrap_or(0).min(queue.len());
                queue.insert(to, item);
            }
            "resume" => {
                self.paused.remove(topic);
            }
            "clear" => queue.clear(),
            _ => bail!("Unsupported queue action"),
        }
        if self.queues.get(topic).is_some_and(VecDeque::is_empty)
            && !self.flights.contains_key(topic)
        {
            self.queues.remove(topic);
            self.paused.remove(topic);
        }
        self.emit_queue(topic);
        Ok(added)
    }

    /// Notes a chat's agent state for queue dispatch.
    fn observe_state(&mut self, topic: &str, state: TopicState) {
        if state == TopicState::Idle {
            self.idle_since
                .entry(topic.to_owned())
                .or_insert_with(Instant::now);
        } else {
            self.idle_since.remove(topic);
        }
        let Some(flight) = self.flights.get_mut(topic) else {
            return;
        };
        // The turn is over when the agent stops running, however it stops:
        // idle, a question, an approval, or an unknown state.
        if state == TopicState::Running {
            flight.ran = true;
        } else if flight.ran {
            self.flights.remove(topic);
            self.emit_queue(topic);
        }
    }

    /// The next queued message whose agent has finished its turn, taken off
    /// its queue and marked in flight.
    fn next_queued(&mut self) -> Option<(String, Queued)> {
        let now = Instant::now();
        // Clear flights whose turn was too quick to observe.
        let stale: Vec<String> = self
            .flights
            .iter()
            .filter(|(topic, flight)| {
                !flight.ran
                    && now.duration_since(flight.dispatched) > QUEUE_FLIGHT_LIMIT
                    && self
                        .topic(topic)
                        .is_some_and(|meta| parse_name(&meta.name).0 != TopicState::Running)
            })
            .map(|(topic, _)| topic.clone())
            .collect();
        for topic in stale {
            self.flights.remove(&topic);
            self.emit_queue(&topic);
        }
        // After a restart no state change has been seen yet; read it from the name.
        let unseen: Vec<String> = self
            .queues
            .keys()
            .filter(|topic| !self.idle_since.contains_key(*topic))
            .filter(|topic| {
                self.topic(topic)
                    .is_some_and(|meta| parse_name(&meta.name).0 == TopicState::Idle)
            })
            .cloned()
            .collect();
        for topic in unseen {
            self.idle_since.insert(topic, now);
        }
        let pending: std::collections::HashSet<Option<String>> = self
            .incoming
            .iter()
            .filter_map(|update| self.topic_key_of(update))
            .collect();
        let topic = self
            .queues
            .iter()
            .filter(|(topic, queue)| {
                !queue.is_empty()
                    && !self.flights.contains_key(*topic)
                    && !self.paused.contains(*topic)
                    && !pending.contains(&Some((*topic).clone()))
                    && self
                        .idle_since
                        .get(*topic)
                        .is_some_and(|since| now.duration_since(*since) >= QUEUE_SETTLE)
            })
            .map(|(topic, _)| topic.clone())
            .next()?;
        let item = self.queues.get_mut(&topic)?.pop_front()?;
        self.flights.insert(
            topic.clone(),
            Flight {
                item: item.id,
                message: None,
                dispatched: now,
                ran: false,
            },
        );
        Some((topic, item))
    }

    fn topic_key_of(&self, update: &crate::Incoming) -> Option<Option<String>> {
        Some(update.destination.thread.clone())
    }

    /// The group of a router project, when there is one.
    pub(crate) fn group_of(&self, project: &str) -> Option<String> {
        self.persisted
            .groups
            .iter()
            .find(|(_, name)| name.as_str() == project)
            .map(|(id, _)| id.clone())
    }

    /// The group of a project another person shares with this one, made
    /// when it has none yet, so it is listed, and an agent can start in it,
    /// before anyone does.
    pub(crate) fn received_group(&mut self, project: &str, by: &str) -> Result<String> {
        let changed = self
            .received
            .insert(project.to_owned(), by.to_owned())
            .as_deref()
            != Some(by);
        if let Some(id) = self.group_of(project) {
            if changed {
                let group = self.wire_group(&id, project);
                self.emit(json!({"type": "group", "group": group}));
            }
            return Ok(id);
        }
        let id = format!("g{}", self.next_id());
        self.persisted.groups.insert(id.clone(), project.into());
        self.save()?;
        let group = self.wire_group(&id, project);
        self.emit(json!({"type": "group", "group": group}));
        Ok(id)
    }

    /// Forgets who shared each project no longer shared with this person.
    pub(crate) fn keep_received(&mut self, projects: &HashSet<String>) {
        self.received
            .retain(|project, _| projects.contains(project));
    }

    pub(crate) fn group(&self, id: &str) -> Option<&str> {
        self.persisted.groups.get(id).map(String::as_str)
    }

    /// A chat in the project kept for a Master that is off: devices never get it.
    pub(crate) fn hidden(&self, topic: &TopicMeta) -> bool {
        !self.kept_master.is_empty()
            && topic
                .group
                .as_ref()
                .and_then(|group| self.persisted.groups.get(group))
                .is_some_and(|project| *project == self.kept_master)
    }

    pub(crate) fn topic(&self, id: &str) -> Option<&TopicMeta> {
        self.persisted.topics.get(id).filter(|topic| !topic.deleted)
    }

    /// The exact bound destination for a topic, or the root chat.
    pub(crate) fn destination(&self, topic: Option<&str>) -> Option<Destination> {
        match topic {
            None => Some(Destination {
                channel: CHANNEL.into(),
                thread: None,
                group: None,
            }),
            Some(id) => self.topic(id).map(|topic| Destination {
                channel: CHANNEL.into(),
                thread: Some(topic.id.clone()),
                group: topic.group.clone(),
            }),
        }
    }

    /// The todo list of the chat's newest turn: the newest message with a
    /// plan since the owner's last message.
    pub(crate) fn todo(&self, topic: &str) -> Option<wire::TodoProgress> {
        self.messages
            .get(&Some(topic.to_owned()))?
            .iter()
            .rev()
            .take_while(|message| message.from != Sender::Owner)
            .find_map(|message| message.plan.as_ref())
            .map(|plan| wire::TodoProgress {
                done: plan.done,
                total: plan.total,
            })
    }

    pub(crate) fn message(&self, topic: &Option<String>, id: &str) -> Option<&wire::Message> {
        self.messages
            .get(topic)?
            .iter()
            .rev()
            .find(|message| message.id == id)
    }

    fn message_mut(&mut self, topic: &Option<String>, id: &str) -> Option<&mut wire::Message> {
        self.messages
            .get_mut(topic)?
            .iter_mut()
            .rev()
            .find(|message| message.id == id)
    }

    /// An ID this hub could have minted, in this process or an earlier one.
    /// IDs follow the clock, and the last one is not saved for every message.
    fn issued(&self, id: &str) -> Option<u64> {
        let now = (crate::app_devices::now_ms().max(0) as u64).saturating_mul(1000) + 999;
        id.parse::<u64>()
            .ok()
            .filter(|id| *id > 0 && *id <= self.persisted.last_id.max(now))
    }

    /// Stores a message without announcing it; the caller emits the change.
    fn push_quiet(&mut self, message: wire::Message) {
        let messages = self.messages.entry(message.topic.clone()).or_default();
        messages.push_back(message);
        while messages.len() > MAX_TOPIC_MESSAGES {
            messages.pop_front();
        }
    }

    pub(crate) fn push_message(&mut self, mut message: wire::Message) {
        if let Some(anchor) = message
            .anchor
            .as_ref()
            .filter(|_| message.from == Sender::Agent)
        {
            self.reply_anchor
                .insert(message.topic.clone(), anchor.clone());
        } else if message.from == Sender::Owner || message.format == TextFormat::Progress {
            self.reply_anchor.remove(&message.topic);
        }
        crate::app_wire::derive(&mut message);
        self.link_refs(&mut message);
        self.push_quiet(message.clone());
        self.emit(json!({"type": "message", "message": message}));
    }

    /// Marks the chat's newest message as where the owner interrupted the
    /// agent's turn, and announces it; false when the chat has none.
    pub(crate) fn mark_interrupted(&mut self, topic: &Option<String>) -> bool {
        let Some(message) = self
            .messages
            .get_mut(topic)
            .and_then(|messages| messages.back_mut())
        else {
            return false;
        };
        if message.interrupted {
            return true;
        }
        message.interrupted = true;
        let id = message.id.clone();
        self.emit_edit(topic, &id);
        true
    }

    /// Announces a stored message's new content.
    fn emit_edit(&mut self, topic: &Option<String>, id: &str) {
        self.emit_change(topic, id, None);
    }

    /// Announces a stored message's new content at a new revision: as a
    /// `progress` event when `before`, the copy clients hold, differs from it
    /// only at the end of a running turn's responses, else as a full `edit`.
    fn emit_change(&mut self, topic: &Option<String>, id: &str, before: Option<wire::Message>) {
        // Revisions follow the clock, so they keep growing across restarts.
        let rev = self.next_id();
        let Some(message) = self.message_mut(topic, id) else {
            return;
        };
        crate::app_wire::derive(message);
        message.rev = rev;
        let mut message = message.clone();
        self.link_refs(&mut message);
        if let Some(stored) = self.message_mut(topic, id) {
            stored.refs = message.refs.clone();
        }
        match before.and_then(|before| progress_delta(&before, &message)) {
            Some(delta) => self.emit(wire::frame("progress", &delta)),
            None => self.emit(json!({"type": "edit", "message": message})),
        }
    }

    /// The current copy of messages a `progress` event in `events` changed,
    /// as the full `edit` an `events` batch carries instead: a batch keeps one
    /// event per message, and deltas cannot be merged. `missed`, for the
    /// events a device missed, takes every such message; otherwise only those
    /// with more than one event here, as one delta alone still applies to the
    /// copy the device holds. `None` for one the hub no longer holds. Taken
    /// under the lock `events` was read under, so each copy is the message as
    /// of the batch's `seq`.
    pub(crate) fn copies(
        &self,
        events: &[Arc<String>],
        missed: bool,
    ) -> HashMap<String, Option<Value>> {
        let mut copies = HashMap::new();
        if events.len() < 2
            || !events
                .iter()
                .any(|text| text.contains("\"type\":\"progress\""))
        {
            return copies;
        }
        let parsed: Vec<Value> = events
            .iter()
            .filter_map(|text| serde_json::from_str(text).ok())
            .collect();
        let mut counts: HashMap<String, usize> = HashMap::new();
        for event in &parsed {
            if let Some(subject) = subject(event) {
                *counts.entry(subject).or_default() += 1;
            }
        }
        for event in &parsed {
            if event["type"] != "progress" {
                continue;
            }
            let (Some(subject), Some(id)) = (subject(event), event["id"].as_str()) else {
                continue;
            };
            if !missed && counts.get(&subject).is_some_and(|count| *count < 2) {
                continue;
            }
            let topic = event["topic"].as_str().map(str::to_owned);
            copies.entry(subject).or_insert_with(|| {
                self.message(&topic, id).map(|message| {
                    let mut message = message.clone();
                    self.link_refs(&mut message);
                    json!({"type": "edit", "message": message})
                })
            });
        }
        copies
    }

    /// The reply to `get_message`: the message as it is now.
    pub(crate) fn message_copy(&self, topic: Option<String>, id: &str) -> Value {
        let message = self.message(&topic, id).map(|message| {
            let mut message = message.clone();
            self.link_refs(&mut message);
            message
        });
        wire::frame(
            "message_copy",
            &wire::MessageCopy {
                topic,
                id: id.to_owned(),
                message,
            },
        )
    }

    pub(crate) fn add_blob(&mut self, id: String, blob: Blob) -> Result<()> {
        ensure!(
            blob.bytes.len() <= MAX_BLOB_BYTES / 4,
            "Attachment exceeds the app media bound"
        );
        // The same page in another reply is already held.
        if self.blobs.contains_key(&id) {
            return Ok(());
        }
        self.blob_bytes += blob.bytes.len();
        self.blobs.insert(id.clone(), blob);
        self.blob_order.push_back(id);
        while self.blob_bytes > MAX_BLOB_BYTES {
            let Some(old) = self.blob_order.pop_front() else {
                break;
            };
            if let Some(blob) = self.blobs.remove(&old) {
                self.blob_bytes -= blob.bytes.len();
            }
        }
        Ok(())
    }

    /// Marks each chat read up to its message, saving once: a project's or a
    /// team's Mark as Read. Each chat that moved gets its own `read` event.
    pub(crate) fn mark_reads(&mut self, reads: &[(Option<String>, u64)]) -> Result<()> {
        let mut moved = Vec::new();
        for (topic, upto) in reads {
            let (topic, upto) = (topic.as_deref(), *upto);
            let changed = match topic {
                None if upto > self.persisted.root_read => {
                    self.persisted.root_read = upto;
                    true
                }
                Some(id) => match self.persisted.topics.get_mut(id) {
                    Some(meta) if !meta.deleted && upto > meta.read => {
                        meta.read = upto;
                        true
                    }
                    _ => false,
                },
                None => false,
            };
            if changed {
                moved.push((topic, upto));
            }
        }
        if moved.is_empty() {
            return Ok(());
        }
        self.save()?;
        let mut cleared = Vec::new();
        for (topic, upto) in moved {
            self.emit(json!({"type": "read", "topic": topic, "upto": upto.to_string()}));
            cleared.push(crate::apns::Cleared {
                topic: topic.map(str::to_owned),
                upto: Some(upto.to_string()),
                message: None,
            });
        }
        // Read anywhere: every device drops those notices and its badge follows.
        self.clear_notices(cleared);
        Ok(())
    }

    pub(crate) fn register_callback(&mut self, connection: u64) -> String {
        let id = format!("c{}", self.next_id());
        if self.callbacks.len() > 256 {
            self.callbacks.clear();
        }
        self.callbacks.insert(id.clone(), connection);
        id
    }

    /// The chat and message of alert `id`'s timer, and its state.
    pub(crate) fn timer(&self, id: u64) -> Option<(Option<String>, String, wire::TimerState)> {
        let id = id.to_string();
        self.messages.iter().find_map(|(topic, messages)| {
            messages.iter().rev().find_map(|message| {
                let timer = message.timer.as_ref().filter(|timer| timer.id == id)?;
                Some((topic.clone(), message.id.clone(), timer.state))
            })
        })
    }

    /// Unread across the chats that notify, for the app icon badge, by the
    /// apps' own rule (the kit's `unread`, over `ChatState.totalUnread`): an
    /// agent's messages past the chat's read marker, not history copies, in
    /// agent chats that are not muted. The root chat is not one: the apps show
    /// no unread for it.
    pub(crate) fn unread(&self) -> usize {
        self.messages
            .iter()
            .map(|(topic, messages)| {
                let read = match topic {
                    None => return 0,
                    Some(id) if self.muted.contains(id) => return 0,
                    Some(id) => match self.topic(id) {
                        Some(topic) => topic.read,
                        None => return 0,
                    },
                };
                messages
                    .iter()
                    .filter(|message| {
                        counts_unread(message)
                            && message.id.parse::<u64>().is_ok_and(|id| id > read)
                    })
                    .count()
            })
            .sum()
    }

    /// Tells every device that these notices are done: each removes them,
    /// and the badge shows what is unread now.
    pub(crate) fn clear_notices(&self, clear: Vec<crate::apns::Cleared>) {
        if clear.is_empty() || self.push.is_empty() {
            return;
        }
        let notice = crate::apns::Notice::clearing(clear, self.unread());
        for push in &self.push {
            let _ = push.try_send(notice.clone());
        }
    }
}

/// One hub and server per plugin process, kept across router reconnects so
/// devices keep their in-memory history.
pub(crate) struct Service {
    pub hub: Arc<Hub>,
}

static SERVICE: OnceLock<Arc<Service>> = OnceLock::new();

pub(crate) struct App {
    hub: Arc<Hub>,
    stop: Arc<AtomicBool>,
    inbox: Option<Arc<Inbox>>,
    /// Where pages a reply links must live to travel with it.
    pages: PathBuf,
    /// The endpoint's `public_url`, whose web links to pages attach them too.
    public_url: Option<String>,
    /// What is delivered now belongs to a quiet turn: no push.
    quiet: bool,
    /// What history backfills copied into the store this router tick.
    backfilled: Backfilled,
    /// Each reply video decided in this process, by chat, reply, and file.
    videos: HashMap<
        (Option<String>, String, PathBuf),
        std::result::Result<wire::BlobRef, muxscope_media::video::Refusal>,
    >,
    /// Each reply subtitle file decided in this process, by chat, reply, and
    /// file: kept, or the line saying why not.
    tracks: HashMap<(Option<String>, String, PathBuf), Option<String>>,
}

/// Reply videos remembered in memory; the store's index keeps them too.
const MAX_VIDEO_DECISIONS: usize = 1024;
/// What one reply's videos may keep together.
#[cfg(not(test))]
const MAX_REPLY_VIDEO_BYTES: u64 = 1024 * 1024 * 1024;
#[cfg(test)]
const MAX_REPLY_VIDEO_BYTES: u64 = 10_000;

/// One tick's history copying, bounded so a start with many agents never
/// holds the router: the rest waits for later ticks.
#[derive(Default)]
struct Backfilled {
    files: usize,
    bytes: u64,
}

/// New files history backfills copy per router tick, and their bytes; the
/// first file of a tick may be larger. Both stay far below the store's
/// bounds, so a tick's copies never remove one another.
const HISTORY_FILES_PER_TICK: usize = 4;
const HISTORY_BYTES_PER_TICK: u64 = 64 * 1024 * 1024;

impl App {
    pub(crate) fn connect(
        settings: &crate::AppSettings,
        options: &crate::app_server::Options,
        stop: Arc<AtomicBool>,
    ) -> Result<Self> {
        let service = match SERVICE.get() {
            Some(service) => service.clone(),
            None => {
                let hub = Arc::new(Hub::open(options.directory.clone())?);
                crate::app_server::start(settings, options, hub.clone(), stop.clone())?;
                let service = Arc::new(Service { hub });
                SERVICE.get_or_init(|| service).clone()
            }
        };
        let mut app = Self::with_hub(service.hub.clone(), stop);
        app.public_url = Some(settings.public_url.clone());
        Ok(app)
    }

    pub(crate) fn with_hub(hub: Arc<Hub>, stop: Arc<AtomicBool>) -> Self {
        Self {
            hub,
            stop,
            inbox: None,
            pages: pages_directory(),
            public_url: None,
            quiet: false,
            backfilled: Backfilled::default(),
            videos: HashMap::new(),
            tracks: HashMap::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_public_url(mut self, url: &str) -> Self {
        self.public_url = Some(url.into());
        self
    }

    #[cfg(test)]
    pub(crate) fn with_pages(mut self, directory: PathBuf) -> Self {
        self.hub.lock().pages = directory.clone();
        self.pages = directory;
        self
    }

    fn topic_key(destination: &Destination) -> Result<Option<String>> {
        ensure!(destination.channel == CHANNEL, "Not an app destination");
        Ok(destination.thread.clone())
    }

    /// Validate an exact bound destination and return its topic key.
    fn check(state: &State, destination: &Destination) -> Result<Option<String>> {
        let topic = Self::topic_key(destination)?;
        ensure!(
            state.destination(topic.as_deref()).as_ref() == Some(destination),
            "Unknown or deleted app topic"
        );
        Ok(topic)
    }

    fn deliver(&mut self, destination: &Destination, message: &Rendered) -> Result<String> {
        let mut state = self.hub.lock();
        let topic = Self::check(&state, destination)?;
        let id = state.next_id().to_string();
        let mut body = wire::Message::new(
            id.clone(),
            topic.clone(),
            Sender::Agent,
            crate::app_devices::now_ms(),
            Kind::Text,
            String::new(),
        );
        content(&message.payload)?.apply(&mut body);
        body.anchor = message.payload["anchor"]
            .as_str()
            .filter(|anchor| valid_anchor(anchor))
            .map(str::to_owned);
        let mut delivered = Vec::new();
        for path in message.payload["pages"].as_array().into_iter().flatten() {
            let Some(page) = path
                .as_str()
                .and_then(|path| read_page(Path::new(path), &self.pages))
            else {
                continue;
            };
            let blob = page_blob_id(&page);
            let size = page.bytes.len();
            state.add_blob(
                blob.clone(),
                Blob {
                    bytes: Arc::new(page.bytes),
                    mime: "text/html".into(),
                    owner: false,
                    topic: topic.clone(),
                    file_name: Some(page.name.clone()),
                    duration: None,
                },
            )?;
            delivered.push(page.name.clone());
            body.blobs.push(wire::BlobRef {
                id: blob,
                mime: "text/html".into(),
                size: size as u32,
                width: None,
                height: None,
                file_name: Some(page.name),
                duration: None,
                subtitles: Vec::new(),
                duration_ms: None,
                frame_rate: None,
            });
        }
        if !delivered.is_empty() {
            for page in &delivered {
                state.page_seen(page, topic.as_deref());
            }
            // Only `open` reads it; the reply goes either way.
            let _ = state.save();
        }
        if !self.quiet {
            notify(&mut state, &body);
        }
        state.push_message(body);
        drop(state);
        self.hub.changed.notify_all();
        Ok(id)
    }
}

/// A reply anchor as `muxscope_protocol::reference` makes them.
fn valid_anchor(anchor: &str) -> bool {
    anchor.len() == muxscope_protocol::reference::ANCHOR_LEN
        && anchor
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Where agents save pages for the app, as Muxscope's page skill tells them.
pub(crate) fn pages_directory() -> PathBuf {
    muxscope_protocol::state_directory().join("pages")
}

/// The most pages one reply carries, and the largest page.
const MAX_PAGES: usize = 3;
const MAX_PAGE_BYTES: u64 = 2 * 1024 * 1024;

/// Links in a reply to HTML pages inside the pages folder, as canonical
/// paths: `file://` and absolute paths, and web links exactly
/// `<web base>?page=<name>` for the endpoint's `public_url`, also written
/// bare. Anything outside the folder, or not a regular `.html` file, is
/// ignored.
pub(crate) fn page_links(text: &str, directory: &Path, public_url: Option<&str>) -> Vec<String> {
    use pulldown_cmark::{Event, Parser, Tag};
    let Ok(root) = std::fs::canonicalize(directory) else {
        return Vec::new();
    };
    let base = public_url.and_then(muxscope_protocol::web_base);
    let web = |link: &str| {
        let page = muxscope_protocol::linked_page(link, public_url?)?;
        valid_page_name(&page).then(|| directory.join(format!("{page}.html")))
    };
    let mut targets = Vec::new();
    for event in Parser::new(text) {
        match event {
            Event::Start(Tag::Link { dest_url, .. }) => {
                let target = dest_url.as_ref();
                if let Some(path) = web(target) {
                    targets.push(path);
                    continue;
                }
                let raw = target.strip_prefix("file://").unwrap_or(target);
                targets.push(PathBuf::from(raw.replace("%20", " ")));
            }
            // A web link written bare.
            Event::Text(text) => {
                let Some(base) = &base else { continue };
                let prefix = format!("{base}?page=");
                for (at, _) in text.match_indices(&prefix) {
                    let link = text[at..]
                        .split(|ch: char| ch.is_whitespace() || "()<>[]\"'`".contains(ch))
                        .next()
                        .unwrap_or_default()
                        .trim_end_matches(['.', ',', ';', ':', '!', '?']);
                    targets.extend(web(link));
                }
            }
            _ => {}
        }
    }
    let mut pages = Vec::new();
    for path in targets {
        if !path.is_absolute() || path.extension().is_none_or(|ext| ext != "html") {
            continue;
        }
        let Ok(path) = std::fs::canonicalize(path) else {
            continue;
        };
        let Some(path) = path
            .to_str()
            .filter(|_| path.starts_with(&root))
            .map(str::to_owned)
        else {
            continue;
        };
        if !pages.contains(&path) && pages.len() < MAX_PAGES {
            pages.push(path);
        }
    }
    pages
}

struct Page {
    name: String,
    bytes: Vec<u8>,
}

/// A page's bytes, rechecked at delivery: still inside the folder, a regular
/// file, and within the size limit.
fn read_page(path: &Path, directory: &Path) -> Option<Page> {
    let root = std::fs::canonicalize(directory).ok()?;
    let path = std::fs::canonicalize(path).ok()?;
    let metadata = std::fs::metadata(&path).ok()?;
    if !path.starts_with(&root) || !metadata.is_file() || metadata.len() > MAX_PAGE_BYTES {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    let name = path.file_stem()?.to_string_lossy().into_owned();
    Some(Page { name, bytes })
}

/// A page's blob ID names its file and pins its content, so the page can be
/// read again from the folder once the server no longer holds it.
fn page_blob_id(page: &Page) -> String {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(&page.bytes);
    let hash: String = digest[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("p{hash}.{}", page.name)
}

/// A page by its blob ID, from the folder, while its file still holds the
/// same content.
pub(crate) fn stored_page(id: &str, directory: &Path) -> Option<Blob> {
    let (_, name) = id.strip_prefix('p')?.split_once('.')?;
    let page = read_page(&directory.join(format!("{name}.html")), directory)?;
    (page_blob_id(&page) == id).then(|| Blob {
        bytes: Arc::new(page.bytes),
        mime: "text/html".into(),
        owner: false,
        topic: None,
        file_name: Some(page.name),
        duration: None,
    })
}

/// A page's current blob ID, for tests outside this module.
#[cfg(test)]
pub(crate) fn current_page_blob(directory: &Path, page: &str) -> Option<String> {
    read_page(&directory.join(format!("{page}.html")), directory).map(|page| page_blob_id(&page))
}

/// The page a blob ID names: its file name without `.html`. Every blob ID a
/// page has had names it, whatever content it pinned.
pub(crate) fn page_name(blob: &str) -> Option<&str> {
    let (hash, name) = blob.strip_prefix('p')?.split_once('.')?;
    (hash.len() == 16
        && hash
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        && valid_page_name(name))
    .then_some(name)
}

/// A page's file name without `.html`: one path component, not hidden, and
/// short enough to name its state file.
fn valid_page_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && !name.starts_with('.')
        && !name.chars().any(|ch| ch == '/' || ch.is_control())
}

/// The pages folder and a page's file in it, both canonical: a regular file
/// inside the folder, never one a link leads elsewhere.
fn page_file(directory: &Path, page: &str) -> Result<(PathBuf, PathBuf)> {
    ensure!(valid_page_name(page), "That is not a page");
    let gone = || anyhow::anyhow!("That page is no longer in the pages folder");
    let root = fs::canonicalize(directory).map_err(|_| gone())?;
    let path = fs::canonicalize(root.join(format!("{page}.html"))).map_err(|_| gone())?;
    ensure!(
        path.parent() == Some(root.as_path())
            && fs::metadata(&path).is_ok_and(|metadata| metadata.is_file()),
        "That page is no longer in the pages folder"
    );
    Ok((root, path))
}

/// The most of a page searched for its title.
const TITLE_SCAN: usize = 64 * 1024;
const MAX_TITLE_CHARS: usize = 120;

/// A page's `<title>` as one line of plain text, else its file name made
/// readable.
fn page_title(bytes: &[u8], page: &str) -> String {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(TITLE_SCAN)]);
    // ASCII lowercasing keeps every byte offset.
    let lower = head.to_ascii_lowercase();
    let end = lower.find("</head").unwrap_or(lower.len());
    let title = lower[..end]
        .match_indices("<title")
        .find(|(at, _)| {
            lower[at + 6..]
                .chars()
                .next()
                .is_some_and(|ch| ch == '>' || ch.is_ascii_whitespace())
        })
        .and_then(|(at, _)| {
            let start = at + lower[at..].find('>')? + 1;
            let length = lower[start..].find("</title")?;
            Some(unescape_html(&head[start..start + length]))
        })
        .map(|title| {
            title
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .chars()
                .filter(|ch| !ch.is_control())
                .take(MAX_TITLE_CHARS)
                .collect::<String>()
        })
        .filter(|title| !title.is_empty());
    title.unwrap_or_else(|| readable_page_name(page))
}

/// `2026-10-29-arms-delts-core` reads as `Arms delts core`.
fn readable_page_name(page: &str) -> String {
    let bytes = page.as_bytes();
    let dated = bytes.len() > 11
        && bytes[..10]
            .iter()
            .enumerate()
            .all(|(index, byte)| match index {
                4 | 7 => *byte == b'-',
                _ => byte.is_ascii_digit(),
            })
        && matches!(bytes[10], b'-' | b'_');
    let rest = if dated { &page[11..] } else { page };
    let words = rest
        .split(['-', '_', ' '])
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let mut chars = words.chars();
    match chars.next() {
        Some(first) => first
            .to_uppercase()
            .chain(chars)
            .take(MAX_TITLE_CHARS)
            .collect(),
        None => page.chars().take(MAX_TITLE_CHARS).collect(),
    }
}

/// HTML character references in a title: the named ones titles use and
/// numeric ones. Anything else stays as written.
fn unescape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let reference = rest[1..]
            .find(';')
            .filter(|end| *end <= 10)
            .map(|end| &rest[1..=end]);
        let decoded = reference.and_then(|name| match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            "middot" => Some('·'),
            "mdash" => Some('—'),
            "ndash" => Some('–'),
            "hellip" => Some('…'),
            _ => {
                let number = name.strip_prefix('#')?;
                let code = match number.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                    None => number.parse().ok()?,
                };
                char::from_u32(code)
            }
        });
        match (reference, decoded) {
            (Some(name), Some(ch)) => {
                out.push(ch);
                rest = &rest[name.len() + 2..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The JSON a page saved, or `null` before its first save. The agent may
/// write the file too, so it is read as it is: a regular file, never a link.
pub(crate) fn load_page_state(directory: &Path, blob: &str) -> Result<Value> {
    let page = page_name(blob).context("That is not a page")?;
    let (root, _) = page_file(directory, page)?;
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(root.join(format!("{page}.state.json")))
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Value::Null),
        Err(_) => bail!("The page's saved state cannot be read"),
    };
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file() && metadata.uid() == muxscope_protocol::process::uid(),
        "The page's saved state cannot be read"
    );
    let mut raw = Vec::new();
    file.take(MAX_PAGE_STATE as u64 + 1)
        .read_to_end(&mut raw)
        .context("The page's saved state cannot be read")?;
    ensure!(
        raw.len() <= MAX_PAGE_STATE,
        "The page's saved state is over 256 KiB"
    );
    serde_json::from_slice(&raw).context("The page's saved state is not valid JSON")
}

static PAGE_SAVES: AtomicU64 = AtomicU64::new(0);

/// Replaces a page's saved JSON with `data`, at most 256 KiB, written
/// atomically as a private file beside the page.
pub(crate) fn save_page_state(directory: &Path, blob: &str, data: &Value) -> Result<()> {
    let page = page_name(blob).context("That is not a page")?;
    let raw = serde_json::to_vec(data)?;
    ensure!(raw.len() <= MAX_PAGE_STATE, "A page saves at most 256 KiB");
    let (root, _) = page_file(directory, page)?;
    let temporary = root.join(format!(
        ".{page}.state-{}-{}.tmp",
        std::process::id(),
        PAGE_SAVES.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| -> Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)?;
        file.write_all(&raw)?;
        file.sync_all()?;
        fs::rename(&temporary, root.join(format!("{page}.state.json")))?;
        File::open(&root)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result.context("The page's state could not be saved")
}

/// The line before what the owner sent from a page: which page, and its file.
const FROM_PAGE: &str = "Sent from the Muxscope page ";

fn page_prompt(title: &str, path: &Path, text: &str) -> String {
    format!(
        "{FROM_PAGE}{} ({}):\n{text}",
        serde_json::to_string(title).unwrap_or_default(),
        path.display()
    )
}

/// The page's title and what the owner sent from it, from a prompt that
/// begins with [`page_prompt`]'s line.
fn from_page(prompt: &str) -> Option<(String, &str)> {
    let rest = prompt.strip_prefix(FROM_PAGE)?;
    let (line, text) = rest.split_once('\n')?;
    let mut titles = serde_json::Deserializer::from_str(line).into_iter::<String>();
    let title = titles.next()?.ok()?;
    let after = &line[titles.byte_offset()..];
    (after.starts_with(" (") && after.ends_with("):")).then_some((title, text))
}

/// A rendered payload's content, including router-injected buttons.
struct Content {
    text: String,
    format: TextFormat,
    bold: Vec<[u32; 2]>,
    responses: Vec<String>,
    thinking: Vec<u32>,
    plan: Option<wire::Plan>,
    footer: Option<wire::Styled>,
    buttons: Vec<Vec<wire::Button>>,
    question: Option<wire::Question>,
    answered: Option<wire::Answered>,
    approval: Option<wire::Approval>,
}

impl Content {
    /// Replaces the message's content; like a platform text edit, content
    /// without buttons removes them.
    fn apply(self, message: &mut wire::Message) {
        message.text = self.text;
        message.format = self.format;
        message.bold = self.bold;
        message.responses = self.responses;
        message.thinking = self.thinking;
        message.plan = self.plan;
        message.footer = self.footer;
        message.buttons = self.buttons;
        message.question = self.question;
        message.answered = self.answered;
        message.approval = self.approval;
    }
}

fn content(payload: &Value) -> Result<Content> {
    let mut text = payload["text"]
        .as_str()
        .context("App message without text")?
        .to_owned();
    let format = match payload["format"].as_str().unwrap_or("plain") {
        "plain" => TextFormat::Plain,
        "markdown" => TextFormat::Markdown,
        "question" => TextFormat::Question,
        "progress" => TextFormat::Progress,
        "styled" => TextFormat::Styled,
        _ => bail!("Unknown app message format"),
    };
    // Each response of a running turn shows as its own message.
    let responses = if format == TextFormat::Progress
        && text.contains(['\u{2029}', muxscope_protocol::THINKING])
    {
        wire::responses(&std::mem::take(&mut text))
    } else {
        wire::Responses::default()
    };
    let parse = |key: &str| -> Result<Option<Value>> { Ok(payload.get(key).cloned()) };
    let mut buttons = Vec::new();
    if let Some(rows) = payload["reply_markup"]["inline_keyboard"].as_array() {
        let mut count = 0;
        for row in rows {
            let mut out = Vec::new();
            for button in row.as_array().context("Invalid app button row")? {
                let text = button["text"].as_str().context("Invalid app button")?;
                let data = button["callback_data"]
                    .as_str()
                    .context("Invalid app button")?;
                ensure!(
                    !text.is_empty() && text.len() <= 256 && !data.is_empty() && data.len() <= 128,
                    "Invalid app button"
                );
                out.push(wire::Button {
                    text: text.into(),
                    data: data.into(),
                    role: wire::button_role(text, data),
                });
                count += 1;
            }
            buttons.push(out);
        }
        ensure!(count <= MAX_BUTTONS, "Too many app buttons");
    }
    Ok(Content {
        text,
        format,
        bold: parse("bold")?
            .map(serde_json::from_value)
            .transpose()
            .context("Invalid bold ranges")?
            .unwrap_or_default(),
        responses: responses.responses,
        thinking: responses.thinking,
        plan: parse("plan")?
            .map(serde_json::from_value)
            .transpose()
            .context("Invalid plan")?,
        footer: parse("footer")?
            .map(serde_json::from_value)
            .transpose()
            .context("Invalid footer")?,
        buttons,
        question: parse("question")?
            .map(serde_json::from_value)
            .transpose()
            .context("Invalid question card")?,
        answered: parse("answered")?
            .map(serde_json::from_value)
            .transpose()
            .context("Invalid answer card")?,
        approval: parse("approval")?
            .map(serde_json::from_value)
            .transpose()
            .context("Invalid approval card")?,
    })
}

/// Whether a message counts as unread once past its chat's read marker, as
/// the apps count it: an agent's, not a history copy. A timer is news as it
/// starts, as the apps show it.
fn counts_unread(message: &wire::Message) -> bool {
    message.from == Sender::Agent && !message.history
}

/// Whether a message may push: never a turn's in-between work, its running
/// copy or the responses it carries, only what ends or stops a turn and what an
/// agent sends on purpose; an alert always.
fn pushes(message: &wire::Message) -> bool {
    message.alert.is_some()
        || !(message.format == TextFormat::Progress || !message.responses.is_empty())
}

/// A notice's title and subtitle: the chat as the apps title it, its project
/// beneath; the root chat is Muxscope.
fn titled(state: &State, topic: Option<&str>) -> (String, Option<String>) {
    match topic.and_then(|id| state.topic(id)) {
        Some(meta) => {
            let project = meta
                .group
                .as_ref()
                .and_then(|group| state.persisted.groups.get(group))
                .map(|project| crate::project_label(project).into_owned());
            (state.wire_topic(meta).title, project)
        }
        None => ("Muxscope".into(), None),
    }
}

/// Queue a push notification for an agent message when no device is looking.
fn notify(state: &mut State, message: &wire::Message) {
    if state.push.is_empty() || !pushes(message) {
        return;
    }
    let topic = message.topic.clone();
    // A muted chat notifies no one, but for its agent's alerts.
    let muted = topic.as_ref().is_some_and(|id| state.muted.contains(id));
    if muted && message.alert.is_none() {
        return;
    }
    // An alert reaches every device not in the foreground, where the app
    // plays it as it arrives; anything else waits while any device looks.
    let except = if message.alert.is_some() {
        state
            .foreground
            .keys()
            .filter_map(|connection| state.devices.get(connection).cloned())
            .collect()
    } else if state
        .foreground
        .values()
        .any(|viewing| viewing.is_none() || *viewing == topic)
    {
        return;
    } else {
        Vec::new()
    };
    let (title, subtitle) = titled(state, topic.as_deref());
    let body = match message.kind {
        Kind::Image => "Image".to_owned(),
        Kind::Speech => "Voice reply".to_owned(),
        Kind::Audio => match message
            .blobs
            .first()
            .and_then(|blob| blob.file_name.as_deref())
        {
            Some(name) => format!("Audio {name}"),
            None => "Audio".to_owned(),
        },
        _ => message.text.clone(),
    };
    let question = message.format == TextFormat::Question || message.has_buttons();
    // What is unread once this message lands, as the apps will count it: a
    // new one adds itself, an edit (a timer ringing) is already counted.
    let landing = state.message(&topic, &message.id).is_none();
    let badge = state.unread()
        + usize::from(landing && !muted && topic.is_some() && counts_unread(message));
    let notice = crate::apns::Notice {
        title,
        body,
        topic,
        question,
        badge,
        sound: message.alert,
        except,
        mention: None,
        subtitle,
        message: Some(message.id.clone()),
        clear: Vec::new(),
    };
    for push in &state.push {
        let _ = push.try_send(notice.clone());
    }
}

/// Push a note that mentions this person to their devices, unless the chat
/// is muted or a device shows it: the chat's title, the author, and the text.
fn notify_note(state: &mut State, message: &wire::Message, author: &str) {
    if state.push.is_empty() {
        return;
    }
    let topic = message.topic.clone();
    if topic.as_ref().is_some_and(|id| state.muted.contains(id))
        || state
            .foreground
            .values()
            .any(|viewing| viewing.is_none() || *viewing == topic)
    {
        return;
    }
    let (title, subtitle) = titled(state, topic.as_deref());
    let notice = crate::apns::Notice {
        title,
        body: format!("{author}: {}", message.text),
        topic,
        question: false,
        badge: state.unread(),
        sound: None,
        except: Vec::new(),
        mention: Some(author.to_owned()),
        subtitle,
        message: Some(message.id.clone()),
        clear: Vec::new(),
    };
    for push in &state.push {
        let _ = push.try_send(notice.clone());
    }
    state.notice_sent = true;
}

/// Split long Markdown at line boundaries, never inside a code fence.
/// Transcript entries keep one ID across restarts, ordered by their time. Live
/// IDs are a millisecond times 1000 plus a small count, so the upper half is free.
/// What the owner wrote, from a prompt as Muxscope delivered it: without the
/// reply context, file delivery notes, and album framing messaging adds.
/// None when nothing of the owner's own text is left. Text sent from a page
/// comes with the page's title.
fn owner_text(prompt: &str) -> Option<(String, Option<String>)> {
    const CURRENT: &str = "\n\nCurrent message:\n";
    let prompt = prompt
        .rfind(CURRENT)
        .map_or(prompt, |at| &prompt[at + CURRENT.len()..]);
    let (page, prompt) = match from_page(prompt) {
        Some((title, text)) => (Some(title), text),
        None => (None, prompt),
    };
    let mut kept = Vec::new();
    for paragraph in prompt.split("\n\n") {
        let paragraph = paragraph.trim_matches('\n');
        if paragraph.starts_with(muxscope_protocol::PHOTO_FILE_LEAD)
            || paragraph.starts_with("Messaging document delivered")
        {
            continue;
        }
        let mut lines = Vec::new();
        for line in paragraph.lines() {
            if let Some(rest) = line.strip_prefix("Album member ")
                && let Some((_, caption)) = rest.split_once(" caption (quoted): ")
            {
                if let Ok(caption) = serde_json::from_str::<String>(caption)
                    && !caption.trim().is_empty()
                {
                    lines.push(caption);
                }
            } else if !(line.starts_with("Member ")
                && line.contains(" replied-to image caption (quoted): ")
                || line.starts_with("Album member ")
                    && (line.contains(" replied-to voice (transcribed")
                        || line.contains(" replied-to message from ")))
            {
                lines.push(line.to_owned());
            }
        }
        let paragraph = lines.join("\n");
        if !paragraph.trim().is_empty() {
            kept.push(paragraph);
        }
    }
    let text = kept.join("\n\n").trim().to_owned();
    (!text.is_empty()).then_some((text, page))
}

fn history_id(entry: &crate::HistoryEntry) -> u64 {
    (entry.ts_ms.max(0) as u64)
        .saturating_mul(1000)
        .saturating_add(500 + entry.key % 500)
}

fn chunks(text: &str, limit: usize) -> Vec<String> {
    // Like the other transports, empty text renders to no message at all.
    if text.trim().is_empty() {
        return Vec::new();
    }
    if text.encode_utf16().count() <= limit {
        return vec![text.to_owned()];
    }
    let mut out = Vec::new();
    let mut current = String::new();
    let mut units = 0;
    let mut fence: Option<String> = None;
    for line in text.split_inclusive('\n') {
        let line_units = line.encode_utf16().count();
        if units + line_units > limit && !current.is_empty() {
            if let Some(open) = &fence {
                current.push_str("```\n");
                out.push(std::mem::take(&mut current));
                current.push_str(open);
                current.push('\n');
            } else {
                out.push(std::mem::take(&mut current));
            }
            units = current.encode_utf16().count();
        }
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            fence = match fence {
                Some(_) => None,
                None => Some(trimmed.trim_end().to_owned()),
            };
        }
        // A single overlong line is hard-split at character boundaries.
        if line_units > limit {
            let mut piece = String::new();
            let mut piece_units = 0;
            for ch in line.chars() {
                if piece_units + ch.len_utf16() > limit {
                    out.push(std::mem::take(&mut piece));
                    piece_units = 0;
                }
                piece.push(ch);
                piece_units += ch.len_utf16();
            }
            current.push_str(&piece);
            units = piece_units;
            continue;
        }
        current.push_str(line);
        units += line_units;
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

fn styled(text: &StyledText) -> Value {
    json!({"text": text.text, "bold": text.bold})
}

impl Transport for App {
    fn platform(&self) -> &str {
        "app"
    }

    fn live_activities(&mut self, activities: &[(crate::router::LiveListed, Option<Destination>)]) {
        self.set_live(activities);
    }

    fn live_status(&mut self, source: &crate::router::StatusSource) {
        self.set_lanes(source);
    }

    /// Chats are ordered by their messages, and the app shows exited agents apart.
    fn silent_renames(&self) -> bool {
        true
    }

    fn question_cards(&self) -> bool {
        true
    }

    fn holds_alerts(&self) -> bool {
        true
    }

    /// The owner's own paired devices answer permission dialogs.
    fn approval_buttons(&self) -> bool {
        true
    }

    /// Chats keep their messages in memory: after a restart the hub holds none
    /// it sent before.
    fn shows_message(&self, destination: &Destination, id: &str) -> Option<bool> {
        let mut state = self.hub.lock();
        let topic = Self::check(&state, destination).ok()?;
        Some(state.message_mut(&topic, id).is_some())
    }

    fn account(&self) -> &str {
        ACCOUNT
    }

    fn owner(&self) -> &str {
        OWNER
    }

    fn poll(
        &mut self,
        offset: Option<i64>,
        _destinations: &[Destination],
        _history: &[HistoryCursor],
    ) -> Result<Vec<crate::Incoming>> {
        let deadline = Instant::now() + POLL_WAIT;
        self.hub.dispatch_queued();
        let mut state = self.hub.lock();
        let seq = state.seq;
        state.watch_pins();
        if state.seq != seq {
            self.hub.changed.notify_all();
        }
        loop {
            if let Some(offset) = offset {
                let before = state.incoming.len();
                // The router durably consumed everything below its offset.
                let consumed: Vec<String> = state
                    .incoming
                    .iter()
                    .filter(|update| update.sequence < offset)
                    .filter_map(|update| update.message_id.clone())
                    .collect();
                state.incoming.retain(|update| update.sequence >= offset);
                if state.incoming.len() != before {
                    for id in consumed {
                        state.emit(json!({"type": "delivered", "id": id}));
                    }
                    self.hub.changed.notify_all();
                }
            }
            if !state.incoming.is_empty() {
                return Ok(state.incoming.iter().cloned().collect());
            }
            if self.stop.load(Ordering::Acquire)
                || self.inbox.as_ref().is_some_and(|inbox| inbox.has_events())
            {
                return Ok(Vec::new());
            }
            let now = Instant::now();
            if now >= deadline {
                return Ok(Vec::new());
            }
            state = self
                .hub
                .changed
                .wait_timeout(state, (deadline - now).min(Duration::from_millis(50)))
                .unwrap_or_else(|poison| poison.into_inner())
                .0;
        }
    }

    fn set_inbox(&mut self, inbox: Arc<Inbox>) {
        self.inbox = Some(inbox);
    }

    fn acknowledge_input(
        &mut self,
        destination: &Destination,
        message_id: &str,
        outcome: InputOutcome,
    ) -> Result<()> {
        let mut state = self.hub.lock();
        let topic = Self::check(&state, destination)?;
        let outcome = match outcome {
            InputOutcome::Accepted => wire::Outcome::Accepted,
            InputOutcome::Rejected => wire::Outcome::Rejected,
        };
        let message = state
            .message_mut(&topic, message_id)
            .context("Unknown app input message")?;
        message.outcome = Some(outcome);
        message.reason = None;
        state
            .emit(json!({"type": "outcome", "topic": topic, "id": message_id, "outcome": outcome}));
        if outcome == wire::Outcome::Rejected
            && let Some(topic) = &topic
            && state
                .flights
                .get(topic)
                .is_some_and(|flight| flight.message.as_deref() == Some(message_id))
        {
            // A refused queued message stops the queue until the owner resumes it.
            state.flights.remove(topic);
            state.paused.insert(topic.clone());
            state.emit_queue(topic);
        }
        drop(state);
        self.hub.changed.notify_all();
        Ok(())
    }

    fn explains_rejections(&self) -> bool {
        true
    }

    fn explain_rejection(
        &mut self,
        destination: &Destination,
        message_id: &str,
        reason: &str,
    ) -> Result<()> {
        let mut state = self.hub.lock();
        let topic = Self::check(&state, destination)?;
        let message = state
            .message_mut(&topic, message_id)
            .context("Unknown app input message")?;
        ensure!(
            message.outcome == Some(wire::Outcome::Rejected),
            "Only a refused message carries a reason"
        );
        let reason = match message.reason.take() {
            Some(earlier) => format!("{earlier}\n{reason}"),
            None => reason.to_owned(),
        };
        let reason: String = reason.chars().take(MAX_REASON_CHARS).collect();
        message.reason = Some(reason.clone());
        state.emit(json!({"type": "outcome", "topic": topic, "id": message_id,
            "outcome": wire::Outcome::Rejected, "reason": reason}));
        drop(state);
        self.hub.changed.notify_all();
        Ok(())
    }

    fn shows_status_notices(&self) -> bool {
        false
    }

    fn created_cursor(&self, _destination: &Destination) -> Option<HistoryCursor> {
        None
    }

    fn groups_projects(&self) -> bool {
        true
    }

    fn create_group(&mut self, project: &str) -> Result<String> {
        let mut state = self.hub.lock();
        // A project has one group: the app may have made it already, as for a
        // project shared with this person before any of its agents ran.
        if let Some(id) = state.group_of(project) {
            return Ok(id);
        }
        let id = format!("g{}", state.next_id());
        state.persisted.groups.insert(id.clone(), project.into());
        state.save()?;
        let group = state.wire_group(&id, project);
        state.emit(json!({"type": "group", "group": group}));
        drop(state);
        self.hub.changed.notify_all();
        Ok(id)
    }

    fn create(&mut self, name: &str, group: Option<&str>) -> Result<Destination> {
        let mut state = self.hub.lock();
        ensure!(
            state.persisted.topics.len() < MAX_TOPICS,
            "App topic limit reached"
        );
        if let Some(group) = group {
            ensure!(
                state.persisted.groups.contains_key(group),
                "Unknown app project group"
            );
        }
        let id = format!("t{}", state.next_id());
        let topic = TopicMeta {
            id: id.clone(),
            name: name.into(),
            group: group.map(str::to_owned),
            created_ms: crate::app_devices::now_ms(),
            deleted: false,
            read: 0,
            avatar: None,
            pins: Vec::new(),
        };
        state.persisted.topics.insert(id.clone(), topic.clone());
        state.save()?;
        state.emit_topic(&topic);
        drop(state);
        self.hub.changed.notify_all();
        Ok(Destination {
            channel: CHANNEL.into(),
            thread: Some(id),
            group: group.map(str::to_owned),
        })
    }

    fn rename(&mut self, destination: &Destination, name: &str) -> Result<RenameOutcome> {
        let mut state = self.hub.lock();
        let topic = Self::check(&state, destination)?.context("The root chat has no name")?;
        let previous = state.persisted.topics.get(&topic).cloned();
        let meta = state.persisted.topics.get_mut(&topic).expect("checked");
        meta.name = name.into();
        let meta = meta.clone();
        if let Err(error) = state.save() {
            // Nothing was published; restore the in-memory name.
            if let Some(previous) = previous {
                state.persisted.topics.insert(topic, previous);
            }
            return Err(error);
        }
        let previous_state = previous.map(|previous| parse_name(&previous.name).0);
        let (current, _) = parse_name(name);
        // A chat no longer running has nothing in flight, so its next turn starts empty.
        if current != TopicState::Running {
            state.tools.remove(&topic);
        }
        state.emit_topic(&meta);
        state.observe_state(&topic, current);
        if current == TopicState::Approval && previous_state != Some(TopicState::Approval) {
            let notice = wire::Message::new(
                String::new(),
                Some(topic.clone()),
                Sender::Agent,
                crate::app_devices::now_ms(),
                Kind::Text,
                "Approval required. Review it in the provider terminal; the app cannot approve."
                    .into(),
            );
            notify(&mut state, &notice);
        }
        drop(state);
        self.hub.changed.notify_all();
        Ok(RenameOutcome::Applied)
    }

    fn confirm_rename(&mut self, destination: &Destination, name: &str) -> Result<bool> {
        let state = self.hub.lock();
        let topic = Self::check(&state, destination)?.context("The root chat has no name")?;
        Ok(state.topic(&topic).is_some_and(|topic| topic.name == name))
    }

    fn delete_topic(&mut self, destination: &Destination) -> Result<()> {
        let mut state = self.hub.lock();
        let topic =
            Self::check(&state, destination)?.context("Refusing to delete the root chat")?;
        let meta = state.persisted.topics.get_mut(&topic).expect("checked");
        meta.deleted = true;
        let avatar = meta.avatar.take();
        meta.pins.clear();
        state
            .persisted
            .page_chats
            .retain(|chat| chat.topic.as_deref() != Some(topic.as_str()));
        state.save()?;
        state.forget_avatar(avatar.as_ref());
        state.messages.remove(&Some(topic.clone()));
        state.tools.remove(&topic);
        state.shown_pins.remove(&topic);
        state.emit(json!({"type": "topic_deleted", "topic": topic}));
        drop(state);
        self.hub.changed.notify_all();
        Ok(())
    }

    fn render(&self, text: &str, format: Format) -> Result<Vec<Rendered>> {
        let markdown = matches!(format, Format::Markdown);
        let format = match format {
            Format::Plain => "plain",
            Format::Markdown => "markdown",
            Format::Question => "question",
        };
        let mut rendered: Vec<Rendered> = chunks(text, MAX_CHUNK_UNITS)
            .into_iter()
            .map(|text| Rendered {
                payload: json!({"text": text, "format": format}),
            })
            .collect();
        // Pages the reply links travel with its last part; only their paths
        // enter the rendered payload, so delivery receipts stay small.
        let pages = if markdown {
            page_links(text, &self.pages, self.public_url.as_deref())
        } else {
            Vec::new()
        };
        if let Some(last) = rendered.last_mut()
            && !pages.is_empty()
        {
            last.payload["pages"] = json!(pages);
        }
        Ok(rendered)
    }

    /// The anchor goes on the reply's first part.
    fn render_final(&self, text: &str, anchor: &str) -> Result<Vec<Rendered>> {
        let mut parts = self.render(text, Format::Markdown)?;
        if let Some(first) = parts.first_mut() {
            first.payload["anchor"] = json!(anchor);
        }
        Ok(parts)
    }

    fn native_references(&self) -> bool {
        true
    }

    fn set_quiet(&mut self, quiet: bool) {
        self.quiet = quiet;
    }

    fn set_chats(&mut self, chats: &[crate::Chat]) {
        let mut state = self.hub.lock();
        let chats = chats
            .iter()
            .filter_map(|chat| {
                let topic = Self::check(&state, &chat.destination).ok()??;
                Some(BoundChat {
                    topic,
                    conversation_key: chat.conversation_key.clone(),
                    muted: chat.muted,
                    kept: chat.kept,
                    ephemeral: chat.ephemeral,
                    deletes_ms: chat.deletes_ms,
                    machine: chat.machine.clone(),
                    declared: chat.declared.clone(),
                    shared: chat.shared.clone(),
                    shared_key: chat.shared_key.clone(),
                    shares: chat.shares.clone(),
                    reload_pending: chat.reload_pending,
                })
            })
            .collect();
        state.set_chats(chats);
        drop(state);
        self.hub.changed.notify_all();
        // A new agent's first message shows once its chat is there.
        self.hub.show_firsts();
    }

    fn render_progress(&self, text: &str) -> Result<Rendered> {
        Ok(Rendered {
            payload: json!({"text": crate::utf16_tail(text, PROGRESS_UNITS), "format": "progress"}),
        })
    }

    fn render_styled(&self, text: &StyledText) -> Result<Vec<Rendered>> {
        Ok(vec![Rendered {
            payload: json!({"text": text.text, "bold": text.bold, "format": "styled"}),
        }])
    }

    fn render_progress_footer(&self, text: &str, footer: &StyledText) -> Result<Vec<Rendered>> {
        let mut payload =
            json!({"text": crate::utf16_tail(text, PROGRESS_UNITS), "format": "progress"});
        match &footer.plan {
            Some(plan) => payload["plan"] = serde_json::to_value(plan)?,
            None => payload["footer"] = styled(footer),
        }
        Ok(vec![Rendered { payload }])
    }

    fn send(&mut self, destination: &Destination, message: &Rendered) -> Result<()> {
        self.deliver(destination, message).map(|_| ())
    }

    fn send_tracked(&mut self, destination: &Destination, message: &Rendered) -> Result<String> {
        self.deliver(destination, message)
    }

    fn edit(
        &mut self,
        destination: &Destination,
        message_id: &str,
        message: &Rendered,
    ) -> Result<()> {
        let mut state = self.hub.lock();
        let topic = Self::check(&state, destination)?;
        let body = content(&message.payload)?;
        if state.message_mut(&topic, message_id).is_none() {
            // Messages live in memory, but the router's receipts survive restarts:
            // an edit re-creates the message this hub issued under the same ID.
            let id = state.issued(message_id).context("Unknown app message")?;
            state.push_quiet(wire::Message::new(
                message_id.into(),
                topic.clone(),
                Sender::Agent,
                (id / 1000) as i64,
                Kind::Text,
                String::new(),
            ));
        }
        let current = state
            .message_mut(&topic, message_id)
            .context("Unknown app message")?;
        ensure!(
            current.from == Sender::Agent,
            "Only agent messages can be edited"
        );
        let before = current.clone();
        body.apply(current);
        current.edited = Some(crate::app_devices::now_ms());
        // A question whose buttons an edit takes away was answered: its notice is stale.
        let answered = !before.buttons.is_empty() && current.buttons.is_empty();
        state.emit_change(&topic, message_id, Some(before));
        if answered {
            state.clear_notices(vec![crate::apns::Cleared {
                topic: topic.clone(),
                upto: None,
                message: Some(message_id.to_owned()),
            }]);
        }
        drop(state);
        self.hub.changed.notify_all();
        Ok(())
    }

    fn clear_keyboard(&mut self, destination: &Destination, message_id: &str) -> Result<()> {
        let mut state = self.hub.lock();
        let topic = Self::check(&state, destination)?;
        let Some(current) = state.message_mut(&topic, message_id) else {
            // Issued before a restart: clients may still show its buttons.
            state.issued(message_id).context("Unknown app message")?;
            state.emit(json!({"type": "buttons_cleared", "topic": topic, "id": message_id}));
            drop(state);
            self.hub.changed.notify_all();
            return Ok(());
        };
        if !std::mem::take(&mut current.buttons).is_empty() {
            // A question menu stays a card, marked resolved, not its text.
            if let Some(question) = current.question.as_mut() {
                question.resolved = true;
            }
            if let Some(approval) = current.approval.as_mut() {
                approval
                    .decision
                    .get_or_insert(wire::ApprovalDecision::Closed);
            }
            state.emit(json!({"type": "buttons_cleared", "topic": topic, "id": message_id}));
            // Answered: its notice is stale on every device.
            state.clear_notices(vec![crate::apns::Cleared {
                topic: topic.clone(),
                upto: None,
                message: Some(message_id.to_owned()),
            }]);
            drop(state);
            self.hub.changed.notify_all();
        }
        Ok(())
    }

    /// The card stays, saying how the dialog ended, without its buttons.
    fn settle_approval(
        &mut self,
        destination: &Destination,
        message_id: &str,
        decision: wire::ApprovalDecision,
    ) -> Result<()> {
        let mut state = self.hub.lock();
        let topic = Self::check(&state, destination)?;
        let Some(current) = state.message_mut(&topic, message_id) else {
            drop(state);
            return self.clear_keyboard(destination, message_id);
        };
        let before = current.clone();
        current.buttons.clear();
        if let Some(approval) = current.approval.as_mut() {
            approval.decision = Some(decision);
        }
        if *current != before {
            state.emit_change(&topic, message_id, Some(before));
            state.clear_notices(vec![crate::apns::Cleared {
                topic: topic.clone(),
                upto: None,
                message: Some(message_id.to_owned()),
            }]);
            drop(state);
            self.hub.changed.notify_all();
        }
        Ok(())
    }

    fn download(&mut self, photo: &RemotePhoto) -> Result<muxscope_media::Image> {
        let bytes = self.blob(&photo.id)?;
        muxscope_media::Image::from_bytes(bytes.to_vec())
    }

    fn download_document(&mut self, document: &RemoteDocument) -> Result<Vec<u8>> {
        let bytes = self.blob(&document.id)?;
        ensure!(
            bytes.len() <= crate::MAX_DOCUMENT_BYTES,
            "Document exceeds 20 MiB"
        );
        Ok(bytes.to_vec())
    }

    fn kept_file(&mut self, document: &RemoteDocument) -> Result<std::path::PathBuf> {
        self.hub
            .media()
            .path(&document.id)
            .context("The file is no longer kept")
    }

    fn download_voice(&mut self, voice: &RemoteVoice) -> Result<muxscope_transcription::Audio> {
        let bytes = self.blob(&voice.id)?;
        muxscope_transcription::Audio::from_bytes(bytes.to_vec())
    }

    fn send_image(
        &mut self,
        destination: &Destination,
        image: &muxscope_media::Image,
        caption: Option<&str>,
    ) -> Result<()> {
        let mut state = self.hub.lock();
        let topic = Self::check(&state, destination)?;
        let anchor = state.reply_anchor.get(&topic).cloned();
        let name = image
            .source()
            .and_then(|path| path.file_name())
            .and_then(|name| name.to_str())
            .map(str::to_owned);
        let kept = (|| -> Result<wire::BlobRef> {
            let mut media = self.hub.media();
            let blob = media.pin_image(image, name.clone(), topic.as_deref(), false)?;
            if let (Some(anchor), Some(path)) = (&anchor, image.source()) {
                media.record_export(topic.as_deref(), anchor, path, &blob)?;
            }
            media.blob_ref(&blob).context("The image was not kept")
        })();
        let id = state.next_id().to_string();
        // Nothing was shown yet, so this is known, never uncertain: the chat
        // says so, as for a video that stays a link.
        let reference = match kept {
            Ok(reference) => reference,
            Err(_) => {
                let mut message = wire::Message::new(
                    id,
                    topic,
                    Sender::Agent,
                    crate::app_devices::now_ms(),
                    Kind::Text,
                    format!(
                        "Image {} was not attached: {}.",
                        name.as_deref().unwrap_or("from the reply"),
                        muxscope_media::video::Refusal::Unkept
                    ),
                );
                message.format = TextFormat::Plain;
                state.push_message(message);
                drop(state);
                self.hub.changed.notify_all();
                return Ok(());
            }
        };
        let mut message = wire::Message::new(
            id,
            topic,
            Sender::Agent,
            crate::app_devices::now_ms(),
            Kind::Image,
            caption.unwrap_or_default().into(),
        );
        if let Some(anchor) = &anchor {
            message.same.push(wire::media_key(anchor, &reference.id));
        }
        message.blobs.push(reference);
        if !self.quiet {
            notify(&mut state, &message);
        }
        state.push_message(message);
        drop(state);
        self.hub.changed.notify_all();
        Ok(())
    }

    fn takes_media(&self) -> bool {
        true
    }

    fn new_tick(&mut self) {
        self.backfilled = Backfilled::default();
    }

    fn pin_media(
        &mut self,
        destination: &Destination,
        anchor: &str,
        kind: muxscope_media::video::Linked,
        path: &Path,
    ) -> std::result::Result<wire::BlobRef, muxscope_media::video::Refusal> {
        use muxscope_media::video::Refusal;
        let topic = Self::check(&self.hub.lock(), destination).map_err(|_| Refusal::Unreadable)?;
        // A reply's videos and audio are decided once, at its first render,
        // so every later attempt to deliver it renders the same parts.
        let key = (topic.clone(), anchor.to_owned(), path.to_owned());
        if let Some(decided) = self.videos.get(&key) {
            return decided.clone();
        }
        let decided = self.decide_media(topic.as_deref(), anchor, kind, path);
        if self.videos.len() >= MAX_VIDEO_DECISIONS {
            self.videos.clear();
        }
        self.videos.insert(key, decided.clone());
        decided
    }

    fn attach_tracks(
        &mut self,
        destination: &Destination,
        anchor: &str,
        videos: &[(PathBuf, Option<usize>)],
        attached: &mut [crate::Attached],
        subtitles: &[(PathBuf, String)],
    ) -> Vec<String> {
        let Ok(topic) = Self::check(&self.hub.lock(), destination) else {
            return Vec::new();
        };
        let topic = topic.as_deref();
        let durations: Vec<(PathBuf, Option<u32>)> = videos
            .iter()
            .map(|(path, place)| {
                let kept = place
                    .and_then(|place| attached.get(place))
                    .filter(|media| media.blob.size > 0)
                    .and_then(|media| media.blob.duration_ms);
                (path.clone(), kept)
            })
            .collect();
        let notes = self.decide_tracks(topic, anchor, &durations, subtitles);
        let media = self.hub.media();
        for (path, place) in videos {
            if let Some(found) = place.and_then(|place| attached.get_mut(place)) {
                found.blob.subtitles = media.subtitles(&media.tracks(topic, anchor, path));
            }
        }
        notes
    }

    fn send_media(
        &mut self,
        destination: &Destination,
        anchor: &str,
        media: &crate::Attached,
    ) -> Result<()> {
        let mut state = self.hub.lock();
        let topic = Self::check(&state, destination)?;
        let id = state.next_id().to_string();
        let audio = media.blob.mime.starts_with("audio/");
        // The link's text, when it says more than the file's name.
        let label = if audio
            && !media.label.is_empty()
            && media.blob.file_name.as_deref() != Some(media.label.as_str())
        {
            media.label.clone()
        } else {
            String::new()
        };
        let mut message = wire::Message::new(
            id,
            topic,
            Sender::Agent,
            crate::app_devices::now_ms(),
            if audio { Kind::Audio } else { Kind::Video },
            label,
        );
        message.same.push(wire::media_key(anchor, &media.blob.id));
        message.blobs.push(media.blob.clone());
        if !self.quiet && media.notify {
            notify(&mut state, &message);
        }
        state.push_message(message);
        drop(state);
        self.hub.changed.notify_all();
        Ok(())
    }

    fn answer_callback(&mut self, id: &str, text: &str) -> Result<()> {
        let mut state = self.hub.lock();
        let connection = state.callbacks.remove(id).context("Unknown app callback")?;
        state.direct.push(Direct {
            connection,
            payload: json!({"type": "toast", "callback": id, "text": text}),
        });
        drop(state);
        self.hub.changed.notify_all();
        Ok(())
    }

    fn wants_history(&self) -> bool {
        true
    }

    fn progress_follows_input(&self) -> bool {
        true
    }

    fn progress_pages(&self) -> Option<usize> {
        Some(PROGRESS_UNITS)
    }

    fn show_spoken(
        &mut self,
        destination: &Destination,
        message_id: &str,
        transcripts: &[(Option<u32>, String)],
        key: &str,
    ) -> Result<bool> {
        let mut state = self.hub.lock();
        let topic = Self::check(&state, destination)?;
        let Some(message) = state.message_mut(&topic, message_id) else {
            return Ok(false);
        };
        if message.from != Sender::Owner || message.spoken.is_empty() {
            return Ok(false);
        }
        for spoken in &mut message.spoken {
            spoken.transcript = transcripts
                .iter()
                .find(|(mark, _)| *mark == spoken.mark)
                .map(|(_, text)| text.clone());
        }
        message.same.push(key.into());
        state.emit_edit(&topic, message_id);
        drop(state);
        self.hub.changed.notify_all();
        Ok(true)
    }

    fn offer_transcription(&mut self, available: bool) {
        self.hub.transcription.store(available, Ordering::Relaxed);
    }

    fn show_transcription(
        &mut self,
        destination: &Destination,
        message_id: &str,
        text: &str,
    ) -> Result<bool> {
        let mut state = self.hub.lock();
        let topic = Self::check(&state, destination)?;
        let Some(message) = state.message_mut(&topic, message_id) else {
            return Ok(false);
        };
        if message.from != Sender::Owner || message.kind != Kind::Voice {
            return Ok(false);
        }
        message.transcript = Some(text.into());
        state.emit_edit(&topic, message_id);
        drop(state);
        self.hub.changed.notify_all();
        Ok(true)
    }

    fn input_delivery(
        &mut self,
        destination: &Destination,
        message_id: &str,
        delivery: Option<wire::Receipt>,
    ) -> Result<bool> {
        let mut state = self.hub.lock();
        let topic = Self::check(&state, destination)?;
        let Some(message) = state.message_mut(&topic, message_id) else {
            return Ok(false);
        };
        if message.from != Sender::Owner || message.receipt == delivery {
            return Ok(message.from == Sender::Owner);
        }
        message.receipt = delivery;
        state.emit_edit(&topic, message_id);
        drop(state);
        self.hub.changed.notify_all();
        Ok(true)
    }

    fn show_history(
        &mut self,
        destination: &Destination,
        entries: &[crate::HistoryEntry],
    ) -> Result<()> {
        let topic = Self::check(&self.hub.lock(), destination)?;
        let mut media = self.history_media(topic.as_deref(), entries)?;
        let mut state = self.hub.lock();
        let topic = Self::check(&state, destination)?;
        let mut batch = Vec::new();
        for (index, entry) in entries.iter().enumerate() {
            let id = history_id(entry).to_string();
            if state
                .messages
                .get(&topic)
                .is_some_and(|messages| messages.iter().any(|message| message.id == id))
            {
                continue;
            }
            // Prompts Muxscope delivered show as the owner wrote them; a photo
            // alone is already in the chat as the photo. One someone else
            // sent in the owner's place shows as it was sent.
            // A marked prompt reads back its marks; the text is what precedes them.
            let paged = (entry.owner && entry.origin.is_none())
                .then(|| crate::page_marks::parse(&entry.text))
                .flatten();
            let marked = (entry.owner && entry.origin.is_none() && paged.is_none())
                .then(|| crate::marks::parse(&entry.text))
                .flatten();
            let (text, page) = if entry.owner && entry.origin.is_some() {
                (entry.text.trim().to_owned(), None)
            } else if let Some(read) = &paged {
                (
                    owner_text(read.before)
                        .map(|(text, _)| text)
                        .unwrap_or_default(),
                    None,
                )
            } else if let Some(read) = &marked {
                // Spoken text comes back exactly as it went.
                if read.voice.message {
                    (read.before.to_owned(), None)
                } else {
                    owner_text(read.before).unwrap_or_default()
                }
            } else if entry.owner {
                match owner_text(&entry.text) {
                    Some(text) => text,
                    None => continue,
                }
            } else {
                (entry.text.clone(), None)
            };
            let mut message = wire::Message::new(
                id,
                topic.clone(),
                if entry.owner {
                    Sender::Owner
                } else {
                    Sender::Agent
                },
                entry.ts_ms,
                Kind::Text,
                text,
            );
            message.page = page;
            if let Some(read) = paged {
                message.page_marks = read.shown;
                message.same.push(crate::page_marks::key(read.block));
            }
            if let Some(read) = marked {
                let media = self.hub.media();
                message.marked = read
                    .items
                    .iter()
                    .map(|item| {
                        let mut reference = media.blob_ref(&item.id).unwrap_or_else(|| gone(item));
                        // The tracks its marks named: from the store while kept.
                        reference.subtitles = item
                            .tracks
                            .iter()
                            .map(|track| {
                                media
                                    .track_of(topic.as_deref(), &item.id, &track.id)
                                    .and_then(|kept| media.subtitles(&[kept]).pop())
                                    .unwrap_or_else(|| wire::Subtitle {
                                        id: track.id.clone(),
                                        file_name: track.file_name.clone(),
                                        role: track.role,
                                        label: track.label.clone(),
                                        language: None,
                                        cues: 0,
                                    })
                            })
                            .collect();
                        reference
                    })
                    .collect();
                message.marks = read.marks;
                message.same.push(crate::marks::key(read.block));
                // Spoken notes and text come back as transcripts, without audio.
                if read.voice.message {
                    message.spoken.push(wire::Spoken {
                        mark: None,
                        blob: None,
                        transcript: Some(std::mem::take(&mut message.text)),
                    });
                }
                message
                    .spoken
                    .extend(
                        read.voice
                            .notes
                            .into_iter()
                            .map(|(mark, transcript)| wire::Spoken {
                                mark: Some(mark),
                                blob: None,
                                transcript: Some(transcript),
                            }),
                    );
            }
            if entry.response {
                // Text between steps shows as a turn's response, like live progress.
                message.format = TextFormat::Progress;
                message.responses = vec![std::mem::take(&mut message.text)];
                if entry.thinking {
                    message.thinking = vec![0];
                }
            } else if !entry.owner {
                message.format = TextFormat::Markdown;
                message.anchor = entry.anchor.clone().filter(|anchor| valid_anchor(anchor));
                // Its photos and videos ride on it, keyed as their live messages are.
                if let Some(anchor) = &message.anchor {
                    for blob in media.remove(&index).unwrap_or_default() {
                        message.same.push(wire::media_key(anchor, &blob.id));
                        message.blobs.push(blob);
                    }
                }
            } else if let Some(origin) = &entry.origin {
                message.format = TextFormat::Markdown;
                message.origin = Some(state.wire_origin(origin));
            }
            message.history = true;
            crate::app_wire::derive(&mut message);
            state.link_refs(&mut message);
            // The chat already shows what it sent itself.
            let live = state.messages.get(&topic).is_some_and(|messages| {
                messages.iter().any(|shown| {
                    !shown.history && shown.same.iter().any(|key| message.same.contains(key))
                })
            });
            if !live {
                batch.push(message);
            }
        }
        // One frame for the whole backfill, so clients add it at once
        // instead of scrolling through it message by message.
        if !batch.is_empty() {
            for message in &batch {
                state.push_quiet(message.clone());
            }
            state.emit(json!({"type": "messages", "messages": batch}));
        }
        drop(state);
        self.hub.changed.notify_all();
        Ok(())
    }

    fn show_tools(&mut self, destination: &Destination, tools: &[wire::ToolCall]) {
        let mut state = self.hub.lock();
        let Ok(Some(topic)) = Self::check(&state, destination) else {
            return;
        };
        if state.tools.get(&topic).map_or(&[][..], Vec::as_slice) == tools {
            return;
        }
        if tools.is_empty() {
            state.tools.remove(&topic);
        } else {
            state.tools.insert(topic.clone(), tools.to_vec());
        }
        let meta = state.persisted.topics.get(&topic).expect("checked").clone();
        // A chat not shown running yet gets them with its state.
        if parse_name(&meta.name).0 == TopicState::Running {
            state.emit_topic(&meta);
            drop(state);
            self.hub.changed.notify_all();
        }
    }

    fn request_reply(&mut self, destination: &Destination, text: &str) -> Result<String> {
        ensure!(!text.is_empty(), "Empty reply prompt");
        let mut state = self.hub.lock();
        let topic = Self::check(&state, destination)?;
        let id = state.next_id().to_string();
        let mut message = wire::Message::new(
            id.clone(),
            topic,
            Sender::Agent,
            crate::app_devices::now_ms(),
            Kind::Text,
            text.into(),
        );
        message.reply_prompt = true;
        notify(&mut state, &message);
        state.push_message(message);
        drop(state);
        self.hub.changed.notify_all();
        Ok(id)
    }

    /// A countdown to alert `id`, posted quietly: no push, and not unread
    /// until it rings.
    fn timer_started(
        &mut self,
        destination: Option<&Destination>,
        id: u64,
        text: &str,
        ends_ms: i64,
        _sound: wire::AlertSound,
    ) -> Result<()> {
        ensure!(!text.trim().is_empty(), "Empty timer");
        let mut state = self.hub.lock();
        ensure!(state.timer(id).is_none(), "That timer is already shown");
        let topic = destination
            .and_then(|destination| Self::check(&state, destination).ok())
            .flatten();
        let message_id = state.next_id().to_string();
        let mut message = wire::Message::new(
            message_id,
            topic,
            Sender::Agent,
            crate::app_devices::now_ms(),
            Kind::Text,
            text.into(),
        );
        message.timer = Some(wire::Timer {
            id: id.to_string(),
            ends_ms,
            state: wire::TimerState::Running,
        });
        state.push_message(message);
        drop(state);
        self.hub.changed.notify_all();
        Ok(())
    }

    /// An agent message with the alert's text that sounds: unread as usual,
    /// and pushed with its sound to every device not in the foreground. A
    /// running timer for it rings in place; otherwise it is a new message, in
    /// the root chat when its chat was deleted meanwhile.
    fn alert(
        &mut self,
        destination: Option<&Destination>,
        id: u64,
        text: &str,
        sound: wire::AlertSound,
    ) -> Result<()> {
        ensure!(!text.trim().is_empty(), "Empty alert");
        let mut state = self.hub.lock();
        if let Some((topic, message_id, wire::TimerState::Running)) = state.timer(id) {
            let mut rung = state
                .message(&topic, &message_id)
                .context("Unknown timer message")?
                .clone();
            rung.alert = Some(sound);
            if let Some(timer) = rung.timer.as_mut() {
                timer.state = wire::TimerState::Done;
            }
            // Pushed before it counts, so the badge counts it once.
            notify(&mut state, &rung);
            *state
                .message_mut(&topic, &message_id)
                .context("Unknown timer message")? = rung;
            state.emit_edit(&topic, &message_id);
            drop(state);
            self.hub.changed.notify_all();
            return Ok(());
        }
        let topic = destination
            .and_then(|destination| Self::check(&state, destination).ok())
            .flatten();
        let message_id = state.next_id().to_string();
        let mut message = wire::Message::new(
            message_id,
            topic,
            Sender::Agent,
            crate::app_devices::now_ms(),
            Kind::Text,
            text.into(),
        );
        message.alert = Some(sound);
        notify(&mut state, &message);
        state.push_message(message);
        drop(state);
        self.hub.changed.notify_all();
        Ok(())
    }

    /// A note between the people of a shared chat: an owner-side message
    /// with its `note`, one content key across its live and read-back copies,
    /// and a push to this person's devices when it mentions them.
    fn show_person_note(
        &mut self,
        destination: &Destination,
        note: &crate::PersonNote,
        live: bool,
        me: &str,
    ) -> Result<()> {
        let mut state = self.hub.lock();
        let topic = Self::check(&state, destination)?;
        let id = if live {
            state.next_id()
        } else {
            (note.at_ms.max(0) as u64)
                .saturating_mul(1000)
                .saturating_add(500 + note.id % 500)
        };
        let mut message = wire::Message::new(
            id.to_string(),
            topic,
            Sender::Owner,
            note.at_ms,
            Kind::Text,
            note.text.clone(),
        );
        message.history = !live;
        let person = |person: &wire::NotePerson| wire::NotePerson {
            me: person.name == me,
            ..person.clone()
        };
        message.note = Some(wire::Note {
            by: person(&note.from),
            mentions: note.mentions.iter().map(person).collect(),
        });
        message.same = vec![format!("note:{}", note.id)];
        if live && note.for_me(me) {
            notify_note(&mut state, &message, &note.from.display_name);
        }
        state.push_message(message);
        drop(state);
        self.hub.changed.notify_all();
        Ok(())
    }

    /// Stops alert `id`'s running timer, silently.
    fn timer_cancelled(&mut self, _destination: Option<&Destination>, id: u64) -> Result<()> {
        let mut state = self.hub.lock();
        let Some((topic, message_id, wire::TimerState::Running)) = state.timer(id) else {
            return Ok(());
        };
        if let Some(timer) = state
            .message_mut(&topic, &message_id)
            .and_then(|message| message.timer.as_mut())
        {
            timer.state = wire::TimerState::Cancelled;
        }
        state.emit_edit(&topic, &message_id);
        drop(state);
        self.hub.changed.notify_all();
        Ok(())
    }
}

impl App {
    /// A reply's video, as decided before (kept, kept and since removed, or
    /// refused) or now; a decision is recorded with the store.
    fn decide_media(
        &self,
        topic: Option<&str>,
        anchor: &str,
        kind: muxscope_media::video::Linked,
        path: &Path,
    ) -> std::result::Result<wire::BlobRef, muxscope_media::video::Refusal> {
        use crate::media_store::{Exported, Store};
        use muxscope_media::video::Refusal;
        let directory = {
            let media = self.hub.media();
            match media.exported(topic, anchor, path) {
                Some(Exported::Kept(id)) => return media.blob_ref(&id).ok_or(Refusal::Unkept),
                // Removed since: still the reply's video, listed unavailable.
                Some(Exported::Gone(reference)) => return Ok(reference),
                None => {}
            }
            if let Some(refusal) = media.reply_refusal(topic, anchor, path) {
                return Err(refusal);
            }
            media.directory().to_owned()
        };
        let refuse = |refusal: Refusal| {
            let _ = self
                .hub
                .media()
                .record_reply_refusal(topic, anchor, path, refusal);
            Err(refusal)
        };
        // A reply's videos and audio together stay well below the store's
        // bound, so keeping one never removes another before it is sent.
        let size = match fs::metadata(path) {
            Ok(metadata) => metadata.len(),
            Err(_) => return refuse(Refusal::Unreadable),
        };
        if self.hub.media().reply_bytes(topic, anchor) + size > MAX_REPLY_VIDEO_BYTES {
            return refuse(Refusal::ReplyTooLarge);
        }
        // Copying and hashing take the time; the store is locked only to keep it.
        let staged = match Store::stage_media(&directory, path, kind) {
            Ok(staged) => staged,
            Err(refusal) => return refuse(refusal),
        };
        let mut media = self.hub.media();
        let kept = media.commit(staged, topic).and_then(|id| {
            media.record_export(topic, anchor, path, &id)?;
            media.blob_ref(&id).context("Unknown media copy")
        });
        drop(media);
        kept.or_else(|_| refuse(Refusal::Unkept))
    }

    fn blob(&self, id: &str) -> Result<Arc<Vec<u8>>> {
        if crate::media_store::is_pinned(id) {
            return self
                .hub
                .media()
                .read_image(id)
                .map(|(bytes, _)| Arc::new(bytes))
                .context("The attachment is no longer available; send it again");
        }
        let state = self.hub.lock();
        Ok(state
            .blobs
            .get(id)
            .context("The attachment is no longer available; send it again")?
            .bytes
            .clone())
    }

    /// The photos and videos each final reply in `entries` linked, by entry:
    /// the copies its live delivery kept, or, for a reply never delivered
    /// live, its files as they are now, kept from here on. Copies since
    /// removed are listed gone (`size: 0`). Copying new files stays within
    /// this tick's budget; past it, [`crate::HistoryDeferred`], and what was
    /// copied is found kept next time.
    fn history_media(
        &mut self,
        topic: Option<&str>,
        entries: &[crate::HistoryEntry],
    ) -> Result<HashMap<usize, Vec<wire::BlobRef>>> {
        use std::os::unix::fs::MetadataExt;
        let replies: Vec<(usize, &str, &crate::HistoryEntry)> = entries
            .iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                let anchor = entry
                    .anchor
                    .as_deref()
                    .filter(|anchor| valid_anchor(anchor))?;
                Some((index, anchor, entry))
            })
            .collect();
        // Copy what no delivery kept first, so a copy made now can only
        // remove older ones, never one this reply list shows.
        for (_, anchor, entry) in &replies {
            for path in &entry.files {
                // Tracks go with their videos, below.
                if muxscope_media::subtitles::is_subtitle(path)
                    || self.hub.media().exported(topic, anchor, path).is_some()
                {
                    continue;
                }
                let Ok(metadata) = fs::metadata(path) else {
                    continue;
                };
                let modified = i128::from(metadata.mtime()) * 1_000_000_000
                    + i128::from(metadata.mtime_nsec());
                if self.hub.media().was_refused(path, metadata.len(), modified) {
                    continue;
                }
                let budget = &self.backfilled;
                if budget.files >= HISTORY_FILES_PER_TICK
                    || (budget.files > 0 && budget.bytes + metadata.len() > HISTORY_BYTES_PER_TICK)
                {
                    return Err(crate::HistoryDeferred.into());
                }
                self.backfilled.files += 1;
                self.backfilled.bytes += metadata.len();
                if self.pin_history_file(topic, anchor, path).is_none() {
                    let _ = self
                        .hub
                        .media()
                        .record_refused(path, metadata.len(), modified);
                }
            }
        }
        // A reply's tracks, decided with its videos as a live delivery would.
        for (_, anchor, entry) in &replies {
            let labels: HashMap<String, String> =
                muxscope_media::video::media_references(&entry.text)
                    .into_iter()
                    .filter_map(|reference| {
                        let (_, path) =
                            muxscope_media::video::media_reference_path(&reference.target)?;
                        Some((
                            path.file_name()?.to_string_lossy().into_owned(),
                            reference.label,
                        ))
                    })
                    .collect();
            let subtitles: Vec<(PathBuf, String)> = entry
                .files
                .iter()
                .filter(|path| muxscope_media::subtitles::is_subtitle(path))
                .map(|path| {
                    let name = path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned());
                    let label = name.and_then(|name| labels.get(&name).cloned());
                    (path.clone(), label.unwrap_or_default())
                })
                .collect();
            let videos: Vec<(PathBuf, Option<u32>)> = entry
                .files
                .iter()
                .filter(|path| {
                    muxscope_media::video::linked(path)
                        == Some(muxscope_media::video::Linked::Video)
                })
                .map(|path| {
                    let kept = self
                        .hub
                        .media()
                        .export_ref(topic, anchor, path)
                        .filter(|blob| blob.mime.starts_with("video/") && blob.size > 0);
                    (path.clone(), kept.and_then(|blob| blob.duration_ms))
                })
                .collect();
            // Files not decided yet count in this tick's budget, as copies do;
            // the rest wait for a later tick.
            let mut now = Vec::new();
            let mut deferred = false;
            for (path, label) in subtitles {
                let key = (topic.map(str::to_owned), (*anchor).to_owned(), path.clone());
                let name = path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let known = self.tracks.contains_key(&key)
                    || videos.iter().any(|(video, _)| {
                        self.hub
                            .media()
                            .tracks(topic, anchor, video)
                            .iter()
                            .any(|track| track.file_name == name)
                    });
                if !known {
                    let size = fs::metadata(&path).map_or(0, |metadata| metadata.len());
                    let budget = &self.backfilled;
                    if budget.files >= HISTORY_FILES_PER_TICK
                        || (budget.files > 0 && budget.bytes + size > HISTORY_BYTES_PER_TICK)
                    {
                        deferred = true;
                        break;
                    }
                    self.backfilled.files += 1;
                    self.backfilled.bytes += size;
                }
                now.push((path, label));
            }
            if !now.is_empty() {
                self.decide_tracks(topic, anchor, &videos, &now);
            }
            if deferred {
                return Err(crate::HistoryDeferred.into());
            }
        }
        let mut found = HashMap::new();
        let media = self.hub.media();
        for (index, anchor, entry) in replies {
            let blobs: Vec<wire::BlobRef> = entry
                .files
                .iter()
                .filter_map(|path| media.export_ref(topic, anchor, path))
                .collect();
            if !blobs.is_empty() {
                found.insert(index, blobs);
            }
        }
        Ok(found)
    }

    /// Matches a reply's subtitle files to its videos (a duration when kept)
    /// and keeps each on its video's export, once per chat, reply, and file;
    /// returns a line for each that stays a link.
    fn decide_tracks(
        &mut self,
        topic: Option<&str>,
        anchor: &str,
        videos: &[(PathBuf, Option<u32>)],
        subtitles: &[(PathBuf, String)],
    ) -> Vec<String> {
        use muxscope_media::subtitles::{self as subs, Matching};
        let stem = |path: &Path| {
            path.file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        let kept: Vec<(&PathBuf, u32)> = videos
            .iter()
            .filter_map(|(path, duration)| Some((path, (*duration)?)))
            .collect();
        let stems: Vec<String> = kept.iter().map(|(path, _)| stem(path)).collect();
        let stems: Vec<&str> = stems.iter().map(String::as_str).collect();
        let mut notes = Vec::new();
        for (path, label) in subtitles {
            let key = (topic.map(str::to_owned), anchor.to_owned(), path.clone());
            if let Some(decided) = self.tracks.get(&key) {
                notes.extend(decided.clone());
                continue;
            }
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let refuse = |why: String| Some(format!("Subtitles {name} were not attached: {why}."));
            // Named for a video that stayed a link: never the only kept one instead.
            let named_kept = stems.iter().any(|kept| subs::named(&name, kept).is_some());
            let named_unkept = videos.iter().any(|(video, duration)| {
                duration.is_none() && subs::named(&name, &stem(video)).is_some()
            });
            let decided = match subs::video_for(&name, &stems) {
                _ if named_unkept && !named_kept => refuse("its video was not attached".into()),
                Err(Matching::None) => {
                    let linked = videos
                        .iter()
                        .any(|(video, _)| subs::named(&name, &stem(video)).is_some());
                    refuse(if linked {
                        "its video was not attached".into()
                    } else {
                        "no video in this reply matches its name".into()
                    })
                }
                Err(Matching::Several(found)) => refuse(format!(
                    "it matches more than one video ({})",
                    found
                        .iter()
                        .map(|&index| kept[index]
                            .0
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy())
                        .collect::<Vec<_>>()
                        .join(", ")
                )),
                Ok(index) => {
                    let (video, duration) = kept[index];
                    self.keep_track(topic, anchor, video, duration, path, &name, label)
                        .err()
                        .and_then(refuse)
                }
            };
            if self.tracks.len() >= MAX_VIDEO_DECISIONS {
                self.tracks.clear();
            }
            self.tracks.insert(key, decided.clone());
            notes.extend(decided);
        }
        notes
    }

    /// Reads, checks, and keeps one subtitle file as a track of `video`.
    #[allow(clippy::too_many_arguments)]
    fn keep_track(
        &self,
        topic: Option<&str>,
        anchor: &str,
        video: &Path,
        duration_ms: u32,
        path: &Path,
        name: &str,
        label: &str,
    ) -> std::result::Result<(), String> {
        use muxscope_media::subtitles as subs;
        let known = self.hub.media().tracks(topic, anchor, video);
        if known.iter().any(|track| track.file_name == name) {
            return Ok(());
        }
        let video_name = video
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        if known.len() >= subs::MAX_TRACKS {
            return Err(format!(
                "{video_name} already has {} subtitle tracks",
                subs::MAX_TRACKS
            ));
        }
        let unreadable = || muxscope_media::video::Refusal::Unreadable.to_string();
        let (mut file, metadata) = muxscope_media::video::open(path).map_err(|_| unreadable())?;
        if metadata.len() > subs::MAX_BYTES as u64 {
            return Err(subs::Refusal::TooLarge.to_string());
        }
        let mut bytes = Vec::new();
        std::io::Read::by_ref(&mut file)
            .take(subs::MAX_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| unreadable())?;
        let vtt = path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("vtt"));
        let cues = subs::parse(&bytes, vtt, duration_ms).map_err(|refusal| refusal.to_string())?;
        let vtt = subs::kept(&cues).map_err(|refusal| refusal.to_string())?;
        // The parts after the video's name, or after the file's first word
        // when it goes with the reply's only video.
        let video_stem = video
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let named = subs::named(name, &video_stem)
            .or_else(|| subs::named(name, name.split('.').next().unwrap_or_default()))
            .unwrap_or(subs::Named {
                role: subs::Role::Subtitles,
                language: None,
                words: None,
            });
        // The link's text, unless it only repeats the name or a part of it.
        let repeats = name
            .to_lowercase()
            .split('.')
            .chain(std::iter::once(name.to_lowercase().as_str()))
            .any(|part| part == label.to_lowercase());
        let label = if !label.is_empty() && !repeats && label != video_stem {
            label.to_owned()
        } else {
            named
                .words
                .clone()
                .unwrap_or_else(|| named.role.name().to_owned())
        };
        let mut media = self.hub.media();
        let id = media
            .pin_track(&vtt, name, cues.len() as u32, topic)
            .map_err(|_| muxscope_media::video::Refusal::Unkept.to_string())?;
        let sha = media
            .sha(&id)
            .ok_or_else(|| muxscope_media::video::Refusal::Unkept.to_string())?;
        media
            .add_track(
                topic,
                anchor,
                video,
                crate::media_store::Track {
                    sha,
                    file_name: name.to_owned(),
                    role: match named.role {
                        subs::Role::Narration => wire::SubtitleRole::Narration,
                        subs::Role::Onscreen => wire::SubtitleRole::Onscreen,
                        subs::Role::Subtitles => wire::SubtitleRole::Subtitles,
                    },
                    label,
                    language: named.language,
                    source: path.to_owned(),
                },
            )
            .map_err(|_| muxscope_media::video::Refusal::Unkept.to_string())
    }

    fn pin_history_file(
        &self,
        topic: Option<&str>,
        anchor: &str,
        path: &Path,
    ) -> Option<wire::BlobRef> {
        use crate::media_store::Store;
        let id = if let Some(kind) = muxscope_media::video::linked(path) {
            let directory = self.hub.media().directory().to_owned();
            let staged = Store::stage_media(&directory, path, kind).ok()?;
            self.hub.media().commit(staged, topic).ok()?
        } else {
            let image = muxscope_media::Image::read(path).ok()?;
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_owned);
            self.hub
                .media()
                .pin_image(&image, name, topic, false)
                .ok()?
        };
        let mut media = self.hub.media();
        media.record_export(topic, anchor, path, &id).ok()?;
        media.blob_ref(&id)
    }
}

/// A marked item a history copy names that is no longer kept: listed with
/// what its prompt said, `size: 0`.
fn gone(item: &crate::marks::Parsed) -> wire::BlobRef {
    use crate::marks::MediaKind;
    let kind = item.media.kind;
    let mime = match (item.extension.as_deref(), kind) {
        (Some("mov"), MediaKind::Video) => "video/quicktime",
        (_, MediaKind::Video) => "video/mp4",
        (Some("mp3"), MediaKind::Audio) => "audio/mpeg",
        (Some("wav"), MediaKind::Audio) => "audio/wav",
        (Some("flac"), MediaKind::Audio) => "audio/flac",
        (_, MediaKind::Audio) => "audio/mp4",
        (Some("png"), _) => "image/png",
        (Some("webp"), _) => "image/webp",
        _ => "image/jpeg",
    };
    let visual = kind != MediaKind::Audio;
    wire::BlobRef {
        id: item.id.clone(),
        mime: mime.into(),
        size: 0,
        width: visual.then_some(item.media.width),
        height: visual.then_some(item.media.height),
        file_name: Some(item.name.clone()),
        duration: None,
        subtitles: Vec::new(),
        duration_ms: item.media.duration_ms,
        frame_rate: None,
    }
}

/// Owner input decoded by the server, already authenticated.
/// How long a new agent's first message waits for its chat.
const FIRST_MESSAGE_WAIT: std::time::Duration = std::time::Duration::from_secs(30 * 60);
/// New agents' first messages held at once.
const MAX_FIRST_MESSAGES: usize = 16;

/// A new agent's first message as its chat will show it.
pub(crate) struct FirstMessage {
    pub text: Option<String>,
    /// A voice note's transcript, which went as the prompt.
    pub transcript: Option<String>,
    pub attachments: Vec<Attachment>,
    pub ts_ms: i64,
    pub at: std::time::Instant,
}

pub(crate) struct OwnerInput {
    pub client_id: String,
    pub topic: Option<String>,
    pub text: Option<String>,
    pub reply_to: Option<String>,
    pub attachments: Vec<Attachment>,
    /// A blob ID of the page the text was sent from.
    pub page: Option<String>,
    /// The owner's marks on the replied-to message's media.
    pub marks: Vec<wire::Mark>,
    /// The owner's marks on plugin pages, checked against them.
    pub page_marks: Option<crate::page_marks::Resolved>,
}

pub(crate) struct Attachment {
    pub kind: AttachmentKind,
    pub mime: String,
    pub bytes: Vec<u8>,
    pub file_name: Option<String>,
    pub duration: Option<u32>,
    /// A marked picture: the numbers of the marks it shows.
    pub marks: Vec<u32>,
    /// A video's or document's checked upload, staged to keep; `bytes` is
    /// then empty.
    pub video: Option<crate::media_store::Staged>,
}

impl Attachment {
    fn size(&self) -> u64 {
        match &self.video {
            Some(staged) => staged.meta().size,
            None => self.bytes.len() as u64,
        }
    }
}

/// A marked send, checked: what the owner's message keeps, and the block
/// the agent's prompt carries.
struct Marked {
    marked: Vec<wire::BlobRef>,
    pending: crate::marks::Pending,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum AttachmentKind {
    Photo,
    Voice,
    Document,
    Video,
}

impl Hub {
    /// Record owner input as a message and queue its router updates. Returns
    /// the owner message ID shown to every device.
    /// Hands the next queued message whose agent finished its turn to the
    /// router, as ordinary owner input. One that could not be submitted goes
    /// back to the front, and its queue stops until the owner resumes it.
    pub(crate) fn dispatch_queued(&self) {
        let Some((topic, item)) = self.lock().next_queued() else {
            return;
        };
        let result = self.submit(OwnerInput {
            page_marks: None,
            client_id: format!("queue-{}", item.id),
            topic: Some(topic.clone()),
            text: Some(item.text.clone()),
            reply_to: None,
            page: None,
            attachments: Vec::new(),
            marks: Vec::new(),
        });
        let mut state = self.lock();
        match result {
            Ok(id) => {
                if let Some(flight) = state.flights.get_mut(&topic) {
                    flight.message = Some(id);
                }
            }
            Err(_) => {
                state.flights.remove(&topic);
                state
                    .queues
                    .entry(topic.clone())
                    .or_default()
                    .push_front(item);
                state.paused.insert(topic.clone());
            }
        }
        state.emit_queue(&topic);
        drop(state);
        self.changed.notify_all();
    }

    /// Checks a marked send against what the chat shows: every marked photo
    /// or video is a kept copy this chat showed, live or in a history copy,
    /// and when the server still holds the replied-to message, at least one
    /// is on it (a reply's photos and videos are messages of their own). Then
    /// words the block for the agent.
    fn marked(&self, state: &State, input: &OwnerInput) -> Result<Marked> {
        use crate::marks;
        ensure!(input.page.is_none(), "A page sends text alone");
        let target = input
            .reply_to
            .as_deref()
            .filter(|target| !target.contains('~'))
            .context("Marks reply to a photo, video, or album")?;
        let held = state.message(&input.topic, target);
        let ids = marks::order(&input.marks);
        let media = self.media();
        let mut known = HashMap::new();
        let mut marked = Vec::new();
        for id in &ids {
            let meta = media.meta(id).context(
                "That photo, video, or audio file is no longer kept; it cannot be marked",
            )?;
            let kind = match meta.mime.split('/').next() {
                Some("image") => marks::MediaKind::Photo,
                Some("video") => marks::MediaKind::Video,
                Some("audio") => marks::MediaKind::Audio,
                _ => bail!("Only photos, videos, and audio files take marks"),
            };
            ensure!(
                media.shown_in(id, input.topic.as_deref()),
                "A mark names media this chat did not show"
            );
            known.insert(
                id.clone(),
                marks::Media {
                    kind,
                    width: meta.width,
                    height: meta.height,
                    duration_ms: meta.duration_ms,
                },
            );
            marked.push(
                media
                    .blob_ref(id)
                    .context("That photo or video is no longer kept")?,
            );
        }
        if let Some(message) = held {
            ensure!(
                ids.iter()
                    .any(|id| message.blobs.iter().any(|blob| blob.id == *id)),
                "Marks name media of the message they reply to"
            );
        }
        ensure!(
            input.attachments.iter().all(|attachment| {
                attachment.kind == AttachmentKind::Voice
                    || (attachment.kind == AttachmentKind::Photo
                        && matches!(attachment.mime.as_str(), "image/jpeg" | "image/png"))
            }),
            "Only the marked pictures, JPEG or PNG, and spoken notes go with marks"
        );
        let (clips, photos): (Vec<&Attachment>, Vec<&Attachment>) = input
            .attachments
            .iter()
            .partition(|attachment| attachment.kind == AttachmentKind::Voice);
        ensure!(photos.len() <= 10, "At most ten marked pictures");
        let total: usize = photos.iter().map(|attachment| attachment.bytes.len()).sum();
        ensure!(
            total <= 16 * 1024 * 1024,
            "The marked pictures exceed 16 MiB in all"
        );
        if !clips.is_empty() {
            use crate::spoken::{GRACE_SECONDS, SPOKEN_TOTAL_BYTES};
            ensure!(
                self.transcription.load(Ordering::Relaxed),
                "Voice marks need [transcription] in the Muxscope config"
            );
            let mut spoken = HashSet::new();
            let mut message = 0;
            for clip in &clips {
                match clip.marks.as_slice() {
                    [] => message += 1,
                    [number] => {
                        ensure!(
                            input.marks.iter().any(|mark| mark.number == *number),
                            "A spoken note names a mark the send does not have"
                        );
                        ensure!(spoken.insert(*number), "At most one spoken note per mark");
                    }
                    _ => bail!("A spoken note belongs to one mark"),
                }
            }
            ensure!(message <= 1, "At most one spoken message");
            ensure!(
                message == 0 || input.text.is_none(),
                "A spoken message stands in place of text"
            );
            // Measured by the server as each recording arrived, never as declared.
            ensure!(
                clips
                    .iter()
                    .all(|clip| clip.duration.is_some_and(|seconds| seconds > 0)),
                "Spoken notes have no measured length"
            );
            let seconds: u32 = clips.iter().map(|clip| clip.duration.unwrap_or(0)).sum();
            // Measuring stops just past what Muxscope transcribes of one recording.
            ensure!(
                clips.iter().all(|clip| clip
                    .duration
                    .is_some_and(|seconds| seconds <= muxscope_transcription::MAX_AUDIO_SECONDS)),
                "A spoken note runs past {}, more than Muxscope transcribes. Nothing was sent: record less, then send it again.",
                crate::spoken::clock(muxscope_transcription::MAX_AUDIO_SECONDS)
            );
            let limit = self.voice_max_seconds.load(Ordering::Relaxed);
            ensure!(
                seconds <= limit + GRACE_SECONDS,
                "The voice in this marked message runs {}; one send takes at most {}. Nothing was sent: record less, then send it again.",
                crate::spoken::clock(seconds),
                crate::spoken::clock(limit)
            );
            let bytes: usize = clips.iter().map(|clip| clip.bytes.len()).sum();
            ensure!(
                bytes <= SPOKEN_TOTAL_BYTES,
                "Spoken notes exceed {} MiB in all",
                SPOKEN_TOTAL_BYTES >> 20
            );
        }
        let pictures: Vec<Vec<u32>> = photos
            .iter()
            .map(|attachment| attachment.marks.clone())
            .collect();
        let machine = input
            .topic
            .as_ref()
            .is_some_and(|topic| state.machines.contains_key(topic));
        // Each track a cue mark names, read from its kept copy.
        let mut tracks = marks::Tracks::new();
        let mut kept_tracks: Vec<(String, crate::media_store::Track)> = Vec::new();
        for mark in input.marks.iter().filter(|mark| marks::is_cue_mark(mark)) {
            let Some(id) = mark.track.clone() else {
                continue;
            };
            let key = (mark.blob.clone(), id.clone());
            if tracks.contains_key(&key) {
                continue;
            }
            let track = media
                .track_of(input.topic.as_deref(), &mark.blob, &id)
                .context("A cue mark names a track that video did not show")?;
            let cues = media
                .read_track(&id)
                .and_then(|text| muxscope_media::subtitles::read_normalized(&text).ok())
                .context("That subtitle track is no longer kept; it cannot be marked")?;
            let pinned = match media.path(&id) {
                Some(path) if !machine => format!("{} {}", path.display(), marks::TRACK_COPY),
                _ => format!("kept by Muxscope, not readable in your machine ({id})"),
            };
            tracks.insert(
                key,
                marks::Track {
                    id,
                    video: mark.blob.clone(),
                    file_name: track.file_name.clone(),
                    role: track.role,
                    label: track.label.clone(),
                    cues,
                    sent_from: track.source.display().to_string(),
                    pinned,
                },
            );
            kept_tracks.push((mark.blob.clone(), track));
        }
        // A marked video lists the tracks its marks name.
        for reference in &mut marked {
            let named: Vec<crate::media_store::Track> = kept_tracks
                .iter()
                .filter(|(video, _)| *video == reference.id)
                .map(|(_, track)| track.clone())
                .collect();
            reference.subtitles = media.subtitles(&named);
        }
        let spoken: Vec<u32> = input
            .attachments
            .iter()
            .filter(|attachment| attachment.kind == AttachmentKind::Voice)
            .filter_map(|attachment| match attachment.marks.as_slice() {
                [number] => Some(*number),
                _ => None,
            })
            .collect();
        marks::validate(&input.marks, &pictures, &known, &tracks, &spoken)?;
        let items: Vec<marks::Item> = ids
            .iter()
            .zip(&marked)
            .map(|(id, reference)| {
                let meta = media.meta(id).expect("checked above");
                let sent_from = match media.source(id, input.topic.as_deref()) {
                    Some(path) => path.display().to_string(),
                    None if meta.owner => "the owner".into(),
                    None => "not recorded (a tool result or your project machine)".into(),
                };
                let pinned = match media.path(id) {
                    Some(path) if !machine => {
                        format!("{} {}", path.display(), marks::witnessed(known[id].kind))
                    }
                    _ => format!("kept by Muxscope, not readable in your machine ({id})"),
                };
                marks::Item {
                    id: id.clone(),
                    media: known[id].clone(),
                    name: reference.file_name.clone().unwrap_or_else(|| {
                        format!(
                            "{}.{}",
                            known[id].kind.word().to_lowercase(),
                            meta.mime.rsplit('/').next().unwrap_or("bin")
                        )
                    }),
                    sent_from,
                    pinned,
                    tracks: input
                        .marks
                        .iter()
                        .filter(|mark| mark.blob == *id)
                        .filter_map(|mark| tracks.get(&(id.clone(), mark.track.clone()?)))
                        .fold(Vec::new(), |mut found: Vec<marks::Track>, track| {
                            if !found.iter().any(|known| known.id == track.id) {
                                found.push(track.clone());
                            }
                            found
                        }),
                }
            })
            .collect();
        ensure!(
            marks::render(&input.marks, &items, &pictures, &marks::Voice::default()).len()
                <= marks::MAX_TYPED_BLOCK,
            "Too much for one message; send fewer marks."
        );
        Ok(Marked {
            pending: marks::Pending {
                marks: input.marks.clone(),
                items,
                pictures,
                clips: Vec::new(),
                heard: None,
            },
            marked,
        })
    }

    /// Keeps an owner's attachment as its chat shows it: a photo pinned like
    /// the agent's, so it can be marked later (`pin`), else a blob of its own.
    fn keep_owner_attachment(
        &self,
        state: &mut State,
        id: u64,
        index: usize,
        attachment: Attachment,
        topic: &Option<String>,
        pin: bool,
    ) -> Result<wire::BlobRef> {
        if let Some(staged) = attachment.video {
            let mut media = self.media();
            let id = media.commit(staged, topic.as_deref())?;
            return media.blob_ref(&id).context("The video was not kept");
        }
        if attachment.kind == AttachmentKind::Photo && pin {
            let image = muxscope_media::Image::from_bytes(attachment.bytes)?;
            let mut media = self.media();
            let id = media.pin_image(&image, attachment.file_name, topic.as_deref(), true)?;
            return media.blob_ref(&id).context("The photo was not kept");
        }
        let blob = format!("b{id}x{index}");
        let reference = wire::BlobRef {
            id: blob.clone(),
            mime: attachment.mime.clone(),
            size: attachment.bytes.len() as u32,
            width: None,
            height: None,
            file_name: attachment.file_name.clone(),
            duration: attachment.duration,
            subtitles: Vec::new(),
            duration_ms: None,
            frame_rate: None,
        };
        state.add_blob(
            blob,
            Blob {
                bytes: Arc::new(attachment.bytes),
                mime: attachment.mime,
                owner: true,
                topic: topic.clone(),
                file_name: attachment.file_name,
                duration: attachment.duration,
            },
        )?;
        Ok(reference)
    }

    /// Holds a new agent's first message, which went through the worker, to
    /// show in its chat once that appears: the provider names its
    /// conversation, for OMP after its first turn.
    pub(crate) fn expect_first(&self, conversation_key: String, first: FirstMessage) {
        {
            let mut state = self.lock();
            state
                .first_messages
                .retain(|_, held| held.at.elapsed() < FIRST_MESSAGE_WAIT);
            if state.first_messages.len() >= MAX_FIRST_MESSAGES {
                return;
            }
            state.first_messages.insert(conversation_key, first);
        }
        self.show_firsts();
    }

    /// Shows each held first message whose chat has appeared, as the owner's
    /// message, never delivered again. Its text is the prompt's, so the
    /// transcript's copy of it is the same message to clients.
    pub(crate) fn show_firsts(&self) {
        let ready: Vec<(String, FirstMessage)> = {
            let mut state = self.lock();
            if state.first_messages.is_empty() {
                return;
            }
            let keys: Vec<(String, String)> = state
                .first_messages
                .keys()
                .filter_map(|key| {
                    let topic = state
                        .chats
                        .get(&muxscope_protocol::reference::conversation_hash(key))?;
                    Some((key.clone(), topic.clone()))
                })
                .collect();
            keys.into_iter()
                .filter_map(|(key, topic)| Some((topic, state.first_messages.remove(&key)?)))
                .collect()
        };
        for (topic, first) in ready {
            if let Err(error) = self.show_first(Some(topic), first) {
                eprintln!("app: a new agent's first message was not shown: {error:#}");
            }
        }
    }

    fn show_first(&self, topic: Option<String>, first: FirstMessage) -> Result<()> {
        let mut state = self.lock();
        ensure!(
            topic.as_deref().is_some_and(|id| state.topic(id).is_some()),
            "Its chat is gone"
        );
        let id = state.next_id();
        let mut blobs = Vec::new();
        for (index, attachment) in first.attachments.into_iter().enumerate() {
            let kind = attachment.kind;
            blobs.push((
                kind,
                self.keep_owner_attachment(&mut state, id, index, attachment, &topic, true)?,
            ));
        }
        let kind = match blobs.as_slice() {
            [] => Kind::Text,
            [(AttachmentKind::Photo, _)] => Kind::Image,
            [(AttachmentKind::Voice, _)] => Kind::Voice,
            [(AttachmentKind::Document, _)] => Kind::Document,
            [(AttachmentKind::Video, _)] => Kind::Video,
            _ => Kind::Album,
        };
        let mut message = wire::Message::new(
            id.to_string(),
            topic,
            Sender::Owner,
            first.ts_ms,
            kind,
            first.text.unwrap_or_default(),
        );
        message.blobs = blobs.into_iter().map(|(_, blob)| blob).collect();
        message.transcript = first.transcript;
        state.push_message(message);
        drop(state);
        self.changed.notify_all();
        Ok(())
    }

    pub(crate) fn submit(&self, mut input: OwnerInput) -> Result<String> {
        let mut state = self.lock();
        let destination = state
            .destination(input.topic.as_deref())
            .context("Unknown or deleted app topic")?;
        ensure!(
            input.text.is_some()
                || !input.attachments.is_empty()
                || !input.marks.is_empty()
                || input.page_marks.is_some(),
            "Empty message"
        );
        ensure!(
            input.page_marks.is_none()
                || (input.marks.is_empty()
                    && input.attachments.is_empty()
                    && input.page.is_none()
                    && input.reply_to.is_none()),
            "Page marks are sent with text alone"
        );
        let marked = if input.marks.is_empty() {
            ensure!(
                input
                    .attachments
                    .iter()
                    .all(|attachment| attachment.marks.is_empty()),
                "Marked pictures come with their marks"
            );
            None
        } else {
            Some(self.marked(&state, &input)?)
        };
        // A marked send's pictures and recordings are counted with its marks.
        ensure!(
            marked.is_some() || input.attachments.len() <= 10,
            "At most ten attachments"
        );
        let voice = input
            .attachments
            .iter()
            .filter(|attachment| attachment.kind == AttachmentKind::Voice)
            .count();
        ensure!(
            voice == 0
                || marked.is_some()
                || (input.attachments.len() == 1 && input.text.is_none()),
            "A voice note must be sent on its own"
        );
        if let Some(text) = &input.text {
            ensure!(
                !text.trim().is_empty() && text.len() <= 64 * 1024 && !text.contains('\0'),
                "Invalid message text"
            );
        }
        // A page sends text alone; the agent learns which page and file.
        let page = match &input.page {
            Some(blob) => {
                ensure!(
                    input.text.is_some()
                        && input.attachments.is_empty()
                        && input.reply_to.is_none(),
                    "A page sends text alone"
                );
                let page = page_name(blob).context("That is not a page")?;
                let (_, path) = page_file(&state.pages, page)?;
                let info = state
                    .page_info(page)
                    .context("That page is no longer in the pages folder")?;
                Some((info.title, path))
            }
            None => None,
        };
        // Replies resolve to exact messages in the same topic: a question
        // prompt takes the reply as its answer, a single attachment goes with it,
        // and a text message is quoted. Clients show each response of a running
        // turn as its own message, `{id}~{index}`.
        let mut reply_to = None;
        let mut reply_photo = None;
        let mut reply_document = None;
        let mut reply_voice = None;
        let mut reply_text = None;
        if let Some(target) = input.reply_to.as_ref().filter(|_| marked.is_none()) {
            const GONE: &str = "The replied-to message is no longer available";
            let (id, response) = match target.split_once('~') {
                Some((id, index)) => (id, Some(index.parse::<usize>().ok().context(GONE)?)),
                None => (target.as_str(), None),
            };
            let message = state.message(&input.topic, id).context(GONE)?.clone();
            let question = message.from == Sender::Agent
                && (message.reply_prompt
                    || message.format == TextFormat::Question
                    || message.buttons.iter().flatten().any(|button| {
                        button.data.starts_with("q:") || button.data.starts_with("w:")
                    }));
            if let Some(index) = response {
                let text = message
                    .responses
                    .get(index)
                    .filter(|_| {
                        message.from == Sender::Agent && message.format == TextFormat::Progress
                    })
                    .context(GONE)?;
                reply_text = Some(crate::ReplyText {
                    text: text.clone(),
                    owner: false,
                });
            } else if question {
                reply_to = Some(target.clone());
            } else if message.kind == Kind::Text
                && message.blobs.is_empty()
                && !message.text.trim().is_empty()
            {
                reply_text = Some(crate::ReplyText {
                    text: message.text.clone(),
                    owner: message.from == Sender::Owner,
                });
            }
            // Only a single attachment can be replied to, not an album.
            if let [blob] = message.blobs.as_slice() {
                let caption = Some(message.text.clone()).filter(|text| !text.is_empty());
                let size = Some(u64::from(blob.size));
                match message.kind {
                    Kind::Image => {
                        reply_photo = Some(crate::ReplyPhoto {
                            photo: RemotePhoto {
                                id: blob.id.clone(),
                                unique_id: blob.id.clone(),
                                size,
                            },
                            caption,
                        })
                    }
                    Kind::Document => {
                        reply_document = Some(crate::ReplyDocument {
                            document: RemoteDocument {
                                id: blob.id.clone(),
                                unique_id: blob.id.clone(),
                                size,
                                file_name: blob.file_name.clone(),
                                mime_type: Some(blob.mime.clone()),
                                // An uploaded document is a kept file.
                                kept: crate::media_store::is_pinned(&blob.id),
                                video: false,
                            },
                            caption,
                        })
                    }
                    Kind::Voice if message.from == Sender::Owner => {
                        reply_voice = Some(RemoteVoice {
                            id: blob.id.clone(),
                            unique_id: blob.id.clone(),
                            size,
                            duration: blob.duration.unwrap_or(0),
                        })
                    }
                    _ => {}
                }
            }
        }
        // A marked send's recordings go with its marks, for the router to
        // transcribe; they are never sent as voice notes.
        let clips: Vec<Attachment> = if marked.is_some() {
            let (clips, pictures) = std::mem::take(&mut input.attachments)
                .into_iter()
                .partition(|attachment| attachment.kind == AttachmentKind::Voice);
            input.attachments = pictures;
            clips
        } else {
            Vec::new()
        };
        let mut marked = marked;
        let id = state.next_id();
        let ts = crate::app_devices::now_ms();
        let mut spoken = Vec::new();
        for (index, clip) in clips.into_iter().enumerate() {
            let blob = format!("b{id}v{index}");
            let mark = clip.marks.first().copied();
            let size = clip.bytes.len() as u64;
            spoken.push(wire::Spoken {
                mark,
                blob: Some(wire::BlobRef {
                    id: blob.clone(),
                    mime: clip.mime.clone(),
                    size: size as u32,
                    width: None,
                    height: None,
                    file_name: clip.file_name.clone(),
                    duration: clip.duration,
                    subtitles: Vec::new(),
                    duration_ms: None,
                    frame_rate: None,
                }),
                transcript: None,
            });
            if let Some(marked) = &mut marked {
                marked.pending.clips.push(crate::marks::Clip {
                    mark,
                    voice: RemoteVoice {
                        id: blob.clone(),
                        unique_id: blob.clone(),
                        size: Some(size),
                        duration: clip.duration.unwrap_or(0),
                    },
                });
            }
            state.add_blob(
                blob,
                Blob {
                    bytes: Arc::new(clip.bytes),
                    mime: clip.mime,
                    owner: true,
                    topic: input.topic.clone(),
                    file_name: clip.file_name,
                    duration: clip.duration,
                },
            )?;
        }
        let group = (input.attachments.len() > 1).then(|| format!("m{id}"));
        let attachment_count = input.attachments.len();
        let mut updates = Vec::new();
        let mut blobs = Vec::new();
        for (index, attachment) in input.attachments.into_iter().enumerate() {
            let size = attachment.size();
            let kind = attachment.kind;
            let kept_upload = attachment.video.is_some();
            let duration = attachment.duration;
            let reference = self.keep_owner_attachment(
                &mut state,
                id,
                index,
                attachment,
                &input.topic,
                marked.is_none(),
            )?;
            let blob = reference.id.clone();
            blobs.push((kind, reference.clone()));
            let mut update = incoming(destination.clone());
            match kind {
                AttachmentKind::Photo => {
                    update.photo = Some(RemotePhoto {
                        id: blob.clone(),
                        unique_id: blob.clone(),
                        size: Some(size),
                    })
                }
                AttachmentKind::Document | AttachmentKind::Video => {
                    update.document = Some(RemoteDocument {
                        id: blob.clone(),
                        unique_id: blob.clone(),
                        size: Some(size),
                        file_name: reference.file_name.clone(),
                        mime_type: Some(reference.mime.clone()),
                        kept: kept_upload,
                        video: kind == AttachmentKind::Video,
                    })
                }
                AttachmentKind::Voice => {
                    update.voice = Some(RemoteVoice {
                        id: blob.clone(),
                        unique_id: blob.clone(),
                        size: Some(size),
                        duration: duration.unwrap_or(0),
                    })
                }
            }
            update.media_group_id = group.clone();
            // Every member is queued here at once: nothing more will arrive.
            update.album_size = group.as_ref().map(|_| attachment_count);
            updates.push(update);
        }
        if updates.is_empty() {
            updates.push(incoming(destination.clone()));
        }
        let message_id = id.to_string();
        for (index, update) in updates.iter_mut().enumerate() {
            // Album members after the first get their own exact message IDs.
            update.message_id = Some(if index == 0 {
                message_id.clone()
            } else {
                format!("{message_id}{index:02}")
            });
            update.sequence = state.next_id() as i64;
        }
        let first = &mut updates[0];
        first.text = match (&page, &input.text, &input.page_marks) {
            (_, text, Some(marked)) => {
                Some(crate::page_marks::prompt(text.as_deref(), &marked.block))
            }
            (Some((title, path)), Some(text), None) => Some(page_prompt(title, path, text)),
            _ => input.text.clone(),
        };
        first.reply_to = reply_to;
        first.reply_photo = reply_photo;
        first.reply_document = reply_document;
        first.reply_voice = reply_voice;
        first.reply_text = reply_text;
        first.marks = marked.as_ref().map(|marked| marked.pending.clone());
        let kind = match blobs.as_slice() {
            // Marked pictures go to the agent; the message shows the marks.
            _ if marked.is_some() => Kind::Text,
            [] => Kind::Text,
            [(AttachmentKind::Photo, _)] => Kind::Image,
            [(AttachmentKind::Voice, _)] => Kind::Voice,
            [(AttachmentKind::Document, _)] => Kind::Document,
            [(AttachmentKind::Video, _)] => Kind::Video,
            _ => Kind::Album,
        };
        let mut message = wire::Message::new(
            message_id.clone(),
            input.topic,
            Sender::Owner,
            ts,
            kind,
            input.text.unwrap_or_default(),
        );
        if let Some(marked) = marked {
            message.marks = input.marks;
            message.marked = marked.marked;
            message.spoken = spoken;
            // A spoken send's key comes with its transcripts, once it went.
            if marked.pending.clips.is_empty() {
                message
                    .same
                    .push(crate::marks::key(&marked.pending.block()));
            }
        } else {
            message.blobs = blobs.into_iter().map(|(_, blob)| blob).collect();
        }
        if let Some(marked) = input.page_marks {
            message.same.push(crate::page_marks::key(&marked.block));
            message.page_marks = marked.shown;
        }
        message.client_id = Some(input.client_id);
        message.reply_to = input.reply_to;
        message.page = page.map(|(title, _)| title);
        state.push_message(message);
        state.incoming.extend(updates);
        drop(state);
        self.changed.notify_all();
        Ok(message_id)
    }

    /// Queue an authenticated button press on an exact agent message.
    pub(crate) fn press(
        &self,
        connection: u64,
        topic: Option<String>,
        message: &str,
        data: &str,
    ) -> Result<()> {
        let mut state = self.lock();
        let destination = state
            .destination(topic.as_deref())
            .context("Unknown or deleted app topic")?;
        let target = state
            .message(&topic, message)
            .context("The message is no longer available")?;
        ensure!(target.offers(data), "That choice is no longer offered");
        let id = state.register_callback(connection);
        let mut update = incoming(destination);
        update.sequence = state.next_id() as i64;
        update.callback = Some(crate::Callback {
            id,
            data: data.into(),
            message_id: message.into(),
        });
        state.incoming.push_back(update);
        drop(state);
        self.changed.notify_all();
        Ok(())
    }
}

fn incoming(destination: Destination) -> crate::Incoming {
    crate::Incoming {
        authorized: true,
        ..crate::Incoming::new(destination)
    }
}

/// A voice recording's length in whole seconds, rounded up, measured by
/// decoding it within bounds.
pub(crate) fn measure_voice(bytes: &[u8], stop: &AtomicBool) -> Result<u32> {
    let audio = muxscope_transcription::Audio::from_bytes(bytes.to_vec())?;
    let seconds = audio
        .seconds(stop, Instant::now() + Duration::from_secs(60))
        .context("The voice recording could not be measured")?;
    Ok((seconds.ceil() as u32).max(1))
}

pub(crate) fn validate_upload(kind: AttachmentKind, mime: &str, bytes: &[u8]) -> Result<()> {
    match kind {
        AttachmentKind::Photo => {
            ensure!(
                bytes.len() <= muxscope_media::MAX_IMAGE_BYTES,
                "Photos must be at most 8 MiB"
            );
            muxscope_media::Image::from_bytes(bytes.to_vec())
                .map(|_| ())
                .context("Photos must be JPEG, PNG, or WebP")
        }
        AttachmentKind::Voice => {
            muxscope_transcription::Audio::from_bytes(bytes.to_vec()).map(|_| ())
        }
        AttachmentKind::Video => bail!("A video is uploaded first"),
        AttachmentKind::Document => {
            ensure!(
                !bytes.is_empty() && bytes.len() <= crate::MAX_DOCUMENT_BYTES,
                "Documents must be at most 20 MiB"
            );
            ensure!(
                mime.len() <= 128 && !mime.chars().any(char::is_control),
                "Invalid document type"
            );
            Ok(())
        }
    }
}

pub(crate) mod live;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod fixtures;
