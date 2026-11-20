//! The contract each agent provider implements: what core asks of one
//! provider, as a trait whose defaults mean "not supported", so a provider
//! Vendetta only observes implements `id` and nothing else.

pub mod commands;
mod session;
mod transcript;
pub mod usage;

pub use commands::{Command, Reported};
pub use session::{
    ResumeTarget, SessionLayout, complete_line, header_identity, resume_from_file, safe_session_id,
    session_metadata, session_metadata_file,
};
pub use transcript::{
    MAX_IMAGE_BASE64_BYTES, MAX_IMAGE_BYTES, MAX_IMAGES, MAX_SCAN_BYTES, Message, ParseContext,
    ProgressBlocks, TurnEvent, fallback_id, hash_bytes, same_blob_metadata,
};
pub use usage::{Info, UsageRecords};

use anyhow::{Result, bail, ensure};
use serde_json::Value;
use std::{
    fs::File,
    io::BufRead,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};
use vendetta_protocol::{Capability, Declaration, Provider};

/// What a provider can do, as data. Mirrors the capability methods on
/// `Provider` and the provider-wide facts core reads from transcripts.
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
    /// The Claude Mod runs inside it.
    pub has_mod: bool,
    /// The native bridge reports the agent's todos and slash commands.
    pub native_reports: bool,
    /// Takes a conversation's display name as a launch argument.
    pub names_at_launch: bool,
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
    /// Atomically rewrites earlier transcript records during a live turn.
    pub rewrites_transcripts: bool,
    /// Moves a running agent to another model or effort with its own commands.
    pub changes_model_live: bool,
    /// Its conversations' titles come from their own metadata, never the pane's.
    pub conversation_titles: bool,
    /// Those titles are kept in a title index, apart from the transcript.
    pub index_titles: bool,
    /// It titles its pane with the conversation's name; until it does, tmux's
    /// is the host's name, which is no title.
    pub titles_pane: bool,
    /// The transcript header holds the working directory a conversation
    /// resumes in, and a conversation whose transcript is gone is gone.
    pub transcript_cwd: bool,
    /// It may write a final answer again; the record's identity dedupes it.
    pub repeats_finals: bool,
    /// Idle, it appends untimed bookkeeping records that are not activity.
    pub idle_bookkeeping: bool,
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
            resumes_from_file: has(Capability::ResumesFromFile),
            resets_from_chat: has(Capability::ResetsFromChat),
            queues_prompts: has(Capability::QueuesPrompts),
            question_notes: has(Capability::QuestionNotes),
            session_profiles: has(Capability::SessionProfiles),
            defers_baseline: has(Capability::DefersBaseline),
            rewrites_transcripts: has(Capability::RewritesTranscripts),
            changes_model_live: has(Capability::ChangesModelLive),
            conversation_titles: has(Capability::ConversationTitles),
            index_titles: has(Capability::IndexTitles),
            titles_pane: has(Capability::TitlesPane),
            transcript_cwd: has(Capability::TranscriptCwd),
            repeats_finals: has(Capability::RepeatsFinals),
            idle_bookkeeping: has(Capability::IdleBookkeeping),
        }
    }

    pub const fn of(provider: Provider) -> Self {
        let mut launchable = false;
        let mut index = 0;
        while index < vendetta_protocol::LAUNCHABLE.len() {
            launchable |= vendetta_protocol::LAUNCHABLE[index] as u8 == provider as u8;
            index += 1;
        }
        Self {
            launchable,
            transcripts: provider.has_transcripts(),
            native_images: provider.has_native_images(),
            native_interaction: provider.has_native_interaction(),
            has_mod: provider.has_mod(),
            native_reports: provider.has_native_reports(),
            names_at_launch: provider.names_at_launch(),
            resumes_from_file: provider.resumes_from_file(),
            resets_from_chat: provider.resets_from_chat(),
            queues_prompts: provider.queues_prompts(),
            question_notes: provider.has_question_notes(),
            session_profiles: provider.has_session_profiles(),
            defers_baseline: matches!(provider, Provider::Omp | Provider::Claude),
            rewrites_transcripts: matches!(provider, Provider::Omp),
            changes_model_live: provider.changes_model_live(),
            conversation_titles: matches!(provider, Provider::Omp | Provider::Codex),
            index_titles: matches!(provider, Provider::Codex),
            titles_pane: matches!(provider, Provider::Claude),
            transcript_cwd: matches!(provider, Provider::Claude),
            repeats_finals: matches!(provider, Provider::Claude),
            idle_bookkeeping: matches!(provider, Provider::Claude),
        }
    }
}

