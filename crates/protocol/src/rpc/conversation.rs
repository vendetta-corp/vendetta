//! Talking to an agent: its messages, progress, questions, approvals,
//! prompts, and interrupts.

use super::{off, request};
use crate::relayed::AgentJobs;
use crate::{Answer, FinalReference, InputBlockReason, ProgressContent};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A cursor at the transcript's end before a prompt is sent, which
/// `read_agent_messages` reads the reply from.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PrepareAgentMessages {
    pub id: String,
}

request!(PrepareAgentMessages = "prepare_agent_messages" => Prepared);

/// What [`PrepareAgentMessages`] answers.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Prepared {
    pub id: String,
    pub cursor: String,
}

/// An agent's todos: the plan it set itself, unless its harness reported a
/// newer list, else the harness's.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadAgentTodos {
    pub id: String,
}

request!(ReadAgentTodos = "read_agent_todos" => AgentTodos);

/// What [`ReadAgentTodos`] answers.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AgentTodos {
    pub id: String,
    /// Its harness reports todos, or it set a plan.
    pub supported: bool,
    pub todos: Option<crate::plan::TodoSnapshot>,
}

/// The question an agent asks through its native bridge.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadAgentQuestion {
    pub id: String,
}

request!(ReadAgentQuestion = "read_agent_question" => AgentQuestion);

/// What [`ReadAgentQuestion`] answers.
#[derive(Clone, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AgentQuestion {
    pub id: String,
    pub question_pending: bool,
    pub question: Option<crate::Question>,
    /// The key of the tool call that asks it, where the harness tells.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call: Option<String>,
    /// Its answers may carry images.
    pub images_supported: bool,
}

/// The permission dialogs a natively bridged agent has open.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadAgentApproval {
    pub id: String,
}

request!(ReadAgentApproval = "read_agent_approval" => AgentApproval);

/// What [`ReadAgentApproval`] answers: its main loop's and its subagents',
/// oldest first, each answered on its own by its id.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AgentApproval {
    pub id: String,
    pub approvals: Vec<crate::relayed::Approval>,
}

/// A dialog a Mod-bridged agent waits on in its terminal that its bridge
/// did not raise.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadAgentDialog {
    pub id: String,
    /// Also what holds the terminal of a harness whose messages go
    /// natively, as omp's: asked once a command typed there was refused.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub screen: bool,
}

request!(ReadAgentDialog = "read_agent_dialog" => AgentDialog);

/// What [`ReadAgentDialog`] answers: null while none is open. Its `answer`
/// says how an app can answer it, absent where only the terminal can. With
/// `unread` its screen could not be read: what was open there before may still
/// be, and `dialog` is only what is known without it.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AgentDialog {
    pub id: String,
    pub dialog: Option<crate::Dialog>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unread: bool,
    /// Why nothing can be typed there though no dialog is open: a draft in its
    /// message box, or a screen not recognised (Codex).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<InputBlockReason>,
    /// The key of the tool call that asks it, where the agent's records say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call: Option<String>,
}

/// Ends an agent's running turn, as Escape or Ctrl+C does.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InterruptAgent {
    pub id: String,
    /// Also a turn that waits on an approval, which goes unanswered: the
    /// owner's alone, as the approval's answer is.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub approval: bool,
    /// Send now on this waiting prompt (its `send_message` id): only while
    /// it still waits; one that already joined the turn leaves it running
    /// (`taken`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<String>,
    /// Only the turn that this message alone began, by the id its harness has
    /// it under: `not_running` while another runs. A harness that can't tell
    /// ends the turn that runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<String>,
}

request!(InterruptAgent = "interrupt_agent" => Interrupted);

/// What [`InterruptAgent`] did.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Interrupted {
    pub id: String,
    pub interrupt_sent: bool,
    #[serde(default, skip_serializing_if = "off")]
    pub rejected: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<InputBlockReason>,
}

/// The calling agent's own plan as clients show it.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AgentPlan {}

