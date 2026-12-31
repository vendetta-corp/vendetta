//! What a harness plugin implements: a trait whose defaults mean "not
//! supported", so a harness Vendetta only observes implements `id` and
//! nothing else. `served` answers the worker's calls from it.

use crate::*;

use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::{
    fs::File,
    io::BufRead,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};
use vendetta_protocol::{Capability, Declaration, rpc::homes::ChatState};

/// What a harness declared it can do, as flags read on hot paths.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Capabilities {
    /// Vendetta starts agents of it.
    pub launchable: bool,
    /// Transcripts Vendetta can read, resolve, and resume exactly.
    pub transcripts: bool,
    /// The guarded native bridge accepts image input.
    pub native_images: bool,
    /// A native extension or Mod answers questions and delivers images.
    pub native_interaction: bool,
    /// Vendetta's bridge runs in it, or keeps it: turns, questions and approvals go through that.
    pub has_mod: bool,
    /// The native bridge reports the agent's todos and slash commands.
    pub native_reports: bool,
    /// Takes a conversation's display name as a launch argument.
    pub names_at_launch: bool,
    /// Takes its new conversation's id, a UUID, as a launch argument.
    pub session_at_launch: bool,
    /// Resumes an exact conversation from its transcript file.
    pub resumes_from_file: bool,
    /// `/new` from a chat resets its idle conversation in the same process.
    pub resets_from_chat: bool,
    /// `/queue` from a chat queues a prompt behind the running turn.
    pub queues_prompts: bool,
    /// Its native questions take a free-text note beside the chosen options.
    pub question_notes: bool,
    /// Launches with and resumes under a session capability profile.
    pub session_profiles: bool,
    /// Creates the transcript only after the first input.
    pub defers_baseline: bool,
    /// Reads on from the first owner input after a time (`is_user_input`).
    pub reads_since_start: bool,
    /// Atomically rewrites earlier transcript records during a live turn.
    pub rewrites_transcripts: bool,
    /// Moves a running agent to another model or effort with its own commands.
    pub changes_model_live: bool,
    /// Its conversations' titles come from their own metadata; a pane's comes
    /// first with `titles_pane`.
    pub conversation_titles: bool,
    /// Those titles are kept in a title index, apart from the transcript.
    pub index_titles: bool,
    /// It titles its pane with the conversation's name; until it does, tmux's
    /// is the host's name, which is no title.
    pub titles_pane: bool,
    /// The transcript header holds the working directory a conversation
    /// resumes in, and a conversation whose transcript is gone is gone.
    pub transcript_cwd: bool,
    /// [`Capability::Moves`].
    pub moves: bool,
    /// It may write a final answer again; the record's identity dedupes it.
    pub repeats_finals: bool,
    /// Idle, it appends untimed bookkeeping records that are not activity.
    pub idle_bookkeeping: bool,
    /// Its agents' status comes from the transcript each holds open.
    pub transcript_status: bool,
    /// Answers one prompt headless (`complete_command`).
    pub completes: bool,
    /// Runs a voice call's model process (`talk_command`).
    pub talks: bool,
    /// Runs as the Master (`master_command`).
    pub master: bool,
    /// Its extension or Mod puts the owner's workflows in each root
    /// session's system prompt.
    pub system_instructions: bool,
    pub launch_instructions: bool,
    /// Its permission prompts show only on its screen.
    pub screen_prompts: bool,
    /// Until its first status record, its process reads idle.
    pub idle_until_recorded: bool,
    /// It reads off its terminal's cells what has the keys there (`holds`),
    /// which stands in for `blocker` and says where typed text goes.
    pub terminal_holds: bool,
    /// A message goes to it under the log's id, which names its record.
    pub names_messages: bool,
    /// Nothing names the record of a message typed to it: that is told by words, order and time.
    pub matches_messages: bool,
    /// Its bridge tells what became of each message, gives it back, and runs one given again once.
    pub saves_messages: bool,
    /// Vendetta's plugin in it writes its transcripts: a conversation may have none.
    pub plugin_transcripts: bool,
    /// One whose state stays unknown is restarted.
    pub restarts_unknown: bool,
    /// [`Capability::Headless`].
    pub headless: bool,
}

/// The file a conversation goes on from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionState {
    pub state: ChatState,
    /// That file or a copy of it, whole and written no more; none while it is written, or when it
    /// is too large.
    pub file: Option<PathBuf>,
}

/// The arguments and environment that start an agent without approval prompts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Unattended {
    pub arguments: &'static [&'static str],
    pub environment: &'static [&'static str],
}

