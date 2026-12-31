//! A harness as the worker calls it ([`Harness`]), answered from its
//! [`Plugin`]: what a harness plugin serves on its socket, and what
//! the worker calls in its own process for a harness it runs there.

mod calls;
mod central;
mod fates;
mod jobs;
mod sessions;
mod titles;
mod tool_detail;
mod tool_input;
pub(crate) mod transcripts;
mod usage;
mod watch;

pub use fates::{input_digest, input_lines};
pub use sessions::{find_session, no_session};
pub use titles::TitleIndex;

use crate::{CONTRACT, Harness, wire::*};
use crate::{Capabilities, Plugin};
use anyhow::{Result, ensure};
use std::{
    collections::HashMap,
    fmt,
    fs::File,
    ops::Deref,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use vendetta_protocol::{FinalReference, rpc::homes::ChatState};

/// What every call needs of the harness: the plugin, its id, and what it
/// declared it can do, read once.
#[derive(Clone)]
pub(crate) struct Kit {
    pub(crate) plugin: &'static dyn Plugin,
    pub(crate) id: String,
    pub(crate) capabilities: Capabilities,
    /// Whether registrations and removals are refused unless this worker owns the home.
    pub(crate) guarded: bool,
    /// Where transcripts gone from the path the worker knows were found, by their ids.
    pub(crate) moved: Arc<Mutex<HashMap<String, PathBuf>>>,
}

impl Deref for Kit {
    type Target = dyn Plugin;
    fn deref(&self) -> &Self::Target {
        self.plugin
    }
}

impl fmt::Display for Kit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.id)
    }
}

impl Kit {
    /// Fails when this plugin may not write the home's harness configs.
    pub(crate) fn ensure_writable(&self) -> Result<()> {
        if self.guarded {
            crate::real_home::ensure_writable()?;
        }
        Ok(())
    }

    /// The transcript of conversation `id`, by `hint` or under its roots.
    pub(crate) fn resolve(&self, id: &str, hint: Option<&Path>) -> Result<Option<PathBuf>> {
        Ok(sessions::locate(self, id, hint)?.map(|(path, _)| path))
    }

    /// The saved ID and working directory of an opened transcript, read from
    /// its start, when it is conversation `id`'s.
    pub(crate) fn session_metadata_file(
        &self,
        file: &mut File,
        id: &str,
    ) -> Option<(String, String)> {
        crate::session_metadata_file(self.plugin, file, id)
    }

    /// A message ID for a record that carries none of its own.
    pub(crate) fn fallback_id(&self, line_start: u64, line_hash: u64) -> String {
        format!("{}-line-{line_start:016x}-{line_hash:016x}", self.id)
    }

    /// The harness creates the transcript only after the first input.
    pub(crate) fn defers_baseline(&self) -> bool {
        self.capabilities.defers_baseline
    }

    /// The harness atomically rewrites earlier records during a live turn.
    pub(crate) fn rewrites_transcripts(&self) -> bool {
        self.capabilities.rewrites_transcripts
    }
}

/// `plugin`, answering the worker's calls; a call its capabilities do not
/// promise is `unsupported`.
pub struct Served {
    kit: Kit,
    /// The title indexes read so far, read on from where each ended.
    indexes: Mutex<HashMap<PathBuf, TitleIndex>>,
    /// Where the conversations asked about by id alone were found.
    located: Mutex<HashMap<String, PathBuf>>,
    /// Where the transcripts asked about lately tell of background jobs.
    jobs: Mutex<jobs::Indexes>,
    /// The live agents whose transcripts say their status.
    watching: Arc<Mutex<watch::Watching>>,
}

impl Served {
    /// Serves `plugin` without the home guard, for conformance runs that
    /// write only the folders they are given.
    pub fn unguarded(plugin: &'static dyn Plugin) -> Self {
        let mut served = Self::new(plugin);
        served.kit.guarded = false;
        served
    }

    fn shares_server(&self) -> Result<()> {
        ensure!(
            self.kit.declaration().detect.shared_server.is_some(),
            "unsupported: {} shares no server",
            self.kit.id
        );
        Ok(())
    }

