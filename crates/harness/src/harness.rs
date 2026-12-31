//! What the worker calls on a harness: one method per call of the wire, the
//! same whether the harness runs in the worker or behind its socket.

use crate::wire::*;
use anyhow::Result;
use std::path::Path;
use vendetta_protocol::{FinalReference, Profile, rpc::homes::ChatState};

/// The version of these calls and their types. A harness speaking another is
/// refused at `hello`.
pub const CONTRACT: u32 = 23;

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
    /// Whether nothing of this conversation is saved: no file named for it
    /// in the session folders, the harness's and the process's, each read
    /// whole. An error wherever that can't be told.
    fn unsaved(&self, _session: &SessionProcess) -> Result<bool> {
        unsupported("unsaved")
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
    /// The reply that a conversation without a native bridge writes now, waited for up to
    /// `read.wait_ms`; `None` where the harness tells none.
    fn live(&self, _read: &LiveRead) -> Result<Option<crate::live::Answer>> {
        unsupported("live")
    }
    /// One tool call in full, with its result when written, found in the
    /// transcript's newest part by its key; `None` when it is not there.
    fn tool_detail(
        &self,
        _read: &ToolRead,
    ) -> Result<Option<vendetta_protocol::relayed::ToolDetail>> {
        unsupported("tool_detail")
    }
    /// What the background jobs are that a conversation's status names, and one
    /// of them in full: read as asked, kept and logged nowhere.
    fn jobs(&self, _read: &JobsRead) -> Result<JobsTold> {
        unsupported("jobs")
    }
    /// The newest prompts and replies, oldest first; `None` without a transcript.
    fn history(&self, _read: &HistoryRead) -> Result<Option<Vec<HistoryEntry>>> {
        unsupported("history")
    }
    /// When the transcript was last written, if its newest turn is over and
    /// nothing it was given since goes on, nor any of `read.work`; `None` when that is not certain.
    fn turn_over(&self, _read: &TurnOverRead) -> Result<Option<i64>> {
        unsupported("turn_over")
    }
    /// The next part of the transcript as the message log keeps it; `None` without a transcript.
    fn log_part(&self, _read: &LogRead) -> Result<Option<LogPart>> {
        unsupported("log_part")
    }
    /// The files a conversation needs to go on elsewhere, as they are now; `None` without a
    /// transcript.
    fn session_files(&self, _session: &SessionRef) -> Result<Option<SessionFiles>> {
        unsupported("session_files")
    }
    /// What the conversation shares with its project's others, as it is now; `None` where the
    /// harness keeps no such thing, or has none of it.
    fn project_files(&self, _project: &ProjectRef) -> Result<Option<ProjectFiles>> {
        unsupported("project_files")
    }
    /// Puts the files of a conversation fetched from another computer where the harness looks for
    /// them, and answers its transcript there. Asked again, it does the same.
    fn place_session(&self, _placed: &SessionPlaced) -> Result<std::path::PathBuf> {
        unsupported("place_session")
    }
    /// Refuses the files of conversation `session` when its harness here can't go on from them, or has
    /// it open and would write on beside them, saying what is to be done first; no `state` where the
    /// copy names nothing but the transcript.
    fn takes_session(&self, _session: &str, _state: Option<&ChatState>) -> Result<()> {
        unsupported("takes_session")
    }
    /// Whether anybody said anything to the conversation after a time, whoever: false only when
    /// every record since is known to be nobody's words, an error when that can't be told.
    fn said_since(&self, _since: &SaidSince) -> Result<bool> {
        unsupported("said_since")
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
    /// What `screen` (plain text) says of the agent that no event does: idle
    /// at its prompt, or what still runs; `None` when it cannot tell.
    fn screen_status(&self, _screen: &str) -> Result<Option<crate::native::ScreenStatus>> {
        unsupported("screen_status")
    }
    /// The next thing an interrupt types into a terminal showing `screen`;
    /// `None` for a harness Ctrl+C interrupts.
    fn interrupt_step(&self, _screen: &str) -> Result<Option<crate::native::InterruptStep>> {
        unsupported("interrupt_step")
    }
    /// The key that clears what holds the agent's idle prompt on `screen`
    /// before input is typed, deciding nothing; `None` when nothing does.
    fn clear_key(&self, _screen: &str) -> Result<Option<String>> {
        unsupported("clear_key")
    }
    /// Where `text`, just submitted into the agent's prompt, is on `screen`;
    /// `None` when the harness cannot tell.
    fn typed(&self, _screen: &str, _text: &str) -> Result<Option<crate::native::Typed>> {
        unsupported("typed")
    }
    /// The words that stand in the agent's prompt on `screen`; `None` when it
    /// is empty or the harness cannot tell all of them for sure.
    fn standing(&self, _screen: &str) -> Result<Option<String>> {
        unsupported("standing")
    }
    /// What has the keys on `screen`, and whether its prompt holds `text`;
    /// `None` when the harness cannot tell.
    fn holds(
        &self,
        _screen: &crate::native::Drawn,
        _text: &str,
    ) -> Result<Option<crate::native::Holds>> {
        unsupported("holds")
    }
    /// The whole set of live agents whose status the harness derives from
    /// their transcripts. A newly watched path's status comes from its tail.
    fn watch(&self, _agents: &[Watched]) -> Result<()> {
        unsupported("watch")
    }
    /// What each of `query.clients` that is a client of shared server
    /// `query.server` shows.
    fn clients(&self, _query: &ClientsQuery) -> Result<Clients> {
        unsupported("clients")
    }
    /// Ends the turn of a conversation a shared server runs; done once it
    /// has ended, or none was running.
    fn end_turn(&self, _turn: &SharedTurn) -> Result<()> {
        unsupported("end_turn")
    }
    /// Gives a prompt to a conversation a shared server runs, whichever its
    /// terminals show. An error after which the server may have it is
    /// [`vendetta_protocol_rt::Uncertain`]; one it never got is [`Took::Refused`].
    fn prompt(&self, _prompt: &SharedPrompt) -> Result<Took> {
        unsupported("prompt")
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
    /// What its own model picker offers an agent started as `_request` says:
    /// what it holds now, renewed first when stale if `_request` says so.
    fn models(
        &self,
        _request: &crate::wire::ModelsRequest,
    ) -> Result<Vec<crate::wire::OfferedModel>> {
        unsupported("models")
    }
    /// What an agent started as `_request` says runs with when nobody picks,
    /// at once: outside any project, then in each folder where it differs.
    fn start_defaults(
        &self,
        _request: &crate::wire::DefaultsRequest,
    ) -> Result<Vec<crate::wire::StartDefault>> {
        unsupported("start_defaults")
    }
    /// Whether an agent started as `_request` says has a login.
    fn sign_in(&self, _request: &crate::wire::ModelsRequest) -> Result<crate::wire::SignIn> {
        unsupported("sign_in")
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

    // Tools.

    /// Registers a target's folder of skills and gateway entry in the harness,
    /// or removes that registration when the folder is gone. Idempotent.
    fn tools_register(&self, _request: &RegisterRequest) -> Result<Registered> {
        unsupported("tools_register")
    }
    /// A registered target's folder changed: its running sessions take it up
    /// once idle, or are told to restart. A harness whose next start reads
    /// the folder answers `needed: false`.
    fn tools_reload(&self, _request: &ReloadRequest) -> Result<Reloaded> {
        Ok(Reloaded::default())
    }
    /// The owner's skills and MCP servers in the harness's own config, or the
    /// removal of those the owner confirmed.
    fn tools_import(&self, _request: &ImportRequest) -> Result<Imported> {
        unsupported("tools_import")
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
