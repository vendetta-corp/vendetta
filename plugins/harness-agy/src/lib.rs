//! Antigravity CLI (`agy`) as a harness: how its processes are told apart,
//! launch, resume, and its models, its transcripts
//! (`brain/ID/.system_generated/logs/transcript_full.jsonl`), the dialogs its
//! screen shows, and the Vendetta plugin `install` writes for it: hooks that
//! report status and give each root conversation the owner's note and
//! workflows.

mod blocker;
mod cached;
mod commands;
mod faults;
pub mod hook;
pub mod index;
mod install;
mod jobs;
pub mod keep;
mod log;

/// What `tools_register` answers once the links are as asked.
fn registered(
    request: &vendetta_harness::wire::RegisterRequest,
    plugin: std::path::PathBuf,
    gemini: &std::path::Path,
) -> vendetta_harness::wire::Registered {
    let clashes = if request.gone {
        Vec::new()
    } else {
        install::all_clashes(&plugin, &request.dir, gemini)
    };
    vendetta_harness::wire::Registered {
        registered: !request.gone,
        removed: request.gone,
        how: "links in ~/.gemini/config/plugins/vendetta".into(),
        clashes,
        paths: vec![plugin],
    }
}
mod live;
mod saved;
mod screen;
mod status;
mod subagents;
mod tail;
mod usage;

use crate::cached::Cached;
use anyhow::{Result, ensure};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    io::BufRead,
    path::{Path, PathBuf},
    time::Duration,
};
use vendetta_harness::{
    Background, Command, HiddenInput, HookStatus, JobAt, JobOutput, JobWords, Message,
    ParseContext, Plugin, ProgressItem, Reported, ResumeTarget, SessionLayout, SessionState,
    TurnEvent, Unattended, UsageRecords, complete_line, owned,
    wire::{Asks, Decided, Noted},
    wire::{DefaultsRequest, ModelsRequest, OfferedModel, StartDefault},
};
use vendetta_protocol::{
    Capability, Declaration, Detect, HarnessIcon, Logo, MAX_MESSAGE_ID_BYTES, ProviderId, Services,
    rpc::homes::ChatState,
};

/// The transcript each conversation keeps, every step in full.
pub const TRANSCRIPT: &str = "transcript_full.jsonl";

/// The CLI's executable as it is released: Homebrew's `agy` is a script that
/// runs `…/Caskroom/antigravity-cli/VERSION/antigravity`.
const BINARY: &str = "antigravity";
const CLI_FOLDER: &str = "antigravity-cli";

/// Its subcommands, which are no agent.
const SERVICES: &[&str] = &[
    "acp",
    "agent",
    "agentapi",
    "agents",
    "changelog",
    "conversations",
    "help",
    "install",
    "login",
    "logout",
    "mcp",
    "mic-serve",
    "models",
    "plugin",
    "plugins",
    "remote-control",
    "server",
    "update",
    "usage",
];

/// Its options that take the next argument.
const VALUE_OPTIONS: &[&str] = &[
    "--add-dir",
    "--agent",
    "--conversation",
    "--resume",
    "-r",
    "--effort",
    "--hub-port",
    "--input-format",
    "--json-schema",
    "--log-file",
    "--mode",
    "--model",
    "--output-format",
    "--print-timeout",
    "--project",
    "--settings",
];

/// Its options that take none.
const SWITCHES: &[&str] = &[
    "-c",
    "--continue",
    "--dangerously-skip-permissions",
    "--disable-slash-commands",
    "--hub",
    "--new-project",
    "--no-server",
    "--remote-agent",
    "--remote-control",
    "--sandbox",
    "--server",
    "-i",
    "--prompt-interactive",
    "-p",
    "--print",
    "--prompt",
];

/// What `agy models` printed, read at most every ten minutes.
static MODELS: Cached = Cached::new(|| cached::run(&["models"]), Duration::from_secs(600));

/// The model agy starts on, as `/model` says without a turn, read at most
/// every minute.
static START_MODEL: Cached = Cached::new(|| start_model(&[]), Duration::from_secs(60));

