//! The app protocol's wire types (docs/app-protocol.md). Items marked
//! `#[typeshare]` generate the web client's `web/src/kit/wire.ts` and the iOS
//! kit's `Wire.swift`; `wire_types_are_current` fails while those are stale.
//!
//! The server derives what clients show (clean titles, question cards, plans,
//! button roles, links, and history match keys), so clients only render.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use typeshare::typeshare;

/// What a media key starts with; text keys are hex.
pub(crate) const MEDIA_KEY: &str = "r";

/// The content key of a photo or video a final reply attached: the same for
/// its live message and its reply's history copy, which carries it as a blob.
pub(crate) fn media_key(anchor: &str, blob: &str) -> String {
    let digest = Sha256::digest(format!("agent\nmedia\n{anchor}\n{blob}"));
    let hex: String = digest[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("{MEDIA_KEY}{hex}")
}

/// Milliseconds since the Unix epoch.
pub(crate) type Millis = i64;
/// An event sequence number.
pub(crate) type Seq = u64;
/// A message revision: from the hub's clock-based IDs, so below 2^53.
pub(crate) type Rev = u64;

#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sender {
    Agent,
    Owner,
}

#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Text,
    Image,
    /// An agent's video: its one blob streams through `media`.
    Video,
    /// An agent's audio file: its one blob streams through `media`.
    Audio,
    /// The agent's reply read aloud: an in-memory blob, through `fetch`.
    Speech,
    Voice,
    Document,
    Album,
}

/// How a message's text is shown.
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextFormat {
    Plain,
    Markdown,
    /// A question menu; `question` carries it as a card.
    Question,
    /// A running turn: `responses`, then `plan` or `footer`.
    Progress,
    /// Literal text with `bold` ranges.
    Styled,
}

#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Accepted,
    Rejected,
}

/// What became of an owner prompt the agent accepted.
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Receipt {
    /// Not yet in the agent's input.
    Waiting,
    /// The agent has it: it started a turn or joined the running one.
    Read,
    /// The agent will never read it; the owner may send it again.
    Dropped,
}

/// What an agent is doing, from the router's leading status symbol.
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TopicState {
    Approval,
    Question,
    Running,
    Idle,
    /// Started, and its provider has yet to report anything.
    Starting,
    Unknown,
    Exited,
}

/// A button that confirms something irreversible, or backs out.
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ButtonRole {
    Destructive,
    Cancel,
}

#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Button {
    pub text: String,
    pub data: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<ButtonRole>,
}

/// Literal text with bold UTF-16 ranges.
#[typeshare]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Styled {
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bold: Vec<[u32; 2]>,
}

/// An attachment; `fetch` returns its bytes.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BlobRef {
    pub id: String,
    pub mime: String,
    pub size: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_name: Option<String>,
    /// Seconds of a voice note or spoken reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<u32>,
    /// Milliseconds of a video or audio file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u32>,
    /// A video's frames a second: its first video track's samples over
    /// their length, a variable rate's average, to three decimals.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_rate: Option<f64>,
    /// A video's timed text tracks, in link order: each streams through
    /// `media` as WebVTT.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subtitles: Vec<Subtitle>,
}

/// A video's timed text track, kept as normalized WebVTT.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subtitle {
    /// The kept copy, `m-` and 32 hex digits.
    pub id: String,
    /// The file as the agent named it.
    pub file_name: String,
    pub role: SubtitleRole,
    /// What clients call it: the link's text, the name's words, or the role.
    pub label: String,
    /// A language tag from the file's name, such as `en` or `pt-BR`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// Its cues; 0 once the copy is gone.
    pub cues: u32,
}

/// What a track's text is, which says what a change to it means.
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubtitleRole {
    /// The voice-over's words: a changed line is voiced again.
    Narration,
    /// Text drawn on the frames.
    Onscreen,
    /// Captions.
    Subtitles,
}

/// What a cue mark suggests doing to its cue.
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CueEdit {
    /// Its text becomes `suggest`.
    Change,
    /// It goes.
    Remove,
    /// A new cue with `suggest` follows cue `cue`, from `at_ms`.
    Add,
}

/// The owner's note on a place in a photo, video, or audio file: a region of a
/// photo, a frame (`at_ms`) or segment (`start_ms`..`end_ms`) of a video,
/// optionally with a region on it, or a time or segment of an audio file, with
/// no region; or a cue of a video's track (`track`, `cue`), with a suggested
/// change to it (`cue_edit`, `suggest`) or a note alone. Coordinates are 0..1 of the image as displayed, from
/// its top left.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mark {
    /// Its shown order, 1 to N across the message.
    pub number: u32,
    /// The blob it marks: on a stored message, the server's `m-` copy.
    pub blob: String,
    #[serde(default)]
    pub note: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_ms: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_ms: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_ms: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rect: Option<MarkRect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<MarkStroke>,
    /// The subtitle track of `blob` a cue mark is on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<String>,
    /// Its cue's number in the track, from 1; for an added cue, the cue it
    /// follows (0 before the first).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cue: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cue_edit: Option<CueEdit>,
    /// The owner's wording for a changed or added cue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suggest: Option<String>,
}

#[typeshare]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MarkRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// A freehand highlight: `width` is a fraction of the image's width.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MarkStroke {
    pub width: f64,
    pub points: Vec<[f64; 2]>,
}

#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionOption {
    pub number: u32,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub recommended: bool,
    pub selected: bool,
    /// The button data that picks this option.
    pub data: String,
}

/// One page of a native question menu.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    /// The page's place among several questions; absent on the review page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steps: Option<u32>,
    /// The review page lists every answer before submitting.
    pub review: bool,
    pub prompt: String,
    pub multi: bool,
    /// No options: the answer is typed.
    pub freeform: bool,
    pub options: Vec<QuestionOption>,
    /// Custom, note, done, back, submit, and cancel, in that order.
    pub actions: Vec<Button>,
    /// The custom answer and note given so far.
    pub extras: Vec<String>,
    /// Picking an option answers at once.
    pub submits_on_pick: bool,
    /// The menu takes no more answers: answered, cancelled, or resolved in the
    /// agent's terminal. Its buttons are gone.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub resolved: bool,
}

/// What the owner answered to an agent's question, once the agent took it.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answered {
    /// Cancelled instead of answered.
    pub cancelled: bool,
    pub items: Vec<AnsweredItem>,
}

/// One question of an answer, as asked, with what was picked or typed.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnsweredItem {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    pub question: String,
    /// The options picked, in their order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStatus {
    Pending,
    Active,
    Done,
    Blocked,
    Abandoned,
}

#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanItem {
    pub text: String,
    pub status: PlanStatus,
}

#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanPhase {
    pub name: String,
    pub items: Vec<PlanItem>,
}

/// The agent's todo list during a turn.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    pub title: String,
    pub done: u32,
    pub total: u32,
    pub phases: Vec<PlanPhase>,
}

#[typeshare]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub id: String,
    /// Absent for the root chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    pub from: Sender,
    pub ts: Millis,
    pub kind: Kind,
    pub text: String,
    pub format: TextFormat,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bold: Vec<[u32; 2]>,
    /// Each separate agent response of a running turn, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub responses: Vec<String>,
    /// Which `responses` are the agent's thinking, by index, ascending.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub thinking: Vec<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<Plan>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub footer: Option<Styled>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub buttons: Vec<Vec<Button>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<Question>,
    /// The answer the agent took, on its receipt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered: Option<Answered>,
    /// The agent waits for a typed reply to this message.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reply_prompt: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blobs: Vec<BlobRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<Outcome>,
    /// Why the worker refused this owner message, on a `rejected` outcome.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Whether the agent has read an accepted owner prompt; absent when
    /// untracked or unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<Receipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited: Option<Millis>,
    /// What an owner voice note said, once transcribed and submitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript: Option<String>,
    /// The owner interrupted the agent's turn from the app after this message, the chat's newest then.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interrupted: bool,
    /// Read back from the agent's transcript: never unread, and a live copy wins.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub history: bool,
    /// Web links in the text, in order and without repeats.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<String>,
    /// Content keys: a history message sharing one with a live message is
    /// the same message.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub same: Vec<String>,
    /// An agent's alert: clients play this sound when the message arrives
    /// live, even with notifications muted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alert: Option<AlertSound>,
    /// The title of the page an owner message was sent from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<String>,
    /// An agent's timer: a countdown to an alert, edited when it rings or
    /// is cancelled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timer: Option<Timer>,
    /// The reply's reference anchor, on the first message of each agent final
    /// reply: what `muxscope://conversation/HASH/reply/ANCHOR` names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<String>,
    /// The `muxscope://conversation/…` links in the text, in order and
    /// without repeats.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refs: Vec<Ref>,
    /// Who sent an owner-side message the owner did not; absent when the
    /// owner sent it, or it is unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<Origin>,
    /// The message's revision: 0 when sent, greater with each change, and
    /// greater across restarts. A `progress` event applies to the revision
    /// it names as its `base`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub rev: Rev,
    /// The owner's marks on the media of the message replied to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<Mark>,
    /// The media `marks` name, in first-mark order: drawn with the marks,
    /// never in the gallery.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marked: Vec<BlobRef>,
    /// The owner's voice in a marked send: one per spoken mark note, and one
    /// without `mark` for the message's own text.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spoken: Vec<Spoken>,
}