request!(AgentPlan = "agent_plan" => Plan);

/// What [`AgentPlan`] answers.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Plan {
    pub conversation_key: String,
    pub supported: bool,
    pub todos: Option<crate::plan::TodoSnapshot>,
}

/// Sets the calling agent's own plan, shown as its todos; none, or no items,
/// clears it.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetAgentPlan {
    pub todos: Option<crate::plan::TodoSnapshot>,
}

request!(SetAgentPlan = "set_agent_plan" => PlanSet);

/// What [`SetAgentPlan`] kept.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PlanSet {
    pub conversation_key: String,
    pub todos: Option<crate::plan::TodoSnapshot>,
}

/// Who sent a prompt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Origin {
    pub kind: OriginKind,
    /// The sending agent's conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_key: Option<String>,
    /// What to call the sender: the sending agent's title, the schedule's ID,
    /// what Vendetta sent ("Team update"), or a person's display name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// For a `person`: what of theirs sent it, as their worker says; shown,
    /// never trusted for rights.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<Via>,
}

/// What of a person's sent a prompt across a share.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Via {
    pub kind: ViaKind,
    /// The agent's title, for `agent`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ViaKind {
    App,
    Terminal,
    Agent,
    Dictation,
    Schedule,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OriginKind {
    /// The chooser, a supervised plugin for an owner message, an owner shell.
    Owner,
    /// Another agent's `vendetta agent send`.
    Agent,
    /// Vendetta itself: a manager's brief, team changes, the relay's updates.
    Worker,
    Schedule,
    Dictation,
    /// Another person, across a share: `name` is their display name, from
    /// the uid of the link it came over.
    Person,
    /// A supervised plugin, through `plugin_prompt`: `name` is its label.
    Plugin,
    /// Relayed from another worker or a sandbox's host, where no agent sent
    /// it and nothing says the owner did: a script, or a plugin by itself.
    Unconfirmed,
}

impl Origin {
    pub fn owner() -> Self {
        Self::of(OriginKind::Owner, None)
    }

    pub fn of(kind: OriginKind, name: Option<String>) -> Self {
        Self {
            kind,
            conversation_key: None,
            name,
            via: None,
        }
    }
}

/// A prompt for an agent, through its input guards.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SendMessage {
    pub id: String,
    pub text: String,
    #[serde(default)]
    pub require_idle: bool,
    /// A schedule or dictation sending for the owner; an agent's own sends
    /// are always the agent's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<Origin>,
    /// The sender's own id of the message, 1 to 64 letters, digits, `-` or
    /// `_`, the same with every try. To an agent listed with
    /// `saves_messages`, the message is saved on its computer before this
    /// answers: it waits there until the agent takes it, and the same id
    /// again sends nothing and answers how it stands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request: Option<String>,
    /// The files the text names, by their paths on the agent's computer, each
    /// written for this message alone in a messaging or `stage_agent_file`
    /// folder: they stay until a saved message was given, and go with one that
    /// never is.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// A sandbox's host alone: the id its log gave the message, 32 hexadecimal digits, for an agent
    /// listed with `takes_given`. The agent gets it under that id, and the same id again gives
    /// nothing and answers what became of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub given: Option<String>,
    /// With `given`: a message of the owner's waits behind this one, so a panel that only shows and
    /// holds this one up is closed.
    #[serde(default, skip_serializing_if = "off")]
    pub owner_waits: bool,
    /// The recordings whose words the text lacks yet, in the order of their places, for an agent
    /// listed with `saves_voice`: the message is saved and waits until `hear_prompt` brings them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recordings: Vec<Recording>,
    /// The owner's own words for a turn of their own, once the agent's turn has ended: they are saved
    /// whatever its harness, and stand in the chat's queue until then (`queue_prompt`).
    #[serde(default, skip_serializing_if = "off")]
    pub after_turn: bool,
}