/// The effort agy starts each of its models at, read at most every ten minutes.
static EFFORTS: Cached = Cached::new(model_efforts, Duration::from_secs(600));

/// What the last reading of `cached` printed; empty before the first.
fn read(cached: &'static Cached) -> String {
    cached.get().map(|read| read.text).unwrap_or_default()
}

pub struct Agy;

/// A Stop hook's block, as agy tells the agent of it.
fn stop_hook(value: &Value) -> Option<&str> {
    let text = value["content"].as_str()?;
    (value["type"] == "SYSTEM_MESSAGE" && text.contains("Stop hook blocked termination:"))
        .then_some(text)
}

impl Plugin for Agy {
    fn id(&self) -> &'static str {
        "agy"
    }

    fn declaration(&self) -> Declaration {
        use Capability::*;
        Declaration {
            id: ProviderId::new("agy").expect("valid id"),
            name: "Antigravity".into(),
            icon: HarnessIcon {
                glyph: "\u{f135}".into(), // nf-fa-rocket
                fallback: "Antigravity".into(),
                color: "#89b4fa".into(),
                large_glyph: false,
                logo: Some(Logo {
                    svg: include_str!("logo.svg").into(),
                    svg_dark: None,
                }),
            },
            capabilities: vec![
                Launch,
                Headless,
                Transcripts,
                UsageLimits,
                Sandboxes,
                ConversationTitles,
                IndexTitles,
                ReadsSinceStart,
                ChangesModelLive,
                SystemInstructions,
                TranscriptStatus,
                ScreenPrompts,
                IdleUntilRecorded,
                DefersBaseline,
                MatchesMessages,
                Moves,
            ],
            detect: Detect {
                names: owned(&["agy", BINARY]),
                // The desktop app is an `antigravity` too, on Linux.
                folders: [(BINARY.to_owned(), CLI_FOLDER.to_owned())].into(),
                services: Some(Services {
                    commands: owned(SERVICES),
                    value_options: owned(VALUE_OPTIONS),
                    switches: owned(SWITCHES),
                    ..Services::default()
                }),
                ..Detect::default()
            },
            efforts: owned(&["low", "medium", "high", "xhigh", "max"]),
            short_flags: Default::default(),
            profile_tools: Vec::new(),
            refusals: Default::default(),
            status_source: "hook".into(),
            logins: vec![vendetta_protocol::LoginProvider::Google],
            // It holds its conversation's presence lock open as long as it
            // runs it; its database only at times, its transcript never.
            open_transcript_prefix: Some("presence/".into()),
            // It never titles its pane: its conversation's title stands in.
            pane_title: vendetta_protocol::PaneTitle {
                generic: Some(owned(&["agy", BINARY])),
                ..Default::default()
            },
        }
    }

    fn hook_status(&self, event: &str, value: &Value) -> Option<HookStatus> {
        hook::status(event, value)
    }

    fn hook_session_id(&self, id: &str) -> bool {
        valid_id(id)
    }

    fn install(&self, executable: &Path) -> Result<()> {
        install::install(executable)
    }

    fn uninstall(&self) -> Result<()> {
        install::uninstall()
    }

    fn tools_home(&self) -> Result<PathBuf> {
        install::tools_plugin_dir()
    }

    fn tools_register(
        &self,
        request: &vendetta_harness::wire::RegisterRequest,
    ) -> Result<vendetta_harness::wire::Registered> {
        let gemini = install::tools_gemini_home()?;
        let plugin = gemini.join("config/plugins/vendetta");
        install::register_in(&plugin, &request.dir, request.gone)?;
        Ok(registered(request, plugin, &gemini))
    }

    fn tools_import(
        &self,
        request: &vendetta_harness::wire::ImportRequest,
    ) -> Result<vendetta_harness::wire::Imported> {
        let gemini = install::tools_gemini_home()?;
        install::import(&gemini, request)
    }

    fn status_records(&self) -> Option<Box<dyn vendetta_harness::StatusRecords>> {
        Some(Box::<status::Transcript>::default())
    }

    /// `antigravity-cli/presence/ID.lock` stands for that conversation's
    /// transcript under `brain`; a transcript, as history names one, for
    /// itself.
    fn open_transcript(&self, open: &Path) -> Option<PathBuf> {
        if self.transcript_session(open).is_some() {
            return Some(open.to_owned());
        }
        let id = open.file_name()?.to_str()?.strip_suffix(".lock")?;
        let data = open.parent()?.parent()?;
        valid_id(id).then(|| transcript(data, id))
    }

    fn transcript_session(&self, transcript: &Path) -> Option<String> {
        let id = transcript.ancestors().nth(3)?.file_name()?.to_str()?;
        (valid_id(id) && self.accepts_session_path(transcript, id)).then(|| id.to_owned())
    }

    fn blocker(&self, screen: &str) -> Option<vendetta_harness::native::Blocker> {
        blocker::blocker(screen)
    }

    fn screen_status(&self, screen: &str) -> Option<vendetta_harness::native::ScreenStatus> {
        screen::screen_status(screen)
    }

    fn interrupt_step(&self, screen: &str) -> Option<vendetta_harness::native::InterruptStep> {
        Some(screen::interrupt_step(screen))
    }

    fn clear_key(&self, screen: &str) -> Option<String> {
        blocker::clear_key(screen)
    }

    fn typed(&self, screen: &str, text: &str) -> Option<vendetta_harness::native::Typed> {
        screen::typed(screen, text)
    }

    fn standing(&self, screen: &str) -> Option<String> {
        screen::standing(screen)
    }

    // Sessions.

    fn session_roots(&self, home: Option<&Path>) -> Vec<PathBuf> {
        index::data_dir(home)
            .map(|data| data.join("brain"))
            .into_iter()
            .collect()
    }

    fn session_layout(&self, _id: &str) -> Option<SessionLayout> {
        Some(SessionLayout {
            suffix: TRANSCRIPT.into(),
            exact_name: true,
            max_depth: 3,
            skip_directory: None,
        })
    }

    fn valid_session_id(&self, id: &str) -> bool {
        valid_id(id)
    }

    fn accepts_session_path(&self, path: &Path, id: &str) -> bool {
        path.ends_with(
            Path::new(id)
                .join(".system_generated/logs")
                .join(TRANSCRIPT),
        )
    }

    /// agy's transcripts name neither their conversation nor its folder:
    /// the conversation is the one asked for, on a transcript of agy's, and
    /// its folder the workspace its index records.
    fn session_header(&self, mut reader: &mut dyn BufRead, id: &str) -> Option<(String, String)> {
        if !valid_id(id) {
            return None;
        }
        let first: Value = serde_json::from_str(&complete_line(&mut reader)?).ok()?;
        if !first["step_index"].is_u64() || !first["type"].is_string() {
            return None;
        }
        // agy indexes a conversation some time after it starts; its hooks'
        // records name the folder of one still running.
        let cwd = index::data_dir(None)
            .and_then(|data| index::entry(&data, id)?.cwd)
            .or_else(|| hooked_cwd(&vendetta_protocol_rt::state_directory(), id));
        // Nor does either know one that came from another computer, until it ran here.
        let Some(cwd) = cwd else {
            return Some((id.to_owned(), String::new()));
        };
        vendetta_harness::header_identity(id, &cwd, id, valid_id)
    }

    fn conversation_title(&self, _file: &mut std::fs::File, id: &str) -> Option<String> {
        index::entry(&index::data_dir(None)?, id)?.title
    }

    /// agy writes a title into its index as the turn that earned it ends,
    /// when the transcript may not change again: into its log, the database
    /// itself at a checkpoint.
    fn title_files(&self) -> Vec<PathBuf> {
        index::data_dir(None)
            .map(|data| index::files(&data))
            .unwrap_or_default()
    }

    // Launch and resume.

    fn resume_arguments<'a>(&self, target: &ResumeTarget<'a>) -> Result<Vec<&'a str>> {
        Ok(vec!["--conversation", target.session_id])
    }

    fn effort_argument(&self, effort: &str) -> Option<String> {
        Some(format!("--effort={effort}"))
    }

    /// A model picked alone starts at its own effort, named: without a terminal
    /// agy would keep the effort of the model before it.
    fn choice_arguments(&self, model: Option<&str>, effort: Option<&str>) -> Result<Vec<String>> {
        choice_arguments(model, effort, &models(&read(&MODELS)), &read(&EFFORTS))
    }

    fn prepare(&self, cwd: &Path) -> Result<()> {
        install::trust(cwd)
    }

    fn unattended(&self) -> Unattended {
        Unattended {
            arguments: &["--dangerously-skip-permissions"],
            environment: &[],
        }
    }

    /// `agy models`, as its picker names them.
    fn models(&self, request: &ModelsRequest) -> Vec<OfferedModel> {
        if request.renewed {
            MODELS.renew();
        }
        models(&read(&MODELS))
    }

    /// Never sure at a start: `/model` in any terminal changes agy's default,
    /// and a model named without its effort may start at another one.
    fn start_defaults(&self, request: &DefaultsRequest) -> Vec<StartDefault> {
        if request.starting {
            return Vec::new();
        }
        vec![start_default(
            request,
            &read(&MODELS),
            &read(&START_MODEL),
            &read(&EFFORTS),
        )]
    }

    /// In a terminal its built-ins, which are typed; without one what its server said it takes.
    fn commands(
        &self,
        reported: Option<Vec<Reported>>,
        terminal: bool,
        _cwd: &str,
    ) -> (bool, Vec<Command>) {
        match reported {
            _ if terminal => (false, commands::list()),
            Some(reported) => (true, commands::reported(reported)),
            None => (false, Vec::new()),
        }
    }

    fn usage(&self) -> Option<Box<dyn UsageRecords>> {
        Some(Box::<usage::Usage>::default())
    }

    fn live_limits(
        &self,
        live: &vendetta_harness::wire::LiveLimits,
    ) -> vendetta_harness::wire::AccountLimits {
        let mut merged = live.current.clone();
        if let Some(read) = usage::QUOTA.get() {
            let now = chrono::Utc::now().timestamp_millis();
            let limits = usage::limits(&read.text, read.at, now);
            if !limits.is_empty() {
                merged.limits = limits;
                merged.email = read.email;
            }
        }
        merged
    }

    // Transcript records.

    fn live(
        &self,
        read: &vendetta_harness::wire::LiveRead,
    ) -> Option<vendetta_harness::live::Answer> {
        live::read(read)
    }

    fn user_text(&self, value: &Value) -> Option<String> {
        self.is_user_input(value)
            .then(|| value["content"].as_str().map(request))
            .flatten()
    }

    fn history_text(&self, value: &Value) -> Option<String> {
        self.user_text(value)
    }

    fn joins_queued(&self) -> bool {
        true
    }

    fn hidden_input(&self, value: &Value) -> Option<HiddenInput> {
        if value["type"] == "SYSTEM_MESSAGE" {
            // The turn goes on with it.
            if stop_hook(value).is_some() {
                return None;
            }
            return Some(match jobs::told_over(value) {
                Some(ended) => HiddenInput::FollowUp(vec![ended.to_owned()]),
                None => HiddenInput::Wake,
            });
        }
        if log::stopped(value) {
            return Some(HiddenInput::Interrupt);
        }
        // agy stops a step of its own too, as where it ends a task.
        (value["source"] == "MODEL" && value["status"] == "CANCELED").then(|| {
            if value["type"] == "GENERIC" {
                HiddenInput::StepStop
            } else {
                HiddenInput::Interrupt
            }
        })
    }

    /// A hook's note is context; its block, another agent's message and a task's end are not.
    fn goes_on(&self, value: &Value) -> bool {
        value["type"] == "SYSTEM_MESSAGE"
            && !value["content"]
                .as_str()
                .is_some_and(|text| text.contains("system message was injected by "))
    }

    /// agy tries most failed requests again itself.
    fn is_error(&self, value: &Value) -> bool {
        value["type"] == "ERROR_MESSAGE"
    }

    fn jobs(&self, value: &Value) -> Vec<String> {
        let started = jobs::started(value).map(str::to_owned);
        started.into_iter().collect()
    }

    fn background<'v>(&self, value: &'v Value) -> Vec<Background<'v>> {
        jobs::given(value).map(Background::Started).collect()
    }

    fn ended_work<'v>(&self, value: &'v Value) -> Option<&'v str> {
        jobs::over(value)
    }

    fn tells_jobs(&self) -> bool {
        true
    }

    fn job_words(&self, name: &str, input: &Value) -> JobWords {
        jobs::words(name, input)
    }

    fn job_output(&self, job: &JobAt) -> Option<JobOutput> {
        jobs::output(job.id, job.transcript)
    }

    fn subagents(&self, _id: &str, transcript: &Path) -> Vec<vendetta_harness::native::Subagent> {
        subagents::read(transcript)
    }

    fn is_user_input(&self, value: &Value) -> bool {
        value["type"] == "USER_INPUT"
            && value["source"] == "USER_EXPLICIT"
            && !self.is_continuation(value)
    }

    /// What its keeper goes on with after a passing fault.
    fn is_continuation(&self, value: &Value) -> bool {
        use vendetta_keeper::again::CONTINUE;
        value["type"] == "USER_INPUT"
            && value["content"]
                .as_str()
                .is_some_and(|text| text.contains(CONTINUE) && request(text).trim() == CONTINUE)
    }

    fn reminder_content<'v>(&self, value: &'v Value) -> Option<&'v Value> {
        self.is_user_input(value).then_some(&value["content"])
    }

    fn final_text_blocks<'v>(&self, value: &'v Value) -> (&'v Value, &'static str) {
        (&value["content"], "")
    }

    fn is_final_record(&self, value: &Value) -> bool {
        value["type"] == "PLANNER_RESPONSE"
            && value["status"] == "DONE"
            && value["content"]
                .as_str()
                .is_some_and(|text| !text.trim().is_empty())
            && value["tool_calls"]
                .as_array()
                .is_none_or(|calls| calls.is_empty())
    }

    fn turn_event(&self, value: &Value, _offset: u64) -> TurnEvent {
        if self.is_user_input(value) {
            value["step_index"]
                .as_u64()
                .map_or(TurnEvent::None, |step| {
                    TurnEvent::Opened(format!("step-{step}"))
                })
        } else if self.is_final_record(value) {
            TurnEvent::Closed
        } else {
            TurnEvent::None
        }
    }

    fn progress_items<'v>(&self, value: &'v Value) -> Vec<ProgressItem<'v>> {
        if value["type"] != "PLANNER_RESPONSE" || value["status"] != "DONE" {
            return Vec::new();
        }
        let mut items = Vec::new();
        if let Some(thinking) = value["thinking"].as_str()
            && !thinking.trim().is_empty()
        {
            items.push(ProgressItem::Thinking(thinking));
        }
        let has_tools = value["tool_calls"]
            .as_array()
            .is_some_and(|calls| !calls.is_empty());
        if has_tools
            && let Some(content) = value["content"].as_str()
            && !content.trim().is_empty()
        {
            items.push(ProgressItem::Commentary(content));
        }
        items
    }

    fn calls<'v>(&self, value: &'v Value) -> Vec<(Option<&'v str>, &'v str, &'v Value)> {
        if value["type"] != "PLANNER_RESPONSE" {
            return Vec::new();
        }
        value["tool_calls"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|call| Some((None, call["name"].as_str()?, &call["args"])))
            .collect()
    }

    /// A call made up an ID from its step, as its edits do.
    fn call_ids(&self, value: &Value) -> Vec<Option<String>> {
        (0..self.calls(value).len())
            .map(|index| Some(log::call_id(value, index)))
            .collect()
    }

    fn keeps_log(&self) -> bool {
        true
    }
    fn stopped_words<'v>(&self, value: &'v Value) -> Option<&'v str> {
        value["content"].as_str().filter(|_| log::stopped(value))
    }
    fn session_files(&self, transcript: &Path, id: &str) -> (PathBuf, Vec<PathBuf>) {
        log::session_files(transcript, id)
    }
    fn session_state(&self, transcript: &Path, id: &str) -> Option<SessionState> {
        saved::state(transcript, id)
    }
    fn takes_session(&self, id: &str, state: Option<&ChatState>) -> Result<()> {
        saved::takes(id, state)
    }
    fn session_place(&self, root: &Path, name: &Path, id: &str) -> Option<PathBuf> {
        saved::place(root, name, id)
    }
    fn placed(&self, value: Value, before: &mut dyn FnMut() -> Option<Value>) -> Value {
        log::placed(value, before)
    }
    fn result_ids<'v>(&self, value: &'v Value) -> Vec<&'v str> {
        log::answered(value).into_iter().collect()
    }
    fn failed<'v>(&self, value: &'v Value) -> Vec<&'v str> {
        let call = log::answered(value).filter(|_| log::failed(value));
        call.into_iter().collect()
    }
    fn asks(&self, name: &str) -> Option<Asks> {
        log::asks(name)
    }
    fn asked(&self, name: &str, input: &Value) -> Option<String> {
        log::asked(name, input)
    }
    fn answer(&self, value: &Value, id: &str) -> Option<String> {
        log::answer(value, id)
    }
    fn decided(&self, value: &Value, id: &str) -> Option<Decided> {
        log::decided(value, id)
    }
    fn noted(&self, value: &Value, input: &HiddenInput) -> Option<Noted> {
        log::noted(value, input)
    }
    fn quiet(&self, value: &Value) -> bool {
        log::quiet(value)
    }
    fn holds_words(&self, value: &Value) -> bool {
        log::holds_words(value)
    }

    /// A step's record names no call: only the log finds which one it answers.
    fn records_results(&self) -> bool {
        false
    }

    /// agy's calls carry no ID and are never answered: their edits show applied.
    fn edit_calls(&self, value: &Value) -> Vec<vendetta_harness::edits::EditCall> {
        vendetta_harness::edits::edit_calls(self.calls(value), |index| {
            Some(log::call_id(value, index))
        })
    }

    fn checks_links(&self) -> bool {
        true
    }

    /// A Stop hook's block is a system message naming the hook.
    fn is_links_continuation(&self, value: &Value) -> bool {
        stop_hook(value).is_some_and(vendetta_harness::native::sends_back)
    }

    fn parse_final(&self, value: &Value, context: &ParseContext<'_>) -> Result<Option<Message>> {
        if !self.is_final_record(value) {
            return Ok(None);
        }
        let text = value["content"].as_str().unwrap_or_default().to_owned();
        let id = log::reply_id(value)
            .filter(|id| id.len() <= MAX_MESSAGE_ID_BYTES)
            .unwrap_or_else(|| {
                vendetta_harness::fallback_id("agy", context.line_start, context.line_hash)
            });
        Ok(Some(Message {
            id,
            text,
            images: Vec::new(),
            image_refs: Vec::new(),
            final_reference: None,
            schedule_run: None,
            error: false,
            record: None,
        }))
    }
}