/// A spoken note on a marked send, or its spoken text.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Spoken {
    /// The mark it is the note of; absent for the message's own text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark: Option<u32>,
    /// The recording, live only: `fetch` serves it until the plugin restarts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob: Option<BlobRef>,
    /// What it said, once transcribed and sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript: Option<String>,
}

fn is_zero(value: &Rev) -> bool {
    *value == 0
}

/// A running turn's change that only touches its end, sent instead of a full
/// `edit`: the responses from `from` on are replaced by `responses`, with
/// their content keys in `same`. It applies to a held copy whose `rev` is
/// `base` and makes it `rev`; any other copy asks for the message with
/// `get_message`.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProgressDelta {
    /// Absent for the root chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    pub id: String,
    pub base: Rev,
    pub rev: Rev,
    /// The index of the first response replaced; the count when only appending.
    pub from: u32,
    pub responses: Vec<String>,
    /// The content keys of `responses`, one each.
    pub same: Vec<String>,
    /// Every response that is thinking, by index, ascending.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub thinking: Vec<u32>,
    /// The plan and footer stay as they were; otherwise they are as given,
    /// absent being none.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub plan_unchanged: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<Plan>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub footer: Option<Styled>,
    /// The message's web links and references after the change, in full.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refs: Vec<Ref>,
    pub edited: Millis,
}

/// A client's request for a message's current copy, when a `progress` event
/// does not apply to the copy it holds.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetMessage {
    /// Absent for the root chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    pub id: String,
}

/// The reply to `get_message`, to that connection alone and without `seq`:
/// the message as it is now, absent when the server no longer holds it.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MessageCopy {
    /// Absent for the root chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<Message>,
}

/// Who sent an owner-side message in the owner's place.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Origin {
    pub kind: OriginKind,
    /// What to call the sender: "Team update", the sending agent's title,
    /// or the schedule's ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The sending agent's chat, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    /// For a `person`: what of theirs sent it, as their worker says; shown,
    /// never trusted for rights.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<OriginVia>,
}

/// What of a person's sent a prompt: their app or chooser, dictation, a
/// schedule, or one of their agents, named.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OriginVia {
    pub kind: OriginViaKind,
    /// The agent's title, for `agent`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OriginViaKind {
    App,
    Chooser,
    Agent,
    Dictation,
    Schedule,
}

#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OriginKind {
    /// Another agent, through `muxscope agent send`.
    Agent,
    /// Muxscope itself: a manager's brief and its team's updates.
    Worker,
    /// A schedule's run.
    Schedule,
    /// The owner's dictation.
    Dictation,
    /// Another person a share lets prompt (docs/protocol.md, "Shares"):
    /// `name` is their display name.
    Person,
}

/// A link to another agent's chat, or to one final reply in it.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ref {
    /// The link as the text has it.
    pub link: String,
    /// The app chat of that conversation, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    /// The reply's anchor, for a link to one reply.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<String>,
}

/// A countdown an agent set: the alert it ends with sounds at `ends_ms`.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Timer {
    /// The alert's ID, which `timer` requests name.
    pub id: String,
    pub ends_ms: Millis,
    pub state: TimerState,
}

#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimerState {
    Running,
    Done,
    Cancelled,
}

/// The sounds an agent's alert can make.
#[typeshare]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlertSound {
    #[default]
    Ping,
    Chime,
    Bell,
    Alarm,
}

#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Group {
    pub id: String,
    pub name: String,
    /// A project another person shares: their display name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_by: Option<String>,
    /// The project's machine, when it is a container project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<AgentMachine>,
}

/// Whether another person's worker answers.
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeerState {
    Linked,
    /// What it shows is the last it reported, and it takes no input.
    Unreachable,
}

/// A project another person shares with this one, in full.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedFrom {
    /// The sharer's display name.
    pub by: String,
    pub state: PeerState,
}

/// Someone this person shares the project with.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShareTo {
    pub id: String,
    /// Their display name.
    pub name: String,
}

/// A share this person gave (`shares` `list`).
#[typeshare]
// Built by the sharing surfaces (CONTRACT-sharing.md).
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Share {
    pub id: String,
    /// The container project shared.
    pub project: String,
    /// The person's name and display name.
    pub person: String,
    pub name: String,
    pub created_ms: Millis,
}

/// A share another person gave this one.
#[typeshare]
// Built by the sharing surfaces (CONTRACT-sharing.md).
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceivedShare {
    pub id: String,
    pub project: String,
    /// The shared project's group here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    /// The sharer's display name.
    pub by: String,
    pub state: PeerState,
}

/// `shares` `list` and the `shares` event.
#[typeshare]
// Built by the sharing surfaces (CONTRACT-sharing.md).
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shares {
    pub given: Vec<Share>,
    pub received: Vec<ReceivedShare>,
}

/// A person on this computer: an instance, or the admin.
#[typeshare]
// Built by the sharing surfaces (CONTRACT-sharing.md).
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    /// Their name on this computer; what shares name.
    pub name: String,
    pub display_name: String,
    pub admin: bool,
    /// This device's own person.
    pub me: bool,
    pub state: PeerState,
}

/// A slow step's job: an instance or a container project being made,
/// updated, or removed.
#[typeshare]
// Built by the sharing surfaces (CONTRACT-sharing.md).
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    pub kind: JobKind,
    /// The person whose instance it acts in; none for the admin's own
    /// machine, such as an instance being added.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    /// The instance or project it makes or removes.
    pub target: String,
    /// The step it is on, or ended on; one of `steps`. None until the
    /// first step starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<String>,
    pub steps: Vec<String>,
    /// Each of `steps` in words, as this job means it.
    #[serde(default)]
    pub labels: Vec<String>,
    /// `step` in words, or "Starting" before the first.
    #[serde(default)]
    pub step_label: String,
    pub state: JobState,
    /// Why it failed: the step's command and output, for people.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub started_ms: Millis,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_ms: Option<Millis>,
    /// An added person's first pairing code, on their `instance_add` once
    /// done and their Muxscope linked; `pair` makes a new one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pairing: Option<Pairing>,
}

impl Job {
    /// A step's name in words, as its job means it: `image` is "Build the
    /// image", `restart` "Start it after a reboot" in a new project and
    /// "Restart their Muxscope" in an update. The worker's step names are in
    /// src/instances and src/machines/container.rs.
    pub(crate) fn step_title(step: &str, kind: JobKind) -> String {
        use JobKind::*;
        let removing = matches!(kind, InstanceRemove | ProjectRemove);
        let person = matches!(kind, InstanceAdd | InstanceUpdate | InstanceRemove);
        match step {
            // A container project made or recreated.
            "config" => "Write the configuration",
            "image" => "Build the image",
            "clone" => "Clone the repository",
            "claude" => "Connect Claude",
            "create" => "Create the machine",
            "recreate" => "Recreate the machine",
            "restart" if person => "Restart their Muxscope",
            "restart" => "Start it after a reboot",
            "ready" if kind == InstanceAdd => "Mark them ready",
            "ready" => "Ready",
            // A person added, updated, or removed.
            "record" => "Record them",
            "removing" => "Mark them as leaving",
            "units" => "Set up the services that run their Muxscope",
            "folder" if removing => "Remove or keep their folder",
            "folder" => "Write their folder and settings",
            "worker" if removing => "Stop their Muxscope",
            "worker" => "Start their Muxscope",
            "serve" if removing => "Take back their address",
            "serve" => "Give them their address",
            "master" => "Make their Master",
            "machines" if removing => "Remove their containers and volumes",
            "machines" => "Move their stopped machines to the new image",
            "targets" => "Remove their Claude and git access",
            // A container project removed.
            "shares" => "End the shares",
            "container" => "Remove the container",
            "volumes" => "Delete the volumes",
            "forget" if kind == ProjectRemove => "Forget the project",
            "forget" => "Forget them",
            _ => {
                let words = step.replace('_', " ");
                let mut chars = words.chars();
                return chars
                    .next()
                    .map(|first| first.to_uppercase().chain(chars).collect())
                    .unwrap_or_default();
            }
        }
        .to_owned()
    }

