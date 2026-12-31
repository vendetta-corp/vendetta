//! A harness as its own process: it serves [`Harness`] on a private socket,
//! one JSON line per request and per answer, and the worker reaches it by a
//! [`Remote`]. Each side checks the other by its kernel credentials; every
//! call has a size cap each way and a deadline, and nothing retries.

use crate::{CONTRACT, Harness, native::Drawn, wire::*};
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{
    fmt, fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::{
        fs::{DirBuilderExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use vendetta_protocol::{FinalReference, Profile, ProviderId, rpc::homes::ChatState};
use vendetta_protocol_rt::{Uncertain, bounded::Within, uncertain};

const KIB: usize = 1024;
const MIB: usize = 1024 * KIB;
/// The largest request any call takes.
const MAX_REQUEST: usize = MIB;
/// A call still running this long exits the plugin, for its supervisor to restart.
const CALL_LIMIT: Duration = Duration::from_secs(30);
/// A connection that sends nothing this long is closed.
const IDLE: Duration = Duration::from_secs(60);
const MAX_TITLES: usize = 512;
const MAX_WATCHED: usize = 256;

#[derive(Debug, Serialize, Deserialize)]
#[serde(
    tag = "method",
    content = "params",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Request {
    Hello,
    Locate(SessionRef),
    Unsaved(SessionProcess),
    Messages(MessagesRead),
    PrepareInput(MessagesRead),
    Progress(ProgressRead),
    Live(LiveRead),
    ToolDetail(ToolRead),
    Jobs(JobsRead),
    History(HistoryRead),
    TurnOver(TurnOverRead),
    LogPart(LogRead),
    SessionFiles(SessionRef),
    ProjectFiles(ProjectRef),
    PlaceSession(SessionPlaced),
    TakesSession {
        session: String,
        state: Option<ChatState>,
    },
    SaidSince(SaidSince),
    Peek(SessionRef),
    FinalText {
        reference: FinalReference,
    },
    UserInputSince(InputWatch),
    Usage(SessionRef),
    Titles {
        sessions: Vec<TitleQuery>,
    },
    Account {
        transcript: PathBuf,
    },
    LiveLimits(LiveLimits),
    Composer {
        screen: String,
    },
    Blocker {
        screen: String,
    },
    ScreenStatus {
        screen: String,
    },
    InterruptStep {
        screen: String,
    },
    ClearKey {
        screen: String,
    },
    Typed {
        screen: String,
        text: String,
    },
    Standing {
        screen: String,
    },
    Holds {
        screen: Drawn,
        text: String,
    },
    Watch {
        agents: Vec<Watched>,
    },
    Clients(ClientsQuery),
    EndTurn(SharedTurn),
    Prompt(SharedPrompt),
    Launch(LaunchRequest),
    VerifyResume {
        target: ResumeTarget,
    },
    Resume {
        target: ResumeTarget,
    },
    LiveCommands {
        choice: Choice,
    },
    Models(ModelsRequest),
    SignIn(ModelsRequest),
    StartDefaults(DefaultsRequest),
    CheckProfile {
        profile: Profile,
    },
    Prepare {
        cwd: PathBuf,
    },
    Commands(CommandsRequest),
    CompleteCommand(CompleteRequest),
    TalkCommand(TalkRequest),
    MasterCommand(MasterRequest),
    ToolsRegister(RegisterRequest),
    ToolsReload(ReloadRequest),
    ToolsImport(ImportRequest),
}

/// What one call may send, answer, and take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub request: usize,
    pub answer: usize,
    pub deadline: Duration,
}

impl Request {
    pub fn method(&self) -> &'static str {
        match self {
            Self::Hello => "hello",
            Self::Locate(_) => "locate",
            Self::Unsaved(_) => "unsaved",
            Self::Messages(_) => "messages",
            Self::PrepareInput(_) => "prepare_input",
            Self::Progress(_) => "progress",
            Self::Live(_) => "live",
            Self::ToolDetail(_) => "tool_detail",
            Self::Jobs(_) => "jobs",
            Self::History(_) => "history",
            Self::TurnOver(_) => "turn_over",
            Self::LogPart(_) => "log_part",
            Self::SessionFiles(_) => "session_files",
            Self::ProjectFiles(_) => "project_files",
            Self::PlaceSession(_) => "place_session",
            Self::TakesSession { .. } => "takes_session",
            Self::SaidSince(_) => "said_since",
            Self::Peek(_) => "peek",
            Self::FinalText { .. } => "final_text",
            Self::UserInputSince(_) => "user_input_since",
            Self::Usage(_) => "usage",
            Self::Titles { .. } => "titles",
            Self::Account { .. } => "account",
            Self::LiveLimits(_) => "live_limits",
            Self::Composer { .. } => "composer",
            Self::Blocker { .. } => "blocker",
            Self::ScreenStatus { .. } => "screen_status",
            Self::InterruptStep { .. } => "interrupt_step",
            Self::ClearKey { .. } => "clear_key",
            Self::Typed { .. } => "typed",
            Self::Standing { .. } => "standing",
            Self::Holds { .. } => "holds",
            Self::Watch { .. } => "watch",
            Self::Clients(_) => "clients",
            Self::EndTurn(_) => "end_turn",
            Self::Prompt(_) => "prompt",
            Self::Launch(_) => "launch",
            Self::VerifyResume { .. } => "verify_resume",
            Self::Resume { .. } => "resume",
            Self::LiveCommands { .. } => "live_commands",
            Self::Models(_) => "models",
            Self::StartDefaults(_) => "start_defaults",
            Self::SignIn(_) => "sign_in",
            Self::CheckProfile { .. } => "check_profile",
            Self::Prepare { .. } => "prepare",
            Self::Commands(_) => "commands",
            Self::CompleteCommand(_) => "complete_command",
            Self::TalkCommand(_) => "talk_command",
            Self::MasterCommand(_) => "master_command",
            Self::ToolsRegister(_) => "tools_register",
            Self::ToolsReload(_) => "tools_reload",
            Self::ToolsImport(_) => "tools_import",
        }
    }

    /// The caps and deadline of this call (docs: the P1 contract, §3).
    pub fn limits(&self) -> Limits {
        let limits = |request, answer, seconds| Limits {
            request,
            answer,
            deadline: Duration::from_secs(seconds),
        };
        match self {
            Self::Hello => limits(64, 4 * KIB, 2),
            Self::Locate(_) | Self::Peek(_) => limits(8 * KIB, 256 * KIB, 2),
            Self::Unsaved(_) => limits(8 * KIB, 64, 5),
            Self::TurnOver(_) => limits(64 * KIB, KIB, 5),
            Self::Messages(_) | Self::Progress(_) => {
                limits(64 * KIB, vendetta_protocol::MAX_FRAME, 10)
            }
            // Past the time it waits; its text may double as JSON.
            Self::Live(_) => limits(KIB, 512 * KIB, crate::live::MAX_LIVE_WAIT_MS / 1000 + 5),
            Self::PrepareInput(_) => limits(64 * KIB, 64 * KIB, 2),
            Self::ToolDetail(_) => limits(8 * KIB, 64 * KIB, 5),
            Self::Jobs(_) => limits(64 * KIB, 512 * KIB, 5),
            Self::History(_) => limits(64 * KIB, MIB, 5),
            // A part ends with the line it is in, which may hold ten pictures.
            Self::LogPart(_) => limits(8 * KIB, vendetta_protocol::MAX_FRAME, 10),
            Self::SessionFiles(_) | Self::ProjectFiles(_) => limits(8 * KIB, 16 * MIB, 10),
            // It writes the whole transcript.
            Self::PlaceSession(_) => limits(16 * KIB, 8 * KIB, 120),
            // It may ask the harness for its version, and says why not.
            Self::TakesSession { .. } => limits(8 * KIB, 8 * KIB, 10),
            // It reads the whole transcript.
            Self::SaidSince(_) => limits(8 * KIB, 64, 30),
            Self::FinalText { .. } => limits(16 * KIB, MIB + 128 * KIB, 2),
            Self::UserInputSince(_) => limits(8 * KIB, 64, 2),
            Self::Usage(_) => limits(8 * KIB, 256 * KIB, 5),
            Self::Titles { .. } => limits(MIB, MIB, 2),
            Self::Account { .. } => limits(8 * KIB, 8 * KIB, 2),
            Self::LiveLimits(_) => limits(256 * KIB, 64 * KIB, 2),
            Self::Composer { .. } => limits(256 * KIB, 64, 2),
            Self::Blocker { .. } => limits(256 * KIB, 16 * KIB, 2),
            Self::ScreenStatus { .. } => limits(256 * KIB, KIB, 2),
            Self::InterruptStep { .. } => limits(256 * KIB, KIB, 2),
            Self::ClearKey { .. } => limits(256 * KIB, 64, 2),
            Self::Typed { .. } => limits(320 * KIB, KIB, 2),
            Self::Standing { .. } => limits(256 * KIB, 16 * KIB, 2),
            // A view says up to what the screen does.
            Self::Holds { .. } => limits(MIB, 64 * KIB, 2),
            Self::Watch { .. } => limits(256 * KIB, 64, 2),
            Self::Clients(_) => limits(MIB, 256 * KIB, 3),
            Self::EndTurn(_) => limits(8 * KIB, 64, 5),
            Self::Prompt(_) => limits(MIB, 8 * KIB, 5),
            Self::Launch(_)
            | Self::VerifyResume { .. }
            | Self::Resume { .. }
            | Self::LiveCommands { .. }
            | Self::Models(ModelsRequest { renewed: false, .. })
            | Self::SignIn(_)
            | Self::CheckProfile { .. }
            | Self::Prepare { .. } => limits(64 * KIB, 256 * KIB, 5),
            // Of every project folder.
            Self::StartDefaults(_) => limits(MIB, MIB, 5),
            // Past the renewal it waits for.
            Self::Models(_) => Limits {
                deadline: crate::listing::RENEWAL + Duration::from_secs(5),
                ..limits(64 * KIB, 256 * KIB, 0)
            },
            Self::Commands(_) => limits(256 * KIB, 512 * KIB, 2),
            // A prompt of a reply at most narration reads, sent back as stdin.
            Self::CompleteCommand(_) => limits(256 * KIB, 512 * KIB, 2),
            // The model process's instructions, which go in its argv.
            Self::TalkCommand(_) => limits(64 * KIB, 128 * KIB, 2),
            // Writing its launcher first, if it changed.
            Self::MasterCommand(_) => limits(64 * KIB, 64 * KIB, 5),
            // Edits the harness's config files, or reads them with their skills' sizes.
            Self::ToolsRegister(_) => limits(8 * KIB, 16 * KIB, 5),
            Self::ToolsReload(_) => limits(8 * KIB, 64 * KIB, 5),
            // Removing servers runs the harness's own program for each, bounded as a batch below this.
            Self::ToolsImport(_) => limits(64 * KIB, MIB, 30),
        }
    }

    /// Refuses a request with more entries than its call takes.
    fn check_counts(&self) -> Result<()> {
        let (count, max, what) = match self {
            Self::Titles { sessions } => (sessions.len(), MAX_TITLES, "titles"),
            Self::Watch { agents } => (agents.len(), MAX_WATCHED, "watched agents"),
            Self::Clients(query) => (query.clients.len(), MAX_WATCHED, "terminals"),
            Self::Commands(request) => (
                request.reported.as_ref().map_or(0, Vec::len),
                MAX_COMMANDS,
                "reported commands",
            ),
            _ => return Ok(()),
        };
        ensure!(count <= max, "invalid: more than {max} {what}");
        Ok(())
    }
}

/// The error of a call that could not reach a running harness, or that it
/// did not answer in time: the worker's `harness_unavailable`.
#[derive(Debug)]
pub struct Unavailable(pub String);

impl fmt::Display for Unavailable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "harness_unavailable: {}", self.0)
    }
}