/// A recording of a message, and where its words go.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Recording {
    /// What the sender, which keeps it, calls it.
    pub id: String,
    /// The byte of the text its words go before. The text itself has no mark there.
    pub at: usize,
    /// They are quoted, as a JSON string.
    #[serde(default, skip_serializing_if = "off")]
    pub quoted: bool,
}

impl Recording {
    /// `text` with `words`, one for each of `recordings`, in their places; none where they don't fit.
    pub fn fill(text: &str, recordings: &[Self], words: &[String]) -> Option<String> {
        if recordings.len() != words.len() {
            return None;
        }
        let mut filled = String::with_capacity(text.len());
        let mut from = 0;
        for (recording, words) in recordings.iter().zip(words) {
            filled.push_str(text.get(from..recording.at)?);
            match recording.quoted {
                true => filled.push_str(&crate::prompt_lines::quoted_json(words)),
                false => filled.push_str(words),
            }
            from = recording.at;
        }
        filled.push_str(text.get(from..)?);
        Some(filled)
    }
}

impl SendMessage {
    /// Whether `given` can be the id a message is given under.
    pub fn is_given(given: &str) -> bool {
        given.len() == 32 && given.bytes().all(|byte| byte.is_ascii_hexdigit())
    }

    /// Whether `request` can be a message's id.
    pub fn is_request(request: &str) -> bool {
        (1..=64).contains(&request.len())
            && request
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    }
}

request!(SendMessage = "send_message" => Sent);

/// What [`SendMessage`] did.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Sent {
    pub id: String,
    pub submitted: bool,
    /// False once submitted: its reply is read with `read_agent_messages`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed: Option<bool>,
    /// Nothing was sent.
    #[serde(default, skip_serializing_if = "off")]
    pub rejected: bool,
    /// Why nothing was sent, or, once `submitted`, why a saved message waits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<SendRefusal>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The prompt's id in `prompts`, when its delivery is followed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery: Option<crate::relayed::Delivery>,
    /// What a command the agent's bridge answered itself says, shown in the
    /// chat as its reply (Claude's info-only panels: `/mcp`, `/memory`, …).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// The read-only panel that held the agent's terminal (`/mcp`, or a
    /// title such as `Settings`), closed with Esc so this could go.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_panel: Option<String>,
    /// Its row in the message log, where that took it before the agent got it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row: Option<GivenRow>,
    /// Of one sent with `given`, `rejected`: the agent's harness was asked, and refused it.
    #[serde(default, skip_serializing_if = "off")]
    pub asked: bool,
}

/// The message log's row of a message sent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GivenRow {
    /// The row's `source`: of one saved before its agent gets it, its `request`; of any other sent
    /// with a `request`, `given_source` of that.
    pub source: String,
    /// The row's `at_ms`; 0 while not known.
    pub ts_ms: i64,
}

/// A running agent's new model, effort, or both, by its handle or
/// conversation key: `set_agent_choice`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetAgentChoice {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

request!(SetAgentChoice = "set_agent_choice" => ChoiceSet);

impl Sent {
    /// Accepted: its reply is still to come.
    pub fn submitted(id: &str) -> Self {
        Self {
            id: id.to_owned(),
            submitted: true,
            completed: Some(false),
            ..Self::default()
        }
    }

    /// Nothing was sent.
    pub fn refused(id: &str) -> Self {
        Self {
            id: id.to_owned(),
            rejected: true,
            ..Self::default()
        }
    }
}

/// Why a prompt was not sent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum SendRefusal {
    Blocked(InputBlockReason),
    /// A code, a colon, and words for the owner, such as `declared: …`.
    Other(String),
}

/// What [`SetAgentChoice`] did.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ChoiceSet {
    /// The agent's handle; null for another worker's or a sandbox's asked by
    /// its conversation key.
    #[serde(default)]
    pub id: Option<String>,
    pub changed: bool,
    /// Not finished: it may yet change, ask, or be refused.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub switching: bool,
    /// Why nothing changed.
    #[serde(default, flatten, skip_serializing_if = "Option::is_none")]
    pub refused: Option<Refused>,
    /// What changed, or may yet.
    #[serde(default, flatten, skip_serializing_if = "Option::is_none")]
    pub applied: Option<ChoiceApplied>,
}

