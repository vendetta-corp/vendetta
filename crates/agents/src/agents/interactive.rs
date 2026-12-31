//! Exact-process native question and image IPC (with `crates/harness/integrations/interactive.ts`).

use crate::agents::{listed::Stale, message_log::Sending, prompts::Delivery};
use crate::terminals::terminal::{Pane, Terminal};
use crate::{
    agents::discovery::Agent, agents::harness::commands::Reported, agents::transcripts::ToolCall,
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, BufWriter, Read, Write},
    os::unix::{
        fs::{FileTypeExt, MetadataExt},
        net::UnixStream,
    },
    path::{Component, Path, PathBuf},
    time::{Duration, Instant},
};
pub use vendetta_harness::native::directory;
use vendetta_harness::native::{DialogEnd, StoredRow};
use vendetta_harness::wire::Process;
use vendetta_media::Image;
use vendetta_protocol::rpc::conversation::{AgentLive, LiveBlock};
use vendetta_protocol::{
    Answer, InputBlockReason, MAX_ID_BYTES, MAX_QUESTION_BYTES, Question, valid_nonce,
};
use vendetta_protocol_rt::bounded::{Within, connect};

const MAX_RESPONSE_BYTES: usize = 128 * 1024;
/// A command list is larger than any other reply.
const MAX_COMMANDS_RESPONSE_BYTES: usize = 512 * 1024;
/// A piece of a reply may be escaped to several times its length.
const MAX_LIVE_RESPONSE_BYTES: usize = 512 * 1024;
const MAX_REQUEST_BYTES: usize = 24 * 1024 * 1024;
/// How long one native exchange may take. Its peer answers in milliseconds;
/// a loaded host makes it slower, and refusing a send then is worse
/// than waiting.
const TIMEOUT: Duration = Duration::from_secs(10);
/// How long a bridge whose helper went without an answer is asked again: its next one is up by then.
const REPLACED: Duration = Duration::from_secs(2);
/// How soon at most a bridge that failed a live read is asked again.
const UNREAD: Duration = Duration::from_secs(1);
/// How often a bridge without its socket is looked for.
const AWAY: Duration = Duration::from_millis(50);

#[derive(Clone, Deserialize, Serialize)]
pub struct Inspection {
    pub question: Option<Question>,
    /// The key of the tool call that asks it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question_call: Option<String>,
    /// The bridge tells the reply as it is written (`vendetta_harness::live`).
    #[serde(default)]
    pub live: bool,
    pub images_supported: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_submit: Option<bool>,
    /// The bridge knows a message that comes again by its id, and never runs it twice.
    #[serde(default)]
    pub keeps_ids: bool,
    /// Something its session started runs on or wakes it, though its turn ended.
    #[serde(default)]
    pub goes_on: bool,
    /// A bridge without a Mod takes a message's id and names the record it became: one that runs on
    /// from before takes none, and would refuse the message for it.
    #[serde(default)]
    pub takes_ids: bool,
    /// The bridge queues text prompts itself.
    #[serde(default)]
    pub text_supported: bool,
    /// The bridge moves the session to another model or effort itself,
    /// running or not.
    #[serde(default)]
    pub choice_supported: bool,
    /// Its integration on disk is no longer the one it loaded, and nothing is
    /// typed in its terminal: the worker restarts it once idle.
    #[serde(default)]
    pub replaced: bool,
    /// A dialog open in the terminal that the bridge cannot answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dialog: Option<vendetta_harness::native::Dialog>,
    /// A dialog the command it runs may open, which the bridge cannot tell from
    /// that command's progress: open once its screen asks this `question`
    /// ([`crate::agents::dialogs::open_dialog`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unseen: Option<vendetta_harness::native::Dialog>,
    /// The newest model switch its bridge ran for Vendetta.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub switch: Option<vendetta_harness::native::ModelSwitch>,
}

// Native plans remain memory-only, including their serializable transport form.
pub use vendetta_protocol::plan::TodoSnapshot;
#[cfg(test)]
use vendetta_protocol::plan::TodoStatus;

#[derive(Deserialize, Serialize, PartialEq, Eq)]
struct Identity {
    provider: String,
    pid: u32,
    process_start: String,
    session_id: String,
}

/// What a bridge replies. A deploy leaves helpers of the release before or
/// after this one running, so a field this build does not know is ignored; what
/// it reads is checked as ever.
#[derive(Deserialize)]
struct Response {
    v: u8,
    identity: Identity,
    ok: bool,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    question: Option<Question>,
    #[serde(default)]
    question_call: Option<String>,
    #[serde(default)]
    live: bool,
    #[serde(default)]
    cursor: Option<String>,
    #[serde(default)]
    reset: bool,
    #[serde(default)]
    blocks: Vec<LiveBlock>,
    images_supported: bool,
    #[serde(default)]
    text_supported: bool,
    #[serde(default)]
    choice_supported: bool,
    #[serde(default)]
    replaced: bool,
    #[serde(default)]
    can_submit: Option<bool>,
    #[serde(default)]
    keeps_ids: bool,
    #[serde(default)]
    goes_on: bool,
    #[serde(default)]
    takes_ids: bool,
    #[serde(default)]
    submitted: Option<bool>,
    #[serde(default)]
    rejected: Option<bool>,
    #[serde(default)]
    supported: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_todos")]
    todos: Option<Option<TodoSnapshot>>,
    #[serde(default)]
    commands: Option<Vec<Reported>>,
    #[serde(default)]
    tools: Option<Vec<ToolCall>>,
    #[serde(default)]
    subagents: Option<Vec<vendetta_harness::native::Subagent>>,
    #[serde(default)]
    usage: Option<vendetta_harness::native::Usage>,
    #[serde(default)]
    running: Option<vendetta_harness::native::Running>,
    #[serde(default)]
    config: Option<std::path::PathBuf>,
    #[serde(default)]
    approvals: Vec<vendetta_harness::native::Approval>,
    #[serde(default)]
    dialog: Option<vendetta_harness::native::Dialog>,
    #[serde(default)]
    unseen: Option<vendetta_harness::native::Dialog>,
    #[serde(default)]
    switch: Option<vendetta_harness::native::ModelSwitch>,
    /// A Mod bridge's submission's command id, which names its fate.
    #[serde(default)]
    prompt: Option<String>,
    #[serde(default)]
    delivery: Option<Delivery>,
    /// What a command its bridge answered or refused itself says, for the
    /// chat: an info-only panel's answer, or why a panel was not run.
    #[serde(default)]
    output: Option<String>,
    /// The fates the Mod reported of the prompts it accepted.
    #[serde(default)]
    deliveries: Option<Vec<Fate>>,
    /// The rows it saw them stored as.
    #[serde(default)]
    rows: Vec<StoredRow>,
    /// The permission dialogs it saw the owner answer.
    #[serde(default)]
    dialog_ends: Vec<DialogEnd>,
}