impl std::error::Error for Unavailable {}

/// Whether a call failed for want of a running harness.
pub fn unavailable(error: &anyhow::Error) -> bool {
    error.downcast_ref::<Unavailable>().is_some()
}

/// The harness sockets of the worker whose control socket is `control`.
fn directory_for(control: &Path) -> Result<PathBuf> {
    let root = control
        .parent()
        .and_then(Path::parent)
        .context("Invalid control socket")?;
    Ok(root.join("harnesses"))
}

/// Where harness `id` of the worker whose control socket is `control`
/// serves: beside the host sockets, named after the control socket so each
/// state directory has its own.
pub fn socket_path_in(control: &Path, id: &ProviderId) -> Result<PathBuf> {
    let name = control.file_stem().context("Invalid control socket")?;
    Ok(directory_for(control)?.join(format!("{}-{id}.sock", name.to_string_lossy())))
}

/// [`socket_path_in`] of the worker a supervised plugin was started by, else
/// of this user's worker.
pub fn socket_path(id: &ProviderId) -> Result<PathBuf> {
    let control = match vendetta_instance::var_os(vendetta_protocol::SOCKET_ENV) {
        Some(control) => PathBuf::from(control),
        None => vendetta_protocol_rt::socket_path()?,
    };
    socket_path_in(&control, id)
}

