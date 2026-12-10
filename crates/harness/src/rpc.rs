//! A harness as its own process: it serves [`Harness`] on a private socket,
//! one JSON line per request and per answer, and the worker reaches it by a
//! [`Remote`]. Each side checks the other by its kernel credentials; every
//! call has a size cap each way and a deadline, and nothing retries.

use crate::{CONTRACT, Harness, wire::*};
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
use vendetta_protocol::{FinalReference, Profile, ProviderId};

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
    Messages(MessagesRead),
    PrepareInput(MessagesRead),
    Progress(ProgressRead),
    History(HistoryRead),
    Peek(SessionRef),
    FinalText { reference: FinalReference },
    UserInputSince(InputWatch),
    Usage(SessionRef),
    Titles { sessions: Vec<TitleQuery> },
    Account { transcript: PathBuf },
    LiveLimits(LiveLimits),
    Composer { screen: String },
    Blocker { screen: String },
    ScreenIdle { screen: String },
    Watch { agents: Vec<Watched> },
    Launch(LaunchRequest),
    VerifyResume { target: ResumeTarget },
    Resume { target: ResumeTarget },
    LiveCommands { choice: Choice },
    Models { environment: Vec<String> },
    CheckProfile { profile: Profile },
    Prepare { cwd: PathBuf },
    Commands(CommandsRequest),
    CompleteCommand(CompleteRequest),
    TalkCommand(TalkRequest),
    MasterCommand(MasterRequest),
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
            Self::Messages(_) => "messages",
            Self::PrepareInput(_) => "prepare_input",
            Self::Progress(_) => "progress",
            Self::History(_) => "history",
            Self::Peek(_) => "peek",
            Self::FinalText { .. } => "final_text",
            Self::UserInputSince(_) => "user_input_since",
            Self::Usage(_) => "usage",
            Self::Titles { .. } => "titles",
            Self::Account { .. } => "account",
            Self::LiveLimits(_) => "live_limits",
            Self::Composer { .. } => "composer",
            Self::Blocker { .. } => "blocker",
            Self::ScreenIdle { .. } => "screen_idle",
            Self::Watch { .. } => "watch",
            Self::Launch(_) => "launch",
            Self::VerifyResume { .. } => "verify_resume",
            Self::Resume { .. } => "resume",
            Self::LiveCommands { .. } => "live_commands",
            Self::Models { .. } => "models",
            Self::CheckProfile { .. } => "check_profile",
            Self::Prepare { .. } => "prepare",
            Self::Commands(_) => "commands",
            Self::CompleteCommand(_) => "complete_command",
            Self::TalkCommand(_) => "talk_command",
            Self::MasterCommand(_) => "master_command",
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
            Self::Messages(_) | Self::Progress(_) => {
                limits(64 * KIB, vendetta_protocol::MAX_FRAME, 10)
            }
            Self::PrepareInput(_) => limits(64 * KIB, 64 * KIB, 2),
            Self::History(_) => limits(64 * KIB, MIB, 5),
            Self::FinalText { .. } => limits(16 * KIB, MIB + 128 * KIB, 2),
            Self::UserInputSince(_) => limits(8 * KIB, 64, 2),
            Self::Usage(_) => limits(8 * KIB, 256 * KIB, 5),
            Self::Titles { .. } => limits(MIB, MIB, 2),
            Self::Account { .. } => limits(8 * KIB, 8 * KIB, 2),
            Self::LiveLimits(_) => limits(256 * KIB, 64 * KIB, 2),
            Self::Composer { .. } => limits(256 * KIB, 64, 2),
            Self::Blocker { .. } => limits(256 * KIB, 16 * KIB, 2),
            Self::ScreenIdle { .. } => limits(256 * KIB, KIB, 2),
            Self::Watch { .. } => limits(256 * KIB, 64, 2),
            Self::Launch(_)
            | Self::VerifyResume { .. }
            | Self::Resume { .. }
            | Self::LiveCommands { .. }
            | Self::Models { .. }
            | Self::CheckProfile { .. }
            | Self::Prepare { .. } => limits(64 * KIB, 256 * KIB, 5),
            Self::Commands(_) => limits(256 * KIB, 512 * KIB, 2),
            // A prompt of a reply at most narration reads, sent back as stdin.
            Self::CompleteCommand(_) => limits(256 * KIB, 512 * KIB, 2),
            // The model process's instructions, which go in its argv.
            Self::TalkCommand(_) => limits(64 * KIB, 128 * KIB, 2),
            // Writing its launcher first, if it changed.
            Self::MasterCommand(_) => limits(64 * KIB, 64 * KIB, 5),
        }
    }

    /// Refuses a request with more entries than its call takes.
    fn check_counts(&self) -> Result<()> {
        let (count, max, what) = match self {
            Self::Titles { sessions } => (sessions.len(), MAX_TITLES, "titles"),
            Self::Watch { agents } => (agents.len(), MAX_WATCHED, "watched agents"),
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
        None => vendetta_protocol::socket_path()?,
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
                let trusted = vendetta_protocol::process::peer(&stream).is_ok_and(|(pid, uid)| {
                    pid == client && uid == vendetta_protocol::process::uid()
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
            Err(error) => write_line(
                &mut writer,
                &serde_json::json!({ "error": format!("{error:#}") }),
            )?,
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
    let call =
        vendetta_protocol::Heartbeat::new(format!("harness call {}", request.method()), CALL_LIMIT);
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
        Request::Messages(read) => json(harness.messages(&read)?),
        Request::PrepareInput(read) => json(harness.prepare_input(&read)?),
        Request::Progress(read) => json(harness.progress(&read)?),
        Request::History(read) => json(harness.history(&read)?),
        Request::Peek(session) => json(harness.peek(&session)?),
        Request::FinalText { reference } => json(harness.final_text(&reference)?),
        Request::UserInputSince(watch) => json(harness.user_input_since(&watch)?),
        Request::Usage(session) => json(harness.usage(&session)?),
        Request::Titles { sessions } => json(harness.titles(&sessions)?),
        Request::Account { transcript } => json(harness.account(&transcript)?),
        Request::LiveLimits(live) => json(harness.live_limits(&live)?),
        Request::Composer { screen } => json(harness.composer(&screen)?),
        Request::Blocker { screen } => json(harness.blocker(&screen)?),
        Request::ScreenIdle { screen } => json(harness.screen_idle(&screen)?),
        Request::Watch { agents } => json(harness.watch(&agents)?),
        Request::Launch(launch) => json(harness.launch(&launch)?),
        Request::VerifyResume { target } => json(harness.verify_resume(&target)?),
        Request::Resume { target } => json(harness.resume(&target)?),
        Request::LiveCommands { choice } => json(harness.live_commands(&choice)?),
        Request::Models { environment } => json(harness.models(&environment)?),
        Request::CheckProfile { profile } => json(harness.check_profile(&profile)?),
        Request::Prepare { cwd } => json(harness.prepare(&cwd)?),
        Request::Commands(request) => json(harness.commands(&request)?),
        Request::CompleteCommand(request) => json(harness.complete_command(&request)?),
        Request::TalkCommand(request) => json(harness.talk_command(&request)?),
        Request::MasterCommand(request) => json(harness.master_command(&request)?),
    }
}

/// A harness in another process: the plugin the worker supervises as pid
/// `pid`, started at `start`, which every connection's peer must be.
#[derive(Debug)]
pub struct Remote {
    path: PathBuf,
    id: ProviderId,
    pid: u32,
    start: String,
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
        let stream =
            UnixStream::connect(&self.path).map_err(|_| self.unavailable("is not running"))?;
        let served = vendetta_protocol::process::peer(&stream).is_ok_and(|(pid, uid)| {
            pid == self.pid
                && uid == vendetta_protocol::process::uid()
                && vendetta_protocol::process::process_start(pid) == self.start
        });
        if !served {
            return Err(self.unavailable("is served by another process"));
        }
        stream.set_write_timeout(Some(limits.deadline))?;
        (&stream)
            .write_all(&line)
            .map_err(|_| self.unavailable("ended before answering"))?;
        let answer = read_answer(&stream, limits.answer, started + limits.deadline)
            .map_err(|why| self.unavailable(why))?;
        let mut answer: Value =
            serde_json::from_slice(&answer).context("Invalid harness answer")?;
        if let Some(error) = answer.get("error").and_then(Value::as_str) {
            return Err(anyhow!("{error}"));
        }
        Ok(serde_json::from_value(answer["ok"].take())?)
    }
}

/// One answer line of at most `cap` bytes, read by `deadline`.
fn read_answer(
    mut stream: &UnixStream,
    cap: usize,
    deadline: Instant,
) -> Result<Vec<u8>, &'static str> {
    let mut answer = Vec::new();
    let mut chunk = vec![0; 64 * KIB];
    loop {
        let left = deadline
            .checked_duration_since(Instant::now())
            .filter(|left| !left.is_zero())
            .ok_or("did not answer in time")?;
        // macOS refuses a timeout once the peer has closed (EINVAL); what it wrote is
        // still there to read, and a read of a closed peer never blocks.
        let _ = stream.set_read_timeout(Some(left));
        let read = match stream.read(&mut chunk) {
            Ok(0) => return Err("ended before answering"),
            Ok(read) => read,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                return Err("did not answer in time");
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err("ended before answering"),
        };
        let part = &chunk[..read];
        if let Some(end) = part.iter().position(|byte| *byte == b'\n') {
            answer.extend_from_slice(&part[..end]);
            return if answer.len() > cap {
                Err("answered past its cap")
            } else {
                Ok(answer)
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
        fn messages(&self, read: &MessagesRead) -> Result<Messages> {
            self.call(&Request::Messages(read.clone()))
        }
        fn prepare_input(&self, read: &MessagesRead) -> Result<Cursor> {
            self.call(&Request::PrepareInput(read.clone()))
        }
        fn progress(&self, read: &ProgressRead) -> Result<Progress> {
            self.call(&Request::Progress(read.clone()))
        }
        fn history(&self, read: &HistoryRead) -> Result<Option<Vec<HistoryEntry>>> {
            self.call(&Request::History(read.clone()))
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
        fn models(&self, environment: &[String]) -> Result<Vec<crate::wire::OfferedModel>> {
            self.call(&Request::Models {
                environment: environment.to_vec(),
            })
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
        fn screen_idle(&self, screen: &str) -> Result<Option<String>> {
            self.call(&Request::ScreenIdle {
                screen: screen.to_owned(),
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