#[derive(Deserialize)]
pub(super) struct Fate {
    pub(super) id: String,
    pub(super) state: Delivery,
}

fn deserialize_todos<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<Option<TodoSnapshot>>, D::Error> {
    Option::<TodoSnapshot>::deserialize(deserializer).map(Some)
}

#[derive(Serialize)]
struct Request<'a> {
    v: u8,
    identity: &'a Identity,
    #[serde(flatten)]
    operation: Operation<'a>,
}

#[derive(Clone, Copy, Serialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Operation<'a> {
    Inspect,
    Todos,
    Tools,
    Usage,
    Commands,
    Live {
        #[serde(skip_serializing_if = "Option::is_none")]
        after: Option<&'a str>,
        wait_ms: u64,
    },
    Submit {
        text: &'a str,
        require_idle: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        naming: Option<&'a vendetta_harness::native::Naming>,
        /// The command id to run it under.
        #[serde(skip_serializing_if = "Option::is_none")]
        request: Option<&'a str>,
    },
    Answer {
        question_id: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        answers: Option<&'a [Answer]>,
        cancel: bool,
    },
    Image {
        images: &'a [ImagePayload<'a>],
        text: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        request: Option<&'a str>,
    },
    Text {
        text: &'a str,
        /// The id the message log has it by.
        #[serde(skip_serializing_if = "Option::is_none")]
        request: Option<&'a str>,
    },
    Interrupt {
        /// Send now: only while a prompt the bridge holds still waits.
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        held: bool,
        /// Send now's prompt, by the command id a Mod accepted it under.
        #[serde(skip_serializing_if = "Option::is_none")]
        prompt: Option<&'a str>,
        /// Only while the message of this command id alone has the turn.
        #[serde(skip_serializing_if = "Option::is_none")]
        turn: Option<&'a str>,
        /// The owner's own: ends a turn that waits on an approval too.
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        approval: bool,
    },
    End,
    Approve {
        approval_id: &'a str,
        allow: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        words: Option<&'a str>,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        always: bool,
    },
    Choice {
        #[serde(skip_serializing_if = "Option::is_none")]
        model: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        effort: Option<&'a str>,
    },
    Withdraw {
        prompt: &'a str,
    },
    Type {
        text: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        request: Option<&'a str>,
    },
    Alone {
        prompt: &'a str,
    },
}

#[derive(Serialize)]
struct ImagePayload<'a> {
    mime_type: &'a str,
    data: String,
}

#[derive(Debug)]
struct Rejected(&'static str, Refusal);

/// A Send now interrupt its bridge left unsent: the prompts it was for
/// already joined the running turn, which goes on with them.
#[derive(Debug)]
pub struct Taken;

impl std::fmt::Display for Taken {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("The running turn already took the waiting prompts")
    }
}

impl std::error::Error for Taken {}

/// An interrupt its bridge left unsent: the turn it named is not the one that runs.
#[derive(Debug)]
pub struct OtherTurn;

impl std::fmt::Display for OtherTurn {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Another turn runs")
    }
}

impl std::error::Error for OtherTurn {}

/// A Send now interrupt that ended the turn just after it took its prompt,
/// which may have no answer.
#[derive(Debug)]
pub struct ReadAndStopped;

impl std::fmt::Display for ReadAndStopped {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("The turn was stopped just after it took the waiting prompt")
    }
}

impl std::error::Error for ReadAndStopped {}

/// A command its bridge refused unrun because it opens a panel only the
/// agent's terminal shows, with the bridge's line saying so.
#[derive(Debug)]
pub struct TerminalOnly(pub String);

impl std::fmt::Display for TerminalOnly {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for TerminalOnly {}

/// A command that ran, and opened the dialog that now waits in the terminal.
#[derive(Debug)]
pub struct OpenedDialog;

impl std::fmt::Display for OpenedDialog {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("The command ran, and its dialog waits in the terminal")
    }
}

/// What a submission did: the prompt's id and delivery, when its fate is
/// followed, and what a command its bridge answered itself says.
#[derive(Debug, Default)]
pub struct Submitted {
    pub prompt: Option<(String, Delivery)>,
    pub output: Option<String>,
}

/// Why nothing was sent, as an app card says it (docs/app-protocol.md,
/// "Answerable").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// What it answers is no longer open: answered, closed, or changed.
    Closed,
    /// The session cannot be reached to answer it.
    Unreachable,
    /// The answer itself was refused; it can still be answered.
    Invalid,
}

impl Refusal {
    pub fn code(self) -> &'static str {
        match self {
            Self::Closed => "closed",
            Self::Unreachable => "unreachable",
            Self::Invalid => "invalid",
        }
    }
}

impl std::fmt::Display for Rejected {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.0)
    }
}

impl std::error::Error for Rejected {}

/// The helper went before its answer was whole, as when it is replaced: what became of what it was
/// asked is not known yet.
#[derive(Debug)]
struct CutOff;

impl std::fmt::Display for CutOff {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("The agent's helper was replaced before it answered: not known yet")
    }
}

impl std::error::Error for CutOff {}

fn rejection(message: &'static str) -> anyhow::Error {
    refusal(message, Refusal::Unreachable)
}

fn refusal(message: &'static str, why: Refusal) -> anyhow::Error {
    anyhow::Error::new(Rejected(message, why))
}

/// A bridge that has no handler for what it was asked.
const UNSUPPORTED: &str = "Native interaction does not support this";

fn refused_as_unsupported(error: &anyhow::Error) -> bool {
    let rejected = error.downcast_ref::<Rejected>();
    rejected.is_some_and(|rejected| rejected.0 == UNSUPPORTED)
}

/// Why a [`rejected`] error sent nothing.
pub fn refusal_of(error: &anyhow::Error) -> Option<Refusal> {
    error.downcast_ref::<Rejected>().map(|rejected| rejected.1)
}

/// True only when no mutation was attempted, or the matching native peer explicitly
/// rejected it. Missing or malformed receipts after dispatch remain uncertain.
pub fn rejected(error: &anyhow::Error) -> bool {
    error.is::<Rejected>()
}

pub fn inspect(agent: &Agent, start: &str) -> Result<Option<Inspection>> {
    if !crate::agents::harness::of(agent).native_interaction {
        return Ok(None);
    }
    Client::new(agent, start, directory()?)?.inspect()
}