/// Serve `harness` at its socket until the process ends, answering only
/// process `client` of this user: the worker. Each connection runs on its
/// own thread.
pub fn serve(harness: Arc<dyn Harness>, client: u32) -> Result<PathBuf> {
    let path = socket_path(&harness.hello()?.id)?;
    serve_at(&path, harness, client)?;
    Ok(path)
}

/// [`serve`] at `path`.
pub fn serve_at(path: &Path, harness: Arc<dyn Harness>, client: u32) -> Result<()> {
    let directory = path.parent().context("Invalid harness socket")?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory)?;
    fs::set_permissions(directory, fs::Permissions::from_mode(0o700))?;
    // One still running answers, and a stale file refuses.
    if UnixStream::connect(path).is_ok() {
        bail!("Another harness is serving {}", path.display());
    }
    let _ = fs::remove_file(path);
    let listener = UnixListener::bind(path).context("Could not bind the harness socket")?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    vendetta_instance::Builder::new()
        .name("harness-accept".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let trusted =
                    vendetta_protocol_rt::process::peer(&stream).is_ok_and(|(pid, uid)| {
                        pid == client && uid == vendetta_protocol_rt::process::uid()
                    });
                if !trusted {
                    continue;
                }
                let harness = harness.clone();
                let _ = vendetta_instance::Builder::new()
                    .name("harness-connection".into())
                    .spawn(move || connection(stream, harness.as_ref()));
            }
        })?;
    Ok(())
}