impl Capabilities {
    /// What a declaration's capability list says.
    pub fn declared(capabilities: &[Capability]) -> Self {
        let has = |capability| capabilities.contains(&capability);
        Self {
            launchable: has(Capability::Launch),
            transcripts: has(Capability::Transcripts),
            native_images: has(Capability::NativeImages),
            native_interaction: has(Capability::NativeInteraction),
            has_mod: has(Capability::ModBridge),
            native_reports: has(Capability::NativeReports),
            names_at_launch: has(Capability::NamesAtLaunch),
            session_at_launch: has(Capability::SessionAtLaunch),
            resumes_from_file: has(Capability::ResumesFromFile),
            resets_from_chat: has(Capability::ResetsFromChat),
            queues_prompts: has(Capability::QueuesPrompts),
            question_notes: has(Capability::QuestionNotes),
            session_profiles: has(Capability::SessionProfiles),
            defers_baseline: has(Capability::DefersBaseline),
            reads_since_start: has(Capability::ReadsSinceStart),
            rewrites_transcripts: has(Capability::RewritesTranscripts),
            changes_model_live: has(Capability::ChangesModelLive),
            conversation_titles: has(Capability::ConversationTitles),
            index_titles: has(Capability::IndexTitles),
            titles_pane: has(Capability::TitlesPane),
            transcript_cwd: has(Capability::TranscriptCwd),
            moves: has(Capability::Moves),
            repeats_finals: has(Capability::RepeatsFinals),
            idle_bookkeeping: has(Capability::IdleBookkeeping),
            transcript_status: has(Capability::TranscriptStatus),
            completes: has(Capability::Completes),
            talks: has(Capability::Talks),
            master: has(Capability::Master),
            system_instructions: has(Capability::SystemInstructions),
            launch_instructions: has(Capability::LaunchInstructions),
            screen_prompts: has(Capability::ScreenPrompts),
            idle_until_recorded: has(Capability::IdleUntilRecorded),
            terminal_holds: has(Capability::TerminalHolds),
            names_messages: has(Capability::NamesMessages),
            matches_messages: has(Capability::MatchesMessages),
            saves_messages: has(Capability::SavesMessages),
            plugin_transcripts: has(Capability::PluginTranscripts),
            restarts_unknown: has(Capability::RestartsUnknown),
            headless: has(Capability::Headless),
        }
    }
    /// Of its agent that runs without a terminal: all goes through its keeper, whatever the harness
    /// can do in a terminal, and there is no screen to read.
    pub fn kept(self) -> Self {
        Self {
            has_mod: true,
            native_interaction: true,
            native_images: false,
            native_reports: true,
            changes_model_live: true,
            names_messages: true,
            saves_messages: true,
            matches_messages: false,
            screen_prompts: false,
            terminal_holds: false,
            transcript_status: false,
            idle_until_recorded: false,
            ..self
        }
    }
}

/// One agent provider. Implementations are unit structs registered once in
/// the core's registry; every method is a plain dispatch, so hot paths pay a
/// virtual call and no allocation beyond what the method itself returns.
/// Input a record holds that history shows no prompt for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HiddenInput {
    /// The owner's, such as a slash command logged as markup.
    Owner,
    /// The owner's, carried out by the harness itself: the agent has nothing to do for it.
    Command,
    /// The harness's own, following up tool calls, as a finished background task's notification
    /// does: the IDs of the calls it names, or of their [jobs](Plugin::jobs).
    FollowUp(Vec<String>),
    /// Any other, such as another agent's message or context for a prompt: it opened a turn if,
    /// the last one over, the agent works on it with no prompt between.
    Wake,
    /// The owner's, stopping the agent's turn, unless the agent works on after it.
    Interrupt,
    /// The stopping of one step, by the owner or the agent itself: of the turn too, if a prompt
    /// or nothing comes next.
    StepStop,
}

/// What a record says of [background work](Plugin::background).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Background<'v> {
    /// The call of this ID asks for some: its result is to say what became of it.
    Asked(&'v str),
    /// It started, or was resumed.
    Started(&'v str),
    /// Some started whose end no record would tell.
    Unknown,
    /// The calls the record answers left none running.
    Nothing,
}

/// A background job, as [`Plugin::job_output`] finds its output.
pub struct JobAt<'a> {
    pub id: &'a str,
    /// The record that says it started, in `transcript`.
    pub started: &'a Value,
    pub transcript: &'a Path,
    /// The last record that [names](Plugin::names_job_output) an output file.
    pub named: Option<&'a Value>,
    /// The live agent's environment, `NAME=value` each; empty when there is none to read.
    pub environment: &'a [String],
}

/// What the call that started a background job says of it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct JobWords {
    pub description: Option<String>,
    /// The command it runs, whole.
    pub command: Option<String>,
}

/// Where a background job prints to.
#[derive(Debug, PartialEq, Eq)]
pub struct JobOutput {
    /// The files it may be, the likeliest first.
    pub files: Vec<PathBuf>,
    /// What the path of the file opened must end with, whole names: the session's own folder and
    /// the job's file in it.
    pub own: PathBuf,
    /// The job is a child process of the agent's that prints there as long as it runs.
    pub printed: bool,
}

/// What a record says in a form of its own. The log takes all of it, history the prompts shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OtherForm {
    /// What the owner typed that the harness carried out itself, such as a shell line.
    Command(String),
    /// A prompt; not `shown` when its words may be the harness's own.
    Prompt {
        text: String,
        images: Vec<vendetta_protocol::MessageImage>,
        shown: bool,
    },
    /// Something said to the agent by no prompt, such as another session's message.
    Told(String),
    /// A command nobody gave: Vendetta's own.
    Reload,
}

impl HiddenInput {
    /// Whether it may have stopped the turn.
    pub fn stops(&self) -> bool {
        matches!(self, Self::Interrupt | Self::StepStop)
    }
}

pub trait Plugin: Send + Sync {
    /// Its declared id.
    fn id(&self) -> &'static str;

    /// What it says of itself: its name, look, capabilities, how its
    /// processes are told apart, and its efforts.
    fn declaration(&self) -> Declaration;

    // Titles.

    /// The index of conversation titles beside `transcript`, or with none,
    /// the default one; read as JSON lines of `id` and `thread_name`.
    fn title_index(&self, _transcript: Option<&Path>) -> Option<PathBuf> {
        None
    }

    /// The title conversation `id` holds in its own transcript `file`.
    fn conversation_title(&self, _file: &mut File, _id: &str) -> Option<String> {
        None
    }

    /// The title of conversation `id`, for a harness that keeps no transcripts
    /// itself: from a store of its own, one of `title_files`.
    fn stored_title(&self, _id: &str) -> Option<String> {
        None
    }

    /// The files apart from its transcripts that `conversation_title` or
    /// `stored_title` reads: a change to any asks for the title again.
    fn title_files(&self) -> Vec<PathBuf> {
        Vec::new()
    }

