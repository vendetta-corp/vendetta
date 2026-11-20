//! What the worker calls on a harness: one method per call of the wire, the
//! same whether the harness runs in the worker or behind its socket.

use crate::wire::*;
use anyhow::Result;
use std::path::Path;
use vendetta_protocol::{FinalReference, Profile};

/// The version of these calls and their types. A harness speaking another is
/// refused at `hello`.
pub const CONTRACT: u32 = 1;

/// One harness, as the worker reaches it. Every call may fail; a call its
/// declared capabilities do not promise fails with `unsupported: …`. Errors
/// start with a code: `unsupported`, `invalid`, `not_found`, or `changed`.
pub trait Harness: Send + Sync {
    fn hello(&self) -> Result<Hello>;

    // Transcripts.

    /// The transcript whose header names this conversation, if it exists yet.
    fn locate(&self, session: &SessionRef) -> Result<Option<Located>>;
    /// The completed replies past the cursor; with none, a baseline at the end.
    fn messages(&self, read: &MessagesRead) -> Result<Messages>;
    /// A cursor at the transcript's end, taken before a prompt is sent.
    fn prepare_input(&self, read: &MessagesRead) -> Result<Cursor>;
    /// The open turn's text and tool calls past the cursor.
    fn progress(&self, read: &ProgressRead) -> Result<Progress>;
    /// The newest prompts and replies, oldest first; `None` without a transcript.
    fn history(&self, read: &HistoryRead) -> Result<Option<Vec<HistoryEntry>>>;
    /// The newest few messages; `None` without a transcript.
    fn peek(&self, session: &SessionRef) -> Result<Option<Peek>>;
    /// The full text of one unchanged final reply.
    fn final_text(&self, reference: &FinalReference) -> Result<String>;
    /// Whether a prompt reached the transcript since `watch.offset`.
    fn user_input_since(&self, watch: &InputWatch) -> Result<InputSeen>;
    fn usage(&self, session: &SessionRef) -> Result<Usage>;
    fn titles(&self, sessions: &[TitleQuery]) -> Result<Titles>;
    /// The whole set of live agents whose status the harness derives from
    /// their transcripts. A newly watched path's status comes from its tail.
    fn watch(&self, agents: &[Watched]) -> Result<()>;

    // Launch.

    fn launch(&self, launch: &LaunchRequest) -> Result<Arguments>;
    fn verify_resume(&self, target: &ResumeTarget) -> Result<()>;
    /// The arguments that resume this exact conversation, verified first.
    fn resume(&self, target: &ResumeTarget) -> Result<Vec<String>>;
    /// The harness's own commands that move a running agent to the choice.
    fn live_commands(&self, choice: &Choice) -> Result<Vec<String>>;
    /// What its own model picker offers, given a launch's environment.
    fn models(&self, environment: &[String]) -> Result<Vec<String>>;
    fn check_profile(&self, profile: &Profile) -> Result<()>;
    /// Ready `cwd` before a launch there. Idempotent.
    fn prepare(&self, cwd: &Path) -> Result<()>;
    fn commands(&self, request: &CommandsRequest) -> Result<CommandList>;
}