fn connection(stream: UnixStream, harness: &dyn Harness) -> Result<()> {
    stream.set_read_timeout(Some(IDLE))?;
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream.take(0));
    let mut line = Vec::new();
    loop {
        line.clear();
        reader.get_mut().set_limit(MAX_REQUEST as u64 + 1);
        if reader.read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        if line.last() != Some(&b'\n') {
            // Too long, or cut off: nothing after it can be framed.
            let error = if line.len() > MAX_REQUEST {
                format!("invalid: request exceeds {MAX_REQUEST} bytes")
            } else {
                "invalid: request ended without a newline".into()
            };
            write_line(&mut writer, &serde_json::json!({ "error": error }))?;
            return Ok(());
        }
        match handle(harness, &line) {
            Ok(text) => writer.write_all(&text)?,
            Err(error) => {
                let mut answer = serde_json::json!({ "error": format!("{error:#}") });
                if uncertain(&error) {
                    answer["uncertain"] = true.into();
                }
                write_line(&mut writer, &answer)?;
            }
        }
    }
}

/// The answer's line, `{"ok":…}` and its newline, serialized once: an answer
/// runs to a hundred megabytes of images.
fn handle(harness: &dyn Harness, line: &[u8]) -> Result<Vec<u8>> {
    let request: Request =
        serde_json::from_slice(line).map_err(|error| anyhow!("invalid: {error}"))?;
    let limits = request.limits();
    ensure!(
        line.len() <= limits.request,
        "invalid: {} takes at most {} bytes",
        request.method(),
        limits.request
    );
    request.check_counts()?;
    let call = vendetta_protocol_rt::Heartbeat::new(
        format!("harness call {}", request.method()),
        CALL_LIMIT,
    );
    let method = request.method();
    let value = answer(harness, request)?;
    drop(call);
    let mut text = serde_json::to_vec(&serde_json::json!({ "ok": value }))?;
    // The answer's own size, without the `{"ok":…}` around it.
    let size = text.len() - r#"{"ok":}"#.len();
    ensure!(
        size <= limits.answer,
        "invalid: {method}'s answer of {size} bytes exceeds {}",
        limits.answer
    );
    text.push(b'\n');
    Ok(text)
}

fn write_line(writer: &mut UnixStream, value: &Value) -> Result<()> {
    let mut text = serde_json::to_vec(value)?;
    text.push(b'\n');
    writer.write_all(&text)?;
    Ok(())
}