pub fn read_todos(agent: &Agent, start: &str) -> Result<(bool, Option<TodoSnapshot>)> {
    if !crate::agents::harness::of(agent).native_reports {
        return Ok((false, None));
    }
    let client = Client::new(agent, start, directory()?)?;
    let Some(response) = client.exchange(Operation::Todos)? else {
        return Ok((false, None));
    };
    ensure!(
        response.submitted.is_none() && response.question.is_none(),
        "Unexpected native todo acknowledgement"
    );
    let supported = response
        .supported
        .context("Missing native todo support status")?;
    let todos = response.todos.context("Missing native todo snapshot")?;
    ensure!(
        supported || todos.is_none(),
        "Unsupported native todo payload"
    );
    if let Some(todos) = &todos {
        todos.validate()?;
    }
    Ok((supported, todos))
}

/// The reply the agent writes now, past `after`, waiting up to `wait` for more of it; `id` is left
/// to the caller.
pub fn read_live(
    agent: &Agent,
    start: &str,
    after: Option<String>,
    wait: Duration,
) -> Result<AgentLive> {
    if !crate::agents::harness::of(agent).native_interaction {
        return written(agent, after, wait);
    }
    Client::new(agent, start, directory()?)?.live(after, wait)
}

/// [`read_live`] of an agent without a bridge, whose harness may read what it writes elsewhere.
fn written(agent: &Agent, after: Option<String>, wait: Duration) -> Result<AgentLive> {
    if agent.session_id.is_empty() {
        return Ok(AgentLive::default());
    }
    let read = vendetta_harness::wire::LiveRead {
        session_id: agent.session_id.clone(),
        after: after.clone(),
        wait_ms: wait.as_millis() as u64,
    };
    let answer = crate::agents::harness_link::link(&agent.provider)?
        .get()
        .live(&read);
    Ok(match answer {
        Ok(Some(answer)) => AgentLive {
            id: String::new(),
            supported: true,
            cursor: Some(answer.cursor),
            reset: answer.reset,
            blocks: answer.blocks,
        },
        Ok(None) => AgentLive::default(),
        // Its plugin is away for a moment, as during an update.
        Err(error) if vendetta_harness::rpc::unavailable(&error) => {
            std::thread::sleep(UNREAD.min(wait));
            AgentLive {
                supported: true,
                cursor: after,
                ..AgentLive::default()
            }
        }
        Err(error) => return Err(error),
    })
}

/// What a Mod bridge reads of its session beside the session's own records.
pub struct UsageReading {
    /// Its account's limits, and its cost.
    pub usage: vendetta_harness::native::Usage,
    /// The configuration whose account it is.
    pub config: Option<std::path::PathBuf>,
    /// What its next prompt runs with.
    pub running: Option<vendetta_harness::native::Running>,
}

/// A Mod bridge's reading of its session; none before the Mod read one.
pub fn read_usage(agent: &Agent, start: &str) -> Result<Option<UsageReading>> {
    if !crate::agents::harness::of(agent).has_mod {
        return Ok(None);
    }
    let client = Client::new(agent, start, directory()?)?;
    let Some(response) = client.exchange(Operation::Usage)? else {
        return Ok(None);
    };
    ensure!(
        response.submitted.is_none() && response.question.is_none(),
        "Unexpected native usage acknowledgement"
    );
    if response.usage.is_none() && response.running.is_none() && response.config.is_none() {
        return Ok(None);
    }
    let usage = response.usage.unwrap_or_default();
    ensure!(usage.valid(), "Invalid native usage");
    Ok(Some(UsageReading {
        usage,
        config: response.config,
        running: response.running,
    }))
}

/// A native bridge's sub-agents' calls in flight (a Mod's), and the
/// sub-agents it lists as working, whatever its main loop's state.
pub fn read_tools(
    agent: &Agent,
    start: &str,
) -> Result<(Vec<ToolCall>, Vec<vendetta_harness::native::Subagent>)> {
    let capabilities = crate::agents::harness::of(agent);
    if !capabilities.has_mod && !capabilities.native_reports {
        return Ok(Default::default());
    }
    let client = Client::new(agent, start, directory()?)?;
    let Some(response) = client.exchange(Operation::Tools)? else {
        return Ok(Default::default());
    };
    ensure!(
        response.submitted.is_none() && response.question.is_none(),
        "Unexpected native tools acknowledgement"
    );
    let tools = response.tools.context("Missing native tools")?;
    ensure!(
        tools.len() <= 4
            && tools.iter().all(|tool| {
                !tool.name.is_empty()
                    && tool.name.len() <= 256
                    && tool
                        .detail
                        .as_ref()
                        .is_none_or(|detail| detail.len() <= 1024)
            }),
        "Invalid native tools"
    );
    // A helper from before subagents were listed sends none.
    let subagents = response.subagents.unwrap_or_default();
    ensure!(
        subagents.len() <= vendetta_harness::native::MAX_SUBAGENTS
            && subagents
                .iter()
                .all(vendetta_harness::native::Subagent::valid),
        "Invalid native subagents"
    );
    Ok((tools, subagents))
}

/// The slash commands the running agent reports, `None` when its bridge
/// reports none. Read-only.
pub fn read_commands(agent: &Agent, start: &str) -> Result<Option<Vec<Reported>>> {
    if !crate::agents::harness::of(agent).native_reports {
        return Ok(None);
    }
    Client::new(agent, start, directory()?)?.commands()
}

pub fn answer(
    agent: &Agent,
    start: &str,
    question_id: &str,
    answers: &[Answer],
    cancel: bool,
) -> Result<()> {
    directory()
        .and_then(|directory| Client::new(agent, start, directory))
        .map_err(|_| rejection("Native answer target is unavailable"))?
        .answer(question_id, answers, cancel)
}

