//! What the worker calls on a harness: one method per call of the wire, the
//! same whether the harness runs in the worker or behind its socket.

use crate::wire::*;
use anyhow::Result;
use std::path::Path;
use vendetta_protocol::{FinalReference, Profile};

/// The version of these calls and their types. A harness speaking another is
/// refused at `hello`.
pub const CONTRACT: u32 = 4;

/// The error of a call a harness does not answer.
fn unsupported<T>(call: &str) -> Result<T> {
    anyhow::bail!("unsupported: this harness does not answer {call}")
}

/// One harness, as the worker reaches it. Every call may fail; a call its
/// declared capabilities do not promise fails with `unsupported: …`, which
/// each call but `hello` does unless the harness answers it. Errors start
/// with a code: `unsupported`, `invalid`, `not_found`, or `changed`.
pub trait Harness: Send + Sync {
    fn hello(&self) -> Result<Hello>;

    // Transcripts.

    /// The transcript whose header names this conversation, if it exists yet.
    fn locate(&self, _session: &SessionRef) -> Result<Option<Located>> {
        unsupported("locate")
    }
    /// The completed replies past the cursor; with none, a baseline at the end.
    fn messages(&self, _read: &MessagesRead) -> Result<Messages> {
        unsupported("messages")
    }
    /// A cursor at the transcript's end, taken before a prompt is sent.
    fn prepare_input(&self, _read: &MessagesRead) -> Result<Cursor> {
        unsupported("prepare_input")
    }
    /// The open turn's text and tool calls past the cursor.
    fn progress(&self, _read: &ProgressRead) -> Result<Progress> {
        unsupported("progress")
    }
    /// The newest prompts and replies, oldest first; `None` without a transcript.
    fn history(&self, _read: &HistoryRead) -> Result<Option<Vec<HistoryEntry>>> {
        unsupported("history")
    }
    /// The newest few messages; `None` without a transcript.
    fn peek(&self, _session: &SessionRef) -> Result<Option<Peek>> {
        unsupported("peek")
    }
    /// The full text of one unchanged final reply.
    fn final_text(&self, _reference: &FinalReference) -> Result<String> {
        unsupported("final_text")
    }
    /// Whether a prompt reached the transcript since `watch.offset`.
    fn user_input_since(&self, _watch: &InputWatch) -> Result<InputSeen> {
        unsupported("user_input_since")
    }
    fn usage(&self, _session: &SessionRef) -> Result<Usage> {
        unsupported("usage")
    }
    fn titles(&self, _sessions: &[TitleQuery]) -> Result<Titles> {
        unsupported("titles")
    }
    /// The configuration folder of the account whose conversation `transcript` is.
    fn account(&self, _transcript: &Path) -> Result<Option<std::path::PathBuf>> {
        unsupported("account")
    }
    /// `live.current`, with what the account's cache in `live.config` and its
    /// live sessions' readings say of its plan and limits merged in.
    fn live_limits(&self, _live: &LiveLimits) -> Result<AccountLimits> {
        unsupported("live_limits")
    }
    /// Whether the agent's composer on `screen` (its text with SGR escapes,
    /// as its host captures it) holds unsent text; `None` when none shows.
    fn composer(&self, _screen: &str) -> Result<Option<bool>> {
        unsupported("composer")
    }
    /// What holds the agent's terminal instead of its prompt, read off
    /// `screen` (plain text); `None` when its prompt shows or it cannot tell.
    fn blocker(&self, _screen: &str) -> Result<Option<crate::native::Blocker>> {
        unsupported("blocker")
    }
    /// Why `screen` (plain text) shows the agent waiting at its prompt with
    /// nothing running, as after an interrupt it has no event for; `None`
    /// when it shows anything else or it cannot tell.
    fn screen_idle(&self, _screen: &str) -> Result<Option<String>> {
        unsupported("screen_idle")
    }
    /// The whole set of live agents whose status the harness derives from
    /// their transcripts. A newly watched path's status comes from its tail.
    fn watch(&self, _agents: &[Watched]) -> Result<()> {
        unsupported("watch")
    }

    // Launch.

    fn launch(&self, _launch: &LaunchRequest) -> Result<Arguments> {
        unsupported("launch")
    }
    fn verify_resume(&self, _target: &ResumeTarget) -> Result<()> {
        unsupported("verify_resume")
    }
    /// The arguments that resume this exact conversation, verified first.
    fn resume(&self, _target: &ResumeTarget) -> Result<Vec<String>> {
        unsupported("resume")
    }
    /// The harness's own commands that move a running agent to the choice.
    fn live_commands(&self, _choice: &Choice) -> Result<Vec<String>> {
        unsupported("live_commands")
    }
    /// What its own model picker offers, given a launch's environment.
    fn models(&self, _environment: &[String]) -> Result<Vec<crate::wire::OfferedModel>> {
        unsupported("models")
    }
    fn check_profile(&self, _profile: &Profile) -> Result<()> {
        unsupported("check_profile")
    }
    /// Ready `cwd` before a launch there. Idempotent.
    fn prepare(&self, _cwd: &Path) -> Result<()> {
        unsupported("prepare")
    }
    fn commands(&self, _request: &CommandsRequest) -> Result<CommandList> {
        unsupported("commands")
    }

    // Capability::Completes

    /// The command that answers one prompt headless, which the caller runs.
    fn complete_command(&self, _request: &CompleteRequest) -> Result<CompleteCommand> {
        unsupported("complete_command")
    }

    // Capability::Talks

    /// The command that runs a voice call's model process, which the caller runs.
    fn talk_command(&self, _request: &TalkRequest) -> Result<TalkCommand> {
        unsupported("talk_command")
    }

    // Capability::Master

    /// The command that starts the Master, which the worker launches.
    fn master_command(&self, _request: &MasterRequest) -> Result<MasterCommand> {
        unsupported("master_command")
    }
}