    pub fn new(plugin: &'static dyn Plugin) -> Self {
        let declaration = plugin.declaration();
        Self {
            kit: Kit {
                plugin,
                id: declaration.id.to_string(),
                capabilities: Capabilities::declared(&declaration.capabilities),
                guarded: true,
                moved: Arc::default(),
            },
            indexes: Mutex::default(),
            located: Mutex::default(),
            jobs: Mutex::default(),
            watching: Arc::default(),
        }
    }

    fn transcripts(&self) -> Result<&Kit> {
        ensure!(
            self.kit.capabilities.transcripts,
            "unsupported: {} keeps no transcripts",
            self.kit.id
        );
        Ok(&self.kit)
    }

    /// What the log would keep of a transcript, of a harness that keeps none too.
    pub(crate) fn log_of(&self, read: &LogRead) -> Result<Option<LogPart>> {
        transcripts::log_part(self.transcripts()?, read)
    }
}

impl Harness for Served {
    fn hello(&self) -> Result<Hello> {
        Ok(Hello {
            id: vendetta_protocol::ProviderId::new(&self.kit.id)?,
            contract: CONTRACT,
            pid: std::process::id(),
        })
    }

    fn locate(&self, session: &SessionRef) -> Result<Option<Located>> {
        Ok(sessions::locate(
            self.transcripts()?,
            &session.session_id,
            session.hint.as_deref(),
        )?
        .map(|(path, cwd)| Located { path, cwd }))
    }

    fn unsaved(&self, session: &SessionProcess) -> Result<bool> {
        sessions::unsaved_by(self.transcripts()?, &session.session_id, session.pid)
    }

    fn messages(&self, read: &MessagesRead) -> Result<Messages> {
        if read.cursor.is_none()
            && let Some(since) = read.since_ms
            && let Some(cursor) = transcripts::since(
                self.transcripts()?,
                &read.session.session_id,
                &read.conversation,
                since,
            )?
        {
            return Ok(Messages {
                cursor: Cursor(cursor),
                messages: Vec::new(),
                has_more: false,
                reset: false,
                local_root: None,
                path: None,
                held_until_ms: None,
            });
        }
        let result = transcripts::read(
            self.transcripts()?,
            &read.session.session_id,
            &read.conversation,
            read.session.hint.as_deref(),
            read.cursor.as_ref().map(|cursor| cursor.0.as_str()),
            read.ended,
        )?;
        Ok(Messages {
            cursor: Cursor(result.cursor),
            messages: result.messages,
            has_more: result.has_more,
            reset: result.reset,
            local_root: result
                .path
                .as_deref()
                .and_then(|path| self.kit.local_root(path)),
            path: result.path,
            held_until_ms: result.held_until_ms,
        })
    }

    fn prepare_input(&self, read: &MessagesRead) -> Result<Cursor> {
        Ok(Cursor(transcripts::prepare_input(
            self.transcripts()?,
            &read.session.session_id,
            &read.conversation,
            read.session.hint.as_deref(),
        )?))
    }

    fn progress(&self, read: &ProgressRead) -> Result<Progress> {
        let result = transcripts::read_progress(
            self.transcripts()?,
            &read.read.session.session_id,
            &read.read.conversation,
            read.read.session.hint.as_deref(),
            read.read.cursor.as_ref().map(|cursor| cursor.0.as_str()),
            read.from_turn_start,
            read.content,
        )?;
        let subagents = result
            .path
            .as_deref()
            .map(|path| self.kit.subagents(&read.read.session.session_id, path))
            .unwrap_or_default()
            .into_iter()
            .filter(crate::native::Subagent::valid)
            .take(crate::native::MAX_SUBAGENTS)
            .collect();
        Ok(Progress {
            cursor: Cursor(result.cursor),
            text: result.text,
            tools: result.tools,
            subagents,
            edits: result.edits,
            pieces: result.pieces,
            turn_id: result.turn_id,
            schedule_run: result.schedule_run,
            reset: result.reset,
            path: result.path,
        })
    }