/// One agent provider. Implementations are unit structs registered once in
/// the core's registry; every method is a plain dispatch, so hot paths pay a
/// virtual call and no allocation beyond what the method itself returns.
pub trait ProviderPlugin: Send + Sync {
    fn id(&self) -> Provider;

    /// What it says of itself: its name, look, capabilities, how its
    /// processes are told apart, and its efforts.
    fn declaration(&self) -> Declaration;

    fn capabilities(&self) -> Capabilities {
        Capabilities::of(self.id())
    }

    /// Its name as the owner reads it in notifications.
    fn name(&self) -> &'static str {
        self.id().as_str()
    }

    /// Where its agent's status comes from when not its transcript.
    fn status_source(&self) -> &'static str {
        "hook"
    }

    // Titles.

    /// An agent's title from its pane's `terminal` title, the conversation's
    /// own title, and the pane's project and working directory.
    fn pane_title(
        &self,
        terminal: &str,
        _conversation: Option<&str>,
        _project: &str,
        _cwd: &str,
    ) -> String {
        terminal.trim().to_owned()
    }

    /// The index of conversation titles beside `transcript`, or with none,
    /// the default one; read as JSON lines of `id` and `thread_name`.
    fn title_index(&self, _transcript: Option<&Path>) -> Option<PathBuf> {
        None
    }

    /// The title conversation `id` holds in its own transcript `file`.
    fn conversation_title(&self, _file: &mut File, _id: &str) -> Option<String> {
        None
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

    /// The efforts a launch takes, lowest first.
    fn efforts(&self) -> &'static [&'static str] {
        &[]
    }

    /// The flag that starts a launch on `effort`, one of `efforts()`.
    fn effort_argument(&self, _effort: &str) -> Option<String> {
        None
    }

    /// The flags that start a launch on `model` and `effort`.
    fn launch_arguments(&self, model: Option<&str>, effort: Option<&str>) -> Result<Vec<String>> {
        let provider = self.id();
        ensure!(
            self.capabilities().launchable,
            "Unsupported launch provider: {provider}"
        );
        let mut arguments = Vec::new();
        if let Some(model) = model {
            ensure!(
                valid_model(model),
                "model must be one word of at most 256 bytes, not starting with -"
            );
            arguments.push(format!("--model={model}"));
        }
        if let Some(effort) = effort {
            let efforts = self.efforts();
            ensure!(!efforts.is_empty(), "{provider} takes no effort at launch");
            ensure!(
                efforts.contains(&effort),
                "{provider}'s effort is one of {}",
                efforts.join(", ")
            );
            arguments.extend(self.effort_argument(effort));
        }
        Ok(arguments)
    }

    /// The provider's own commands that move a running agent to `model`, then
    /// `effort`, as typed; checked as a launch's are.
    fn live_commands(&self, model: Option<&str>, effort: Option<&str>) -> Result<Vec<String>> {
        let provider = self.id();
        ensure!(
            self.capabilities().changes_model_live,
            "{provider} cannot change a running agent's model or effort"
        );
        ensure!(
            model.is_some() || effort.is_some(),
            "Give a model, an effort, or both"
        );
        // The launch's checks, so a live change takes what a launch takes.
        self.launch_arguments(model, effort)?;
        let mut commands = Vec::new();
        commands.extend(model.map(|model| self.model_command(model)));
        commands.extend(effort.map(|effort| format!("/effort {effort}")));
        Ok(commands)
    }

    /// The command that moves a running agent to `model`.
    fn model_command(&self, model: &str) -> String {
        format!("/model {model}")
    }

    /// How a launch runs without approval prompts, as a machine's agents do.
    fn unattended(&self) -> Unattended {
        Unattended::default()
    }

    /// What its own model picker offers, given a launch's environment assignments.
    fn models(&self, _environment: &[String]) -> Vec<String> {
        Vec::new()
    }

    /// Session capability profile flags for its launches.
    fn profile_arguments(
        &self,
        _skills: Option<&[String]>,
        _tools: Option<&[String]>,
    ) -> Vec<String> {
        Vec::new()
    }

    // Processes.

    /// A process of its own executable that is a service, not an agent.
    fn is_service(&self, _command_line: &[u8]) -> bool {
        false
    }

    /// How its live transcript is named among an agent's open files, when it
    /// is found there.
    fn open_transcript_prefix(&self) -> Option<&'static str> {
        None
    }

    /// A process named `name` with NUL-separated `command_line` is one of its agents.
    fn identifies(&self, name: &str, _command_line: &[u8]) -> bool {
        name == self.id().as_str()
    }

    /// Its executable on `PATH`, relative entries resolved against `cwd`.
    fn executable(&self, cwd: &Path) -> Result<PathBuf> {
        find_executable(self.id().as_str(), cwd)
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

    /// The record of a prompt it logs, when it logs each in several.
    fn is_logged_prompt(&self, _value: &Value) -> bool {
        true
    }

    /// A tool call's input as an object, where it sends one as JSON text.
    fn call_input<'v>(&self, input: &'v Value) -> std::borrow::Cow<'v, Value> {
        std::borrow::Cow::Borrowed(input)
    }

    /// A user input record that appeared after a deferred baseline.
    fn is_user_input(&self, _value: &Value) -> bool {
        false
    }

    /// An API error the agent's turn may be continued past.
    fn is_transient_error(&self, _value: &Value) -> bool {
        false
    }

    /// Vendetta's own prompt continuing a turn past a transient error.
    fn is_continuation(&self, _value: &Value) -> bool {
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

    fn turn_event(&self, _value: &Value, _offset: u64) -> TurnEvent {
        TurnEvent::None
    }

    fn progress_blocks<'v>(&self, _value: &'v Value) -> Option<ProgressBlocks<'v>> {
        None
    }

    /// A record's tool calls as `(id, name, input)`.
    fn calls<'v>(&self, _value: &'v Value) -> Vec<(Option<&'v str>, &'v str, &'v Value)> {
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

    /// Prompts a record's tool result carries, delivered mid-turn.
    fn steered_prompts(&self, _value: &Value) -> Vec<String> {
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

/// A model name a launch may pass: one word of at most 256 bytes, not a flag.
pub fn valid_model(model: &str) -> bool {
    !model.trim().is_empty()
        && model.len() <= 256
        && !model.starts_with('-')
        && !model.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// The executable `name` on `PATH`, relative entries resolved against `cwd`.
pub fn find_executable(name: &str, cwd: &Path) -> Result<PathBuf> {
    if let Some(path) = std::env::var_os("PATH") {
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
        .or_else(|| std::env::var_os(variable).map(PathBuf::from))
        .filter(|path| !path.as_os_str().is_empty())
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(default)))
}

/// Owned strings from literals, as a declaration holds them.
pub fn owned(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Observed;

    impl ProviderPlugin for Observed {
        fn id(&self) -> Provider {
            Provider::Gemini
        }
        fn declaration(&self) -> Declaration {
            Declaration {
                id: vendetta_protocol::ProviderId::new("gemini").unwrap(),
                name: "Gemini".into(),
                icon: vendetta_protocol::HarnessIcon {
                    glyph: "G".into(),
                    fallback: "Gemini".into(),
                    color: "#000000".into(),
                    large_glyph: false,
                    logo: None,
                },
                capabilities: Vec::new(),
                detect: Default::default(),
                efforts: Vec::new(),
                profile_tools: Vec::new(),
                refusals: Default::default(),
            }
        }
    }

    #[test]
    fn observed_providers_support_nothing_by_default() {
        let plugin: &dyn ProviderPlugin = &Observed;
        assert!(!plugin.capabilities().launchable);
        assert!(plugin.session_layout("id").is_none());
        assert!(plugin.launch_arguments(None, None).is_err());
        let target = ResumeTarget {
            session_id: "id",
            session_file: "",
            cwd: "/",
        };
        assert!(plugin.resume_arguments(&target).is_err());
        assert!(plugin.identifies("gemini", b"gemini\0"));
    }

    #[test]
    fn capabilities_mirror_the_protocol() {
        for provider in Provider::ALL {
            let capabilities = Capabilities::of(provider);
            assert_eq!(
                capabilities.launchable,
                vendetta_protocol::LAUNCHABLE.contains(&provider)
            );
            assert_eq!(capabilities.transcripts, provider.has_transcripts());
            assert_eq!(capabilities.has_mod, provider.has_mod());
        }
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