    /// The job with its steps in words, as the apps show them.
    pub(crate) fn labelled(mut self) -> Self {
        self.labels = self
            .steps
            .iter()
            .map(|step| Self::step_title(step, self.kind))
            .collect();
        self.step_label = self.step.as_deref().map_or_else(
            || "Starting".to_owned(),
            |step| Self::step_title(step, self.kind),
        );
        self
    }
}

#[typeshare]
// Built by the sharing surfaces (CONTRACT-sharing.md).
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobKind {
    InstanceAdd,
    InstanceUpdate,
    InstanceRemove,
    ProjectCreate,
    ProjectRemove,
    MachineRecreate,
}

#[typeshare]
// Built by the sharing surfaces (CONTRACT-sharing.md).
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Running,
    Done,
    Failed,
}

/// The People `instances` answer: each person's instance, and the picker of
/// what the admin shares with their own container projects (`name: "_machines"`).
#[typeshare]
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstancesResult {
    pub instances: Vec<Instance>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machines_shared: Option<Provider>,
}

/// One person, as the admin's People screen lists it.
#[typeshare]
// Built by the sharing surfaces (CONTRACT-sharing.md).
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Instance {
    pub name: String,
    pub display_name: String,
    pub port: u16,
    /// Their web client's address.
    pub web_url: String,
    /// `ready`, `incomplete: STEP`, or `removing: STEP`.
    pub state: String,
    pub worker_running: bool,
    pub endpoint_up: bool,
    /// Their installed Muxscope matches the admin's.
    pub current: bool,
    pub link: PeerState,
    /// Their projects' names and machines; never their chats.
    pub projects: Vec<InstanceProject>,
    /// Their tailnet address, while the Tailscale plugin serves it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<InstanceAddress>,
    /// What the admin gives them (`origin: "admin"`, each with its switch,
    /// `share` or `unshare`), then their own providers' state, as their
    /// worker last said (`origin: "own"`, no actions).
    pub providers: Vec<Provider>,
}

/// Something a person can connect or is given (docs/app-protocol.md,
/// "Providers"), rendered from this data alone. Clients skip offer kinds,
/// actions, and flow kinds they do not know, and show an unknown status as
/// its `detail`.
#[typeshare]
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Provider {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub icon: ProviderIcon,
    /// `own`: this person connects it; `admin`: the admin gives it.
    pub origin: String,
    pub state: ProviderState,
    /// What a device may do now: `connect`, `disconnect`, `cancel`, `submit`,
    /// `share`, `unshare`, or ones a newer client knows.
    pub actions: Vec<String>,
    pub offers: Vec<ProviderOffer>,
    /// Rows beneath it, such as each skill and MCP server the admin may share.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<ProviderEntry>>,
}

/// One row beneath a provider: grouped by `subtitle`, with a switch from
/// `share`/`unshare` and "Share with everyone" from `share_all`/`unshare_all`
/// (locked on while `everyone`). Clients skip actions they do not know and
/// show an unknown `status` as its `detail`. With `reload`, turning it on asks
/// whether to reload the person's running conversations now.
#[typeshare]
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderEntry {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    /// `shared`, `off`, `unavailable`, `own` (theirs wins), or one a newer client knows.
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default)]
    pub everyone: bool,
    #[serde(default)]
    pub reload: bool,
    pub actions: Vec<String>,
}

/// A symbol from the fixed set (`code`, `git`, `cloud`, `key`, `mic`,
/// `sparkles`, `server`, `person`, `box`; any other is drawn as `box`), or a
/// small PNG or SVG data URL.
#[typeshare]
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderIcon {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
}

#[typeshare]
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderState {
    /// `not_connected`, `connecting`, `connected`, `error`, `shared`, `off`,
    /// `unavailable`, or one a newer client knows.
    pub status: String,
    /// The account's name only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// While `connecting`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow: Option<ProviderFlow>,
}

/// How to connect: `device_code` (show `code`, open `url`), `open_url`, or
/// `secret` (a field labelled `label`, sent with `submit`).
#[typeshare]
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderFlow {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_ms: Option<Millis>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub help_url: Option<String>,
}

/// What a provider serves: `project_source` (New project lists its items,
/// `label`), `git_host` (`hosts`), or a kind a newer client knows.
#[typeshare]
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderOffer {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hosts: Option<Vec<String>>,
}

/// `providers` → `list`, and the `providers` event.
#[typeshare]
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Providers {
    pub version: u32,
    pub providers: Vec<Provider>,
}

/// One item of a project source, from `call` with action `list`.
#[typeshare]
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderItem {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default)]
    pub private: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_ms: Option<Millis>,
    pub clone_url: String,
}

/// Where the Tailscale plugin serves an instance: by port, and at its own
/// name once a tailnet admin approved it.
#[typeshare]
// Built by the sharing surfaces (CONTRACT-ts-services.md).
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceAddress {
    /// `answering` (at its name), `waiting` (for approval), `unavailable`
    /// (its name cannot be served), or `off` (by port only).
    pub state: String,
    /// `svc:muxscope-NAME`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<String>,
    /// The address in use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port_web_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_web_url: Option<String>,
    /// A sentence to show as is: the address, or the one step the owner
    /// takes for an approval.
    pub note: String,
    /// While it waits: the tailnet policy that approves every current name
    /// at once, to show as code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<String>,
}

#[typeshare]
// Built by the sharing surfaces (CONTRACT-sharing.md).
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceProject {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<AgentMachine>,
    /// Its machine runs on an image an earlier install built: true until it
    /// is recreated, which an update does only for a stopped one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_image: Option<bool>,
}

/// A new instance's pairing code, to hand over.
#[typeshare]
// Built by the sharing surfaces (CONTRACT-sharing.md).
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pairing {
    pub code: String,
    /// What the QR code holds.
    pub qr: String,
    pub web_url: String,
    pub expires_ms: Millis,
}

/// A container project (`projects` `list`).
#[typeshare]
// Built by the sharing surfaces (CONTRACT-sharing.md).
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContainerProject {
    pub name: String,
    pub state: ContainerState,
    /// The person's checkout it was cloned from.
    pub repo: String,
    pub origin: ContainerOrigin,
    /// It runs the image the person's Muxscope builds now.
    pub image_current: bool,
    pub memory: String,
    /// Live agents in it.
    pub agents: u32,
    /// Its branches not yet fetched into `repo`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unfetched: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shares: Vec<ShareTo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[typeshare]
// Built by the sharing surfaces (CONTRACT-sharing.md).
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContainerState {
    Running,
    Stopped,
    Unreachable,
    Unavailable,
    /// Listed, not made yet (a job may be making it).
    Absent,
}

/// How a container project began.
#[typeshare]
// Built by the sharing surfaces (CONTRACT-sharing.md).
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContainerOrigin {
    Existing,
    New,
    Clone,
}

/// The admin's Claude proxy (`claude_login`, CONTRACT-proxy.md): the login's
/// expiry and each target's state and use, never a token.
#[typeshare]
// Shown by the apps' Settings (CONTRACT-proxy.md).
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClaudeLogin {
    pub plugin: ProxyPlugin,
    /// The admin's login as the proxy reads it; `None` while it is not running.
    pub source: Option<LoginSource>,
    pub targets: Vec<LoginTarget>,
}

#[typeshare]
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxyPlugin {
    Running,
    /// `[plugins.claude-proxy]` is off, or the plugin is restarting.
    Unavailable,
}

#[typeshare]
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginSource {
    /// The admin's login is there.
    pub present: bool,
    /// When its access token expires; Claude refreshes it.
    pub expires_ms: Option<Millis>,
    /// When the proxy last ran the admin's `claude auth status` to refresh it.
    pub refreshed_ms: Option<Millis>,
    pub refresh: Option<RefreshState>,
}

#[typeshare]
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefreshState {
    Ok,
    Running,
    /// The admin needs to `/login` in their own Claude.
    Failed,
}

/// A machine, or an instance's host Claude, served on a socket of its own.
#[typeshare]
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginTarget {
    /// `machine:NAME`, `instance:NAME`, or `instance:NAME/machine:NAME`.
    pub id: String,
    pub kind: LoginTargetKind,
    pub instance: Option<String>,
    pub machine: Option<String>,
    pub state: LoginTargetState,
    pub last_used_ms: Option<Millis>,
    /// Since the proxy started.
    pub requests: Millis,
    pub input_tokens: Millis,
    pub output_tokens: Millis,
    /// Why it is `error`.
    pub error: Option<String>,
}

#[typeshare]
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoginTargetKind {
    Machine,
    Instance,
}

#[typeshare]
#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoginTargetState {
    /// Its socket is not made yet.
    Waiting,
    Ready,
    /// Used in the last two minutes.
    Active,
    /// A connection from another user was refused in the last hour.
    Refused,
    Error,
}