/// Why nothing was sent.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Refused {
    pub rejected: bool,
    pub reason: InputBlockReason,
    pub message: String,
}

/// A model and effort an agent was moved to.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ChoiceApplied {
    /// Its bridge holds the commands behind the running turn.
    pub queued: bool,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// The saved launch a restore repeats took them too.
    pub saved: bool,
    /// Why the saved launch did not.
    pub save_error: Option<String>,
}

/// Who sent a prompt the scheduler submitted from its own process.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecordPrompt {
    pub conversation_key: String,
    pub text_hash: String,
    pub origin: Origin,
}

request!(RecordPrompt = "record_prompt" => Recorded);

/// The prompt's id in `prompts`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Recorded {
    pub prompt: String,
}

/// Withdraws a prompt `send_message` accepted that still waits where its
/// harness holds it (`cancellable` in `prompts`), by its `prompt` id.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CancelPrompt {
    pub prompt: String,
}

request!(CancelPrompt = "cancel_prompt" => Cancelled);

/// What [`CancelPrompt`] did.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Cancelled {
    pub prompt: String,
    pub cancelled: bool,
    /// Why not: `gone`, `delivered`, `never` (no message of that request is here, and one that
    /// still comes is not taken), or why the prompt cannot be withdrawn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Changes the words of a saved message that its agent has not been given
/// yet, by its `prompt` id.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EditPrompt {
    pub prompt: String,
    pub text: String,
}

request!(EditPrompt = "edit_prompt" => Edited);

/// Changes a chat's queue, by the `prompt` id of a message in it (`LogChat.queue`).
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QueuePrompt {
    pub prompt: String,
    pub action: QueueAction,
    /// For `move`: its new place, from 0.
    #[serde(default)]
    pub to: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum QueueAction {
    Move,
    /// The whole queue stands still.
    Pause,
    Resume,
    /// Queues again one that nobody can say arrived, and has the queue go on.
    Again,
    /// Takes all out.
    Clear,
}

request!(QueuePrompt = "queue_prompt" => Edited);

/// What came of transcribing the recordings of a saved message, by its `prompt` id.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HearPrompt {
    pub prompt: String,
    pub came: Hearing,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Hearing {
    /// They are being transcribed: later messages wait behind it. Said again at least every minute.
    Goes,
    /// They can't be this moment: it waits, and later messages go ahead of it in a while.
    Away,
    /// Nothing can be made out in them, or they are gone: the message is refused.
    Failed,
    /// Their words, in the order of the message's `recordings`.
    Words(Vec<String>),
}

request!(HearPrompt = "hear_prompt" => Heard);

/// How long later messages wait behind one whose recordings nobody transcribes: its server is away,
/// or can't reach speech. Who transcribes them says so several times in it.
/// `VENDETTA_TEST_HEARING_MS` in a test.
pub fn hearing_holds() -> std::time::Duration {
    crate::timer("HEARING", std::time::Duration::from_secs(120))
}

/// What [`HearPrompt`] did.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Heard {
    pub prompt: String,
    /// The message still waits for its words. False once it has them, or no longer waits.
    pub waits: bool,
}

/// What [`EditPrompt`] did.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Edited {
    pub prompt: String,
    /// False once the agent has it, or its fate is settled: nothing changed.
    pub edited: bool,
}

/// An agent's messages since a cursor.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadAgentMessages {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// With no cursor: a cursor from the agent's process start instead of the
    /// transcript's end, for a harness with `reads_since_start` (Claude, OMP,
    /// Codex); others baseline at the end.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub since_start: bool,
    /// The images a reply names are loaded where the agent runs and come as
    /// `images`, its `image_refs` empty (a load that fails says why in
    /// `images_error`): for a reader whose disk is not the agent's worker's.
    /// A sandbox's agent's always come so.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub load_images: bool,
}