    // Sessions.

    /// The folders holding its transcripts, under the home folder `home`.
    fn session_roots(&self, _home: Option<&Path>) -> Vec<PathBuf> {
        Vec::new()
    }

    /// How the transcript of conversation `id` is named and nested.
    fn session_layout(&self, _id: &str) -> Option<SessionLayout> {
        None
    }

    /// The session roots a process with this environment keeps, which may be
    /// other than [`Plugin::session_roots`]; `None` where it can't be told.
    fn process_session_roots(&self, _environment: &[String]) -> Option<Vec<PathBuf>> {
        None
    }

    /// A session ID this provider could have written, beyond `safe_session_id`.
    fn valid_session_id(&self, _id: &str) -> bool {
        true
    }

    /// The transcript path may hold conversation `id`.
    fn accepts_session_path(&self, _path: &Path, _id: &str) -> bool {
        true
    }

    /// The saved ID and working directory of a transcript header, when it is `id`'s.
    fn session_header(&self, _reader: &mut dyn BufRead, _id: &str) -> Option<(String, String)> {
        None
    }

    // Launch and resume.

    /// Arguments that resume this exact conversation. Core has already checked
    /// the conversation exited and its working directory exists.
    fn resume_arguments<'a>(&self, _target: &ResumeTarget<'a>) -> Result<Vec<&'a str>> {
        bail!("Cannot restore provider: {}", self.id())
    }

    /// Check the saved transcript still holds this conversation, in its saved
    /// working directory, before a resume.
    fn verify_resume(&self, _target: &ResumeTarget<'_>) -> Result<()> {
        Ok(())
    }

    /// The flag that starts a launch on `effort`, one of its declared efforts.
    fn effort_argument(&self, _effort: &str) -> Option<String> {
        None
    }

    /// The flag that starts a launch, or a session profile, on `model`.
    fn model_argument(&self, model: &str) -> String {
        format!("--model={model}")
    }

    /// The flags that start a launch on `model` and `effort`: each one's own
    /// by default. A harness that lists each model's efforts refuses others.
    fn choice_arguments(&self, model: Option<&str>, effort: Option<&str>) -> Result<Vec<String>> {
        Ok(model
            .map(|model| self.model_argument(model))
            .into_iter()
            .chain(effort.and_then(|effort| self.effort_argument(effort)))
            .collect())
    }

    /// The command that moves a running agent to `model`.
    fn model_command(&self, model: &str) -> String {
        format!("/model {model}")
    }

    /// The command that moves a running agent to `effort`.
    fn effort_command(&self, effort: &str) -> String {
        format!("/effort {effort}")
    }

    /// The arguments that give a new conversation display name `name`, for a
    /// harness that declares `names_at_launch`.
    fn instructions_arguments(&self, _text: &str) -> Vec<String> {
        Vec::new()
    }

    fn name_arguments(&self, _name: &str) -> Vec<String> {
        Vec::new()
    }

    /// The arguments that give a new conversation its id, for a harness that declares
    /// `session_at_launch`.
    fn session_arguments(&self, _id: &str) -> Vec<String> {
        Vec::new()
    }

    /// Readies `cwd` before a launch there, such as trusting the workspace a
    /// launch Vendetta was asked for opens. Idempotent.
    fn prepare(&self, _cwd: &Path) -> Result<()> {
        Ok(())
    }

    /// The reply conversation `read.session_id` writes now, for a harness that writes it where it
    /// can be read before its record; waits up to `read.wait_ms` for more, on the caller's thread.
    fn live(&self, _read: &crate::wire::LiveRead) -> Option<crate::live::Answer> {
        None
    }

    // A live session's account and terminal, for a harness with a native bridge.

    /// The configuration folder of the account a transcript belongs to.
    fn account(&self, _transcript: &Path) -> Option<std::path::PathBuf> {
        None
    }

    /// `live.current` with the account's cached and live readings merged in.
    fn live_limits(&self, live: &crate::wire::LiveLimits) -> crate::wire::AccountLimits {
        live.current.clone()
    }

    /// Whether the composer on `screen` holds unsent text; `None` when none shows.
    fn composer(&self, _screen: &str) -> Option<bool> {
        None
    }

    /// What holds the terminal instead of the prompt, read off `screen`
    /// (plain text); `None` when the prompt shows or it cannot tell.
    fn blocker(&self, _screen: &str) -> Option<crate::native::Blocker> {
        None
    }

    /// What `screen` (plain text) says of the agent, for a harness that
    /// declares `screen_prompts`: the worker reads a quiet running agent's
    /// screen, and this makes it idle, or names what still runs. `None` when
    /// it cannot tell.
    fn screen_status(&self, _screen: &str) -> Option<crate::native::ScreenStatus> {
        None
    }

    /// The next thing an interrupt types into a terminal showing `screen`
    /// (plain text); `None` for a harness Ctrl+C interrupts.
    fn interrupt_step(&self, _screen: &str) -> Option<crate::native::InterruptStep> {
        None
    }

    /// The key that clears what holds the agent's idle prompt on `screen`
    /// (plain text) before input is typed, where pressing it decides nothing
    /// for the owner (agy's feedback survey: `0` skips it); `None` otherwise.
    fn clear_key(&self, _screen: &str) -> Option<String> {
        None
    }

    /// Where `text`, just typed into the agent's prompt and submitted, is on
    /// `screen` (plain text); `None` when the harness cannot tell, and the
    /// worker trusts the keys took.
    fn typed(&self, _screen: &str, _text: &str) -> Option<crate::native::Typed> {
        None
    }

    /// The words that stand in the agent's prompt on `screen` (plain text):
    /// text typed now goes behind them, and both become one message. `None`
    /// when there are none, or the screen may not show them as they are (cut,
    /// scrolled, wrapped).
    fn standing(&self, _screen: &str) -> Option<String> {
        None
    }

    /// What has the keys on `screen`, for a harness that declares
    /// `terminal_holds`: text goes into an `Empty` prompt alone, and Enter is
    /// pressed on one that holds `Text`, all of `text`. `None` when it cannot
    /// tell, and nothing is typed. It stands in for `blocker` too.
    fn holds(&self, _screen: &crate::native::Drawn, _text: &str) -> Option<crate::native::Holds> {
        None
    }

    /// How a launch runs without approval prompts, as a sandbox's agents do.
    fn unattended(&self) -> Unattended {
        Unattended::default()
    }

    /// What its own model picker offers an agent started as `_request` says: at
    /// once, or renewed first when stale (`listing::Keeper`) if it says so.
    fn models(&self, _request: &crate::wire::ModelsRequest) -> Vec<crate::wire::OfferedModel> {
        Vec::new()
    }

    /// What an agent started as `_request` says runs with when nobody picks:
    /// what the configured arguments name, else its environment, else the
    /// harness's own settings, else its list's default. Read at once, and never
    /// guessed: what the harness doesn't say stays absent.
    fn start_defaults(
        &self,
        _request: &crate::wire::DefaultsRequest,
    ) -> Vec<crate::wire::StartDefault> {
        vec![crate::wire::StartDefault::default()]
    }

    /// Whether an agent started as `_request` says has a login, by the
    /// harness's own files: signed out only when they leave no doubt, since
    /// Auto then passes this computer over.
    fn sign_in(&self, _request: &crate::wire::ModelsRequest) -> crate::wire::SignIn {
        crate::wire::SignIn::default()
    }

    /// What it refuses in `profile`, beyond its declared `profile_tools`.
    fn check_profile(&self, _profile: &vendetta_protocol::Profile) -> Result<()> {
        Ok(())
    }

    /// Session capability profile flags for its launches.
    fn profile_arguments(
        &self,
        _skills: Option<&[String]>,
        _tools: Option<&[String]>,
    ) -> Vec<String> {
        Vec::new()
    }

    // Observer hooks.

    /// Where its observer hooks are installed, when it reports through them.
    fn hook_settings(&self) -> Option<HookSettings> {
        None
    }

    /// What hook `event`, with its input `value`, says; nothing to ignore it.
    fn hook_status(&self, _event: &str, _value: &Value) -> Option<HookStatus> {
        None
    }

    /// The transcript an open file of its agent stands for, where its live
    /// transcript is not what it holds open (`open_transcript_prefix` names
    /// that file): none for an open file that stands for none.
    fn open_transcript(&self, open: &Path) -> Option<PathBuf> {
        Some(open.to_owned())
    }

    /// The conversation a transcript is, by its path, for a harness whose
    /// transcripts do not name theirs.
    fn transcript_session(&self, _transcript: &Path) -> Option<String> {
        None
    }

    /// A fresh reader of what one transcript says of its agent's status,
    /// for a harness that declares `transcript_status`.
    fn status_records(&self) -> Option<Box<dyn StatusRecords>> {
        None
    }

    /// What `install` writes besides its hook settings: the extension it
    /// runs inside the harness.
    fn extension(&self) -> Result<Option<Extension>> {
        Ok(None)
    }

    /// Installs its integration, `executable` being what its hooks run.
    fn install(&self, executable: &Path) -> Result<()> {
        install::install(
            &self.declaration().name,
            self.hook_settings(),
            self.extension()?,
            executable,
        )
    }

    /// Takes its integration out again: its hooks and its extension's files.
    fn uninstall(&self) -> Result<()> {
        install::uninstall(
            &self.declaration().name,
            self.hook_settings(),
            self.extension()?,
        )
    }

    /// The folder this plugin keeps the tools it registers under, which
    /// `VENDETTA_TEST_HARNESS_HOME` moves (`tools_import::test_home`): the
    /// `tools-home` command prints it, and tests/fixtures/own_folders.py
    /// refuses to start an owned worker whose binary answers another.
    fn tools_home(&self) -> Result<std::path::PathBuf> {
        crate::tools_import::test_home().map_or_else(
            || Ok(std::env::var_os("HOME").context("HOME is not set")?.into()),
            Ok,
        )
    }

    /// Registers `request.dir`, a target's folder (`.claude-plugin/plugin.json`,
    /// `skills/NAME`, `.mcp.json`), where the harness loads skills and MCP
    /// servers, in its user config or its Vendetta extension, so sessions the
    /// owner starts by hand get it too; or removes that registration when
    /// `gone`. Idempotent; touches only what it marked; never writes skills
    /// into a folder another harness scans.
    fn tools_register(
        &self,
        _request: &crate::wire::RegisterRequest,
    ) -> Result<crate::wire::Registered> {
        anyhow::bail!("unsupported: this harness does not register tools")
    }

    /// A registered target's folder changed (`revision`): its sessions that
    /// loaded the folder earlier reload once idle, or are told once to
    /// restart. Answers `needed: false` when the next start reads it.
    fn tools_reload(&self, _request: &crate::wire::ReloadRequest) -> Result<crate::wire::Reloaded> {
        Ok(crate::wire::Reloaded::default())
    }

    /// The owner's skills and MCP servers in the harness's own config
    /// (`List`), or the removal of those the owner confirmed (`Remove`),
    /// which keeps every other entry and the file's formatting.
    fn tools_import(&self, _request: &crate::wire::ImportRequest) -> Result<crate::wire::Imported> {
        anyhow::bail!("unsupported: this harness does not import tools")
    }

    /// Its hooks name a session by `id`.
    fn hook_session_id(&self, id: &str) -> bool {
        !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    }

    // Processes.

    /// Process `name` running `command_line`, found to be one of its agents,
    /// may record its hooks.
    fn records_hooks(&self, _name: &str, _command_line: &[u8]) -> bool {
        true
    }

    /// What each of `query.clients` that is a client of `query.server` shows,
    /// for a harness that declares `shared_server`: none where that is not
    /// certain. Bounded below the call's deadline.
    fn clients(&self, _query: &crate::wire::ClientsQuery) -> Result<crate::wire::Clients> {
        Ok(crate::wire::Clients::default())
    }

    /// Ends `turn`, which a server that `shared_server` declares runs, and
    /// returns once it has ended or none was running. Bounded below the
    /// call's deadline.
    fn end_turn(&self, _turn: &crate::wire::SharedTurn) -> Result<()> {
        bail!("unsupported: it ends no turn of a shared server")
    }

    /// Gives `prompt` to a conversation that a server `shared_server` declares
    /// runs; `Typed` leaves it to the terminal. An error once the server may
    /// have it is [`vendetta_protocol_rt::Uncertain`]. Bounded below the
    /// call's deadline.
    fn prompt(&self, _prompt: &crate::wire::SharedPrompt) -> Result<crate::wire::Took> {
        Ok(crate::wire::Took::Typed { switches: false })
    }

    /// Its slash commands, and whether they came from the running agent.
    fn commands(
        &self,
        _reported: Option<Vec<Reported>>,
        _terminal: bool,
        _cwd: &str,
    ) -> (bool, Vec<Command>) {
        (false, Vec::new())
    }

    /// The command that starts the Master, for a harness that declares
    /// `master`: its own launcher, which it may write first (see
    /// [`crate::install::launcher`]).
    fn master_command(
        &self,
        _request: &crate::wire::MasterRequest,
    ) -> Result<crate::wire::MasterCommand> {
        bail!("unsupported: {} runs no Master", self.id())
    }

    /// The command that answers `request` headless and prints the answer as
    /// plain text as it is written, for a harness that declares `completes`.
    fn complete_command(
        &self,
        _request: &crate::wire::CompleteRequest,
    ) -> Result<crate::wire::CompleteCommand> {
        bail!("unsupported: {} answers no prompt headless", self.id())
    }

    /// The command that runs a voice call's model process, speaking
    /// the JSON lines [`crate::wire::TalkCommand`] describes, for a harness
    /// that declares `talks`.
    fn talk_command(
        &self,
        _request: &crate::wire::TalkRequest,
    ) -> Result<crate::wire::TalkCommand> {
        bail!("unsupported: {} holds no conversation", self.id())
    }

    // Usage.

    /// A fresh reader of its transcripts' model, context, and usage records.
    fn usage(&self) -> Option<Box<dyn UsageRecords>> {
        None
    }

    // Transcript records.

    /// After a rewrite, the offset of one unchanged, already consumed record.
    fn recover_offset(&self, _file: &mut File, _len: u64, _expected: u64) -> Result<Option<u64>> {
        Ok(None)
    }

    /// The exact blob store for transcript-referenced images.
    fn blob_root(&self, _session: &Path, _cwd: &str) -> Option<PathBuf> {
        None
    }

    /// Where the agent's local files live beside its transcript.
    fn local_root(&self, _transcript: &Path) -> Option<PathBuf> {
        None
    }

    /// Reject a record that cannot belong to this exact conversation.
    fn validate_record(&self, _value: Option<&Value>, _session_id: &str) -> Result<()> {
        Ok(())
    }

    /// The transcript's own identifier for a record.
    fn record_id<'v>(&self, value: &'v Value) -> Option<&'v str> {
        value["id"].as_str()
    }

    /// The identity of a final the provider may repeat, for dedupe.
    fn final_uuid<'v>(&self, _value: &'v Value) -> Option<&'v str> {
        None
    }

    /// The content blocks of a final answer and the type of its text blocks.
    fn final_text_blocks<'v>(&self, value: &'v Value) -> (&'v Value, &'static str) {
        (&value["payload"]["content"], "output_text")
    }

    /// The text the owner typed, from a user-input record.
    fn user_text(&self, _value: &Value) -> Option<String> {
        None
    }

    /// Whether a record says a turn was stopped, and with it what waited to be
    /// read in it: that never is, unless a record soon after shows it.
    fn stops_turn(&self, _value: &Value) -> bool {
        false
    }

    /// Prompts queued behind a turn are recorded as one, their texts joined
    /// line by line (agy, Codex as Esc sends them): a prompt then lands as a run of its lines.
    fn joins_queued(&self) -> bool {
        false
    }

    /// The owner's prompt a record holds, for a harness that wraps it in
    /// text of its own; others are read from `reminder_content`.
    fn history_text(&self, _value: &Value) -> Option<String> {
        None
    }

    /// Input in a record history shows no prompt for, an interrupted turn's end too. Shown as an
    /// entry with no text when history asks, in place of any prompt the record shows, except what
    /// the agent takes in while at work, and a follow-up of a call made since the last prompt
    /// shown: these continue the same turn.
    fn hidden_input(&self, _value: &Value) -> Option<HiddenInput> {
        None
    }

    /// The slash command a record is of, as it was typed; none where the record says it so itself.
    fn command_typed(&self, _value: &Value) -> Option<String> {
        None
    }

    /// Input the agent works on by itself, even past its reply: a stop hook's block, another
    /// agent's message, a continuation. Not context for a prompt, nor a
    /// [follow-up](HiddenInput::FollowUp), which always is such input.
    fn goes_on(&self, _value: &Value) -> bool {
        false
    }

    /// The id of the background work, as the session's status names it, that a
    /// record says has ended.
    fn ended_work<'v>(&self, _value: &'v Value) -> Option<&'v str> {
        None
    }

    /// The background work a record says is over, told the moment it ended where the harness
    /// writes that before its agent [hears of it](Self::ended_work).
    fn work_over<'v>(&self, value: &'v Value) -> Option<&'v str> {
        self.ended_work(value)
    }

    /// What a record says of background work its calls start, resume or ask
    /// for, by the ids [`ended_work`](Self::ended_work) tells their ends with.
    fn background<'v>(&self, _value: &'v Value) -> Vec<Background<'v>> {
        Vec::new()
    }

    /// Its transcripts say what the background work its status names is: which
    /// call [started](Self::background) it, and when it was [over](Self::work_over).
    fn tells_jobs(&self) -> bool {
        false
    }

    /// What the call of tool `name` with `input` says of the job it started.
    fn job_words(&self, _name: &str, input: &Value) -> JobWords {
        let text = |name: &str| {
            let text = input[name].as_str().filter(|text| !text.trim().is_empty());
            text.map(str::to_owned)
        };
        JobWords {
            description: text("description"),
            command: text("command"),
        }
    }

    /// Whether a record of `transcript` names the output file of one of its session's own jobs.
    fn names_job_output(&self, _value: &Value, _transcript: &Path) -> bool {
        false
    }

    /// Where a background job prints to.
    fn job_output(&self, _job: &JobAt) -> Option<JobOutput> {
        None
    }

    /// The background jobs a record says its calls started, as a later
    /// [follow-up](HiddenInput::FollowUp) names them.
    fn jobs(&self, _value: &Value) -> Vec<String> {
        Vec::new()
    }

    /// The record of a prompt it logs, when it logs each in several.
    fn is_logged_prompt(&self, _value: &Value) -> bool {
        true
    }

    /// A tool call's input as an object, where it sends one as JSON text.
    fn call_input<'v>(&self, input: &'v Value) -> std::borrow::Cow<'v, Value> {
        std::borrow::Cow::Borrowed(input)
    }

    /// The owner's input record, which a cursor from a time reads on from.
    fn is_user_input(&self, _value: &Value) -> bool {
        false
    }

    /// A record that ends a turn on an error of the harness or its provider, a
    /// usage limit too: never the agent's reply, though it may read as one.
    fn is_error(&self, _value: &Value) -> bool {
        false
    }

    /// An [error](Self::is_error) the agent's turn may be continued past.
    fn is_transient_error(&self, _value: &Value) -> bool {
        false
    }

    /// Vendetta's own prompt continuing a turn past a transient error.
    fn is_continuation(&self, _value: &Value) -> bool {
        false
    }

    /// Its Vendetta integration checks a final reply's `vendetta://` links
    /// before the turn ends, and sends a reply with broken ones back
    /// ([`crate::native::LINKS_NOTICE`]): such a final waits to be read until
    /// the record after it says whether it was sent back.
    fn checks_links(&self) -> bool {
        false
    }

    /// The record that sends a final reply back for its broken links, or
    /// for edits it left uncommitted ([`crate::native::sends_back`]).
    fn is_links_continuation(&self, _value: &Value) -> bool {
        false
    }

    /// It writes a record once a turn has truly ended, past any stop hook
    /// that could send its final back ([`Self::is_turn_end_record`]): every
    /// final then waits for it, or a continuation, before it is read.
    fn marks_turn_end(&self) -> bool {
        false
    }

    /// That record.
    fn is_turn_end_record(&self, _value: &Value) -> bool {
        false
    }

    /// The content of the user record that may carry a scheduled-reminder key.
    fn reminder_content<'v>(&self, _value: &'v Value) -> Option<&'v Value> {
        None
    }

    /// An assistant record that completes the turn.
    fn is_final_record(&self, _value: &Value) -> bool {
        false
    }

    /// A record it writes as its process ends, whatever it was at: a later one goes on with
    /// nothing by itself. A stop it writes after that is its own, not the owner's.
    fn is_exit(&self, _value: &Value) -> bool {
        false
    }

    fn turn_event(&self, _value: &Value, _offset: u64) -> TurnEvent {
        TurnEvent::None
    }

    fn progress_blocks<'v>(&self, _value: &'v Value) -> Option<ProgressBlocks<'v>> {
        None
    }

    /// Readable thinking and interim assistant commentary from a record, in
    /// order. Harnesses whose blocks live in an array override
    /// [`Self::progress_blocks`]; those with top-level text fields override
    /// this directly.
    fn progress_items<'v>(&self, value: &'v Value) -> Vec<ProgressItem<'v>> {
        let Some(ProgressBlocks {
            blocks,
            text_type,
            thinking_type,
            thinking_field,
            commentary,
        }) = self.progress_blocks(value)
        else {
            return Vec::new();
        };
        let mut items = Vec::with_capacity(blocks.len());
        for block in blocks {
            if !thinking_type.is_empty() && block["type"] == thinking_type {
                if let Some(part) = block[thinking_field].as_str() {
                    items.push(ProgressItem::Thinking(part));
                }
            } else if commentary
                && !text_type.is_empty()
                && block["type"] == text_type
                && let Some(part) = block["text"].as_str()
            {
                items.push(ProgressItem::Commentary(part));
            }
        }
        items
    }

    /// The sub-agents session `session_id`, whose transcript is `transcript`,
    /// runs now, as the apps list them, from the harness's own records; read
    /// with each progress read, so bounded and cheap. None by default.
    fn subagents(&self, _session_id: &str, _transcript: &Path) -> Vec<crate::native::Subagent> {
        Vec::new()
    }

    /// A record's tool calls as `(id, name, input)`.
    fn calls<'v>(&self, _value: &'v Value) -> Vec<(Option<&'v str>, &'v str, &'v Value)> {
        Vec::new()
    }

    /// `calls` with each one's whole input, for a call's detail: where `calls`
    /// gives a shortened or stated input, the arguments themselves.
    fn full_calls<'v>(&self, value: &'v Value) -> Vec<(Option<&'v str>, &'v str, &'v Value)> {
        self.calls(value)
    }

    /// The ID each of `calls` goes by, in order: the call's own, or, for a
    /// harness whose calls carry none, one made from where the record is.
    fn call_ids(&self, value: &Value) -> Vec<Option<String>> {
        self.calls(value)
            .into_iter()
            .map(|(id, ..)| id.map(str::to_owned))
            .collect()
    }

    /// The message log is kept of its conversations, from its transcripts.
    fn keeps_log(&self) -> bool {
        false
    }

    /// What the agent had written of a reply its owner stopped, where that is in the record that
    /// says so ([`HiddenInput::Interrupt`]).
    fn stopped_words<'v>(&self, _value: &'v Value) -> Option<&'v str> {
        None
    }

    /// The record as the log takes it, for a harness whose results name no call and only stand after
    /// it. `before` reads the records before this one, the nearest first.
    fn placed(&self, value: Value, _before: &mut dyn FnMut() -> Option<Value>) -> Value {
        value
    }

    /// The files and folders a conversation needs to go on elsewhere, besides its `transcript`, and
    /// the folder their names are told from.
    fn session_files(&self, transcript: &Path, _id: &str) -> (PathBuf, Vec<PathBuf>) {
        let folder = transcript.parent().unwrap_or(transcript);
        (folder.to_owned(), Vec::new())
    }

    /// The folder of what the conversations of the project at `project` share, as its memory, for
    /// one with this `transcript`; it need not be there.
    fn project_folder(&self, _transcript: &Path, _project: &Path) -> Option<PathBuf> {
        None
    }

    /// Where a file of conversation `id` that [`Self::session_files`] named so on another computer
    /// goes on this one, whose first session root is `root`; none for a name that is not its own.
    fn session_place(&self, _root: &Path, _name: &Path, _id: &str) -> Option<PathBuf> {
        None
    }

    /// What conversation `id` goes on from besides its `transcript`; none where that is enough.
    fn session_state(&self, _transcript: &Path, _id: &str) -> Option<SessionState> {
        None
    }

    /// Refuses the files of conversation `id` whose copy says this of what it goes on from, when the
    /// harness here can't, or has it open and would write on beside them, naming what is to be done
    /// first.
    fn takes_session(&self, _id: &str, _state: Option<&ChatState>) -> Result<()> {
        Ok(())
    }

    /// Whether a record is of a kind known to be nobody's words to the agent. A deleted chat goes
    /// only when all its later records are: one that may not be is not.
    fn quiet(&self, _value: &Value) -> bool {
        false
    }

    /// The pictures of a prompt's record. `before` reads the record written right before it, for a
    /// harness that has them there. An error that is [`NotYet`](crate::NotYet): one is still being
    /// written.
    fn prompt_images(
        &self,
        _value: &Value,
        _context: &ParseContext<'_>,
        _before: &dyn Fn() -> Option<Value>,
    ) -> Result<Vec<vendetta_protocol::MessageImage>> {
        Ok(Vec::new())
    }

    /// What the log notes of a record that is `input`; none where it says nothing of how the agent
    /// came to go on, as context put beside a prompt.
    fn noted(&self, _value: &Value, input: &HiddenInput) -> Option<crate::wire::Noted> {
        use crate::wire::Noted;
        match input {
            HiddenInput::Interrupt | HiddenInput::StepStop => Some(Noted::Interrupted),
            HiddenInput::FollowUp(_) => Some(Noted::FollowUp),
            HiddenInput::Wake => Some(Noted::Woken),
            HiddenInput::Owner | HiddenInput::Command => None,
        }
    }

    /// The id a prompt's sender gave it under ([`crate::wire::SharedPrompt::name`]), where its
    /// record keeps that.
    fn given_name(&self, _value: &Value) -> Option<String> {
        None
    }

    /// What its tool `name` asks the owner, when it does nothing else.
    fn asks(&self, _name: &str) -> Option<crate::wire::Asks> {
        None
    }

    /// What such a call asks, in Markdown, as the owner reads it.
    fn asked(&self, _name: &str, _input: &Value) -> Option<String> {
        None
    }

    /// How the permission of call `id` was decided, in the record of its result.
    fn decided(&self, _value: &Value, _id: &str) -> Option<crate::wire::Decided> {
        None
    }

    /// What was answered to call `id`, in the record of its result, when the call
    /// [asked](Self::asks) the owner.
    fn answer(&self, _value: &Value, _id: &str) -> Option<String> {
        None
    }

    /// What the record, a tool's result, says call `id` returned, as text.
    fn result_text(&self, _value: &Value, _id: &str) -> Option<String> {
        None
    }

    /// Whether the transcript records what a call returned; without, a call
    /// is done once made.
    fn records_results(&self) -> bool {
        true
    }

    /// The record's tool calls that edit files, with what each changes, from
    /// the full tool input. Read only while a client shows live diffs. By default, those among `calls`
    /// that the known edit tools make.
    fn edit_calls(&self, value: &Value) -> Vec<crate::edits::EditCall> {
        crate::edits::edit_calls(self.calls(value), |_| None)
    }

    /// The IDs of the tool calls a record says failed.
    fn failed<'v>(&self, _value: &'v Value) -> Vec<&'v str> {
        Vec::new()
    }

    /// The IDs of the tool calls a record answers.
    fn answered<'v>(&self, value: &'v Value) -> Vec<&'v str> {
        self.result_ids(value)
    }

    /// The tool-call IDs a tool-result record answers.
    fn result_ids<'v>(&self, _value: &'v Value) -> Vec<&'v str> {
        Vec::new()
    }

    /// Tool calls of a record as `(id, input)`.
    fn call_inputs<'v>(&self, _value: &'v Value) -> Vec<(&'v str, &'v Value)> {
        Vec::new()
    }

    /// What a record says in a form that `reminder_content` alone does not tell.
    fn other_forms(&self, _value: &Value) -> Vec<OtherForm> {
        Vec::new()
    }

    /// Whether a record the log takes nothing from seems to hold what somebody said, in a form not
    /// known here.
    fn holds_words(&self, _value: &Value) -> bool {
        false
    }

    /// Whether a record is a prompt Vendetta's Mod gave: by its mark, never its words.
    fn is_given(&self, _value: &Value) -> bool {
        false
    }

    /// Prompts a record's tool result carries, delivered mid-turn, and whether Vendetta's Mod
    /// gave each, by its mark.
    fn steered_prompts(&self, _value: &Value) -> Vec<(String, bool)> {
        Vec::new()
    }

    fn is_tool_result(&self, _value: &Value) -> bool {
        false
    }

    /// The final-answer message of a record.
    fn parse_final(&self, _value: &Value, _context: &ParseContext<'_>) -> Result<Option<Message>> {
        Ok(None)
    }

    /// Images from a tool-result record, carrying no tool text or arguments.
    fn parse_tool_images(
        &self,
        _value: &Value,
        _context: &ParseContext<'_>,
    ) -> Result<Option<Message>> {
        Ok(None)
    }
}