/// Conversation `id`'s transcript in agy's data folder `data`.
pub fn transcript(data: &Path, id: &str) -> PathBuf {
    data.join("brain")
        .join(id)
        .join(".system_generated/logs")
        .join(TRANSCRIPT)
}

/// The working folder the newest hook record of conversation `id` names, in
/// the status `directory` (`PID-ID.json`).
pub fn hooked_cwd(directory: &Path, id: &str) -> Option<String> {
    let suffix = format!("-{id}.json");
    std::fs::read_dir(directory)
        .ok()?
        .flatten()
        .filter(|file| {
            file.file_name()
                .to_str()
                .is_some_and(|name| name.ends_with(&suffix))
        })
        .filter_map(|file| {
            let modified = file.metadata().ok()?.modified().ok()?;
            let record: Value = serde_json::from_slice(&std::fs::read(file.path()).ok()?).ok()?;
            let cwd = record["cwd"]
                .as_str()
                .filter(|cwd| !cwd.is_empty())?
                .to_owned();
            Some((modified, cwd))
        })
        .max()
        .map(|(_, cwd)| cwd)
}

/// A conversation id as agy writes them: a UUID.
pub fn valid_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

/// What the owner typed, from agy's user input: its request, without the
/// metadata agy adds around it.
pub fn request(content: &str) -> String {
    content
        .split_once("<USER_REQUEST>")
        // The last: the owner's own words may have one.
        .and_then(|(_, rest)| rest.rsplit_once("</USER_REQUEST>"))
        .map_or(content, |(request, _)| request)
        .trim_matches('\n')
        .to_owned()
}