/// Sends text through the agent's native bridge. A Mod bridge's submission
/// answers its command id and whether the harness has read it yet. `message` is the send this is an
/// attempt of.
pub fn send_text(
    agent: &Agent,
    process_start: &str,
    text: &str,
    require_idle: bool,
    naming: Option<&vendetta_harness::native::Naming>,
    message: &mut Sending,
) -> Result<Submitted> {
    let client = directory()
        .and_then(|directory| Client::new(agent, process_start, directory))
        .map_err(|_| rejection("Native text target is unavailable"))?;
    let preflight = || -> Result<bool> {
        ensure!(
            !text.trim().is_empty() && text.len() <= MAX_QUESTION_BYTES,
            "Invalid native text"
        );
        let inspection = client
            .inspect()?
            .context("Native text target is unavailable")?;
        ensure!(
            inspection.question.is_none()
                && if crate::agents::harness::of(agent).has_mod {
                    inspection.can_submit == Some(true)
                } else {
                    inspection.text_supported
                },
            "Native text is not ready"
        );
        ensure!(
            runs_once(message, &inspection),
            "A Mod from before the inbox would run it twice"
        );
        Ok(inspection.takes_ids)
    };
    let takes_ids = preflight().map_err(|_| rejection("Native text preflight was rejected"))?;
    // A Mod bridge enforces idleness itself; the others queue like Enter,
    // after the caller checked the observed state.
    let capabilities = crate::agents::harness::of(agent);
    let request = match capabilities.names_messages && (capabilities.has_mod || takes_ids) {
        true => message
            .give(agent, process_start, text)
            .map_err(|_| rejection("The message could not be noted as given"))?,
        false => None,
    };
    let request = request.as_deref();
    let operation = if capabilities.has_mod {
        Operation::Submit {
            text,
            require_idle,
            naming,
            request,
        }
    } else {
        Operation::Text { text, request }
    };
    let response = client.send(operation).inspect_err(|error| {
        if error.is::<OpenedDialog>() {
            message.opened();
        } else if never_went(error) {
            message.refused();
        }
    })?;
    ensure!(
        response.submitted == Some(true),
        "Native text was not acknowledged"
    );
    Ok(Submitted {
        prompt: response
            .prompt
            .filter(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
            .zip(response.delivery),
        output: response
            .output
            .filter(|output| vendetta_protocol::text_ok(output, 64 * 1024)),
    })
}

/// Whether the bridge runs `message` once however often it is given: a Mod from before the inbox,
/// which Claude keeps until its turn ends, would run one asked for again as a new one.
pub(super) fn runs_once(message: &Sending, bridge: &Inspection) -> bool {
    bridge.keeps_ids || !message.comes_again()
}

/// Whether a message failed so that its harness surely never took it.
pub fn never_went(error: &anyhow::Error) -> bool {
    rejected(error) || error.is::<InputBlockReason>() || error.is::<TerminalOnly>()
}

/// Has a Mod put `text` in its harness's own prompt, where only the owner's
/// input goes on after Escape, for Enter to be pressed there: the command id
/// its fate and its [`withdraw`] go by. An error leaves nothing to enter.
pub(super) fn type_text(
    agent: &Agent,
    start: &str,
    text: &str,
    message: &mut Sending,
) -> Result<String> {
    ensure!(
        crate::agents::harness::of(agent).has_mod,
        "Only a harness with a Mod is typed into through it"
    );
    let client = directory()
        .and_then(|directory| Client::new(agent, start, directory))
        .map_err(|_| rejection("Native typing target is unavailable"))?;
    let bridge = client.inspect().ok().flatten();
    if !bridge.is_some_and(|now| runs_once(message, &now)) {
        return Err(rejection("A Mod from before the inbox would run it twice"));
    }
    let request = message
        .give(agent, start, text)
        .map_err(|_| rejection("The message could not be noted as given"))?;
    let response = client
        .send(Operation::Type {
            text,
            request: request.as_deref(),
        })
        .inspect_err(|error| {
            if never_went(error) {
                message.refused();
            }
        })?;
    ensure!(
        response.submitted == Some(true),
        "Native typing was not acknowledged"
    );
    response
        .prompt
        .filter(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
        .context("Native typing names no prompt")
}

/// Whether what [`type_text`] put there as `command` stands in the prompt
/// alone, with nothing typed beside it since; an error when that is not known.
pub(super) fn typed_alone(agent: &Agent, start: &str, command: &str) -> Result<bool> {
    match Client::new(agent, start, directory()?)?.exchange(Operation::Alone { prompt: command }) {
        Ok(response) => Ok(response
            .context("Native prompt state is unknown")?
            .submitted
            == Some(true)),
        Err(error) if rejected(&error) => Ok(false),
        Err(error) => Err(error),
    }
}

/// What a bridge said became of the prompts it accepted, by command id, newest last.
#[derive(Debug, Default)]
pub(super) struct Told {
    pub(super) fates: Vec<(String, Delivery)>,
    pub(super) rows: Vec<StoredRow>,
    pub(super) dialog_ends: Vec<DialogEnd>,
}

pub(super) fn told(agent: &Agent, start: &str) -> Result<Told> {
    ensure!(
        crate::agents::harness::of(agent).names_messages,
        "Only a harness that names messages tells of them"
    );
    let client = Client::new(agent, start, directory()?)?;
    let response = client
        .exchange(Operation::Inspect)?
        .context("Native inspection is unavailable")?;
    let fates = response.deliveries.unwrap_or_default().into_iter();
    Ok(Told {
        fates: fates.map(|fate| (fate.id, fate.state)).collect(),
        rows: response.rows,
        dialog_ends: response.dialog_ends,
    })
}

/// Sends images with the words `text` through the agent's native bridge; `message` is the send this
/// is an attempt of.
pub fn send_image(
    agent: &Agent,
    start: &str,
    images: &[Image],
    text: &str,
    message: &mut Sending,
) -> Result<()> {
    let client = directory()
        .and_then(|directory| Client::new(agent, start, directory))
        .map_err(|_| rejection("Native image target is unavailable"))?;
    let names = crate::agents::harness::of(agent).names_messages;
    client
        .send_image(images, text, |bridge| match names && bridge.takes_ids {
            true => message.give(agent, start, text),
            false => Ok(None),
        })
        .inspect_err(|error| {
            if never_went(error) {
                message.refused();
            }
        })
}

/// The permission dialogs a natively bridged agent has open now, its
/// subagents' too, oldest first. The owner can answer each from Vendetta
/// unless it is `terminal`; one its bridge tells nothing of stays its
/// terminal's.
pub fn read_approvals(
    agent: &Agent,
    start: &str,
) -> Result<Vec<vendetta_harness::native::Approval>> {
    let capabilities = crate::agents::harness::of(agent);
    if !capabilities.has_mod && !capabilities.native_interaction {
        return Ok(Vec::new());
    }
    let client = Client::new(agent, start, directory()?)?;
    let Some(response) = client.exchange(Operation::Inspect)? else {
        return Ok(Vec::new());
    };
    ensure!(
        response.approvals.len() <= vendetta_harness::native::MAX_APPROVALS,
        "Too many approvals"
    );
    for approval in &response.approvals {
        approval.validate()?;
    }
    Ok(response.approvals)
}

/// The owner's answer to one of those dialogs, once: the Mod ends the call it asks
/// about, refused, or, approved, unrun for the agent to make again; omp's
/// extension closes its dialog as that answer. A plan is approved for the agent
/// to go on with, or rejected with the owner's `words`, which nothing else
/// takes. Accepted only once the bridge has. A plan whose Allow is `typed` is
/// approved in its dialog in the pane, once the bridge has found it unchanged.
pub fn approve(
    agent: &Agent,
    start: &str,
    (pane, host): (Option<&Pane>, &dyn Terminal),
    approval_id: &str,
    allow: bool,
    words: Option<&str>,
    always: bool,
) -> Result<()> {
    let client = directory()
        .and_then(|directory| Client::new(agent, start, directory))
        .map_err(|_| rejection("Native approval target is unavailable"))?;
    let current = read_approvals(agent, start)
        .unwrap_or_default()
        .into_iter()
        .find(|approval| approval.id == approval_id)
        .ok_or_else(|| refusal("That permission dialog is no longer open", Refusal::Closed))?;
    if current.terminal {
        return Err(rejection(
            "Only the agent's terminal can answer that permission dialog",
        ));
    }
    if words.is_some() && current.plan.is_none() && !current.words {
        return Err(rejection("That approval takes no words"));
    }
    if always && (!allow || current.always.is_none()) {
        return Err(rejection("That approval offers no rule to save"));
    }
    let answer = Operation::Approve {
        approval_id,
        allow,
        words,
        always,
    };
    let response = client.send_answer(answer, || {
        let approvals = read_approvals(agent, start)?;
        Ok(approvals.iter().any(|open| open.id == approval_id))
    });
    if let (true, Some(mode), Err(error)) = (allow, &current.typed, &response)
        && matches!(error.downcast_ref(), Some(InputBlockReason::TerminalPrompt))
    {
        use crate::agents::dialogs::{Outcome, approve_plan};
        return match approve_plan(agent, start, pane, host, approval_id, mode)? {
            Outcome::Answered => Ok(()),
            Outcome::Refused("no_terminal" | "terminal_only") => {
                Err(rejection("Only the agent's terminal can approve that plan"))
            }
            Outcome::Refused(_) => Err(refusal(
                "The plan's dialog is not on the agent's screen",
                Refusal::Invalid,
            )),
            _ => bail!("The plan's dialog was not seen closing"),
        };
    }
    let response = response?;
    ensure!(
        response.submitted == Some(true),
        "Native approval was not acknowledged"
    );
    Ok(())
}

/// Moves the agent to `model`, `effort`, or both through its native bridge,
/// which applies them from its next request, mid-turn too. Accepted once the
/// bridge has.
pub fn choose(agent: &Agent, start: &str, model: Option<&str>, effort: Option<&str>) -> Result<()> {
    ensure!(
        model.is_some() || effort.is_some(),
        "Give a model or an effort"
    );
    let client = directory()
        .and_then(|directory| Client::new(agent, start, directory))
        .map_err(|_| rejection("Native choice target is unavailable"))?;
    let response = client.send(Operation::Choice { model, effort })?;
    ensure!(
        response.submitted == Some(true),
        "Native choice was not acknowledged"
    );
    Ok(())
}

/// Ends the agent's running turn through its native bridge, as Escape does.
/// Withdraws a prompt a bridge still holds, by the command id it accepted it
/// under: `Ok` once withdrawn; a rejection (see [`rejected`]) when it no
/// longer held it, as once it reached the agent; any other error when what
/// became of it is unknown. Never repeated.
pub fn withdraw(agent: &Agent, start: &str, command: &str) -> Result<()> {
    if !crate::agents::harness::of(agent).saves_messages {
        return Err(rejection("Its bridge gives no held prompt back"));
    }
    let client = directory()
        .and_then(|directory| Client::new(agent, start, directory))
        .map_err(|_| rejection("Native withdraw target is unavailable"))?;
    client.withdraw(command)
}

/// What an interrupt is for.
#[derive(Clone, Copy, Debug)]
pub enum Ends<'a> {
    /// The turn that runs.
    Any,
    /// Send now, of whatever the bridge holds.
    ForHeld,
    /// Send now, of one prompt a Mod or a keeper holds, by the command id it accepted it under.
    ForPrompt(&'a str),
    /// The turn that this message alone began, by that id; else [`OtherTurn`], and nothing is sent.
    Turn(&'a str),
}

/// Ends the agent's running turn natively. Send now: only while a prompt its
/// bridge holds still waits; else [`Taken`], and nothing is sent.
/// One that waits on an approval, only where `approval` says the owner ends it so.
pub fn interrupt(agent: &Agent, start: &str, ends: Ends, approval: bool) -> Result<()> {
    directory()
        .and_then(|directory| Client::new(agent, start, directory))
        .map_err(|_| rejection("Native interrupt target is unavailable"))?
        .interrupt(ends, approval)
}

/// Ends what conversation `session_id` runs on its harness's shared server,
/// asked of `client`, an agent of harness `provider` that shows it: Ok once its
/// bridge has, or says it has no such work.
pub(super) fn end(provider: &str, client: &Process, session_id: &str) -> Result<()> {
    Client::of(
        provider,
        client.pid,
        &client.start,
        session_id,
        directory()?,
    )?
    .end()
}

struct Client {
    identity: Identity,
    directory: PathBuf,
}

/// A bridge that is connected to and verified, with nothing written to it yet.
struct Reached {
    stream: UnixStream,
    path: PathBuf,
    before: fs::Metadata,
    deadline: Instant,
}

impl Client {
    fn new(agent: &Agent, start: &str, directory: PathBuf) -> Result<Self> {
        ensure!(
            // One that shows no conversation says so itself, and takes the message that starts one.
            !agent.session_id.is_empty() || agent.source != "process",
            "Invalid native session identity"
        );
        Self::of(
            agent.provider.as_str(),
            agent.pid,
            start,
            &agent.session_id,
            directory,
        )
    }

    fn of(
        provider: &str,
        pid: u32,
        start: &str,
        session_id: &str,
        directory: PathBuf,
    ) -> Result<Self> {
        ensure!(
            crate::agents::harness::capabilities(provider).native_interaction
                || vendetta_harness::native::is_kept(pid),
            "Provider does not support native interaction"
        );
        ensure!(
            pid > 0
                && !start.is_empty()
                && start.len() <= 32
                && start.bytes().all(|byte| byte.is_ascii_digit()),
            "Invalid native process identity"
        );
        ensure!(
            session_id.len() <= MAX_ID_BYTES,
            "Invalid native session identity"
        );
        ensure!(
            directory.is_absolute()
                && directory.components().all(|component| matches!(
                    component,
                    Component::RootDir | Component::Normal(_)
                )),
            "Invalid native socket directory"
        );
        Ok(Self {
            identity: Identity {
                provider: provider.to_owned(),
                pid,
                process_start: start.to_owned(),
                session_id: session_id.to_owned(),
            },
            directory,
        })
    }

    fn socket_path(&self) -> PathBuf {
        self.directory.join(format!(
            "{}-{}-{}.sock",
            self.identity.provider, self.identity.pid, self.identity.process_start
        ))
    }

    fn current_process(&self) -> Result<()> {
        ensure!(
            crate::agents::discovery::process_start(self.identity.pid)
                == self.identity.process_start,
            "Native process identity is stale"
        );
        Ok(())
    }

    fn inspect(&self) -> Result<Option<Inspection>> {
        let Some(response) = self.exchange(Operation::Inspect)? else {
            return Ok(None);
        };
        ensure!(
            response.submitted != Some(true),
            "Unexpected native inspection acknowledgement"
        );
        Ok(Some(Inspection {
            question: response.question,
            question_call: response.question_call,
            live: response.live,
            images_supported: response.images_supported,
            can_submit: response.can_submit,
            keeps_ids: response.keeps_ids,
            goes_on: response.goes_on,
            takes_ids: response.takes_ids,
            text_supported: response.text_supported,
            choice_supported: response.choice_supported,
            replaced: response.replaced,
            dialog: response.dialog.filter(|dialog| dialog.validate().is_ok()),
            unseen: response.unseen.filter(|dialog| dialog.validate().is_ok()),
            switch: response.switch,
        }))
    }

    fn live(&self, after: Option<String>, wait: Duration) -> Result<AgentLive> {
        let since = Instant::now();
        let asked = || -> Result<Option<Response>> {
            let reached = self.reach(since + wait + TIMEOUT)?;
            let live = Operation::Live {
                after: after.as_deref(),
                wait_ms: wait.as_millis() as u64,
            };
            reached
                .map(|reached| self.converse(reached, live, MAX_LIVE_RESPONSE_BYTES))
                .transpose()
        };
        match asked() {
            Ok(Some(response)) => {
                return Ok(AgentLive {
                    id: String::new(),
                    supported: response.supported == Some(true),
                    cursor: response.cursor,
                    reset: response.reset,
                    blocks: response.blocks,
                });
            }
            Err(error) if refused_as_unsupported(&error) => return Ok(AgentLive::default()),
            // The process is in another conversation by now.
            Err(error) if refusal_of(&error).is_some() => bail!(Stale),
            Ok(None) | Err(_) => {}
        }
        // Its helper is being replaced, or is one of before that hangs up on what it doesn't know:
        // the next one says which. One read before had text, so that it is only away: "none" is
        // for a helper that says so, or an agent that never showed one.
        let until = since + if after.is_some() { wait } else { REPLACED };
        let supported = loop {
            self.current_process()?;
            match self.inspect() {
                Ok(Some(bridge)) => break bridge.live,
                Err(error) if refusal_of(&error).is_some() => bail!(Stale),
                _ if Instant::now() >= until => break after.is_some(),
                _ => std::thread::sleep(AWAY),
            }
        };
        if supported {
            // Not at once again: something is wrong there for a moment.
            std::thread::sleep(UNREAD.min(wait).saturating_sub(since.elapsed()));
        }
        Ok(AgentLive {
            supported,
            cursor: after,
            ..AgentLive::default()
        })
    }

    fn commands(&self) -> Result<Option<Vec<Reported>>> {
        let Some(response) =
            self.exchange_bounded(Operation::Commands, MAX_COMMANDS_RESPONSE_BYTES)?
        else {
            return Ok(None);
        };
        ensure!(
            response.submitted.is_none() && response.question.is_none(),
            "Unexpected native command acknowledgement"
        );
        let supported = response
            .supported
            .context("Missing native command support status")?;
        if !supported {
            ensure!(
                response.commands.is_none(),
                "Unsupported native command payload"
            );
            return Ok(None);
        }
        let commands = response.commands.context("Missing native commands")?;
        Reported::validate(&commands)?;
        Ok(Some(commands))
    }

    fn answer(&self, question_id: &str, answers: &[Answer], cancel: bool) -> Result<()> {
        let preflight = || -> Result<(), Refusal> {
            if !valid_nonce(question_id) || (cancel && !answers.is_empty()) {
                return Err(Refusal::Invalid);
            }
            let inspection = self.inspect().ok().flatten().ok_or(Refusal::Unreachable)?;
            let question = inspection.question.ok_or(Refusal::Closed)?;
            if question.id != question_id {
                return Err(Refusal::Closed);
            }
            if !cancel && question.validate_answers(answers).is_err() {
                return Err(Refusal::Invalid);
            }
            Ok(())
        };
        preflight().map_err(|why| refusal("Native answer preflight was rejected", why))?;
        let answer = Operation::Answer {
            question_id,
            answers: if cancel { None } else { Some(answers) },
            cancel,
        };
        let response = self.send_answer(answer, || {
            let question = self.inspect()?.and_then(|inspection| inspection.question);
            Ok(question.is_some_and(|open| open.id == question_id))
        })?;
        ensure!(
            response.submitted == Some(true),
            "Native answer was not acknowledged"
        );
        Ok(())
    }

    fn interrupt(&self, ends: Ends, approval: bool) -> Result<()> {
        // Nothing is sent while the bridge is unreachable or a question is open.
        self.inspect()
            .ok()
            .flatten()
            .filter(|inspection| inspection.question.is_none())
            .ok_or_else(|| rejection("Native interrupt preflight was rejected"))?;
        let response = self.send(Operation::Interrupt {
            held: matches!(ends, Ends::ForHeld | Ends::ForPrompt(_)),
            prompt: match ends {
                Ends::ForPrompt(prompt) => Some(prompt),
                _ => None,
            },
            turn: match ends {
                Ends::Turn(turn) => Some(turn),
                _ => None,
            },
            approval,
        })?;
        ensure!(
            response.submitted == Some(true),
            "Native interrupt was not acknowledged"
        );
        Ok(())
    }

    fn end(&self) -> Result<()> {
        let response = match self.exchange(Operation::End) {
            Err(error) if refused_as_unsupported(&error) => return Ok(()),
            response => response?.context("Native interaction cannot be reached")?,
        };
        ensure!(
            response.submitted == Some(true),
            "Native end was not acknowledged"
        );
        Ok(())
    }

    /// `give` notes the message as about to be given to this bridge: the id it goes under, if any.
    fn send_image(
        &self,
        images: &[Image],
        text: &str,
        give: impl FnOnce(&Inspection) -> Result<Option<String>>,
    ) -> Result<()> {
        let preflight = || -> Result<Inspection> {
            ensure!(
                (1..=10).contains(&images.len())
                    && images
                        .iter()
                        .map(|image| image.bytes().len())
                        .sum::<usize>()
                        <= 16 * 1024 * 1024,
                "Native image input requires 1–10 images totaling at most 16 MiB"
            );
            ensure!(
                text.len() <= MAX_QUESTION_BYTES,
                "Native image caption exceeds limit"
            );
            let inspection = self
                .inspect()?
                .ok_or_else(|| anyhow!("Native interaction is unavailable"))?;
            ensure!(
                inspection.images_supported && inspection.question.is_none(),
                "Native image input is not ready"
            );
            Ok(inspection)
        };
        let bridge = preflight().map_err(|_| rejection("Native image input is not ready"))?;
        let payloads: Vec<_> = images
            .iter()
            .map(|image| ImagePayload {
                mime_type: image.mime(),
                data: base64::engine::general_purpose::STANDARD.encode(image.bytes()),
            })
            .collect();
        let request =
            give(&bridge).map_err(|_| rejection("The message could not be noted as given"))?;
        let response = self.send(Operation::Image {
            images: &payloads,
            text,
            request: request.as_deref(),
        })?;
        ensure!(
            response.submitted == Some(true),
            "Native image was not acknowledged"
        );
        Ok(())
    }

    /// Asks the bridge what changes nothing there: again when its helper goes meanwhile.
    fn withdraw(&self, command: &str) -> Result<()> {
        // Never repeated: the next helper holds it no more than one that gave it.
        let withdrawn = || {
            let reached = self
                .reach(Instant::now() + TIMEOUT)?
                .context("Native withdraw outcome is unknown")?;
            let withdraw = Operation::Withdraw { prompt: command };
            let response = self.converse(reached, withdraw, MAX_RESPONSE_BYTES)?;
            ensure!(
                response.submitted == Some(true),
                "Native withdraw was not acknowledged"
            );
            Ok(())
        };
        withdrawn().or_else(|error| {
            // Its answer was lost with its helper, or an earlier one took it back.
            let told = self.exchange(Operation::Inspect).ok().flatten();
            let mut fates = told.and_then(|told| told.deliveries).into_iter().flatten();
            match fates.any(|fate| fate.id == command && fate.state == Delivery::Cancelled) {
                true => Ok(()),
                false => Err(error),
            }
        })
    }

    fn exchange(&self, operation: Operation<'_>) -> Result<Option<Response>> {
        self.exchange_bounded(operation, MAX_RESPONSE_BYTES)
    }

    /// Has the bridge do something. Nothing is written until the peer is known, so whatever fails
    /// before is a [`rejection`], as it is while a bridge that reloads has no socket.
    fn send(&self, operation: Operation<'_>) -> Result<Response> {
        let reached = self
            .reach(Instant::now() + TIMEOUT)
            .ok()
            .flatten()
            .ok_or_else(|| rejection("Native interaction cannot be reached"))?;
        self.converse(reached, operation, MAX_RESPONSE_BYTES)
    }

    fn exchange_bounded(&self, operation: Operation<'_>, limit: usize) -> Result<Option<Response>> {
        let by = |deadline| {
            self.reach(deadline)?
                .map(|reached| self.converse(reached, operation, limit))
                .transpose()
        };
        let mut answer = by(Instant::now() + TIMEOUT);
        if answer.as_ref().is_err_and(|error| error.is::<CutOff>()) {
            let until = Instant::now() + REPLACED;
            // Until its next helper listens there is no socket, or one nobody answers.
            while !matches!(answer, Ok(Some(_))) && Instant::now() < until {
                self.current_process()?;
                std::thread::sleep(Duration::from_millis(25));
                answer = by(until);
            }
            if !matches!(answer, Ok(Some(_))) {
                return Err(CutOff.into());
            }
        }
        answer
    }

    /// Gives an answer that names what it is for by an ID used once: again when the helper goes
    /// meanwhile and `open` says the same is still asked.
    fn send_answer(
        &self,
        operation: Operation<'_>,
        open: impl Fn() -> Result<bool>,
    ) -> Result<Response> {
        match self.send(operation) {
            Err(error) if error.is::<CutOff>() && open().unwrap_or(false) => self.send(operation),
            sent => sent,
        }
    }

    /// Connects to the bridge and verifies it: none while it has no socket.
    fn reach(&self, deadline: Instant) -> Result<Option<Reached>> {
        self.current_process()?;
        let path = self.socket_path();
        let Some(before) = secure_socket(&self.directory, &path)? else {
            return Ok(None);
        };
        let stream = connect(&path, deadline)
            .map_err(|_| anyhow!("Cannot connect to native interaction socket"))?;
        verify_peer(&stream, &self.identity, before.uid())?;
        self.current_process()?;
        same_socket(&self.directory, &path, &before)?;
        Ok(Some(Reached {
            stream,
            path,
            before,
            deadline,
        }))
    }

    fn converse(
        &self,
        reached: Reached,
        operation: Operation<'_>,
        limit: usize,
    ) -> Result<Response> {
        let Reached {
            stream,
            path,
            before,
            deadline,
        } = reached;
        {
            let writer = DeadlineWriter {
                within: Within::new(&stream, deadline),
                written: 0,
                maximum: MAX_REQUEST_BYTES,
            };
            let mut writer = BufWriter::with_capacity(16 * 1024, writer);
            serde_json::to_writer(
                &mut writer,
                &Request {
                    v: 1,
                    identity: &self.identity,
                    operation,
                },
            )
            .map_err(|_| anyhow!("Cannot write native interaction request"))?;
            writer
                .write_all(b"\n")
                .and_then(|()| writer.flush())
                .map_err(|_| anyhow!("Cannot write native interaction request"))?;
        }
        let body =
            read_response(Within::new(&stream, deadline), limit).map_err(|error| {
                match error.kind() {
                    io::ErrorKind::UnexpectedEof | io::ErrorKind::ConnectionReset => {
                        anyhow::Error::new(CutOff)
                    }
                    _ => anyhow!("Cannot read bounded native interaction response"),
                }
            })?;
        self.current_process()?;
        same_socket(&self.directory, &path, &before)?;
        let response: Response = serde_json::from_slice(&body)
            .map_err(|_| anyhow!("Invalid native interaction response"))?;
        ensure!(
            response.v == 1 && response.identity == self.identity,
            "Native response identity does not match"
        );
        if !response.ok {
            let opened = response.error.as_deref() == Some("terminal_prompt");
            ensure!(
                (opened || response.submitted != Some(true)) && response.question.is_none(),
                "Contradictory native submission receipt"
            );
            let why = match response.error.as_deref() {
                Some("stale_question" | "busy" | "idle") => Some(Refusal::Closed),
                Some("invalid_question" | "invalid_answer" | "invalid_request") => {
                    Some(Refusal::Invalid)
                }
                Some("stale_identity" | "unsupported" | "unavailable") => {
                    Some(Refusal::Unreachable)
                }
                _ => None,
            };
            if response.rejected == Some(true) && response.error.as_deref() == Some("taken") {
                return Err(anyhow::Error::new(Taken));
            }
            if response.rejected == Some(true) && response.error.as_deref() == Some("other_turn") {
                return Err(anyhow::Error::new(OtherTurn));
            }
            if response.error.as_deref() == Some("read_and_stopped") {
                return Err(anyhow::Error::new(ReadAndStopped));
            }
            if response.rejected == Some(true)
                && response.error.as_deref() == Some("terminal_draft")
            {
                return Err(InputBlockReason::TerminalDraft.into());
            }
            if response.rejected == Some(true)
                && let Some(output) = response
                    .output
                    .filter(|output| vendetta_protocol::text_ok(output, 64 * 1024))
            {
                return Err(anyhow::Error::new(TerminalOnly(output)));
            }
            if response.rejected == Some(true)
                && let Some(why) = why
            {
                let message = match response.error.as_deref() {
                    Some("unsupported") => UNSUPPORTED,
                    _ => "Native interaction was rejected before submission",
                };
                return Err(refusal(message, why));
            }
            // Escape in its terminal: the harness takes nothing until someone types there.
            if response.rejected == Some(true) && response.error.as_deref() == Some("stopped") {
                return Err(InputBlockReason::Stopped.into());
            }
            // Someone types in its prompt.
            if response.rejected == Some(true) && response.error.as_deref() == Some("typing") {
                return Err(InputBlockReason::Busy.into());
            }
            // A dialog waits in the terminal, before it or of its own.
            if opened {
                let error = anyhow::Error::from(InputBlockReason::TerminalPrompt);
                return Err(match response.submitted {
                    Some(true) => error.context(OpenedDialog),
                    _ => error,
                });
            }
            bail!("Native interaction outcome is unknown");
        }
        ensure!(
            response.error.is_none() && response.rejected != Some(true),
            "Invalid native submission receipt"
        );
        if let Some(question) = &response.question {
            question.validate()?;
        }
        Ok(response)
    }
}

fn secure_socket(directory: &Path, socket: &Path) -> Result<Option<fs::Metadata>> {
    let owner = vendetta_protocol_rt::process::uid();
    let mut ancestor = PathBuf::new();
    for component in directory.components() {
        ancestor.push(component);
        let metadata = match fs::symlink_metadata(&ancestor) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(anyhow!("Cannot inspect native socket directory")),
        };
        ensure!(
            metadata.is_dir() && !metadata.file_type().is_symlink(),
            "Native socket directory must not contain symlinks"
        );
        if ancestor == directory || directory.parent() == Some(ancestor.as_path()) {
            ensure!(
                metadata.uid() == owner && metadata.mode() & 0o7777 == 0o700,
                "Native socket directory must be owned and mode 0700"
            );
        }
    }
    let metadata = match fs::symlink_metadata(socket) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(anyhow!("Cannot inspect native interaction socket")),
    };
    ensure!(
        metadata.file_type().is_socket()
            && metadata.uid() == owner
            && metadata.mode() & 0o7777 == 0o600,
        "Native socket must be owned and mode 0600"
    );
    Ok(Some(metadata))
}

fn same_socket(directory: &Path, path: &Path, before: &fs::Metadata) -> Result<()> {
    let after = secure_socket(directory, path)?
        .ok_or_else(|| anyhow!("Native interaction socket disappeared"))?;
    ensure!(
        before.dev() == after.dev() && before.ino() == after.ino(),
        "Native interaction socket changed"
    );
    Ok(())
}

fn verify_peer(stream: &UnixStream, identity: &Identity, owner: u32) -> Result<()> {
    let (pid, uid) = vendetta_protocol_rt::process::peer(stream)?;
    let mod_helper = crate::agents::harness::capabilities(&identity.provider).has_mod
        || vendetta_harness::native::is_kept(identity.pid);
    ensure!(
        (pid == identity.pid && !mod_helper
            || mod_helper
                && crate::agents::native::verify_helper(
                    &identity.provider,
                    pid,
                    identity.pid,
                    &identity.process_start
                )
                .is_ok())
            && uid == owner,
        "Native socket peer identity does not match"
    );
    Ok(())
}

/// Writes by the exchange's deadline, at most `maximum` bytes.
struct DeadlineWriter<'a> {
    within: Within<'a>,
    written: usize,
    maximum: usize,
}
impl Write for DeadlineWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.maximum - self.written {
            return Err(io::Error::other("Native protocol size limit"));
        }
        let written = self.within.write(bytes)?;
        self.written += written;
        Ok(written)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn read_response(mut within: Within<'_>, limit: usize) -> io::Result<Vec<u8>> {
    let mut body = Vec::with_capacity(8192);
    let mut chunk = [0; 8192];
    loop {
        let capacity = chunk.len().min(limit + 1 - body.len());
        let read = within.read(&mut chunk[..capacity])?;
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Incomplete native response",
            ));
        }
        if body.len() + read > limit {
            return Err(io::Error::other("Native response size limit"));
        }
        if let Some(newline) = chunk[..read].iter().position(|byte| *byte == b'\n') {
            if newline != read - 1 {
                return Err(io::Error::other("Multiple native responses"));
            }
            body.extend_from_slice(&chunk[..newline]);
            return Ok(body);
        }
        body.extend_from_slice(&chunk[..read]);
    }
}

#[cfg(test)]
pub(super) mod tests;

#[cfg(test)]
mod todo_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn native_todos_distinguish_missing_snapshot_from_explicit_clear() {
        let mut receipt = json!({
            "v":1,"identity":{"provider":"fixture","pid":1,"process_start":"1","session_id":"session"},
            "ok":true,"images_supported":false,"supported":true
        });
        let missing: Response = serde_json::from_value(receipt.clone()).unwrap();
        assert!(missing.todos.is_none());
        receipt["todos"] = serde_json::Value::Null;
        let cleared: Response = serde_json::from_value(receipt.clone()).unwrap();
        assert!(matches!(cleared.todos, Some(None)));
        receipt["todos"] =
            json!({"phases":[{"name":"phase","items":[{"text":"task","status":"abandoned"}]}]});
        let populated: Response = serde_json::from_value(receipt).unwrap();
        assert!(matches!(
            populated.todos.unwrap().unwrap().phases[0].items[0].status,
            TodoStatus::Abandoned
        ));
    }
}