/// Whether a project machine can be reached (docs/machines.md).
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MachineState {
    Running,
    /// Its container is stopped: its conversations are exited until resumed.
    Stopped,
    /// Its container runs but Muxscope cannot reach it: the state shown is the
    /// last one reported, and the agent takes no input until it is back.
    Unreachable,
    /// The container runtime cannot be used.
    Unavailable,
}

/// The `muxscope.toml` that declares an agent: always running, paused by a
/// stop, failed after a crash loop until the owner starts it.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Declared {
    /// The project folder.
    pub folder: String,
    /// Its id in the file.
    pub id: String,
    pub paused: bool,
    /// Why it failed: `crash_loop` or `start_uncertain`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<String>,
}

impl Declared {
    /// A listing's `declared`.
    pub(crate) fn from_info(declared: &muxscope_protocol::Declared) -> Self {
        Self {
            folder: declared.folder.clone(),
            id: declared.id.clone(),
            paused: declared.paused,
            failed: declared.failed.clone(),
        }
    }

    /// A worker entry's `declared`.
    pub(crate) fn from_entry(entry: &serde_json::Value) -> Option<Self> {
        let declared = entry.get("declared")?;
        Some(Self {
            folder: declared["folder"].as_str()?.to_owned(),
            id: declared["id"].as_str()?.to_owned(),
            paused: declared["paused"] == true,
            failed: declared["failed"].as_str().map(str::to_owned),
        })
    }
}

/// A project's `muxscope.toml`, as `project_files` lists it.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectFile {
    pub folder: String,
    pub project: String,
    /// The file's content hash, which `trust_project` and
    /// `approve_project_item` take back as what the owner was shown.
    #[serde(default)]
    pub hash: String,
    pub state: ProjectFileState,
    /// Whether its folder is trusted. A file that does not check is
    /// `untrusted` with an `error` in an untrusted folder, which nobody can
    /// trust until it checks, and `invalid` in a trusted one, which the owner
    /// can untrust; `missing` is always trusted. Offer Trust only when it is
    /// false and there is no `error`, and Untrust only when it is true.
    #[serde(default)]
    pub trusted: bool,
    /// Why it is invalid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Its agents; the overview leaves them out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agents: Vec<DeclaredAgent>,
    /// Its schedules: the file's as `hash` names it when it checks, else
    /// those in effect.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub schedules: Vec<FileSchedule>,
    /// Agents and schedules added to the trusted file since it was trusted:
    /// none runs until the owner approves it (`approve_project_item`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending: Vec<PendingItem>,
}

/// An agent or schedule a trusted project file added, waiting for approval.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingItem {
    /// `agent` or `schedule`.
    pub kind: String,
    pub id: String,
    /// What approving it starts: the agent, or the schedule.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<DeclaredAgent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<FileSchedule>,
}

/// A schedule a project file declares: when it runs and what it starts,
/// never its prompt.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileSchedule {
    /// Its id in the file.
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cron: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
    /// The declared agent it prompts; absent when it starts `provider` in
    /// `cwd`, new each run or, with `reuse`, its first run's conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    pub provider: String,
    #[serde(default)]
    pub reuse: bool,
    /// The folder it starts in, absolute: the file's `cwd` resolved inside
    /// the project folder. Absent when it prompts a declared agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
}

#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectFileState {
    /// Waiting for the owner to trust its folder: nothing in it runs.
    Untrusted,
    /// It does not check: nothing changed from it.
    Invalid,
    /// Trusted, but gone or empty, as a branch switch leaves it: what it
    /// declared runs on as it was.
    Missing,
    Trusted,
}

/// One agent a project file declares.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeclaredAgent {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub state: DeclaredState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_key: Option<String>,
    /// The id of its declared manager in the same file; absent at the top.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manager: Option<String>,
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// It leads a team.
    #[serde(default)]
    pub manages: bool,
}

#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeclaredState {
    Running,
    Starting,
    /// Waiting to start, or to start again after an exit.
    Waiting,
    /// The owner stopped it; `start_declared` starts it.
    Paused,
    /// It kept exiting, or its start is uncertain; `start_declared` starts it.
    Failed,
    /// An old conversation left running unmanaged after its file changed.
    Superseded,
    /// Added to a trusted file since it was trusted: waits for the owner.
    AwaitingApproval,
    /// Its folder is not trusted.
    Untrusted,
}

/// The project machine an agent runs in; absent for the computer's own.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentMachine {
    pub name: String,
    pub state: MachineState,
}

impl AgentMachine {
    /// A listing's `machine`, when it names a valid machine.
    pub(crate) fn from_info(machine: &muxscope_protocol::Machine) -> Option<Self> {
        muxscope_protocol::valid_machine_name(&machine.name).then(|| Self {
            name: machine.name.clone(),
            state: match machine.state {
                muxscope_protocol::MachineState::Running => MachineState::Running,
                muxscope_protocol::MachineState::Stopped => MachineState::Stopped,
                muxscope_protocol::MachineState::Unreachable => MachineState::Unreachable,
                muxscope_protocol::MachineState::Unavailable => MachineState::Unavailable,
            },
        })
    }

    /// A worker entry's `machine`, when it names a valid machine.
    pub(crate) fn from_entry(entry: &serde_json::Value) -> Option<Self> {
        let machine = entry.get("machine")?;
        let name = machine["name"].as_str()?;
        muxscope_protocol::valid_machine_name(name).then(|| Self {
            name: name.to_owned(),
            state: serde_json::from_value(machine["state"].clone())
                .unwrap_or(MachineState::Unreachable),
        })
    }
}

impl SharedFrom {
    /// A listing's received share, from its typed field.
    pub(crate) fn from_info(shared: &muxscope_protocol::Shared) -> Self {
        Self {
            by: shared.by.clone(),
            state: match shared.state {
                muxscope_protocol::SharedState::Linked => PeerState::Linked,
                muxscope_protocol::SharedState::Unreachable => PeerState::Unreachable,
            },
        }
    }

    /// A worker entry's `shared`, when it names its sharer.
    pub(crate) fn from_entry(entry: &serde_json::Value) -> Option<Self> {
        let shared: muxscope_protocol::Shared =
            serde_json::from_value(entry.get("shared")?.clone()).ok()?;
        (muxscope_protocol::valid_person_name(&shared.person) && !shared.by.is_empty())
            .then(|| Self::from_info(&shared))
    }
}

impl ShareTo {
    /// A listing's given share.
    pub(crate) fn from_given(share: &muxscope_protocol::ShareGiven) -> Self {
        Self {
            id: share.id.clone(),
            name: share.name.clone(),
        }
    }

    /// A worker entry's `shares`; those it cannot read are left out.
    pub(crate) fn from_entry(entry: &serde_json::Value) -> Vec<Self> {
        entry["shares"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|share| serde_json::from_value(share.clone()).ok())
            .map(|share: muxscope_protocol::ShareGiven| Self::from_given(&share))
            .collect()
    }
}

/// Why the worker refused a request about a project machine, before
/// anything reached it: `send_failed` and `*_result` carry it as `reason`
/// beside a `message` for people.
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Refusal {
    #[serde(rename = "machine_stopped")]
    Stopped,
    #[serde(rename = "machine_unreachable")]
    Unreachable,
    #[serde(rename = "machine_unavailable")]
    Unavailable,
    #[serde(rename = "machine_unsupported")]
    Unsupported,
    /// Too many calls into the machine at once: nothing reached it.
    #[serde(rename = "machine_busy")]
    Busy,
    /// The project is not shared with this person.
    #[serde(rename = "share_none")]
    ShareNone,
    /// Only the sharer does this: stop, delete, and the machine's own.
    #[serde(rename = "sharer_only")]
    SharerOnly,
    #[serde(rename = "share_revoked")]
    ShareRevoked,
    /// The sharer's worker cannot be reached.
    #[serde(rename = "peer_unreachable")]
    PeerUnreachable,
    /// What shares do not do: teams or schedules across people, and the like.
    #[serde(rename = "peer_unsupported")]
    PeerUnsupported,
    /// Only container projects and their chats can be shared.
    #[serde(rename = "not_container")]
    NotContainer,
    /// The folder is not a git repository; `make_git` makes it one.
    #[serde(rename = "not_git")]
    NotGit,
    /// Only the admin's devices manage instances.
    #[serde(rename = "admin_only")]
    AdminOnly,
}