/// The efforts agy's model ids end in, lowest first.
const ID_EFFORTS: &[&str] = &["none", "low", "medium", "high", "xhigh", "max"];

/// A model as `agy models` and the transcript have it (`gemini-4-neon-medium`), as `--model`,
/// `--effort` and agy's server take it: the model and the effort its id ends in, where it names one.
fn split_choice(model: &str) -> (&str, Option<&str>) {
    model
        .rsplit_once('-')
        .filter(|(base, effort)| !base.is_empty() && ID_EFFORTS.contains(effort))
        .map_or((model, None), |(base, effort)| (base, Some(effort)))
}

/// The other way round, as a saved launch keeps both in one.
fn joined_choice(model: &str, effort: Option<&str>) -> String {
    match effort {
        Some(effort) => format!("{model}-{effort}"),
        None => model.to_owned(),
    }
}

/// `--model` and `--effort` for a launch; as agy does, it refuses an id that
/// names an effort beside another one, and an effort `listed` doesn't have for
/// the model.
/// `efforts` is what [`model_efforts`] read.
fn choice_arguments(
    model: Option<&str>,
    effort: Option<&str>,
    listed: &[OfferedModel],
    efforts: &str,
) -> Result<Vec<String>> {
    let (model, named) = match model.map(split_choice) {
        Some((model, named)) => (Some(model), named),
        None => (None, None),
    };
    let efforts: Value = serde_json::from_str(efforts).unwrap_or_default();
    let own = model.and_then(|model| efforts[model].as_str());
    if let (Some(effort), Some(named)) = (effort, named) {
        ensure!(
            effort == named,
            "The model names the effort {named}, not {effort}"
        );
    }
    let effort = effort.or(named);
    let known = listed.iter().find(|known| model == Some(&known.id));
    if let (Some(effort), Some(known)) = (effort, known) {
        let takes = known.efforts.as_deref().unwrap_or_default();
        ensure!(!takes.is_empty(), "{} takes no effort", known.name);
        ensure!(
            takes.iter().any(|taken| taken == effort),
            "{}'s effort is one of {}",
            known.name,
            takes.join(", ")
        );
    }
    Ok(model
        .map(|model| format!("--model={model}"))
        .into_iter()
        .chain(effort.or(own).map(|effort| format!("--effort={effort}")))
        .collect())
}