    fn tool_detail(
        &self,
        read: &ToolRead,
    ) -> Result<Option<vendetta_protocol::relayed::ToolDetail>> {
        tool_detail::read_tool_detail(
            self.transcripts()?,
            &read.session.session_id,
            read.session.hint.as_deref(),
            &read.key,
        )
    }

    fn jobs(&self, read: &JobsRead) -> Result<JobsTold> {
        ensure!(
            self.kit.plugin.tells_jobs(),
            "unsupported: {} does not say what its background jobs are",
            self.kit.id
        );
        jobs::read(self.transcripts()?, &self.jobs, read)
    }

    fn history(&self, read: &HistoryRead) -> Result<Option<Vec<HistoryEntry>>> {
        transcripts::history_of(
            self.transcripts()?,
            &read.session.session_id,
            read.session.hint.as_deref(),
            read.limit,
            read.content,
            read.started_ms,
            read.before_ms,
        )
    }

    fn turn_over(&self, read: &TurnOverRead) -> Result<Option<i64>> {
        transcripts::turn_over(
            self.transcripts()?,
            &read.session.session_id,
            read.session.hint.as_deref(),
            &read.work,
            read.started_ms,
        )
    }

    fn log_part(&self, read: &LogRead) -> Result<Option<LogPart>> {
        ensure!(
            self.kit.keeps_log(),
            "unsupported: {} has no message log yet",
            self.kit.id
        );
        self.log_of(read)
    }

    fn session_files(&self, session: &SessionRef) -> Result<Option<SessionFiles>> {
        ensure!(
            self.kit.keeps_log(),
            "unsupported: {} has no message log yet",
            self.kit.id
        );
        // What the plugin wrote is no part of what the conversation goes on from.
        if self.kit.capabilities.plugin_transcripts {
            return Ok(None);
        }
        transcripts::session_files(self.transcripts()?, session)
    }

    fn project_files(&self, project: &ProjectRef) -> Result<Option<ProjectFiles>> {
        Ok(transcripts::project_files(self.transcripts()?, project))
    }

    fn place_session(&self, placed: &SessionPlaced) -> Result<std::path::PathBuf> {
        transcripts::place_session(self.transcripts()?, placed)
    }

    fn takes_session(&self, session: &str, state: Option<&ChatState>) -> Result<()> {
        self.kit.takes_session(session, state)
    }

    fn said_since(&self, since: &SaidSince) -> Result<bool> {
        transcripts::said_since(self.transcripts()?, since)
    }

    fn live(&self, read: &LiveRead) -> Result<Option<crate::live::Answer>> {
        Ok(self.kit.live(read))
    }

    fn peek(&self, session: &SessionRef) -> Result<Option<Peek>> {
        transcripts::peek(
            self.transcripts()?,
            &session.session_id,
            session.hint.as_deref(),
        )
    }

    fn final_text(&self, reference: &FinalReference) -> Result<String> {
        transcripts::read_final(self.transcripts()?, reference)
    }

    fn user_input_since(&self, watch: &InputWatch) -> Result<InputSeen> {
        fates::user_input_since(self.transcripts()?, watch)
    }

    fn usage(&self, session: &SessionRef) -> Result<Usage> {
        let (info, path) = usage::read(&self.kit, &session.session_id, session.hint.as_deref())?;
        Ok(Usage { info, path })
    }

    fn titles(&self, sessions: &[TitleQuery]) -> Result<Titles> {
        ensure!(
            self.kit.capabilities.conversation_titles || self.kit.capabilities.transcripts,
            "unsupported: {} keeps no titles",
            self.kit.id
        );
        titles::titles(&self.kit, &self.indexes, &self.located, sessions)
    }

    fn account(&self, transcript: &Path) -> Result<Option<std::path::PathBuf>> {
        Ok(self.kit.account(transcript))
    }

    fn live_limits(&self, live: &LiveLimits) -> Result<AccountLimits> {
        Ok(self.kit.live_limits(live))
    }

    fn composer(&self, screen: &str) -> Result<Option<bool>> {
        Ok(self.kit.composer(screen))
    }