/// What `request` answers on `harness`.
pub fn answer(harness: &dyn Harness, request: Request) -> Result<Value> {
    fn json(value: impl Serialize) -> Result<Value> {
        Ok(serde_json::to_value(value)?)
    }
    match request {
        Request::Hello => json(harness.hello()?),
        Request::Locate(session) => json(harness.locate(&session)?),
        Request::Unsaved(session) => json(harness.unsaved(&session)?),
        Request::Messages(read) => json(harness.messages(&read)?),
        Request::PrepareInput(read) => json(harness.prepare_input(&read)?),
        Request::Progress(read) => json(harness.progress(&read)?),
        Request::Live(read) => json(harness.live(&read)?),
        Request::ToolDetail(read) => json(harness.tool_detail(&read)?),
        Request::Jobs(read) => json(harness.jobs(&read)?),
        Request::History(read) => json(harness.history(&read)?),
        Request::TurnOver(read) => json(harness.turn_over(&read)?),
        Request::LogPart(read) => json(harness.log_part(&read)?),
        Request::SessionFiles(session) => json(harness.session_files(&session)?),
        Request::ProjectFiles(project) => json(harness.project_files(&project)?),
        Request::PlaceSession(placed) => json(harness.place_session(&placed)?),
        Request::TakesSession { session, state } => {
            json(harness.takes_session(&session, state.as_ref())?)
        }
        Request::SaidSince(since) => json(harness.said_since(&since)?),
        Request::Peek(session) => json(harness.peek(&session)?),
        Request::FinalText { reference } => json(harness.final_text(&reference)?),
        Request::UserInputSince(watch) => json(harness.user_input_since(&watch)?),
        Request::Usage(session) => json(harness.usage(&session)?),
        Request::Titles { sessions } => json(harness.titles(&sessions)?),
        Request::Account { transcript } => json(harness.account(&transcript)?),
        Request::LiveLimits(live) => json(harness.live_limits(&live)?),
        Request::Composer { screen } => json(harness.composer(&screen)?),
        Request::Blocker { screen } => json(harness.blocker(&screen)?),
        Request::ScreenStatus { screen } => json(harness.screen_status(&screen)?),
        Request::InterruptStep { screen } => json(harness.interrupt_step(&screen)?),
        Request::ClearKey { screen } => json(harness.clear_key(&screen)?),
        Request::Typed { screen, text } => json(harness.typed(&screen, &text)?),
        Request::Standing { screen } => json(harness.standing(&screen)?),
        Request::Holds { screen, text } => json(harness.holds(&screen, &text)?),
        Request::Watch { agents } => json(harness.watch(&agents)?),
        Request::Clients(query) => json(harness.clients(&query)?),
        Request::EndTurn(turn) => json(harness.end_turn(&turn)?),
        Request::Prompt(prompt) => json(harness.prompt(&prompt)?),
        Request::Launch(launch) => json(harness.launch(&launch)?),
        Request::VerifyResume { target } => json(harness.verify_resume(&target)?),
        Request::Resume { target } => json(harness.resume(&target)?),
        Request::LiveCommands { choice } => json(harness.live_commands(&choice)?),
        Request::Models(request) => json(harness.models(&request)?),
        Request::StartDefaults(request) => json(harness.start_defaults(&request)?),
        Request::SignIn(request) => json(harness.sign_in(&request)?),
        Request::CheckProfile { profile } => json(harness.check_profile(&profile)?),
        Request::Prepare { cwd } => json(harness.prepare(&cwd)?),
        Request::Commands(request) => json(harness.commands(&request)?),
        Request::CompleteCommand(request) => json(harness.complete_command(&request)?),
        Request::TalkCommand(request) => json(harness.talk_command(&request)?),
        Request::MasterCommand(request) => json(harness.master_command(&request)?),
        Request::ToolsRegister(request) => json(harness.tools_register(&request)?),
        Request::ToolsReload(request) => json(harness.tools_reload(&request)?),
        Request::ToolsImport(request) => json(harness.tools_import(&request)?),
    }
}

/// A harness in another process: the plugin the worker supervises as pid
/// `pid`, started at `start`, which every connection's peer must be.
/// Connections kept between calls: well inside the plugin's [`IDLE`].
const KEPT: Duration = Duration::from_secs(20);
/// The most connections kept to one harness.
const KEPT_MOST: usize = 4;

#[derive(Debug)]
pub struct Remote {
    path: PathBuf,
    id: ProviderId,
    pid: u32,
    start: String,
    idle: vendetta_protocol_rt::idle::Idle,
}

impl Remote {
    /// Harness `id` serving `path` as process `pid` started at `start`,
    /// once its `hello` says so and speaks this [`CONTRACT`].
    pub fn connect(path: &Path, id: ProviderId, pid: u32, start: String) -> Result<Self> {
        let remote = Self {
            path: path.to_owned(),
            id,
            pid,
            start,
            idle: vendetta_protocol_rt::idle::Idle::new(KEPT_MOST, KEPT),
        };
        let hello: Hello = remote.call(&Request::Hello)?;
        ensure!(
            hello.id == remote.id,
            "{} answers as {}",
            remote.id,
            hello.id
        );
        if hello.contract != CONTRACT {
            return Err(Unavailable(format!(
                "{} speaks contract {}, this worker {CONTRACT}",
                remote.id, hello.contract
            ))
            .into());
        }
        ensure!(
            hello.pid == pid,
            "{} says it is process {}, not {pid}",
            remote.id,
            hello.pid
        );
        Ok(remote)
    }