/// `agy models`' lines, each a tagged id and its name, tab apart, as its
/// models with the efforts they are listed at.
pub fn models(text: &str) -> Vec<OfferedModel> {
    let mut models = Vec::<OfferedModel>::new();
    let lines = text
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .map(|(id, name)| (id.trim(), name.trim()))
        .filter(|(id, name)| {
            !id.is_empty()
                && id.len() <= 128
                && !name.is_empty()
                && id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
        })
        .take(64);
    for (tag, name) in lines {
        let (id, effort) = split_choice(tag);
        let at = models.iter().position(|model| model.id == id);
        let at = at.unwrap_or_else(|| {
            models.push(OfferedModel {
                name: name_without(name, effort).chars().take(128).collect(),
                efforts: Some(Vec::new()),
                ..OfferedModel::named_by_id(id)
            });
            models.len() - 1
        });
        let efforts = models[at].efforts.get_or_insert_default();
        efforts.extend(effort.map(str::to_owned));
        efforts.sort_by_key(|effort| ID_EFFORTS.iter().position(|known| known == effort));
        efforts.dedup();
    }
    models
}

/// `name` without the `(High)` that says its id's `effort`.
fn name_without<'a>(name: &'a str, effort: Option<&str>) -> &'a str {
    let without = || {
        let (base, said) = name.strip_suffix(')')?.rsplit_once(" (")?;
        said.eq_ignore_ascii_case(effort?).then_some(base)
    };
    without().unwrap_or(name)
}