impl Refusal {
    /// The reason and sentence of a worker error whose text starts with a
    /// refusal code and `: ` (docs/protocol.md, "Project machines").
    pub(crate) fn parse(text: &str) -> Option<(Self, &str)> {
        let (code, sentence) = text.split_once(": ")?;
        let reason = match code {
            "machine_stopped" => Self::Stopped,
            "machine_unreachable" => Self::Unreachable,
            "machine_unavailable" => Self::Unavailable,
            "machine_unsupported" => Self::Unsupported,
            "machine_busy" => Self::Busy,
            "share_none" => Self::ShareNone,
            "sharer_only" => Self::SharerOnly,
            "share_revoked" => Self::ShareRevoked,
            "peer_unreachable" => Self::PeerUnreachable,
            "peer_unsupported" => Self::PeerUnsupported,
            "not_container" => Self::NotContainer,
            "not_git" => Self::NotGit,
            "admin_only" => Self::AdminOnly,
            _ => return None,
        };
        let sentence = sentence.trim();
        Some((
            reason,
            if sentence.is_empty() {
                reason.sentence()
            } else {
                sentence
            },
        ))
    }

    /// What to tell people when the worker gave no sentence.
    pub(crate) fn sentence(self) -> &'static str {
        match self {
            Self::Stopped => "This agent's machine is stopped.",
            Self::Unreachable => "This agent's machine cannot be reached right now.",
            Self::Unavailable => "The container runtime for this machine cannot be used.",
            Self::Unsupported => "Project machines do not support this.",
            Self::Busy => "This machine is busy; nothing was sent. Try again shortly.",
            Self::ShareNone => "This is not shared with you.",
            Self::SharerOnly => "Only the person who shares it can do this.",
            Self::ShareRevoked => "This is no longer shared with you.",
            Self::PeerUnreachable => "Their Muxscope cannot be reached right now.",
            Self::PeerUnsupported => "Shares do not support this.",
            Self::NotContainer => "Only container projects and their chats can be shared.",
            Self::NotGit => "This folder is not a git repository.",
            Self::AdminOnly => "Only the admin's devices can do this.",
        }
    }
}

/// An agent chat.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Topic {
    pub id: String,
    /// The agent's name, without status symbols, icons, or the project.
    pub title: String,
    pub state: TopicState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    pub master: bool,
    /// The agent manages a team: the chats whose `managed_by` names it.
    pub manager: bool,
    /// The chat of the manager whose team this agent is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_by: Option<String>,
    /// The newest message read on any device.
    pub read: String,
    pub created_ms: Millis,
    /// The picture the owner chose, shown in place of the chat's initials.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<Avatar>,
    /// The tool calls the running agent has started and not yet finished,
    /// oldest first, or with none open the turn's newest, done: live state,
    /// never history.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<ToolCall>,
    /// The pages pinned to this chat, in the order they were pinned.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pins: Vec<Pin>,
    /// The agent is muted: its chat notifies no one, but for its alerts.
    pub muted: bool,
    /// The owner keeps the conversation: auto-delete never removes it.
    pub kept: bool,
    /// Its session reloads for new tools the admin shared once it is idle;
    /// live state, never history.
    pub reload_pending: bool,
    /// When auto-delete will remove this stopped conversation; absent while
    /// it is live, kept, otherwise exempt, or auto-delete is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deletes_ms: Option<Millis>,
    /// The project machine the agent runs in; absent for the computer's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<AgentMachine>,
    /// The project file that declares the agent; absent for any other.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared: Option<Declared>,
    /// Another person shares this chat; absent for one's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared: Option<SharedFrom>,
    /// Who this chat is shared with.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shares: Vec<ShareTo>,
}

/// A page pinned to a chat, as its file now is.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pin {
    /// The page's file name without `.html`; it stays the same as the agent
    /// rewrites the page.
    pub page: String,
    /// The page's `<title>`, or its file name made readable.
    pub title: String,
    /// The blob ID `fetch` returns the page's current content for.
    pub blob: String,
}

/// One tool call, as Claude Code shows it: `⏺ Bash(cargo test)`.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolCall {
    pub name: String,
    /// Its most telling input, shortened to one line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Its result arrived: no call is open, and this was the turn's newest.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub done: bool,
}

/// A chat's picture: exactly one of an emoji or an image.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Avatar {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji: Option<String>,
    /// A blob ID `fetch` returns: a square JPEG, PNG, or WebP.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
}

#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueItem {
    pub id: String,
    pub text: String,
}

/// An agent chat's messages waiting for the end of the agent's turn.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Queue {
    pub topic: String,
    pub items: Vec<QueueItem>,
    /// The item handed to the agent whose turn is still going.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sending: Option<String>,
    /// A refused message stopped the queue until the owner resumes it.
    pub paused: bool,
}

/// What the server offers this device.
#[typeshare]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Features {
    pub personal_hub: bool,
    /// Replies can be read aloud.
    pub narration: bool,
    /// Replies are rewritten for listening, so clients send them whole.
    pub narration_rewrite: bool,
    /// Voice can be transcribed, which spoken marks need.
    #[serde(default)]
    pub transcription: bool,
    /// The most voice one send carries, in seconds: one note, or all of a
    /// marked send's clips together. Clients stop recording there and send.
    pub voice_max_seconds: u32,
    /// The VAPID public key (base64url) a browser subscribes to Web Push
    /// with; absent while Web Push is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web_push_key: Option<String>,
    /// This device's person is the admin: it manages instances (People).
    #[serde(default)]
    pub admin: bool,
    /// The providers layer's version (Settings → Connections, project
    /// sources); absent from a server without it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub providers: Option<u32>,
}

/// The full state, sent when a device cannot resume from its cursor.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub epoch: String,
    pub seq: Seq,
    pub device: String,
    pub features: Features,
    pub groups: Vec<Group>,
    pub topics: Vec<Topic>,
    pub messages: Vec<Message>,
    pub root_read: String,
    pub queues: Vec<Queue>,
}

/// A resumed connection; missed events follow.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Welcome {
    pub epoch: String,
    pub seq: Seq,
    pub device: String,
    pub features: Features,
}

/// A conversation from Muxscope's activity history.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    /// A handle valid until the server lists history again.
    pub id: String,
    pub title: String,
    pub provider: String,
    pub project: String,
    pub state: TopicState,
    pub updated_ms: Millis,
    /// The app chat of this conversation, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    /// Muxscope's identity for the conversation, which notification links hash.
    pub conversation_key: String,
    /// The owner keeps the conversation: auto-delete never removes it.
    pub kept: bool,
    /// When auto-delete will remove this stopped conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deletes_ms: Option<Millis>,
    /// The project machine the agent runs in; absent for the computer's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<AgentMachine>,
    /// The project file that declares the agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared: Option<Declared>,
    /// Another person shares this conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared: Option<SharedFrom>,
}

/// A project a new agent can start in. `projects` lists them most recently
/// used first, as the chooser ranks them.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    pub name: String,
    pub cwd: String,
}

/// A model and effort; `None` leaves the provider's own default.
#[typeshare]
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchChoice {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

/// What a new agent of one provider can run with: suggested models (any
/// other may be typed), its efforts lowest first (none for OpenCode), and
/// what the agents a manager creates run with unless it names its own.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchProvider {
    pub provider: String,
    pub models: Vec<String>,
    pub efforts: Vec<String>,
    pub team: LaunchChoice,
}

/// `agents team_choices` and `set_team_choice`: what the agents a manager
/// creates run with, by provider, unless its create names its own; a part
/// left out is that provider's `team` in `options`.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamChoices {
    pub choices: std::collections::HashMap<String, LaunchChoice>,
}

/// `agents options`: the provider preselected for a new agent, and each
/// launchable provider's choices.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchOptions {
    pub default_provider: String,
    pub providers: Vec<LaunchProvider>,
}

/// The dashboard: agents by what they need, conversations that ended in the
/// last day, the next scheduled runs, and today's personal tasks.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Overview {
    pub as_of_ms: Millis,
    /// A question or an approval, the longest waiting first.
    pub attention: Vec<OverviewAgent>,
    /// The most recent first.
    pub running: Vec<OverviewAgent>,
    /// Waiting for a prompt, the most recent first.
    pub ready: Vec<OverviewAgent>,
    /// Exited in the last day, the newest first.
    pub ended: Vec<OverviewAgent>,
    pub projects: Vec<OverviewProject>,
    pub schedules: OverviewSchedules,
    pub tasks: OverviewTasks,
    /// Project files waiting for trust or invalid.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub project_files: Vec<ProjectFile>,
}