    pub fn id(&self) -> &ProviderId {
        &self.id
    }

    fn unavailable(&self, why: &str) -> anyhow::Error {
        Unavailable(format!("{} {why}", self.id)).into()
    }

    /// A new connection by `deadline`, served by this harness's process
    /// alone. A kept one stays its: a process's connection outlives no process.
    fn open(&self, deadline: Instant) -> Result<UnixStream> {
        let stream =
            vendetta_protocol_rt::bounded::connect(&self.path, deadline).map_err(|error| {
                // A full backlog: it runs, and took nothing in time.
                self.unavailable(if error.kind() == std::io::ErrorKind::TimedOut {
                    "did not take the call in time"
                } else {
                    "is not running"
                })
            })?;
        let served = vendetta_protocol_rt::process::peer(&stream).is_ok_and(|(pid, uid)| {
            pid == self.pid
                && uid == vendetta_protocol_rt::process::uid()
                && vendetta_protocol_rt::process::process_start(pid) == self.start
        });
        if !served {
            return Err(self.unavailable("is served by another process"));
        }
        Ok(stream)
    }

    fn call<T: DeserializeOwned>(&self, request: &Request) -> Result<T> {
        let limits = request.limits();
        let started = Instant::now();
        let mut line = serde_json::to_vec(request)?;
        ensure!(
            line.len() <= limits.request,
            "invalid: {} takes at most {} bytes",
            request.method(),
            limits.request
        );
        request.check_counts()?;
        line.push(b'\n');
        // Every call ends by its own deadline, on a kept connection too.
        let deadline = started + limits.deadline;
        let send = |stream: &UnixStream| Within::new(stream, deadline).write_all(&line);
        let sent = |result: std::io::Result<()>| {
            result.map_err(|error| {
                self.unavailable(if error.kind() == std::io::ErrorKind::TimedOut {
                    "did not take the call in time"
                } else {
                    "ended before answering"
                })
            })
        };
        let stream = match self.idle.take() {
            // Closed by the plugin since its check (it restarted): nothing was
            // read, so the call goes once more on a connection of its own.
            Some(kept) => match send(&kept) {
                Err(error) if vendetta_protocol_rt::idle::closed_by_peer(&error) => {
                    let stream = self.open(deadline)?;
                    sent(send(&stream))?;
                    stream
                }
                result => sent(result).map(|()| kept)?,
            },
            None => {
                let stream = self.open(deadline)?;
                sent(send(&stream))?;
                stream
            }
        };
        // The harness has a prompt from here on: without its answer, so may the agent.
        let lost = |error: anyhow::Error| match request {
            Request::Prompt(_) => error.context(Uncertain("The agent may have it".into())),
            _ => error,
        };
        // A call that failed or timed out drops its connection: never kept out of step.
        let (answer, whole) = read_answer(Within::new(&stream, deadline), limits.answer)
            .map_err(|why| lost(self.unavailable(why)))?;
        if whole {
            self.idle.give(stream);
        }
        let mut answer: Value = serde_json::from_slice(&answer)
            .context("Invalid harness answer")
            .map_err(lost)?;
        if let Some(error) = answer.get("error").and_then(Value::as_str) {
            return Err(if answer["uncertain"] == true {
                Uncertain(error.to_owned()).into()
            } else {
                anyhow!("{error}")
            });
        }
        serde_json::from_value(answer["ok"].take()).map_err(|error| lost(error.into()))
    }
}

