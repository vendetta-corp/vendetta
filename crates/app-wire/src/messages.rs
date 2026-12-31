//! Chat messages, origins, refs, timers, alerts, and progress deltas.

use crate::*;
use serde::{Deserialize, Serialize};
use typeshare::typeshare;

#[typeshare]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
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
    /// The log rows this becomes, by their `source`: the row takes its place, and nothing is matched
    /// by words. A running turn has one for each of `responses`, `""` where there is none; that is
    /// the row of its text, and each tool line's own row has the line's key ([`EDIT_MARK`]). Each
    /// message of a final reply names the reply's one row. An owner's message names its own from before
    /// the agent gets it where the harness's bridge tells the log, else once it was read. Empty on what never becomes a row, as a notice.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<String>,
    /// When each of `sources` was said, as the row will have it in `ts`: by the clock of the
    /// computer the chat runs on, unlike this message's own `ts`. 0 where that is not known.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub said: Vec<Millis>,
    /// The chat in the log that `sources` and `call` are of, its `LogChat::id`: a chat can get
    /// another, and what was said before that is not in it. It comes with the first of them, in a
    /// whole `edit` where they come later than the message: a `progress` event never changes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_chat: Option<String>,
    /// The code changes a running turn's tool calls make, live and in
    /// memory only: each `key` is the one the tool line of a `responses`
    /// entry carries ([`EDIT_MARK`]). Never sent to a device that turned live
    /// diffs off, never stored.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edits: Vec<LiveEdit>,
    /// The page with the turn's full uncommitted changes, `vendetta://page/diff/work-ID`,
    /// where the agent has a change to show.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edits_link: Option<String>,
    /// A `progress_card`'s plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<Progress>,
    /// A `progress_update`'s change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress_update: Option<ProgressUpdate>,
    /// The Progress item an owner message replied to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress_item: Option<ProgressItemRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub buttons: Vec<Vec<Button>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<Question>,
    /// The answer the agent took, on its receipt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered: Option<Answered>,
    /// A permission dialog, on the message holding its buttons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<Approval>,
    /// A request for a secret, on the message holding its buttons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<SecretCard>,
    /// The tool call a question or a permission dialog is about, by its key, on their message (not
    /// in `approval`, which an older app would refuse whole) and on the `answered` one. The card
    /// stands after the row with that `source`, or last while there is none, and is always drawn
    /// while it is open. Once closed it goes with that row's `failed` or a `decision` row with this
    /// `call`. Absent where the harness names no call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call: Option<String>,
    /// The approval's Always allow, beside its buttons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub always: Option<AlwaysAllow>,
    /// The approval's Deny takes the owner's words as its press's `value`, as a plan's Reject does.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deny_words: bool,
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
    /// Why the worker refused this owner message, on a `rejected` outcome; on
    /// a `waiting` receipt, what it waits for, where Vendetta knows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Whether the agent has read an accepted owner prompt; absent when
    /// untracked or unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<Receipt>,
    /// While it waits, the owner may cancel it: `press` with `data: "n:cancel"`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cancellable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edited: Option<Millis>,
    /// What an owner voice note said, once transcribed and submitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript: Option<String>,
    /// The owner interrupted the agent's turn from the app after this message, the chat's newest then.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interrupted: bool,
    /// Read back from the agent's transcript: never unread.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub history: bool,
    /// A worker's note, such as an agent reloaded for new tools, or anything
    /// a muted agent's chat gets but an approval: a message that never
    /// pushes, counts as unread, or badges.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quiet: bool,
    /// A manager's reply to a team update it did not flag, while its updates
    /// are quiet: `quiet` too. Clients fold each run of these, with the team
    /// updates that started them, into one row.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub routine: bool,
    /// Web links in the text, in order and without repeats.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<String>,
    /// Content keys: what a message says and which files it brings, by which its row in the message
    /// log is known.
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
    /// reply: what `vendetta://conversation/HASH/reply/ANCHOR` names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<String>,
    /// The `vendetta://conversation/…` links in the text, in order and
    /// without repeats.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refs: Vec<Ref>,
    /// Who sent an owner-side message the owner did not; absent when the
    /// owner sent it, or it is unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<Origin>,
    /// Extra metadata on a root-chat notice: the computer that raised it and
    /// what a tap opens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<Notice>,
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
    /// The owner's marks on lines of plugin pages, such as a diff.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub page_marks: Vec<PageMarkShown>,
    /// A note between the people of a shared chat, never the agent's: who
    /// wrote it and whom it mentions. Its message is `from` `owner`, with no
    /// delivery, receipt, or Resend.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<Note>,
    /// Of a message in a group chat, which only the message log has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub in_group: Option<InGroup>,
}

/// A note between the people of a shared chat.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Note {
    pub by: NotePerson,
    pub mentions: Vec<NotePerson>,
}

/// A person of a shared chat: their name on this host, what a note's
/// `mentions` name, and their display name.
#[typeshare]
#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct NotePerson {
    pub name: String,
    pub display_name: String,
    /// This person, on a note's `by` or `mentions`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub me: bool,
}

