//! What the worker asks on the private socket, and what is known of the session it asks about.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{os::unix::net::UnixStream, path::PathBuf, time::Instant};
use vendetta_harness::native::{self, Approval, Naming, Usage};
use vendetta_harness::status::Background;
use vendetta_harness::wire::ToolCall;
use vendetta_protocol::plan::TodoSnapshot;
use vendetta_protocol::{Answer, Question, State};

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub provider: String,
    pub pid: u32,
    pub process_start: String,
    pub session_id: String,
}

#[derive(Default)]
pub struct Snapshot {
    pub state: State,
    pub can_submit: bool,
    /// Something its session started runs on or wakes it, whatever its state says.
    pub goes_on: bool,
    /// The harness knows a message that comes again by its id.
    pub keeps_ids: bool,
    /// It sends the reply's text while someone reads along ([`super::reads`]).
    pub live: bool,
    pub question: Option<Question>,
    /// The key of the call that asks it.
    pub question_call: Option<String>,
    pub todos: Option<TodoSnapshot>,
    pub todos_supported: bool,
    /// Its subagents' calls in flight, as shown.
    pub shown: Vec<ToolCall>,
    /// The subagents the program lists as working, whatever the main loop's state;
    /// display only.
    pub subagents: Vec<native::Subagent>,
    /// What the program's status line reads, once the harness has a reading.
    pub usage: Option<Usage>,
    /// The permission dialogs open now, a subagent's too, oldest first: the
    /// owner can answer each from Vendetta unless it is `terminal`.
    pub approvals: Vec<Approval>,
    /// A dialog open in the program's terminal that the harness did not raise and
    /// cannot answer.
    pub dialog: Option<native::Dialog>,
    /// A dialog the command it runs may open that the harness cannot tell from
    /// that command's progress, for the worker to read off the screen.
    pub unseen: Option<native::Dialog>,
    /// The newest model switch Vendetta asked for, and how it went.
    pub switch: Option<native::ModelSwitch>,
    /// Work the session's turn left running in the background: sub-agents
    /// the program lists as working, and the tasks its last turn's end named.
    pub background: Vec<Background>,
    /// The usage limit the main loop's last turn ended on, until another starts.
    pub limit: Option<Hit>,
    /// The main loop's last turn ended on the program's login refused, until another starts.
    pub auth_failed: bool,
    /// The main loop's last turn ended on an unrecovered error, until another starts: its cause in
    /// fixed words of the harness's own, never the provider's; empty where it says none.
    pub turn_error: Option<String>,
    /// The permission mode, as the program's engine reports it.
    pub permission_mode: Option<String>,
    /// The main loop's current turn, which changes as each turn starts.
    pub turn: Option<String>,
    /// The main conversation is being compacted.
    pub compacting: bool,
    /// The conversation's display name as the keeper knows it (from `--name` or
    /// `session_title_changed`), until the transcript has it: `Some(None)` once it was cleared,
    /// `None` while nothing was said of it.
    pub title: Option<Option<String>>,
}

/// As many of `open` as an inspection's answer holds in `left` bytes.
pub fn fitting(open: impl Iterator<Item = Approval>, mut left: usize) -> Vec<Approval> {
    open.filter(|approval| {
        // With the comma or bracket after it.
        let bytes = serde_json::to_vec(approval).map_or(usize::MAX, |said| said.len() + 1);
        let rest = left.checked_sub(bytes);
        left = rest.unwrap_or(left);
        rest.is_some()
    })
    .take(native::MAX_APPROVALS)
    .collect()
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Settlement {
    Accepted,
    Rejected,
    Uncertain,
    /// Run, and a dialog it opened waits for an answer in the program's terminal.
    Terminal,
    /// Unsent: Escape in the terminal stopped the session, and the program takes
    /// nothing from the harness until someone types there.
    Stopped,
    /// Unsent: the owner types in the program's prompt just now.
    Busy,
    /// Unsent: the program's question cannot take this answer; another can answer it.
    Invalid,
    /// A Send now interrupt left unsent: the prompts it was for already
    /// joined the running turn, which goes on with them.
    Taken,
    /// An interrupt left unsent: the turn it named is not the one that runs.
    OtherTurn,
    /// A Send now interrupt that ended the turn just after it took its prompt.
    ReadAndStopped,
}

/// The most characters of a command's output the helper passes on.
pub const MAX_OUTPUT_CHARS: usize = 12_000;

/// Whether `id` is a command's, as the helper or the worker makes one.
pub fn command_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[derive(Deserialize)]
pub struct External {
    pub v: u8,
    pub identity: Identity,
    #[serde(flatten)]
    pub op: Operation,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Operation {
    Inspect,
    Todos,
    Tools,
    Usage,
    Commands,
    Submit {
        text: String,
        require_idle: bool,
        #[serde(default)]
        naming: Option<Naming>,
        /// The command's id, when the worker names it itself.
        #[serde(default)]
        request: Option<String>,
    },
    Answer {
        question_id: String,
        #[serde(default)]
        answers: Vec<Answer>,
        cancel: bool,
    },
    Interrupt {
        /// Send now: only while a prompt the harness holds still waits.
        #[serde(default)]
        held: bool,
        /// Send now's prompt, by the command id the harness accepted it under.
        #[serde(default)]
        prompt: Option<String>,
        /// Only while the message of this command id alone has the turn.
        #[serde(default)]
        turn: Option<String>,
        /// The owner's own: ends a turn that waits on an approval too.
        #[serde(default)]
        approval: bool,
    },
    Approve {
        approval_id: String,
        allow: bool,
        #[serde(default)]
        words: Option<String>,
        /// Saves the rules it offers too.
        #[serde(default)]
        always: bool,
    },
    Withdraw {
        prompt: String,
    },
    /// The owner's own message after Escape, put in the program's prompt for the
    /// worker to enter there.
    Type {
        text: String,
        #[serde(default)]
        request: Option<String>,
    },
    /// Whether that message, by its command id, stands in the prompt alone.
    Alone {
        prompt: String,
    },
    /// The reply as it is written, once there is more of it than `after` (`vendetta_harness::live`).
    Live {
        #[serde(default)]
        after: Option<String>,
        wait_ms: u64,
    },
}

pub struct Pending {
    pub id: String,
    pub session_id: String,
    pub command: Option<Value>,
    pub stream: UnixStream,
    pub deadline: Instant,
    pub dispatched: bool,
    pub queued: Option<Queued>,
    /// A text submission or a typed message, whose acceptance names its fate by this command's id.
    pub submit: bool,
    /// The approval this answers, gone once it is accepted.
    pub approval: Option<String>,
}

/// Where a prompt sent into a running turn is to show up, for
/// [`Harness::recorded`](crate::host::Harness::recorded).
pub struct Queued {
    pub path: PathBuf,
    pub offset: u64,
}

/// The usage limit a turn ended on, in the harness's own words.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Hit {
    pub message: String,
}
impl Hit {
    pub fn valid(&self) -> bool {
        self.message.chars().count() <= 200 && !self.message.chars().any(char::is_control)
    }
}