/// One answer line of at most `cap` bytes, read by `within`'s deadline, and
/// whether nothing followed it: only then may the connection carry another call.
fn read_answer(mut within: Within<'_>, cap: usize) -> Result<(Vec<u8>, bool), &'static str> {
    let mut answer = Vec::new();
    let mut chunk = vec![0; 64 * KIB];
    loop {
        let read = match within.read(&mut chunk) {
            Ok(0) => return Err("ended before answering"),
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::TimedOut => {
                return Err("did not answer in time");
            }
            Err(_) => return Err("ended before answering"),
        };
        let part = &chunk[..read];
        if let Some(end) = part.iter().position(|byte| *byte == b'\n') {
            answer.extend_from_slice(&part[..end]);
            return if answer.len() > cap {
                Err("answered past its cap")
            } else {
                Ok((answer, end + 1 == part.len()))
            };
        }
        answer.extend_from_slice(part);
        if answer.len() > cap {
            return Err("answered past its cap");
        }
    }
}

/// Each call of [`Harness`] as the [`Request`] that carries it, answered
/// by `self.call`.
macro_rules! by_requests {
    () => {
        fn hello(&self) -> Result<Hello> {
            self.call(&Request::Hello)
        }
        fn locate(&self, session: &SessionRef) -> Result<Option<Located>> {
            self.call(&Request::Locate(session.clone()))
        }
        fn unsaved(&self, session: &SessionProcess) -> Result<bool> {
            self.call(&Request::Unsaved(session.clone()))
        }
        fn messages(&self, read: &MessagesRead) -> Result<Messages> {
            self.call(&Request::Messages(read.clone()))
        }
        fn prepare_input(&self, read: &MessagesRead) -> Result<Cursor> {
            self.call(&Request::PrepareInput(read.clone()))
        }
        fn progress(&self, read: &ProgressRead) -> Result<Progress> {
            self.call(&Request::Progress(read.clone()))
        }
        fn live(&self, read: &LiveRead) -> Result<Option<crate::live::Answer>> {
            self.call(&Request::Live(read.clone()))
        }
        fn tool_detail(
            &self,
            read: &ToolRead,
        ) -> Result<Option<vendetta_protocol::relayed::ToolDetail>> {
            self.call(&Request::ToolDetail(read.clone()))
        }
        fn jobs(&self, read: &JobsRead) -> Result<JobsTold> {
            self.call(&Request::Jobs(read.clone()))
        }
        fn history(&self, read: &HistoryRead) -> Result<Option<Vec<HistoryEntry>>> {
            self.call(&Request::History(read.clone()))
        }
        fn turn_over(&self, read: &TurnOverRead) -> Result<Option<i64>> {
            self.call(&Request::TurnOver(read.clone()))
        }
        fn log_part(&self, read: &LogRead) -> Result<Option<LogPart>> {
            self.call(&Request::LogPart(read.clone()))
        }
        fn session_files(&self, session: &SessionRef) -> Result<Option<SessionFiles>> {
            self.call(&Request::SessionFiles(session.clone()))
        }
        fn project_files(&self, project: &ProjectRef) -> Result<Option<ProjectFiles>> {
            self.call(&Request::ProjectFiles(project.clone()))
        }
        fn place_session(&self, placed: &SessionPlaced) -> Result<PathBuf> {
            self.call(&Request::PlaceSession(placed.clone()))
        }
        fn takes_session(&self, session: &str, state: Option<&ChatState>) -> Result<()> {
            self.call(&Request::TakesSession {
                session: session.to_owned(),
                state: state.cloned(),
            })
        }
        fn said_since(&self, since: &SaidSince) -> Result<bool> {
            self.call(&Request::SaidSince(since.clone()))
        }
        fn peek(&self, session: &SessionRef) -> Result<Option<Peek>> {
            self.call(&Request::Peek(session.clone()))
        }
        fn final_text(&self, reference: &FinalReference) -> Result<String> {
            self.call(&Request::FinalText {
                reference: reference.clone(),
            })
        }
        fn user_input_since(&self, watch: &InputWatch) -> Result<InputSeen> {
            self.call(&Request::UserInputSince(watch.clone()))
        }
        fn usage(&self, session: &SessionRef) -> Result<Usage> {
            self.call(&Request::Usage(session.clone()))
        }
        fn titles(&self, sessions: &[TitleQuery]) -> Result<Titles> {
            self.call(&Request::Titles {
                sessions: sessions.to_vec(),
            })
        }
        fn watch(&self, agents: &[Watched]) -> Result<()> {
            self.call(&Request::Watch {
                agents: agents.to_vec(),
            })
        }
        fn clients(&self, query: &ClientsQuery) -> Result<Clients> {
            self.call(&Request::Clients(query.clone()))
        }
        fn end_turn(&self, turn: &SharedTurn) -> Result<()> {
            self.call(&Request::EndTurn(turn.clone()))
        }
        fn prompt(&self, prompt: &SharedPrompt) -> Result<Took> {
            self.call(&Request::Prompt(prompt.clone()))
        }
        fn launch(&self, launch: &LaunchRequest) -> Result<Arguments> {
            self.call(&Request::Launch(launch.clone()))
        }
        fn verify_resume(&self, target: &ResumeTarget) -> Result<()> {
            self.call(&Request::VerifyResume {
                target: target.clone(),
            })
        }
        fn resume(&self, target: &ResumeTarget) -> Result<Vec<String>> {
            self.call(&Request::Resume {
                target: target.clone(),
            })
        }
        fn live_commands(&self, choice: &Choice) -> Result<Vec<String>> {
            self.call(&Request::LiveCommands {
                choice: choice.clone(),
            })
        }
        fn models(&self, request: &ModelsRequest) -> Result<Vec<crate::wire::OfferedModel>> {
            self.call(&Request::Models(request.clone()))
        }
        fn start_defaults(
            &self,
            request: &DefaultsRequest,
        ) -> Result<Vec<crate::wire::StartDefault>> {
            self.call(&Request::StartDefaults(request.clone()))
        }
        fn sign_in(&self, request: &ModelsRequest) -> Result<crate::wire::SignIn> {
            self.call(&Request::SignIn(request.clone()))
        }
        fn check_profile(&self, profile: &Profile) -> Result<()> {
            self.call(&Request::CheckProfile {
                profile: profile.clone(),
            })
        }
        fn prepare(&self, cwd: &Path) -> Result<()> {
            self.call(&Request::Prepare {
                cwd: cwd.to_owned(),
            })
        }
        fn account(&self, transcript: &Path) -> Result<Option<PathBuf>> {
            self.call(&Request::Account {
                transcript: transcript.to_owned(),
            })
        }
        fn live_limits(&self, live: &LiveLimits) -> Result<AccountLimits> {
            self.call(&Request::LiveLimits(live.clone()))
        }
        fn composer(&self, screen: &str) -> Result<Option<bool>> {
            self.call(&Request::Composer {
                screen: screen.to_owned(),
            })
        }
        fn blocker(&self, screen: &str) -> Result<Option<crate::native::Blocker>> {
            self.call(&Request::Blocker {
                screen: screen.to_owned(),
            })
        }
        fn screen_status(&self, screen: &str) -> Result<Option<crate::native::ScreenStatus>> {
            self.call(&Request::ScreenStatus {
                screen: screen.to_owned(),
            })
        }
        fn interrupt_step(&self, screen: &str) -> Result<Option<crate::native::InterruptStep>> {
            self.call(&Request::InterruptStep {
                screen: screen.to_owned(),
            })
        }
        fn clear_key(&self, screen: &str) -> Result<Option<String>> {
            self.call(&Request::ClearKey {
                screen: screen.to_owned(),
            })
        }
        fn typed(&self, screen: &str, text: &str) -> Result<Option<crate::native::Typed>> {
            self.call(&Request::Typed {
                screen: screen.to_owned(),
                text: text.to_owned(),
            })
        }
        fn standing(&self, screen: &str) -> Result<Option<String>> {
            self.call(&Request::Standing {
                screen: screen.to_owned(),
            })
        }
        fn holds(&self, screen: &Drawn, text: &str) -> Result<Option<crate::native::Holds>> {
            self.call(&Request::Holds {
                screen: screen.clone(),
                text: text.to_owned(),
            })
        }
        fn commands(&self, request: &CommandsRequest) -> Result<CommandList> {
            self.call(&Request::Commands(request.clone()))
        }
        fn complete_command(&self, request: &CompleteRequest) -> Result<CompleteCommand> {
            self.call(&Request::CompleteCommand(request.clone()))
        }
        fn master_command(&self, request: &MasterRequest) -> Result<MasterCommand> {
            self.call(&Request::MasterCommand(request.clone()))
        }
        fn talk_command(&self, request: &TalkRequest) -> Result<TalkCommand> {
            self.call(&Request::TalkCommand(request.clone()))
        }
        fn tools_reload(&self, request: &ReloadRequest) -> Result<Reloaded> {
            self.call(&Request::ToolsReload(request.clone()))
        }
        fn tools_register(&self, request: &RegisterRequest) -> Result<Registered> {
            self.call(&Request::ToolsRegister(request.clone()))
        }
        fn tools_import(&self, request: &ImportRequest) -> Result<Imported> {
            self.call(&Request::ToolsImport(request.clone()))
        }
    };
}

impl Harness for Remote {
    by_requests!();
}

/// What carries a call to a harness and brings its answer back: the
/// harness's own socket, or the worker's, for a process that is not the
/// worker. Its error is the call's.
pub trait Exchange: Send + Sync {
    fn exchange(&self, request: &Request) -> Result<Value>;
}

/// A harness reached through `E`.
pub struct Through<E>(pub E);

impl<E: Exchange> Through<E> {
    fn call<T: DeserializeOwned>(&self, request: &Request) -> Result<T> {
        Ok(serde_json::from_value(self.0.exchange(request)?)?)
    }
}

impl<E: Exchange> Harness for Through<E> {
    by_requests!();
}

#[cfg(test)]
mod tests;