/// What `/model` prints for a start with `arguments`, without a turn.
fn start_model(arguments: &[&str]) -> Option<String> {
    let asks = ["-p", "/model", "--output-format", "json"];
    cached::run(&[arguments, &asks].concat())
}

/// The effort agy starts each listed model at, by its id, as JSON.
fn model_efforts() -> Option<String> {
    let listed = MODELS.get().map(|read| read.text);
    let listed = models(&listed.or_else(|| cached::run(&["models"]))?);
    let efforts: serde_json::Map<String, Value> = std::thread::scope(|scope| {
        let asked: Vec<_> = listed
            .iter()
            .filter(|model| model.efforts.as_ref().is_some_and(|all| !all.is_empty()))
            .map(|model| {
                scope.spawn(|| Some((model.id.clone(), start_model(&["--model", &model.id])?)))
            })
            .collect();
        asked
            .into_iter()
            .filter_map(|asked| asked.join().ok()?)
            .filter_map(|(id, said)| {
                let mut said: Value = serde_json::from_str(&said).ok()?;
                Some((id, said["command"]["data"]["effort"].take()))
            })
            .filter(|(_, effort)| effort.is_string())
            .collect()
    });
    (!efforts.is_empty()).then(|| Value::Object(efforts).to_string())
}

/// What agy starts with, by what `agy models`, `/model` and [`model_efforts`]
/// said: the configured arguments' model and effort, else those `/model` names.
fn start_default(
    request: &DefaultsRequest,
    listed: &str,
    start: &str,
    efforts: &str,
) -> StartDefault {
    let listed = models(listed);
    let start: Value = serde_json::from_str(start).unwrap_or_default();
    let start = &start["command"]["data"];
    let mut efforts: BTreeMap<String, String> = serde_json::from_str(efforts).unwrap_or_default();
    let own = start["id"].as_str().filter(|id| !id.is_empty());
    let configured = request.flag(&["--model"]).map(split_choice);
    let asked = request.flag(&["--effort"]);
    let Some((model, tagged)) = configured.or(own.map(split_choice)) else {
        return StartDefault {
            efforts,
            ..StartDefault::default()
        };
    };
    let known = listed.iter().find(|offered| offered.id == model);
    let label = || {
        let (own, effort) = split_choice(own?);
        (own == model).then(|| name_without(start["label"].as_str().unwrap_or(model), effort))
    };
    let name = known.map(|known| known.name.as_str()).or_else(label);
    let takes = |effort: &&str| {
        known
            .and_then(|known| known.efforts.as_ref())
            .is_none_or(|all| all.iter().any(|taken| taken == effort))
    };
    // A configured id's effort holds beside `--effort`, as without a terminal.
    let named = configured.and_then(|(_, effort)| effort);
    if let Some(effort) = named.or(asked.filter(takes)).or(tagged) {
        efforts.insert(model.to_owned(), effort.to_owned());
    }
    StartDefault {
        model: Some(model.to_owned()),
        name: Some(name.unwrap_or(model).to_owned()),
        efforts,
        ..StartDefault::default()
    }
}

/// Antigravity CLI's agents and their state, from its plugin's hooks.
#[derive(Default, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct Settings {}

#[cfg(test)]
mod tests;