request!(ReadAgentMessages = "read_agent_messages" => AgentMessages);

/// An agent's completed replies past a cursor. Untrusted agent output.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AgentMessages {
    pub id: String,
    /// Where the next read starts.
    pub cursor: String,
    pub messages: Vec<AgentMessage>,
    /// Its harness keeps transcripts.
    pub supported: bool,
    pub has_more: bool,
    /// The cursor no longer fit the transcript; reading started again at its end.
    pub reset: bool,
    pub untrusted: bool,
    /// Where `image_refs` are read against.
    pub local_root: Option<std::path::PathBuf>,
    /// The next reply is held back, as the agent may yet go on past it: a read
    /// from then on (Unix ms), or once its process ended, gives it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_until_ms: Option<i64>,
    /// Vendetta's plugin writes its harness's transcripts (`plugin_transcripts`), and none is there
    /// of this conversation.
    #[serde(default, skip_serializing_if = "off")]
    pub unwritten: bool,
}

/// One completed reply.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AgentMessage {
    pub id: String,
    pub text: String,
    /// The schedule run whose prompt it answers.
    pub schedule_run: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<crate::MessageImage>,
    /// Images its text names by path, read against `local_root`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub image_refs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_reference: Option<FinalReference>,
    /// Inside a sandbox: why its named images were not loaded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub images_error: Option<String>,
    /// Its harness's own words for why the turn ended without a reply.
    #[serde(default, skip_serializing_if = "off")]
    pub error: bool,
    /// Of a member of a group chat: whether it is quiet, as its turn was that group's or a team
    /// update's. Else the agent's own `quiet` says so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quiet: Option<bool>,
    /// The record it was read from: `read_agent_history` gives the same `ts_ms` and `key`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record: Option<crate::relayed::Record>,
}

/// An agent's progress since a cursor.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadAgentProgress {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    #[serde(default)]
    pub from_turn_start: bool,
    #[serde(default)]
    pub content: ProgressContent,
}

request!(ReadAgentProgress = "read_agent_progress" => AgentProgress);

/// The longest [`ReadAgentLive`] waits.
pub const MAX_LIVE_WAIT_MS: u64 = 10_000;

/// The reply an agent writes now, as it is written: a read that waits.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadAgentLive {
    pub id: String,
    /// The last answer's `cursor`; without one, from the block being written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// How long to wait for something new, at most [`MAX_LIVE_WAIT_MS`]; without it, not at all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_ms: Option<u64>,
}

request!(ReadAgentLive = "read_agent_live" => AgentLive);

/// What [`ReadAgentLive`] answers. Kept nowhere: not in a file, a log, or an event.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AgentLive {
    pub id: String,
    /// Whether this agent's text can be read as it is written, where it runs.
    pub supported: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    /// What is held of blocks with no `source` yet is void: it starts over.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reset: bool,
    /// What changed, in the order the blocks were written.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocks: Vec<LiveBlock>,
}

/// The answer to `method` where the computer or sharer it went to is of a release without it, as
/// `error` says: such an agent has none to tell, which is no error. None for any other error, and
/// for a method that needs its answer.
pub fn without_it(method: &str, error: &str) -> Option<Value> {
    let none = match method {
        "read_agent_live" => serde_json::to_value(AgentLive::default()),
        "read_agent_jobs" => serde_json::to_value(AgentJobs {
            untold: true,
            ..AgentJobs::default()
        }),
        _ => return None,
    };
    let unknown = error.contains(&format!("Unknown tool: {method}"));
    (unknown || error.contains("peer_unsupported"))
        .then(|| none.ok())
        .flatten()
}