#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverviewAgent {
    /// An ended conversation's history handle, which `resume` takes.
    pub id: String,
    pub title: String,
    pub provider: String,
    pub project: String,
    pub state: TopicState,
    /// What it is doing or asks, when the provider says.
    pub detail: String,
    pub updated_ms: Millis,
    /// Its app chat, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    pub conversation_key: String,
    /// The owner keeps the conversation: auto-delete never removes it.
    pub kept: bool,
    /// When auto-delete will remove this stopped conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deletes_ms: Option<Millis>,
    /// The project machine the agent runs in; absent for the computer's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<AgentMachine>,
    /// The project file that declares the agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared: Option<Declared>,
    /// Another person shares this conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared: Option<SharedFrom>,
    /// A live agent's newest prompts, replies, and in-between text, oldest
    /// first, when it has a transcript.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub peek: Vec<OverviewMessage>,
}

/// One message of an overview peek, as one plain paragraph.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverviewMessage {
    /// The owner's prompt, not the agent's text.
    pub owner: bool,
    /// The agent's text between steps, not a final reply.
    pub response: bool,
    pub text: String,
    pub ts_ms: Millis,
}

#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverviewProject {
    pub name: String,
    pub attention: u32,
    pub running: u32,
    pub ready: u32,
    /// Another person's project shared with the owner: their name, apart
    /// from a project of the owner's own of the same name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
    /// That person's display name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_by: Option<String>,
}

#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverviewSchedules {
    pub available: bool,
    pub worker_running: bool,
    /// Paused schedules, which never appear among the next runs.
    pub paused: u32,
    /// The soonest first.
    pub next: Vec<OverviewSchedule>,
    pub problems: Vec<OverviewSchedule>,
}

/// Why a schedule needs attention.
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleProblem {
    Failed,
    Uncertain,
    Recovery,
}

#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverviewSchedule {
    pub id: String,
    pub provider: String,
    pub project: String,
    /// The prompt's first line.
    pub prompt: String,
    /// A personal hub reminder.
    pub reminder: bool,
    /// From a project's `muxscope.toml`: read-only but for pause and run now.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub file: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_ms: Option<Millis>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<ScheduleProblem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_ms: Option<Millis>,
}

#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverviewTasks {
    /// Off or unreadable: no items, never a partial list.
    pub available: bool,
    pub timezone: String,
    /// Captures still waiting for the Master.
    pub pending: u32,
    /// Overdue, due, or starting by the end of today; overdue first.
    pub items: Vec<OverviewTask>,
}

#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverviewTask {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_ms: Option<Millis>,
    pub all_day: bool,
    pub deadline: bool,
    pub overdue: bool,
}

/// The canvas: every live agent as a window on a board, in one frame per
/// project. Positions and sizes are in terminal cells.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Canvas {
    pub as_of_ms: Millis,
    pub windows: Vec<CanvasWindow>,
    pub frames: Vec<CanvasFrame>,
    /// What started windows besides the owner and other agents.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<CanvasNote>,
}

/// A note on the board for what started agents: a schedule. It sits in the
/// frame of the agents it started, above them; their `parent` is its `key`.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanvasNote {
    pub key: String,
    pub kind: NoteKind,
    /// The schedule's id, which the schedule screens open.
    pub id: String,
    pub title: String,
    pub detail: String,
    pub project: String,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteKind {
    Schedule,
}

#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanvasWindow {
    /// What `canvas_move` takes: the conversation, or the process before
    /// its provider names one.
    pub key: String,
    pub title: String,
    pub provider: String,
    pub project: String,
    pub state: TopicState,
    pub detail: String,
    pub updated_ms: Millis,
    /// Its app chat, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    pub conversation_key: String,
    /// The `key` of the window whose agent launched this one, or of the
    /// note for the schedule that did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    /// It runs in a terminal whose screen `screens` sends; otherwise show
    /// its `peek`.
    pub terminal: bool,
    /// An ended conversation: one that started a live window, or any, when
    /// the client asked for them.
    #[serde(default)]
    pub exited: bool,
    /// The owner keeps the conversation: auto-delete never removes it.
    pub kept: bool,
    /// When auto-delete will remove this stopped conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deletes_ms: Option<Millis>,
    /// The project machine the agent runs in; absent for the computer's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<AgentMachine>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub peek: Vec<OverviewMessage>,
    /// Another person shares this agent; its frame is their project's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared: Option<SharedFrom>,
}

/// What a project's frame shows: its most urgent window.
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FrameState {
    /// A question or an approval.
    Attention,
    Running,
    Ready,
    Unknown,
}

/// A project's frame: its windows' bounds, with room for its header.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanvasFrame {
    pub project: String,
    pub state: FrameState,
    /// The project's own color, 0 to 11: hue `45 + 30 × color` degrees.
    pub color: u32,
    /// The project of the frame above it in the board's tree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    /// Another person's project shared with the owner: their name, which
    /// `canvas_color` takes with the project, apart from a same-named one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
    /// That person's display name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_by: Option<String>,
}

#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanvasMove {
    pub key: String,
    pub x: i32,
    pub y: i32,
}

/// A window's height on this client's board, in rows: in Chat view, its
/// title bar and its whole latest exchange at 80 columns.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CanvasSize {
    pub key: String,
    pub h: u32,
}

/// A chat's terminal screen, as `screens` sends it.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Screen {
    pub topic: String,
    /// Changes whenever the screen does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cols: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<u32>,
    /// Absent when `hash` is the one the client sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<Vec<Vec<ScreenRun>>>,
    /// `no_terminal`, `not_live`, or `error`, when there is no screen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<String>,
}

/// Text in one style. A color is `"0"` to `"15"`, the client's terminal
/// palette, or `"#rrggbb"`.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenRun {
    pub t: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fg: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bg: Option<String>,
    /// Bold.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub b: bool,
    /// Dim.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub d: bool,
    /// Italic.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub i: bool,
    /// Underlined.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub u: bool,
    /// Inverse: foreground and background swapped.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub v: bool,
}

/// A frame of the given `type` with the value's fields.
pub(crate) fn frame<T: Serialize>(kind: &str, value: &T) -> serde_json::Value {
    let mut frame = serde_json::to_value(value).expect("wire types serialize");
    frame["type"] = kind.into();
    frame
}

/// The status symbol the router leads a topic name with, split from the rest.
pub(crate) fn parse_name(name: &str) -> (TopicState, &str) {
    let Some((symbol, rest)) = name.split_once(' ') else {
        return (TopicState::Unknown, name);
    };
    let state = match symbol {
        "⚠" => TopicState::Approval,
        "?" => TopicState::Question,
        "▶" => TopicState::Running,
        "✓" => TopicState::Idle,
        "◌" => TopicState::Starting,
        "○" => TopicState::Unknown,
        "■" => TopicState::Exited,
        _ => return (TopicState::Unknown, name),
    };
    (state, rest)
}

/// A name as people read it: without Nerd Font icons, the `project / `
/// prefix, or provider title markers such as Claude's ✳ and spinner frames.
pub(crate) fn clean_title(name: &str, project: Option<&str>) -> String {
    let visible: String = name
        .chars()
        .filter(|c| !matches!(*c as u32, 0xE000..=0xF8FF | 0xF0000..))
        .collect();
    let mut title = visible.trim();
    if let Some(rest) = project.and_then(|project| {
        title
            .strip_prefix(project)
            .and_then(|rest| rest.strip_prefix(" / "))
    }) {
        title = rest;
    }
    loop {
        let mut chars = title.chars();
        match (chars.next(), chars.next()) {
            (Some(first), Some(' '))
                if matches!(first as u32, 0x2800..=0x28FF) || "✳✱✶✻✽*·•".contains(first) =>
            {
                title = chars.as_str();
            }
            _ => break,
        }
    }
    let title = title.trim_start();
    if title.is_empty() {
        name.trim().to_owned()
    } else {
        title.to_owned()
    }
}

/// Yes on a deletion confirms it; Cancel and No back out.
pub(crate) fn button_role(text: &str, data: &str) -> Option<ButtonRole> {
    let lower = text.to_lowercase();
    if data.starts_with("x:") && data.ends_with(":yes") {
        Some(ButtonRole::Destructive)
    } else if lower == "cancel"
        || lower == "no"
        || data.ends_with(":no")
        || (data.starts_with("a:") && data.ends_with(":deny"))
    {
        Some(ButtonRole::Cancel)
    } else {
        None
    }
}