/// The executable `name` on `PATH`, relative entries resolved against `cwd`.
pub fn find_executable(name: &str, cwd: &Path) -> Result<PathBuf> {
    if let Some(path) = vendetta_instance::var_os("PATH") {
        for directory in std::env::split_paths(&path) {
            let candidate = cwd.join(directory).join(name);
            if candidate.metadata().is_ok_and(|metadata| {
                metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
            }) {
                return Ok(candidate);
            }
        }
    }
    bail!("The {name} executable is not available in PATH")
}

/// A provider's folder: its variable as a launch sets it (`environment`, then
/// this process's), else `default` under the home folder.
pub fn config_folder(environment: &[String], variable: &str, default: &str) -> Option<PathBuf> {
    environment
        .iter()
        .rev()
        .find_map(|assignment| assignment.strip_prefix(variable)?.strip_prefix('='))
        .map(PathBuf::from)
        .or_else(|| vendetta_instance::var_os(variable).map(PathBuf::from))
        .filter(|path| !path.as_os_str().is_empty())
        .or_else(|| Some(PathBuf::from(vendetta_protocol_rt::dirs::var_os("HOME")?).join(default)))
}

/// Owned strings from literals, as a declaration holds them.
pub fn owned(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The worker's flags and the clients' list say the same of an agent without a terminal.
    #[test]
    fn a_headless_agents_flags_are_what_its_clients_read() {
        use Capability::*;
        let all = [
            NativeImages,
            NativeInteraction,
            ModBridge,
            NativeReports,
            ChangesModelLive,
            NamesMessages,
            SavesMessages,
            TranscriptStatus,
            ScreenPrompts,
            IdleUntilRecorded,
            TerminalHolds,
            MatchesMessages,
            QueuesPrompts,
            QuestionNotes,
            Headless,
        ];
        for declared in [&all[..], &[Headless]] {
            let kept: Vec<Capability> = all
                .into_iter()
                .filter(|one| one.kept().unwrap_or(declared.contains(one)))
                .collect();
            assert_eq!(
                Capabilities::declared(declared).kept(),
                Capabilities::declared(&kept)
            );
        }
    }

    struct Observed;

    impl Plugin for Observed {
        fn id(&self) -> &'static str {
            "agy"
        }
        fn declaration(&self) -> Declaration {
            Declaration {
                id: vendetta_protocol::ProviderId::new("agy").unwrap(),
                name: "Antigravity".into(),
                icon: vendetta_protocol::HarnessIcon {
                    glyph: "A".into(),
                    fallback: "Antigravity".into(),
                    color: "#000000".into(),
                    large_glyph: false,
                    logo: None,
                },
                capabilities: Vec::new(),
                detect: Default::default(),
                efforts: Vec::new(),
                short_flags: Default::default(),
                profile_tools: Vec::new(),
                refusals: Default::default(),
                status_source: "hook".into(),
                logins: Vec::new(),
                open_transcript_prefix: None,
                pane_title: Default::default(),
            }
        }
    }

    #[test]
    #[should_panic(expected = "agy must declare how its agents are told apart")]
    fn conformance_refuses_a_harness_that_names_no_agent() {
        conformance::run(&Observed, &conformance::Fixtures::default());
    }

    #[test]
    fn observed_providers_support_nothing_by_default() {
        let plugin: &dyn Plugin = &Observed;
        assert!(!plugin.declaration().has(Capability::Launch));
        assert!(plugin.session_layout("id").is_none());
        let target = ResumeTarget {
            session_id: "id",
            session_file: "",
            cwd: "/",
        };
        assert!(plugin.resume_arguments(&target).is_err());
    }

    #[test]
    fn a_launchs_folder_variable_wins() {
        let launch = ["CLAUDE_CONFIG_DIR=/launch".to_owned()];
        assert_eq!(
            config_folder(&launch, "CLAUDE_CONFIG_DIR", ".claude"),
            Some(PathBuf::from("/launch"))
        );
        assert_eq!(
            config_folder(&[], "VENDETTA_UNSET_FOLDER", ".x")
                .unwrap()
                .file_name()
                .unwrap(),
            ".x"
        );
    }
}