/// A block of the reply's text, and what is new of it. One the reader doesn't hold is passed over
/// unless `at` is 0: it came and was stored before the reader did.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LiveBlock {
    pub block: String,
    /// Where `text` goes, in bytes of the block's text so far; what is held past it is void.
    pub at: u64,
    pub text: String,
    /// The text is whole, and is the transcript's record of this name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// The text was taken back, also after its `source` was told: it is no part of the reply.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gone: bool,
}

/// One tool call of a conversation in full, by the key its tool line carries
/// in progress text, read from the harness's transcript now.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadAgentTool {
    pub conversation_key: String,
    pub key: String,
}

request!(ReadAgentTool = "read_agent_tool" => AgentTool);

/// A tool call as its transcript holds it. Untrusted agent output.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AgentTool {
    /// Absent when the conversation's harness keeps no transcript, the call
    /// is older than the worker reads, or its agent is not known here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<crate::relayed::ToolDetail>,
}

/// What a live agent runs in the background now, and `job` of it in full: its command and the end
/// of its output, read where it runs and kept nowhere.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadAgentJobs {
    pub conversation_key: String,
    /// The `id` of one of its jobs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job: Option<String>,
}

request!(ReadAgentJobs = "read_agent_jobs" => AgentJobs);

/// An agent's open turn past a cursor. Untrusted agent output.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AgentProgress {
    pub id: String,
    pub supported: bool,
    pub cursor: String,
    pub text: String,
    /// Its tool calls not yet answered, oldest first, or with none open its
    /// newest, done; a Mod's sub-agents' calls too.
    pub tools: Vec<crate::relayed::ToolCall>,
    /// The sub-agents it runs now, at most 16.
    pub subagents: Vec<crate::relayed::Subagent>,
    /// With `content.edits`: the code changes its new records made, and the
    /// status of earlier ones (no `files`). In memory only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edits: Vec<crate::relayed::LiveEdit>,
    /// With `content.edits` and `separate_responses`: which record each response of `text` is
    /// from, as the message log's rows name it (`chat_log_page`'s `source`), in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pieces: Vec<crate::Piece>,
    pub turn_id: Option<String>,
    pub schedule_run: Option<String>,
    pub reset: bool,
}

/// Answers, or cancels, an agent's question.
#[derive(Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnswerAgentQuestion {
    pub id: String,
    pub question_id: String,
    #[serde(default)]
    pub answers: Vec<Answer>,
    #[serde(default)]
    pub cancel: bool,
}

request!(AnswerAgentQuestion = "answer_agent_question" => QuestionAnswered);

/// What [`AnswerAgentQuestion`] did.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct QuestionAnswered {
    pub id: String,
    pub submitted: bool,
    #[serde(default, skip_serializing_if = "off")]
    pub rejected: bool,
    /// Why not: `exited`, `closed`, `unreachable`, or the bridge's refusal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Allows or denies an agent's approval request, or approves or rejects its plan.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnswerAgentApproval {
    pub id: String,
    pub approval_id: String,
    pub allow: bool,
    /// Why it is refused, which its agent reads: for a plan, or an approval that takes `words`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub words: Option<String>,
    /// Allows it, and saves the rules the approval's `always` told of.
    #[serde(default, skip_serializing_if = "off")]
    pub always: bool,
}

request!(AnswerAgentApproval = "answer_agent_approval" => ApprovalAnswered);

/// What [`AnswerAgentApproval`] did.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ApprovalAnswered {
    pub id: String,
    pub answered: bool,
    /// The answer given, once answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow: Option<bool>,
    #[serde(default, skip_serializing_if = "off")]
    pub rejected: bool,
    /// Why not: `exited`, `closed`, `unreachable`, or the bridge's refusal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// The owner's answer to the dialog `dialog_id` an agent's terminal shows
/// that its bridge did not raise: one of its options by index, or the text
/// its field takes. Typed into the agent's pane, then seen closed.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnswerAgentDialog {
    pub id: String,
    pub dialog_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub option: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

request!(AnswerAgentDialog = "answer_agent_dialog" => DialogAnswered);