/// Web links in Markdown or bare text, in order and without repeats.
pub(crate) fn links(text: &str) -> Vec<String> {
    use pulldown_cmark::{Event, Parser, Tag};
    let web = |url: &str| {
        let lower = url.to_ascii_lowercase();
        lower.starts_with("http://") || lower.starts_with("https://")
    };
    let mut found: Vec<String> = Parser::new(text)
        .filter_map(|event| match event {
            Event::Start(Tag::Link { dest_url, .. }) if web(&dest_url) => {
                Some(dest_url.to_string())
            }
            _ => None,
        })
        .collect();
    let mut rest = text;
    while let Some(at) = rest
        .find("https://")
        .into_iter()
        .chain(rest.find("http://"))
        .min()
    {
        let tail = &rest[at..];
        let end = tail
            .find(|c: char| c.is_whitespace() || "<>()[]\"'`".contains(c))
            .unwrap_or(tail.len());
        // Sentence punctuation after a link is not part of it.
        let url = tail[..end].trim_end_matches(['.', ',', ';', ':', '!', '?']);
        if url.len() > "https://".len() {
            found.push(url.to_owned());
        }
        rest = &tail[end.max(1)..];
    }
    let mut seen = std::collections::HashSet::new();
    found.retain(|url| seen.insert(url.clone()));
    found
}

/// What a message shows, one string per separately shown part: a voice note's
/// transcript and each response of a running turn. The agent's transcript
/// records each of these on its own.
fn shown(message: &Message) -> Vec<&str> {
    // A reply's video or audio message shows its link's text at most, which
    // no transcript records on its own: only its media key ties it.
    if matches!(message.kind, Kind::Video | Kind::Audio) {
        return Vec::new();
    }
    if message.format == TextFormat::Progress {
        return message.responses.iter().map(String::as_str).collect();
    }
    let text = match (message.kind, &message.transcript) {
        (Kind::Voice, Some(transcript)) => transcript.as_str(),
        _ => message.text.as_str(),
    };
    vec![text]
}

impl Message {
    pub(crate) fn new(
        id: String,
        topic: Option<String>,
        from: Sender,
        ts: Millis,
        kind: Kind,
        text: String,
    ) -> Self {
        Self {
            id,
            topic,
            from,
            ts,
            kind,
            text,
            format: TextFormat::Plain,
            bold: Vec::new(),
            responses: Vec::new(),
            thinking: Vec::new(),
            plan: None,
            footer: None,
            buttons: Vec::new(),
            question: None,
            answered: None,
            reply_prompt: false,
            reply_to: None,
            blobs: Vec::new(),
            client_id: None,
            outcome: None,
            reason: None,
            receipt: None,
            edited: None,
            transcript: None,
            interrupted: false,
            history: false,
            links: Vec::new(),
            same: Vec::new(),
            alert: None,
            page: None,
            timer: None,
            anchor: None,
            refs: Vec::new(),
            origin: None,
            rev: 0,
            marks: Vec::new(),
            marked: Vec::new(),
            spoken: Vec::new(),
        }
    }

    /// Fills what the server derives from the content: links, references
    /// (without their chats, which the hub knows), and match keys.
    pub(crate) fn derive(&mut self) {
        let sender = match self.from {
            Sender::Agent => "agent",
            Sender::Owner => "owner",
        };
        let parts: Vec<String> = shown(self).into_iter().map(str::to_owned).collect();
        let text = parts.join("\n\n");
        self.links = links(&text);
        self.refs = crate::references::find(&text)
            .into_iter()
            .map(|(link, reference)| Ref {
                link,
                topic: None,
                anchor: reference.anchor,
            })
            .collect();
        // Media keys tie a reply's photos and videos to it; they come from
        // the reply, not from what the message shows, so they are kept.
        let media: Vec<String> = self
            .same
            .iter()
            .filter(|key| key.starts_with(MEDIA_KEY))
            .cloned()
            .collect();
        self.same = parts
            .iter()
            .map(|text| text.trim())
            .filter(|text| !text.is_empty())
            .map(|text| {
                let digest = Sha256::digest(format!("{sender}\n{text}"));
                digest[..8]
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect()
            })
            .chain(media)
            .collect();
    }

    pub(crate) fn has_buttons(&self) -> bool {
        self.buttons.iter().any(|row| !row.is_empty())
    }

    pub(crate) fn offers(&self, data: &str) -> bool {
        self.buttons
            .iter()
            .flatten()
            .any(|button| button.data == data)
    }
}

/// A running turn's responses and which of them are thinking.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Responses {
    pub responses: Vec<String>,
    pub thinking: Vec<u32>,
}