    fn blocker(&self, screen: &str) -> Result<Option<crate::native::Blocker>> {
        Ok(self.kit.blocker(screen))
    }

    fn screen_status(&self, screen: &str) -> Result<Option<crate::native::ScreenStatus>> {
        Ok(self.kit.screen_status(screen))
    }

    fn interrupt_step(&self, screen: &str) -> Result<Option<crate::native::InterruptStep>> {
        Ok(self.kit.interrupt_step(screen))
    }

    fn clear_key(&self, screen: &str) -> Result<Option<String>> {
        Ok(self.kit.clear_key(screen))
    }

    fn typed(&self, screen: &str, text: &str) -> Result<Option<crate::native::Typed>> {
        Ok(self.kit.typed(screen, text))
    }

    fn standing(&self, screen: &str) -> Result<Option<String>> {
        Ok(self.kit.standing(screen))
    }

    fn holds(
        &self,
        screen: &crate::native::Drawn,
        text: &str,
    ) -> Result<Option<crate::native::Holds>> {
        Ok(self.kit.holds(screen, text))
    }

    fn launch(&self, launch: &LaunchRequest) -> Result<Arguments> {
        calls::launch(&self.kit, launch)
    }

    fn verify_resume(&self, target: &ResumeTarget) -> Result<()> {
        calls::verify_resume(&self.kit, target)
    }

    fn resume(&self, target: &ResumeTarget) -> Result<Vec<String>> {
        calls::resume(&self.kit, target)
    }

    fn live_commands(&self, choice: &Choice) -> Result<Vec<String>> {
        calls::live_commands(&self.kit, choice)
    }

    fn models(
        &self,
        request: &crate::wire::ModelsRequest,
    ) -> Result<Vec<crate::wire::OfferedModel>> {
        Ok(self.kit.models(request))
    }

    fn start_defaults(
        &self,
        request: &crate::wire::DefaultsRequest,
    ) -> Result<Vec<crate::wire::StartDefault>> {
        Ok(self.kit.start_defaults(request))
    }

    fn sign_in(&self, request: &crate::wire::ModelsRequest) -> Result<crate::wire::SignIn> {
        Ok(self.kit.sign_in(request))
    }

    fn check_profile(&self, profile: &vendetta_protocol::Profile) -> Result<()> {
        calls::check_profile(&self.kit, profile)
    }

    fn prepare(&self, cwd: &Path) -> Result<()> {
        calls::prepare(&self.kit, cwd)
    }

    fn commands(&self, request: &CommandsRequest) -> Result<CommandList> {
        Ok(calls::commands(&self.kit, request))
    }

    fn complete_command(&self, request: &CompleteRequest) -> Result<CompleteCommand> {
        calls::complete_command(&self.kit, request)
    }

    fn master_command(&self, request: &MasterRequest) -> Result<MasterCommand> {
        calls::master_command(&self.kit, request)
    }

    fn talk_command(&self, request: &TalkRequest) -> Result<TalkCommand> {
        calls::talk_command(&self.kit, request)
    }

    fn tools_register(&self, request: &RegisterRequest) -> Result<Registered> {
        central::register(&self.kit, request)
    }

    fn tools_reload(&self, request: &ReloadRequest) -> Result<Reloaded> {
        central::reload(&self.kit, request)
    }

    fn tools_import(&self, request: &ImportRequest) -> Result<Imported> {
        central::import(&self.kit, request)
    }

    fn clients(&self, query: &ClientsQuery) -> Result<Clients> {
        self.shares_server()?;
        self.kit.clients(query)
    }

    fn end_turn(&self, turn: &SharedTurn) -> Result<()> {
        self.shares_server()?;
        self.kit.end_turn(turn)
    }

    fn prompt(&self, prompt: &SharedPrompt) -> Result<Took> {
        self.shares_server()?;
        self.kit.prompt(prompt)
    }

    fn watch(&self, agents: &[Watched]) -> Result<()> {
        ensure!(
            self.kit.capabilities.transcript_status,
            "unsupported: {} reads no status from its transcripts",
            self.kit.id
        );
        watch::watch(&self.kit, &self.watching, agents)
    }
}