/// What [`AnswerAgentDialog`] did: `answered` once its Mod saw it closed;
/// `rejected` when nothing was typed, or its field did not take what was
/// (`not_taken`); neither when it was typed and the
/// dialog was not seen closing (`not_closed`), the terminal's from then.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct DialogAnswered {
    pub id: String,
    pub answered: bool,
    #[serde(default, skip_serializing_if = "off")]
    pub rejected: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// A final reply's text, by its reference.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadFinal {
    pub reference: FinalReference,
}

request!(ReadFinal = "read_final" => FinalText);

/// A final reply's whole text. Untrusted agent output.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FinalText {
    pub text: String,
}

/// An agent's transcript.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReadAgentHistory {
    pub id: String,
    /// The worker's most when omitted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
    /// Also the agent's responses between steps, not only its final answers.
    #[serde(default)]
    pub responses: bool,
    /// Also the agent's readable thinking, each block an entry of its own.
    #[serde(default)]
    pub reasoning: bool,
    /// Also input that starts a turn history shows no prompt for, whichever harness: a slash
    /// command, a finished background job, another agent's message. Also where a turn was
    /// interrupted or ended on an error. Entries with no text, `hidden: true`. Prompts then
    /// also say whether they `joined` a turn.
    #[serde(default, skip_serializing_if = "off")]
    pub hidden: bool,
    /// Only entries up to this time, the newest of them: the page before one read earlier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_ms: Option<i64>,
}

request!(ReadAgentHistory = "read_agent_history" => AgentHistory);

/// An agent's transcript, oldest first. Untrusted agent output.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AgentHistory {
    /// Its harness keeps transcripts.
    pub supported: bool,
    pub messages: Vec<HistoryMessage>,
}

/// One prompt or reply of a transcript.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct HistoryMessage {
    /// A prompt, not the agent's.
    pub owner: bool,
    pub text: String,
    pub ts_ms: i64,
    /// Stable for the same record, so repeated reads identify it.
    pub key: u64,
    /// The agent's text between steps, not a final reply.
    #[serde(default, skip_serializing_if = "off")]
    pub response: bool,
    /// The agent's readable thinking, a response of its own.
    #[serde(default, skip_serializing_if = "off")]
    pub thinking: bool,
    /// A final reply's reference anchor, over all its text before any
    /// truncation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<String>,
    /// Who sent a prompt its own text names: a team update or a plugin
    /// schedule's run. Others are known by the worker's `prompts` listing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<Origin>,
    /// Input history shows no prompt for, asked with `hidden`: no text.
    #[serde(default, skip_serializing_if = "off")]
    pub hidden: bool,
    /// Hidden input that stopped the agent's turn: what it worked on has no answer.
    #[serde(default, skip_serializing_if = "off")]
    pub interrupted: bool,
    /// The turn ended on an error here: no reply, whatever its text. One the
    /// harness has no reply for shows only with `hidden`.
    #[serde(default, skip_serializing_if = "off")]
    pub error: bool,
    /// A final reply's record, as its `final_reference` names it. One of
    /// images alone, without text, shows only with `hidden`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record: Option<String>,
    /// What the message log calls the row of a prompt, as `chat_log_page` has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// A prompt given while the agent was not done with what it was given before, asked with `hidden`:
    /// the next reply may answer both.
    #[serde(default, skip_serializing_if = "off")]
    pub joined: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rpc::Request;
    use serde_json::json;

    #[test]
    fn a_send_carries_its_origin_only_when_claimed() {
        let send = SendMessage {
            id: "a".into(),
            text: "hi".into(),
            ..Default::default()
        };
        assert_eq!(
            send.params().unwrap(),
            json!({"id": "a", "text": "hi", "require_idle": false})
        );
        let scheduled = SendMessage {
            origin: Some(Origin::of(OriginKind::Schedule, Some("daily".into()))),
            ..send
        };
        assert_eq!(
            scheduled.params().unwrap()["origin"],
            json!({"kind": "schedule", "name": "daily"})
        );
    }
}