/// Splits running-turn text into its responses: U+2029 begins each one, and
/// one beginning with the thinking marker is the agent's thinking.
pub(crate) fn responses(text: &str) -> Responses {
    use muxscope_protocol::THINKING;
    let mut out = Responses::default();
    for part in text.split('\u{2029}') {
        let part = part.trim();
        let thinking = part.starts_with(THINKING);
        let part = part.replace(THINKING, "");
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if thinking {
            out.thinking.push(out.responses.len() as u32);
        }
        out.responses.push(part.to_owned());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use typeshare_core::{
        context::{ParseContext, ParseFileContext},
        language::{CrateName, Language, Swift, TypeScript},
    };

    fn generate(language: &mut dyn Language) -> String {
        let source = include_str!("app_wire.rs").to_owned();
        let parsed = typeshare_core::parser::parse(
            &ParseContext::default(),
            ParseFileContext {
                source_code: source,
                crate_name: CrateName::from("muxscope_messaging"),
                file_name: "app_wire.rs".into(),
                file_path: "src/app_wire.rs".into(),
            },
        )
        .expect("wire types parse")
        .expect("wire types are marked");
        let mut out = Vec::new();
        language
            .generate_types(&mut out, &Default::default(), parsed)
            .expect("wire types generate");
        String::from_utf8(out).expect("generated text")
    }

    /// TypeScript string enums are runtime objects; the client compares plain
    /// strings, so each becomes a union of its values.
    fn string_unions(typescript: &str) -> String {
        let mut out = String::new();
        let mut lines = typescript.lines();
        while let Some(line) = lines.next() {
            let Some(name) = line
                .strip_prefix("export enum ")
                .and_then(|rest| rest.strip_suffix(" {"))
            else {
                out.push_str(line);
                out.push('\n');
                continue;
            };
            let mut values = Vec::new();
            for line in lines.by_ref() {
                if line == "}" {
                    break;
                }
                if let Some((_, value)) = line.split_once(" = ") {
                    values.push(value.trim_end_matches(',').to_owned());
                }
            }
            out.push_str(&format!("export type {name} = {};\n", values.join(" | ")));
        }
        out
    }

    fn mappings(pairs: &[(&str, &str)]) -> std::collections::HashMap<String, String> {
        pairs
            .iter()
            .map(|(rust, other)| (rust.to_string(), other.to_string()))
            .collect()
    }

    /// Regenerates the clients' wire types; `UPDATE_WIRE=1` writes them.
    /// Every step the worker names (src/admin, src/machines/container.rs)
    /// has its own words for its job, and a person's removal never reads
    /// as adding them.
    #[test]
    fn job_steps_are_sent_in_words() {
        use JobKind::*;
        let jobs = [
            (
                ProjectCreate,
                &[
                    "config", "image", "clone", "claude", "create", "restart", "ready",
                ][..],
            ),
            (ProjectRemove, &["shares", "container", "forget"]),
            (MachineRecreate, &["recreate"]),
            (
                InstanceAdd,
                &[
                    "record", "units", "folder", "worker", "serve", "ready", "image", "master",
                ],
            ),
            (
                InstanceUpdate,
                &["image", "units", "folder", "restart", "machines"],
            ),
            (
                InstanceRemove,
                &[
                    "removing", "serve", "machines", "worker", "targets", "folder", "forget",
                ],
            ),
        ];
        for (kind, steps) in jobs {
            for step in steps {
                let fallback = Job::step_title(&format!("{step}_unknown"), kind);
                assert!(fallback.ends_with(" unknown"), "{fallback}");
                if *step != "ready" || kind == InstanceAdd {
                    let mut name = step.to_string();
                    name[..1].make_ascii_uppercase();
                    assert_ne!(Job::step_title(step, kind), name, "{kind:?} {step}");
                }
            }
        }
        assert_eq!(
            Job::step_title("restart", ProjectCreate),
            "Start it after a reboot"
        );
        assert_eq!(
            Job::step_title("restart", InstanceUpdate),
            "Restart their Muxscope"
        );
        assert_eq!(Job::step_title("ready", InstanceAdd), "Mark them ready");
        assert_eq!(
            Job::step_title("forget", ProjectRemove),
            "Forget the project"
        );
        assert_eq!(
            Job::step_title("some_new_step", ProjectCreate),
            "Some new step"
        );
        for step in ["serve", "machines", "worker", "folder"] {
            assert_ne!(
                Job::step_title(step, InstanceRemove),
                Job::step_title(step, InstanceAdd)
            );
        }
        let job: Job = serde_json::from_value(serde_json::json!({
            "id": "j", "kind": "project_create", "target": "p", "step": "image",
            "steps": ["config", "image"], "state": "running", "started_ms": 1,
        }))
        .unwrap();
        let job = job.labelled();
        assert_eq!(job.labels, ["Write the configuration", "Build the image"]);
        assert_eq!(job.step_label, "Build the image");
        let starting = Job { step: None, ..job }.labelled();
        assert_eq!(starting.step_label, "Starting");
    }

    #[test]
    fn wire_types_are_current() {
        const HEADER: &str = "// Generated from plugins/messaging/src/app_wire.rs by its wire_types_are_current test; do not edit.\n";
        let mut swift = Swift {
            prefix: "Wire".into(),
            no_version_header: true,
            type_mappings: mappings(&[("Millis", "Int64"), ("Seq", "UInt64"), ("Rev", "UInt64")]),
            default_decorators: vec!["Equatable".into(), "Sendable".into()],
            ..Default::default()
        };
        let mut typescript = TypeScript {
            no_version_header: true,
            type_mappings: mappings(&[("Millis", "number"), ("Seq", "number"), ("Rev", "number")]),
            ..Default::default()
        };
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let outputs = [
            (
                root.join("web/src/kit/wire.ts"),
                format!("{HEADER}{}", string_unions(&generate(&mut typescript))),
            ),
            (
                root.join("ios/Packages/MuxscopeKit/Sources/MuxscopeKit/Wire.swift"),
                format!("{HEADER}{}", generate(&mut swift)),
            ),
        ];
        let update = std::env::var_os("UPDATE_WIRE").is_some();
        for (path, expected) in outputs {
            if update {
                std::fs::write(&path, &expected).unwrap();
            } else {
                let current = std::fs::read_to_string(&path).unwrap_or_default();
                assert!(
                    current == expected,
                    "{} is stale; run UPDATE_WIRE=1 cargo test -p muxscope-messaging wire_types",
                    path.display()
                );
            }
        }
    }

    #[test]
    fn sharing_types_keep_their_wire_shape() {
        let shares: Shares = serde_json::from_value(serde_json::json!({
            "given": [{"id": "s-1", "project": "groceries",
                       "person": "ana", "name": "Ana", "created_ms": 1}],
            "received": [{"id": "s-2", "project": "site", "group": "7",
                          "by": "Georgi", "state": "unreachable"}]}))
        .unwrap();
        assert_eq!(shares.given[0].project, "groceries");
        assert_eq!(shares.received[0].state, PeerState::Unreachable);
        let origin: Origin = serde_json::from_value(serde_json::json!({
            "kind": "person", "name": "Ana", "via": {"kind": "agent", "name": "Shopper"}}))
        .unwrap();
        assert_eq!(origin.kind, OriginKind::Person);
        let job: Job = serde_json::from_value(serde_json::json!({
            "id": "j1", "kind": "project_create", "instance": "ana", "target": "groceries",
            "step": "image", "steps": ["config", "image", "clone", "create", "ready"],
            "state": "running", "started_ms": 1}))
        .unwrap();
        assert_eq!(job.state, JobState::Running);
        let login: ClaudeLogin = serde_json::from_value(serde_json::json!({
            "plugin": "running",
            "source": {"present": true, "expires_ms": 5, "refreshed_ms": null, "refresh": "failed"},
            "targets": [{"id": "instance:ana/machine:shop", "kind": "machine", "instance": "ana",
                         "machine": "shop", "state": "active", "last_used_ms": 4, "requests": 2,
                         "input_tokens": 10, "output_tokens": 3, "error": null}]}))
        .unwrap();
        assert_eq!(login.targets[0].state, LoginTargetState::Active);
        assert_eq!(login.source.unwrap().refresh, Some(RefreshState::Failed));
        let off: ClaudeLogin = serde_json::from_value(serde_json::json!({
            "plugin": "unavailable", "source": null, "targets": []}))
        .unwrap();
        assert_eq!(off.plugin, ProxyPlugin::Unavailable);
        for (code, reason) in [
            ("sharer_only", Refusal::SharerOnly),
            ("machine_busy", Refusal::Busy),
            ("not_git", Refusal::NotGit),
        ] {
            assert_eq!(Refusal::parse(&format!("{code}: x")), Some((reason, "x")));
        }
        let _ = (
            Person {
                name: "ana".into(),
                display_name: "Ana".into(),
                admin: false,
                me: true,
                state: PeerState::Linked,
            },
            ContainerState::Absent,
            ContainerOrigin::Clone,
            JobKind::InstanceAdd,
        );
        let _: Option<(Instance, InstanceProject, Pairing, ContainerProject)> = None;
    }

    #[test]
    fn titles_drop_markers_icons_and_the_project() {
        assert_eq!(
            clean_title("muxscope / ✳ Fix it", Some("muxscope")),
            "Fix it"
        );
        assert_eq!(clean_title("\u{f121} ⠋ Build", None), "Build");
        assert_eq!(clean_title("Master", None), "Master");
        assert_eq!(clean_title("✳", None), "✳");
        assert_eq!(clean_title("other / x", Some("muxscope")), "other / x");
    }

    #[test]
    fn links_come_from_markdown_and_bare_text_once() {
        assert_eq!(
            links("See [docs](https://a.dev/x) and https://b.dev/y. Again https://a.dev/x"),
            ["https://a.dev/x", "https://b.dev/y"]
        );
        assert!(links("[file](/tmp/x.html)").is_empty());
    }

    #[test]
    fn roles_mark_deletion_and_backing_out() {
        assert_eq!(button_role("Yes", "x:1:yes"), Some(ButtonRole::Destructive));
        assert_eq!(button_role("No", "x:1:no"), Some(ButtonRole::Cancel));
        assert_eq!(
            button_role("Cancel", "q:1:cancel-0"),
            Some(ButtonRole::Cancel)
        );
        assert_eq!(button_role("1", "q:1:0:pick-0:0"), None);
    }

    #[test]
    fn same_keys_match_a_voice_transcript_and_each_response() {
        let message = |from, kind, format, text: &str| Message {
            format,
            ..Message::new("1".into(), None, from, 0, kind, text.into())
        };
        let mut voice = message(Sender::Owner, Kind::Voice, TextFormat::Plain, "");
        voice.transcript = Some(" hello there ".into());
        voice.derive();
        let mut prompt = message(Sender::Owner, Kind::Text, TextFormat::Plain, "hello there");
        prompt.derive();
        assert_eq!(voice.same, prompt.same);
        let mut progress = message(Sender::Agent, Kind::Text, TextFormat::Progress, "");
        progress.responses = responses("\u{2029}First\u{2029} Second ").responses;
        progress.derive();
        let mut second = message(Sender::Agent, Kind::Text, TextFormat::Markdown, "Second");
        second.derive();
        assert_eq!(progress.same.len(), 2);
        assert_eq!(progress.same[1], second.same[0]);
        let mut agent = message(Sender::Agent, Kind::Text, TextFormat::Plain, "hello there");
        agent.derive();
        assert_ne!(agent.same, prompt.same);
        // Thinking responses have content keys like any other.
        let split = responses("\u{2029}\u{FDD0}Hmm\u{2029}\n\n\u{2029}Second");
        progress.responses = split.responses;
        progress.thinking = split.thinking;
        progress.derive();
        assert_eq!(progress.thinking, [0]);
        assert_eq!(progress.same.len(), 2);
        assert_eq!(progress.same[1], second.same[0]);
    }

    #[test]
    fn responses_mark_thinking_by_index_without_the_marker() {
        let split = responses(
            "Before any\n\n\u{2029}\u{FDD0}Weigh it\n\n> carefully\u{2029}\n\n⏺ Bash(ls)\
             \n\n\u{2029}Looking\n\n\u{2029}\u{FDD0}  \u{2029}\n\n\u{2029}\u{FDD0}Then\u{2029}",
        );
        assert_eq!(
            split.responses,
            [
                "Before any",
                "Weigh it\n\n> carefully",
                "⏺ Bash(ls)",
                "Looking",
                "Then"
            ]
        );
        assert_eq!(split.thinking, [1, 4]);
        // A tail cut inside thinking starts with its marker, before or after the ellipsis.
        let cut = responses("\u{FDD0}…\nrest of it\u{2029}\n\n\u{2029}Next");
        assert_eq!(cut.responses, ["…\nrest of it", "Next"]);
        assert_eq!(cut.thinking, [0]);
        let plain = responses("\u{2029}No thinking here");
        assert!(plain.thinking.is_empty());
    }
}