/// A spoken note on a marked send, or its spoken text.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Spoken {
    /// The mark it is the note of; absent for the message's own text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark: Option<u32>,
    /// The recording, while the server keeps it.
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
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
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
    /// The `sources` of `responses`, one each; empty where none has one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<String>,
    /// The `said` of `responses`, one each, as `sources`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub said: Vec<Millis>,
    /// Every response that is thinking, by index, ascending.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub thinking: Vec<u32>,
    /// The message's web links and references after the change, in full.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refs: Vec<Ref>,
    /// The live edits that are new or changed, each replacing the held one
    /// with its `key`; an update with no `files` changes only its status.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edits: Vec<LiveEdit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edits_link: Option<String>,
    pub edited: Millis,
}

/// Why a chat may lack messages (`Topic::lacks`): one from before the server started, which the
/// message log has nothing of.
#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TopicLacks {
    /// The server does not know yet whether the log has it.
    Loading,
    /// The log does not have it yet; its conversation may still be read.
    Unsaved,
    /// The log has nothing of it, and its computer (`Topic::worker`) is away: whether it has the
    /// conversation can't be known until it is back.
    Away,
    /// No worker has its conversation any more.
    Missing,
    /// The log of its computer can't be read, so whether it has the chat is not known.
    Unreadable,
    /// The chat has no agent: the one started for it is gone, or was never joined to it.
    Unconnected,
}

impl TopicLacks {
    /// Whether its log has yet to be read.
    pub fn is_open(self) -> bool {
        matches!(self, Self::Loading | Self::Unreadable)
    }
}

/// A client's request for a message's current copy, when a `progress` event
/// does not apply to the copy it holds.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GetMessage {
    /// Absent for the root chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    pub id: String,
}

/// What became of an owner's message, by its ID alone, as the server may no
/// longer hold the message: the `receipt` event, and each entry of a
/// snapshot's `waiting`.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct MessageReceipt {
    /// Absent for the root chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    pub id: String,
    /// Absent when nobody knows any more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<Receipt>,
    /// As the message's own.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cancellable: bool,
    /// What a waiting one waits for, as the message's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// The reply to `get_message`, to that connection alone and without `seq`:
/// the message as it is now, absent when the server no longer holds it.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct MessageCopy {
    /// Absent for the root chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<Message>,
}

/// What tapping a root-chat notice opens (`Notice::target`). `kind` is
/// `"resources"` (Resources), `"project"` (`name` the project), or `"topic"`
/// (`name` the chat); any other `kind` shows the text without a tap.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct NoticeTarget {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// Extra metadata on a root-chat notice (`Message::notice`): the computer that
/// raised it and what a tap opens.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Notice {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<NoticeTarget>,
}

/// Who sent an owner-side message in the owner's place, or what sounded a
/// root-chat alert or timer (`plugin` or `process`).
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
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

/// What of a person's sent a prompt: their app or terminal, dictation, a
/// schedule, or one of their agents, named.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OriginVia {
    pub kind: OriginViaKind,
    /// The agent's title, for `agent`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OriginViaKind {
    App,
    Terminal,
    Agent,
    Dictation,
    Schedule,
}

#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OriginKind {
    /// Another agent, through `vendetta agent send`.
    Agent,
    /// Vendetta itself: a manager's brief and its team's updates.
    Worker,
    /// A schedule's run.
    Schedule,
    /// The owner's dictation.
    Dictation,
    /// Another person a share lets prompt (docs/protocol.md, "People and shares"):
    /// `name` is their display name.
    Person,
    /// A plugin (`plugin_prompt`): `name` is its label, such as "Changes".
    /// On a root-chat alert or timer: the plugin that sounded it, `name` its name.
    Plugin,
    /// On a root-chat alert or timer: the process that sounded it, `name` its
    /// systemd unit or program.
    Process,
}

/// A link to another agent's chat, or to one final reply in it.
#[typeshare]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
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
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Timer {
    /// The alert's ID, which `timer` requests name.
    pub id: String,
    pub ends_ms: Millis,
    pub state: TimerState,
}

#[typeshare]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TimerState {
    Running,
    Done,
    Cancelled,
}

/// The sounds an agent's alert can make.
#[typeshare]
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum AlertSound {
    #[default]
    Ping,
    Chime,
    Bell,
    Alarm,
}
impl Message {
    pub fn new(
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
            sources: Vec::new(),
            said: Vec::new(),
            log_chat: None,
            edits: Vec::new(),
            edits_link: None,
            progress: None,
            progress_update: None,
            progress_item: None,
            buttons: Vec::new(),
            question: None,
            answered: None,
            approval: None,
            secret: None,
            call: None,
            always: None,
            deny_words: false,
            reply_prompt: false,
            reply_to: None,
            blobs: Vec::new(),
            client_id: None,
            outcome: None,
            reason: None,
            receipt: None,
            cancellable: false,
            edited: None,
            transcript: None,
            interrupted: false,
            history: false,
            quiet: false,
            routine: false,
            links: Vec::new(),
            same: Vec::new(),
            alert: None,
            page: None,
            timer: None,
            anchor: None,
            refs: Vec::new(),
            origin: None,
            notice: None,
            rev: 0,
            marks: Vec::new(),
            marked: Vec::new(),
            spoken: Vec::new(),
            page_marks: Vec::new(),
            note: None,
            in_group: None,
        }
    }

    pub fn has_buttons(&self) -> bool {
        self.buttons.iter().any(|row| !row.is_empty())
    }

    pub fn offers(&self, data: &str) -> bool {
        self.buttons
            .iter()
            .flatten()
            .any(|button| button.data == data)
            || self
                .always
                .as_ref()
                .is_some_and(|always| always.data == data)
    }
}
