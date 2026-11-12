//! Exact-process native question and image IPC (with `integrations/.muxscope/interactive.ts`).

use crate::prompts::Delivery;
use crate::{codex::Agent, mcp_messages::ToolCall, media::Image, providers::commands::Reported};
use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::Engine;
use muxscope_protocol::{
    Answer, MAX_ID_BYTES, MAX_QUESTION_BYTES, Provider, Question, SizeLimit, valid_nonce,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, BufWriter, Read, Write},
    os::unix::{
        fs::{FileTypeExt, MetadataExt},
        net::UnixStream,
    },
    path::{Component, Path, PathBuf},
    time::{Duration, Instant},
};

const MAX_RESPONSE_BYTES: usize = 128 * 1024;
/// A command list is larger than any other reply.
const MAX_COMMANDS_RESPONSE_BYTES: usize = 512 * 1024;
const MAX_REQUEST_BYTES: usize = 24 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Inspection {
    pub question: Option<Question>,
    pub images_supported: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_submit: Option<bool>,
    /// The bridge queues text prompts itself (omp and OpenCode).
    #[serde(default)]
    pub text_supported: bool,
    /// Claude drops the bridge's prompts after Escape in the terminal until
    /// someone types there.
    #[serde(default)]
    pub stopped: bool,
}

// Native plans remain memory-only, including their serializable transport form.
#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TodoSnapshot {
    pub phases: Vec<TodoPhase>,
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TodoPhase {
    pub name: String,
    pub items: Vec<TodoItem>,
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TodoItem {
    pub text: String,
    pub status: TodoStatus,
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TodoStatus {
    Pending,
    InProgress,
    Done,
    Blocked,
    Abandoned,
}

impl TodoSnapshot {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            self.phases.len() <= 256
                && self
                    .phases
                    .iter()
                    .map(|phase| phase.items.len())
                    .sum::<usize>()
                    <= 256,
            "Native todo count exceeds limit"
        );
        serde_json::to_writer(SizeLimit::new(64 * 1024), self)
            .map_err(|_| anyhow!("Native todo payload exceeds limit"))?;
        Ok(())
    }
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Identity {
    provider: String,
    pid: u32,
    process_start: String,
    session_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Response {
    v: u8,
    identity: Identity,
    ok: bool,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    question: Option<Question>,
    images_supported: bool,
    #[serde(default)]
    text_supported: bool,
    #[serde(default)]
    can_submit: Option<bool>,
    #[serde(default)]
    submitted: Option<bool>,
    #[serde(default)]
    rejected: Option<bool>,
    #[serde(default)]
    supported: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_todos")]
    todos: Option<Option<TodoSnapshot>>,
    #[serde(default)]
    commands: Option<Vec<Reported>>,
    #[serde(default)]
    tools: Option<Vec<ToolCall>>,
    #[serde(default)]
    usage: Option<crate::claude_bridge::Usage>,
    #[serde(default)]
    stopped: bool,
    #[serde(default)]
    config: Option<std::path::PathBuf>,
    #[serde(default)]
    approval: Option<crate::claude_bridge::Approval>,
    /// A Claude submission's command id, which names its fate.
    #[serde(default)]
    prompt: Option<String>,
    #[serde(default)]
    delivery: Option<Delivery>,
    /// The fates the Claude Mod reported of the prompts it accepted.
    #[serde(default)]
    deliveries: Option<Vec<Fate>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Fate {
    pub id: String,
    pub state: Delivery,
}

fn deserialize_todos<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<Option<TodoSnapshot>>, D::Error> {
    Option::<TodoSnapshot>::deserialize(deserializer).map(Some)
}

#[derive(Serialize)]
struct Request<'a> {
    v: u8,
    identity: &'a Identity,
    #[serde(flatten)]
    operation: Operation<'a>,
}

#[derive(Serialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Operation<'a> {
    Inspect,
    Todos,
    Tools,
    Usage,
    Commands,
    Submit {
        text: &'a str,
        require_idle: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        naming: Option<&'a crate::claude_bridge::Naming>,
    },
    Answer {
        question_id: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        answers: Option<&'a [Answer]>,
        cancel: bool,
    },
    Image {
        images: &'a [ImagePayload<'a>],
        text: &'a str,
    },
    Text {
        text: &'a str,
    },
    Interrupt,
    Approve {
        approval_id: &'a str,
        allow: bool,
    },
}

#[derive(Serialize)]
struct ImagePayload<'a> {
    mime_type: &'a str,
    data: String,
}

pub(crate) fn directory() -> Result<PathBuf> {
    let state = std::env::var_os("XDG_STATE_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|value| !value.is_empty())
                .map(|home| PathBuf::from(home).join(".local/state"))
        })
        .ok_or_else(|| anyhow!("Native interaction state directory is unavailable"))?;
    ensure!(
        state.is_absolute(),
        "Native interaction state directory must be absolute"
    );
    Ok(state.join("muxscope/interactive"))
}

#[derive(Debug)]
struct Rejected(&'static str);

impl std::fmt::Display for Rejected {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.0)
    }
}

impl std::error::Error for Rejected {}

fn rejection(message: &'static str) -> anyhow::Error {
    anyhow::Error::new(Rejected(message))
}

/// True only when no mutation was attempted, or the matching native peer explicitly
/// rejected it. Missing or malformed receipts after dispatch remain uncertain.
pub(crate) fn rejected(error: &anyhow::Error) -> bool {
    error.is::<Rejected>()
}

pub(crate) fn inspect(agent: &Agent, start: &str) -> Result<Option<Inspection>> {
    if !crate::providers::supports_native_interaction(agent.provider) {
        return Ok(None);
    }
    Client::new(agent, start, directory()?)?.inspect()
}

pub(crate) fn read_todos(agent: &Agent, start: &str) -> Result<(bool, Option<TodoSnapshot>)> {
    if !matches!(agent.provider, Provider::Omp | Provider::Claude) {
        return Ok((false, None));
    }
    let client = Client::new(agent, start, directory()?)?;
    let Some(response) = client.exchange(Operation::Todos)? else {
        return Ok((false, None));
    };
    ensure!(
        response.submitted.is_none() && response.question.is_none(),
        "Unexpected native todo acknowledgement"
    );
    let supported = response
        .supported
        .context("Missing native todo support status")?;
    let todos = response.todos.context("Missing native todo snapshot")?;
    ensure!(
        supported || todos.is_none(),
        "Unsupported native todo payload"
    );
    if let Some(todos) = &todos {
        todos.validate()?;
    }
    Ok((supported, todos))
}

/// The calls a Claude session's subagents have in flight, as shown, or with
/// none open the newest one, done. Read-only.
/// A Claude session's reading of its account's limits and its cost, with the
/// Claude configuration whose account it is; none before the Mod read one.
pub(crate) fn read_usage(
    agent: &Agent,
    start: &str,
) -> Result<Option<(crate::claude_bridge::Usage, Option<std::path::PathBuf>)>> {
    if agent.provider != Provider::Claude {
        return Ok(None);
    }
    let client = Client::new(agent, start, directory()?)?;
    let Some(response) = client.exchange(Operation::Usage)? else {
        return Ok(None);
    };
    ensure!(
        response.submitted.is_none() && response.question.is_none(),
        "Unexpected native usage acknowledgement"
    );
    let Some(usage) = response.usage else {
        return Ok(None);
    };
    ensure!(usage.valid(), "Invalid native usage");
    Ok(Some((usage, response.config)))
}

pub(crate) fn read_tools(agent: &Agent, start: &str) -> Result<Vec<ToolCall>> {
    if agent.provider != Provider::Claude {
        return Ok(Vec::new());
    }
    let client = Client::new(agent, start, directory()?)?;
    let Some(response) = client.exchange(Operation::Tools)? else {
        return Ok(Vec::new());
    };
    ensure!(
        response.submitted.is_none() && response.question.is_none(),
        "Unexpected native tools acknowledgement"
    );
    let tools = response.tools.context("Missing native tools")?;
    ensure!(
        tools.len() <= 4
            && tools.iter().all(|tool| {
                !tool.name.is_empty()
                    && tool.name.len() <= 256
                    && tool
                        .detail
                        .as_ref()
                        .is_none_or(|detail| detail.len() <= 1024)
            }),
        "Invalid native tools"
    );
    Ok(tools)
}

/// The slash commands the running agent reports, `None` when its bridge
/// reports none. Read-only.
pub(crate) fn read_commands(agent: &Agent, start: &str) -> Result<Option<Vec<Reported>>> {
    if !matches!(agent.provider, Provider::Omp | Provider::Claude) {
        return Ok(None);
    }
    Client::new(agent, start, directory()?)?.commands()
}

pub(crate) fn answer(
    agent: &Agent,
    start: &str,
    question_id: &str,
    answers: &[Answer],
    cancel: bool,
) -> Result<()> {
    directory()
        .and_then(|directory| Client::new(agent, start, directory))
        .map_err(|_| rejection("Native answer target is unavailable"))?
        .answer(question_id, answers, cancel)
}

/// Sends text through the agent's native bridge. A Claude submission answers
/// its command id and whether Claude has read it yet.
pub(crate) fn send_text(
    agent: &Agent,
    process_start: &str,
    text: &str,
    require_idle: bool,
    naming: Option<&crate::claude_bridge::Naming>,
) -> Result<Option<(String, Delivery)>> {
    let client = directory()
        .and_then(|directory| Client::new(agent, process_start, directory))
        .map_err(|_| rejection("Native text target is unavailable"))?;
    let preflight = || -> Result<()> {
        ensure!(
            !text.trim().is_empty() && text.len() <= MAX_QUESTION_BYTES,
            "Invalid native text"
        );
        let inspection = client
            .inspect()?
            .context("Native text target is unavailable")?;
        ensure!(
            inspection.question.is_none()
                && match agent.provider {
                    Provider::Claude => inspection.can_submit == Some(true),
                    _ => inspection.text_supported,
                },
            "Native text is not ready"
        );
        Ok(())
    };
    preflight().map_err(|_| rejection("Native text preflight was rejected"))?;
    // Claude's bridge enforces idleness itself; the others queue like Enter,
    // after the caller checked the observed state.
    let operation = if agent.provider == Provider::Claude {
        Operation::Submit {
            text,
            require_idle,
            naming,
        }
    } else {
        Operation::Text { text }
    };
    let response = client
        .exchange(operation)?
        .context("Native text outcome is unknown")?;
    ensure!(
        response.submitted == Some(true),
        "Native text was not acknowledged"
    );
    Ok(response
        .prompt
        .filter(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
        .zip(response.delivery))
}

/// The fates the Claude Mod reported of the prompts it accepted, newest last.
pub(crate) fn deliveries(agent: &Agent, start: &str) -> Result<Vec<(String, Delivery)>> {
    ensure!(
        agent.provider == Provider::Claude,
        "Only Claude reports prompt fates"
    );
    let client = Client::new(agent, start, directory()?)?;
    let response = client
        .exchange(Operation::Inspect)?
        .context("Native inspection is unavailable")?;
    Ok(response
        .deliveries
        .unwrap_or_default()
        .into_iter()
        .map(|fate| (fate.id, fate.state))
        .collect())
}

pub(crate) fn send_image(agent: &Agent, start: &str, images: &[Image], text: &str) -> Result<()> {
    directory()
        .and_then(|directory| Client::new(agent, start, directory))
        .map_err(|_| rejection("Native image target is unavailable"))?
        .send_image(images, text)
}

/// The main loop's permission dialog a Claude agent has open now, which the
/// owner can answer from Muxscope; `None` when there is none to answer.
pub(crate) fn read_approval(
    agent: &Agent,
    start: &str,
) -> Result<Option<crate::claude_bridge::Approval>> {
    if agent.provider != Provider::Claude {
        return Ok(None);
    }
    let client = Client::new(agent, start, directory()?)?;
    let Some(response) = client.exchange(Operation::Inspect)? else {
        return Ok(None);
    };
    if let Some(approval) = &response.approval {
        approval.validate()?;
    }
    Ok(response.approval)
}

/// The owner's answer to that dialog, once: the Mod ends the call it asks
/// about, refused, or, approved, unrun for the agent to make again. Accepted
/// only once the call has ended.
pub(crate) fn approve(agent: &Agent, start: &str, approval_id: &str, allow: bool) -> Result<()> {
    let client = directory()
        .and_then(|directory| Client::new(agent, start, directory))
        .map_err(|_| rejection("Native approval target is unavailable"))?;
    let current = read_approval(agent, start)
        .ok()
        .flatten()
        .filter(|approval| approval.id == approval_id);
    current.ok_or_else(|| rejection("That permission dialog is no longer open"))?;
    let response = client
        .exchange(Operation::Approve { approval_id, allow })?
        .context("Native approval outcome is unknown")?;
    ensure!(
        response.submitted == Some(true),
        "Native approval was not acknowledged"
    );
    Ok(())
}

/// Ends the agent's running turn through its native bridge, as Escape does.
pub(crate) fn interrupt(agent: &Agent, start: &str) -> Result<()> {
    directory()
        .and_then(|directory| Client::new(agent, start, directory))
        .map_err(|_| rejection("Native interrupt target is unavailable"))?
        .interrupt()
}

struct Client {
    identity: Identity,
    directory: PathBuf,
}

impl Client {
    fn new(agent: &Agent, start: &str, directory: PathBuf) -> Result<Self> {
        ensure!(
            crate::providers::supports_native_interaction(agent.provider),
            "Provider does not support native interaction"
        );
        ensure!(
            agent.pid > 0
                && !start.is_empty()
                && start.len() <= 32
                && start.bytes().all(|byte| byte.is_ascii_digit()),
            "Invalid native process identity"
        );
        ensure!(
            !agent.session_id.is_empty() && agent.session_id.len() <= MAX_ID_BYTES,
            "Invalid native session identity"
        );
        ensure!(
            directory.is_absolute()
                && directory.components().all(|component| matches!(
                    component,
                    Component::RootDir | Component::Normal(_)
                )),
            "Invalid native socket directory"
        );
        Ok(Self {
            identity: Identity {
                provider: agent.provider.to_string(),
                pid: agent.pid,
                process_start: start.to_owned(),
                session_id: agent.session_id.clone(),
            },
            directory,
        })
    }

    fn socket_path(&self) -> PathBuf {
        self.directory.join(format!(
            "{}-{}-{}.sock",
            self.identity.provider, self.identity.pid, self.identity.process_start
        ))
    }

    fn current_process(&self) -> Result<()> {
        ensure!(
            crate::codex::process_start(self.identity.pid) == self.identity.process_start,
            "Native process identity is stale"
        );
        Ok(())
    }

    fn inspect(&self) -> Result<Option<Inspection>> {
        let Some(response) = self.exchange(Operation::Inspect)? else {
            return Ok(None);
        };
        ensure!(
            response.submitted != Some(true),
            "Unexpected native inspection acknowledgement"
        );
        Ok(Some(Inspection {
            question: response.question,
            images_supported: response.images_supported,
            can_submit: response.can_submit,
            text_supported: response.text_supported,
            stopped: response.stopped,
        }))
    }

    fn commands(&self) -> Result<Option<Vec<Reported>>> {
        let Some(response) =
            self.exchange_bounded(Operation::Commands, MAX_COMMANDS_RESPONSE_BYTES)?
        else {
            return Ok(None);
        };
        ensure!(
            response.submitted.is_none() && response.question.is_none(),
            "Unexpected native command acknowledgement"
        );
        let supported = response
            .supported
            .context("Missing native command support status")?;
        if !supported {
            ensure!(
                response.commands.is_none(),
                "Unsupported native command payload"
            );
            return Ok(None);
        }
        let commands = response.commands.context("Missing native commands")?;
        Reported::validate(&commands)?;
        Ok(Some(commands))
    }

    fn answer(&self, question_id: &str, answers: &[Answer], cancel: bool) -> Result<()> {
        let preflight = || -> Result<()> {
            ensure!(valid_nonce(question_id), "Invalid native question identity");
            ensure!(
                !cancel || answers.is_empty(),
                "Cancellation cannot include native answers"
            );
            let inspection = self
                .inspect()?
                .ok_or_else(|| anyhow!("Native interaction is unavailable"))?;
            let question = inspection
                .question
                .ok_or_else(|| anyhow!("No native question is pending"))?;
            ensure!(
                question.id == question_id,
                "Native question identity is stale"
            );
            if !cancel {
                question.validate_answers(answers)?;
            }
            Ok(())
        };
        preflight().map_err(|_| rejection("Native answer preflight was rejected"))?;
        let response = self
            .exchange(Operation::Answer {
                question_id,
                answers: if cancel { None } else { Some(answers) },
                cancel,
            })?
            .ok_or_else(|| anyhow!("Native interaction is unavailable"))?;
        ensure!(
            response.submitted == Some(true),
            "Native answer was not acknowledged"
        );
        Ok(())
    }

    fn interrupt(&self) -> Result<()> {
        // Nothing is sent while the bridge is unreachable or a question is open.
        self.inspect()
            .ok()
            .flatten()
            .filter(|inspection| inspection.question.is_none())
            .ok_or_else(|| rejection("Native interrupt preflight was rejected"))?;
        let response = self
            .exchange(Operation::Interrupt)?
            .context("Native interrupt outcome is unknown")?;
        ensure!(
            response.submitted == Some(true),
            "Native interrupt was not acknowledged"
        );
        Ok(())
    }

    fn send_image(&self, images: &[Image], text: &str) -> Result<()> {
        let preflight = || -> Result<()> {
            ensure!(
                (1..=10).contains(&images.len())
                    && images
                        .iter()
                        .map(|image| image.bytes().len())
                        .sum::<usize>()
                        <= 16 * 1024 * 1024,
                "Native image input requires 1–10 images totaling at most 16 MiB"
            );
            ensure!(
                text.len() <= MAX_QUESTION_BYTES,
                "Native image caption exceeds limit"
            );
            let inspection = self
                .inspect()?
                .ok_or_else(|| anyhow!("Native interaction is unavailable"))?;
            ensure!(
                inspection.images_supported && inspection.question.is_none(),
                "Native image input is not ready"
            );
            Ok(())
        };
        preflight().map_err(|_| rejection("Native image input is not ready"))?;
        let payloads: Vec<_> = images
            .iter()
            .map(|image| ImagePayload {
                mime_type: image.mime(),
                data: base64::engine::general_purpose::STANDARD.encode(image.bytes()),
            })
            .collect();
        let response = self
            .exchange(Operation::Image {
                images: &payloads,
                text,
            })?
            .ok_or_else(|| anyhow!("Native interaction is unavailable"))?;
        ensure!(
            response.submitted == Some(true),
            "Native image was not acknowledged"
        );
        Ok(())
    }

    fn exchange(&self, operation: Operation<'_>) -> Result<Option<Response>> {
        self.exchange_bounded(operation, MAX_RESPONSE_BYTES)
    }

    fn exchange_bounded(&self, operation: Operation<'_>, limit: usize) -> Result<Option<Response>> {
        self.current_process()?;
        let path = self.socket_path();
        let Some(before) = secure_socket(&self.directory, &path)? else {
            return Ok(None);
        };
        let deadline = Instant::now() + TIMEOUT;
        let mut stream = connect(&path, deadline)
            .map_err(|_| anyhow!("Cannot connect to native interaction socket"))?;
        verify_peer(&stream, &self.identity, before.uid())?;
        self.current_process()?;
        same_socket(&self.directory, &path, &before)?;
        {
            let writer = DeadlineWriter {
                stream: &mut stream,
                deadline,
                written: 0,
                maximum: MAX_REQUEST_BYTES,
            };
            let mut writer = BufWriter::with_capacity(16 * 1024, writer);
            serde_json::to_writer(
                &mut writer,
                &Request {
                    v: 1,
                    identity: &self.identity,
                    operation,
                },
            )
            .map_err(|_| anyhow!("Cannot write native interaction request"))?;
            writer
                .write_all(b"\n")
                .and_then(|()| writer.flush())
                .map_err(|_| anyhow!("Cannot write native interaction request"))?;
        }
        let body = read_response(&mut stream, deadline, limit)
            .map_err(|_| anyhow!("Cannot read bounded native interaction response"))?;
        self.current_process()?;
        same_socket(&self.directory, &path, &before)?;
        let response: Response = serde_json::from_slice(&body)
            .map_err(|_| anyhow!("Invalid native interaction response"))?;
        ensure!(
            response.v == 1 && response.identity == self.identity,
            "Native response identity does not match"
        );
        if !response.ok {
            ensure!(
                response.submitted != Some(true) && response.question.is_none(),
                "Contradictory native submission receipt"
            );
            if response.rejected == Some(true)
                && matches!(
                    response.error.as_deref(),
                    Some(
                        "stale_identity"
                            | "stale_question"
                            | "invalid_question"
                            | "invalid_answer"
                            | "invalid_request"
                            | "busy"
                            | "idle"
                            | "unsupported"
                            | "unavailable"
                    )
                )
            {
                return Err(rejection(
                    "Native interaction was rejected before submission",
                ));
            }
            bail!("Native interaction outcome is unknown");
        }
        ensure!(
            response.error.is_none() && response.rejected != Some(true),
            "Invalid native submission receipt"
        );
        if let Some(question) = &response.question {
            question.validate()?;
        }
        Ok(Some(response))
    }
}

fn secure_socket(directory: &Path, socket: &Path) -> Result<Option<fs::Metadata>> {
    let owner = muxscope_protocol::process::uid();
    let mut ancestor = PathBuf::new();
    for component in directory.components() {
        ancestor.push(component);
        let metadata = match fs::symlink_metadata(&ancestor) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(anyhow!("Cannot inspect native socket directory")),
        };
        ensure!(
            metadata.is_dir() && !metadata.file_type().is_symlink(),
            "Native socket directory must not contain symlinks"
        );
        if ancestor == directory || directory.parent() == Some(ancestor.as_path()) {
            ensure!(
                metadata.uid() == owner && metadata.mode() & 0o7777 == 0o700,
                "Native socket directory must be owned and mode 0700"
            );
        }
    }
    let metadata = match fs::symlink_metadata(socket) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(anyhow!("Cannot inspect native interaction socket")),
    };
    ensure!(
        metadata.file_type().is_socket()
            && metadata.uid() == owner
            && metadata.mode() & 0o7777 == 0o600,
        "Native socket must be owned and mode 0600"
    );
    Ok(Some(metadata))
}

fn same_socket(directory: &Path, path: &Path, before: &fs::Metadata) -> Result<()> {
    let after = secure_socket(directory, path)?
        .ok_or_else(|| anyhow!("Native interaction socket disappeared"))?;
    ensure!(
        before.dev() == after.dev() && before.ino() == after.ino(),
        "Native interaction socket changed"
    );
    Ok(())
}

// AF_UNIX can block indefinitely when its listener backlog is full. On Linux,
// retry a nonblocking connect under the same deadline as the request and reply.
#[cfg(target_os = "linux")]
pub(crate) fn connect(path: &Path, deadline: Instant) -> io::Result<UnixStream> {
    use std::os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::ffi::OsStrExt,
    };
    #[repr(C)]
    struct Address {
        family: u16,
        path: [u8; 108],
    }
    unsafe extern "C" {
        fn socket(domain: i32, kind: i32, protocol: i32) -> i32;
        #[link_name = "connect"]
        fn socket_connect(fd: i32, address: *const std::ffi::c_void, length: u32) -> i32;
    }
    let bytes = path.as_os_str().as_bytes();
    if bytes.contains(&0) || bytes.len() >= 108 {
        return Err(io::Error::other("Invalid native socket path"));
    }
    let mut address = Address {
        family: 1,
        path: [0; 108],
    };
    address.path[..bytes.len()].copy_from_slice(bytes);
    loop {
        remaining(deadline)?;
        // AF_UNIX | SOCK_STREAM, with atomic CLOEXEC and nonblocking creation.
        let fd = unsafe { socket(1, 1 | 0x800 | 0x80000, 0) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // The newly created descriptor has one owner, including on every error path.
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let connected = unsafe {
            socket_connect(
                fd.as_raw_fd(),
                (&address as *const Address).cast(),
                (2 + bytes.len() + 1) as u32,
            )
        };
        if connected == 0 {
            let stream = UnixStream::from(fd);
            stream.set_nonblocking(false)?;
            return Ok(stream);
        }
        let error = io::Error::last_os_error();
        if !matches!(error.raw_os_error(), Some(4 | 11)) {
            return Err(error);
        }
        drop(fd);
        std::thread::sleep(remaining(deadline)?.min(Duration::from_millis(10)));
    }
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn connect(path: &Path, _: Instant) -> io::Result<UnixStream> {
    UnixStream::connect(path)
}

fn verify_peer(stream: &UnixStream, identity: &Identity, owner: u32) -> Result<()> {
    let (pid, uid) = muxscope_protocol::process::peer(stream)?;
    ensure!(
        (pid == identity.pid && identity.provider != Provider::Claude
            || identity.provider == Provider::Claude
                && crate::claude_bridge::verify_helper(pid, identity.pid, &identity.process_start)
                    .is_ok())
            && uid == owner,
        "Native socket peer identity does not match"
    );
    Ok(())
}

fn remaining(deadline: Instant) -> io::Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|duration| !duration.is_zero())
        .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "Native protocol deadline"))
}

struct DeadlineWriter<'a> {
    stream: &'a mut UnixStream,
    deadline: Instant,
    written: usize,
    maximum: usize,
}
impl Write for DeadlineWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.maximum - self.written {
            return Err(io::Error::other("Native protocol size limit"));
        }
        self.stream
            .set_write_timeout(Some(remaining(self.deadline)?))?;
        let written = self.stream.write(bytes)?;
        self.written += written;
        Ok(written)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn read_response(stream: &mut UnixStream, deadline: Instant, limit: usize) -> io::Result<Vec<u8>> {
    let mut body = Vec::with_capacity(8192);
    let mut chunk = [0; 8192];
    loop {
        // macOS refuses socket options once the peer has closed, as a peer
        // that wrote its whole reply may have; a read then never blocks.
        match stream.set_read_timeout(Some(remaining(deadline)?)) {
            Err(error) if error.kind() == io::ErrorKind::InvalidInput => {}
            result => result?,
        }
        let capacity = chunk.len().min(limit + 1 - body.len());
        let read = match stream.read(&mut chunk[..capacity]) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Incomplete native response",
            ));
        }
        if body.len() + read > limit {
            return Err(io::Error::other("Native response size limit"));
        }
        if let Some(newline) = chunk[..read].iter().position(|byte| *byte == b'\n') {
            if newline != read - 1 {
                return Err(io::Error::other("Multiple native responses"));
            }
            body.extend_from_slice(&chunk[..newline]);
            return Ok(body);
        }
        body.extend_from_slice(&chunk[..read]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codex::State;
    use muxscope_protocol::{MAX_ANSWER_TEXT, Provider};
    use serde_json::{Value, json};
    use std::{
        io::{BufRead, BufReader},
        os::unix::{
            fs::{PermissionsExt, symlink},
            net::UnixListener,
        },
        thread::{self, JoinHandle},
    };

    const NONCE: &str = "0123456789abcdef0123456789abcdef";
    const OTHER_NONCE: &str = "fedcba9876543210fedcba9876543210";

    fn agent() -> Agent {
        Agent {
            provider: Provider::Omp,
            title: String::new(),
            pid: std::process::id(),
            session_id: "native-test-session".into(),
            state: State::Input,
            question_pending: true,
            detail: String::new(),
            updated_ms: 0,
            source: String::new(),
            cwd: String::new(),
        }
    }

    fn question() -> Question {
        serde_json::from_value(json!({
            "id": NONCE,
            "questions": [{"id": "choice", "question": "Pick one", "options": [{"label": "A"}, {"label": "B"}]}]
        })).unwrap()
    }

    fn selection() -> Answer {
        Answer {
            id: "choice".into(),
            selected_options: vec!["A".into()],
            custom_input: None,
            note: None,
        }
    }

    struct Fixture {
        _directory: tempfile::TempDir,
        client: Client,
        listener: UnixListener,
    }

    impl Fixture {
        fn new() -> Self {
            // No process-wide environment mutation: concurrent tests retain their HOME.
            let directory = crate::test_support::tempdir().unwrap();
            fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
            let root = directory.path().join("interactive");
            fs::create_dir(&root).unwrap();
            fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
            let agent = agent();
            let client =
                Client::new(&agent, &crate::codex::process_start(agent.pid), root).unwrap();
            let listener = UnixListener::bind(client.socket_path()).unwrap();
            fs::set_permissions(client.socket_path(), fs::Permissions::from_mode(0o600)).unwrap();
            listener.set_nonblocking(true).unwrap();
            Self {
                _directory: directory,
                client,
                listener,
            }
        }

        fn response(&self, question: Option<Question>, submitted: Option<bool>) -> Value {
            json!({
                "v": 1, "identity": self.client.identity, "ok": true,
                "question": question, "images_supported": true, "submitted": submitted,
            })
        }

        fn serve(&self, responses: Vec<Value>) -> JoinHandle<Vec<Value>> {
            self.serve_bytes(
                responses
                    .into_iter()
                    .map(|response| {
                        let mut bytes = serde_json::to_vec(&response).unwrap();
                        bytes.push(b'\n');
                        bytes
                    })
                    .collect(),
            )
        }

        fn serve_bytes(&self, responses: Vec<Vec<u8>>) -> JoinHandle<Vec<Value>> {
            let listener = self.listener.try_clone().unwrap();
            thread::spawn(move || {
                let mut requests = Vec::new();
                for response in responses {
                    let deadline = Instant::now() + TIMEOUT;
                    let mut stream = loop {
                        match listener.accept() {
                            Ok((stream, _)) => break stream,
                            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                                assert!(
                                    Instant::now() < deadline,
                                    "Expected native request did not arrive"
                                );
                                thread::sleep(Duration::from_millis(1));
                            }
                            Err(_) => panic!("Cannot accept native test request"),
                        }
                    };
                    // macOS hands on the listener's nonblocking mode.
                    stream.set_nonblocking(false).unwrap();
                    stream.set_read_timeout(Some(TIMEOUT)).unwrap();
                    stream.set_write_timeout(Some(TIMEOUT)).unwrap();
                    let mut body = Vec::new();
                    BufReader::new(&mut stream)
                        .read_until(b'\n', &mut body)
                        .unwrap();
                    requests.push(serde_json::from_slice(&body).unwrap());
                    // Oversize/malformed fixtures can be rejected before the write finishes.
                    let _ = stream.write_all(&response);
                }
                requests
            })
        }

        fn no_dispatch(&self) {
            assert!(
                matches!(self.listener.accept(), Err(error) if error.kind() == io::ErrorKind::WouldBlock),
                "Unexpected native operation was dispatched"
            );
        }
    }

    #[test]
    fn enforces_single_multi_custom_and_note_authorization() {
        let mut question = question();
        let mut answer = selection();
        assert!(question.validate_answers(&[answer.clone()]).is_ok());
        answer.selected_options.push("B".into());
        assert!(question.validate_answers(&[answer.clone()]).is_err());
        question.questions[0].multi = true;
        assert!(question.validate_answers(&[answer.clone()]).is_ok());
        answer.selected_options.clear();
        assert!(question.validate_answers(&[answer.clone()]).is_ok());
        answer.note = Some("orphan".into());
        assert!(question.validate_answers(&[answer.clone()]).is_err());
        answer.custom_input = Some("Other".into());
        assert!(question.validate_answers(&[answer.clone()]).is_ok());
        question.questions[0].custom = false;
        assert!(question.validate_answers(&[answer.clone()]).is_err());
        question.questions[0].custom = true;
        answer.custom_input = Some(" \n".into());
        assert!(question.validate_answers(&[answer.clone()]).is_err());
        answer.custom_input = Some("x".repeat(MAX_ANSWER_TEXT));
        assert!(question.validate_answers(&[answer.clone()]).is_ok());
        answer.custom_input.as_mut().unwrap().push('x');
        assert!(question.validate_answers(&[answer]).is_err());
    }

    #[test]
    fn rejects_missing_duplicate_unknown_and_oversized_answers() {
        let mut question = question();
        assert!(question.validate_answers(&[]).is_err());
        let mut second = question.questions[0].clone();
        second.id = "second".into();
        question.questions.push(second);
        assert!(
            question
                .validate_answers(&[selection(), selection()])
                .is_err()
        );
        let mut second = selection();
        second.id = "second".into();
        assert!(
            question
                .validate_answers(&[selection(), second.clone()])
                .is_ok()
        );
        second.selected_options = vec!["unknown".into()];
        assert!(
            question
                .validate_answers(&[selection(), second.clone()])
                .is_err()
        );
        second.selected_options = vec!["A".into(), "A".into()];
        question.questions[1].multi = true;
        assert!(
            question
                .validate_answers(&[selection(), second.clone()])
                .is_err()
        );
        second.selected_options = vec!["A".into()];
        second.note = Some("n".repeat(MAX_ANSWER_TEXT + 1));
        assert!(question.validate_answers(&[selection(), second]).is_err());
    }

    #[test]
    fn rejects_malicious_and_oversized_questions() {
        let original = question();
        let mut bad = original.clone();
        bad.id = "00000000-0000-4000-8000-000000000000".into();
        assert!(bad.validate().is_err());
        let mut bad = original.clone();
        bad.questions.push(bad.questions[0].clone());
        assert!(bad.validate().is_err());
        let mut bad = original.clone();
        bad.questions[0].options[1].label = "A".into();
        assert!(bad.validate().is_err());
        let mut bad = original.clone();
        bad.questions[0].options[0].label = "é".repeat(129);
        assert!(bad.validate().is_err());
        let mut bad = original.clone();
        bad.questions[0].recommended = Some(2);
        assert!(bad.validate().is_err());
        let mut bad = original.clone();
        bad.questions[0].question = "q".repeat(MAX_QUESTION_BYTES / 2);
        bad.questions[0].header = Some("h".repeat(MAX_QUESTION_BYTES / 2));
        assert!(bad.validate().is_err());
        let mut bad = original.clone();
        bad.questions[0]
            .options
            .resize(17, original.questions[0].options[0].clone());
        assert!(bad.validate().is_err());
        let mut bad = original;
        bad.questions.resize(17, bad.questions[0].clone());
        assert!(bad.validate().is_err());
    }

    #[test]
    fn inspects_owned_socket_without_emitting_mutations() {
        let fixture = Fixture::new();
        let server = fixture.serve(vec![fixture.response(Some(question()), None)]);
        let inspection = fixture.client.inspect().unwrap().unwrap();
        assert_eq!(inspection.question.unwrap().id, NONCE);
        assert!(inspection.images_supported);
        let requests = server.join().unwrap();
        assert_eq!(requests[0]["op"], "inspect");
        fixture.no_dispatch();
    }

    #[test]
    fn reads_a_whole_reply_whose_peer_already_closed() {
        let (mut reader, mut writer) = UnixStream::pair().unwrap();
        // Written whole and closed before the reader starts; it fits the
        // socket's buffer on macOS too.
        let mut reply = vec![b'x'; 4096];
        reply.push(b'\n');
        writer.write_all(&reply).unwrap();
        drop(writer);
        let body = read_response(&mut reader, Instant::now() + TIMEOUT, 64 * 1024).unwrap();
        assert_eq!(body.len(), 4096);
    }

    #[test]
    fn reads_bounded_native_commands_without_emitting_mutations() {
        let fixture = Fixture::new();
        let mut listed = fixture.response(None, None);
        listed["supported"] = json!(true);
        // Longer than any other reply, within the command list's own bound.
        listed["commands"] = json!((0..500)
            .map(|index| json!({"name": format!("skill:c{index}"), "description": "d".repeat(240), "source": "skill"}))
            .collect::<Vec<_>>());
        let mut unsupported = fixture.response(None, None);
        unsupported["supported"] = json!(false);
        unsupported["commands"] = Value::Null;
        let mut contradictory = unsupported.clone();
        contradictory["commands"] = json!([]);
        let mut invalid = listed.clone();
        invalid["commands"] = json!([{"name":"two words","source":"skill"}]);
        let mut missing = listed.clone();
        missing["commands"] = Value::Null;
        let server = fixture.serve(vec![listed, unsupported, contradictory, invalid, missing]);
        let commands = fixture.client.commands().unwrap().unwrap();
        assert_eq!(commands.len(), 500);
        assert_eq!(commands[0].name, "skill:c0");
        assert!(fixture.client.commands().unwrap().is_none());
        for _ in 0..3 {
            assert!(fixture.client.commands().is_err());
        }
        let requests = server.join().unwrap();
        assert!(
            requests
                .iter()
                .all(|request| request["op"] == "commands"
                    && request.as_object().unwrap().len() == 3)
        );
        fixture.no_dispatch();
    }

    #[test]
    fn rejects_stale_nonce_and_unauthorized_answer_without_dispatch() {
        for (nonce, answer) in [
            (OTHER_NONCE, selection()),
            (
                NONCE,
                Answer {
                    selected_options: vec!["not offered".into()],
                    ..selection()
                },
            ),
        ] {
            let fixture = Fixture::new();
            let server = fixture.serve(vec![fixture.response(Some(question()), None)]);
            let error = fixture
                .client
                .answer(nonce, &[answer], false)
                .err()
                .unwrap();
            assert!(rejected(&error));
            let requests = server.join().unwrap();
            assert_eq!(requests[0]["op"], "inspect");
            fixture.no_dispatch();
        }
    }

    #[test]
    fn rejects_foreign_and_rejected_responses_without_leaking_payloads() {
        for field in ["provider", "pid", "process_start", "session_id", "error"] {
            let fixture = Fixture::new();
            let mut response = fixture.response(Some(question()), None);
            if field == "error" {
                response["ok"] = json!(false);
                response["error"] = json!("private-payload-marker");
            } else {
                response["identity"][field] = if field == "pid" {
                    json!(1)
                } else {
                    json!("private-payload-marker")
                };
            }
            let server = fixture.serve(vec![response]);
            let error = fixture
                .client
                .answer(NONCE, &[selection()], false)
                .err()
                .unwrap();
            assert!(!format!("{error:#}").contains("private-payload-marker"));
            server.join().unwrap();
            fixture.no_dispatch();
        }
    }

    #[test]
    fn requires_acknowledgement_for_answer_and_cancellation() {
        for cancel in [false, true] {
            for acknowledged in [None, Some(false), Some(true)] {
                let fixture = Fixture::new();
                let server = fixture.serve(vec![
                    fixture.response(Some(question()), None),
                    fixture.response(None, acknowledged),
                ]);
                let answers = if cancel {
                    Vec::new()
                } else {
                    vec![selection()]
                };
                let result = fixture.client.answer(NONCE, &answers, cancel);
                assert_eq!(result.is_ok(), acknowledged == Some(true));
                if let Err(error) = result {
                    assert!(!rejected(&error));
                }
                let requests = server.join().unwrap();
                assert_eq!(requests[1]["op"], "answer");
                assert_eq!(requests[1]["question_id"], NONCE);
                assert_eq!(requests[1]["cancel"], cancel);
                assert_eq!(requests[1].get("answers").is_none(), cancel);
            }
        }
    }

    #[test]
    fn distinguishes_native_rejection_from_uncertain_mutation_receipts() {
        for receipt in [
            "rejected",
            "unmarked",
            "not_rejected",
            "internal",
            "unknown_code",
            "no_error",
            "contradictory",
            "question",
            "success",
            "foreign",
            "malformed",
            "missing",
        ] {
            let fixture = Fixture::new();
            let inspection = fixture.response(Some(question()), None);
            let mut response = fixture.response(None, None);
            response["ok"] = json!(false);
            response["error"] = json!("stale_question");
            if receipt != "unmarked" {
                response["rejected"] = json!(receipt != "not_rejected");
            }
            if receipt == "internal" {
                response["error"] = json!("internal");
            }
            if receipt == "unknown_code" {
                response["error"] = json!("private-payload-marker");
            }
            if receipt == "no_error" {
                response.as_object_mut().unwrap().remove("error");
            }
            if receipt == "question" {
                response["question"] = serde_json::to_value(question()).unwrap();
            }
            if receipt == "success" {
                response["ok"] = json!(true);
                response.as_object_mut().unwrap().remove("error");
            }
            if receipt == "contradictory" {
                response["submitted"] = json!(true);
            }
            if receipt == "foreign" {
                response["identity"]["session_id"] = json!("another-session");
            }
            let mut first = serde_json::to_vec(&inspection).unwrap();
            first.push(b'\n');
            let mut second = match receipt {
                "malformed" => b"{bad-json}".to_vec(),
                "missing" => Vec::new(),
                _ => serde_json::to_vec(&response).unwrap(),
            };
            if receipt != "missing" {
                second.push(b'\n');
            }
            let server = fixture.serve_bytes(vec![first, second]);
            let error = fixture
                .client
                .answer(NONCE, &[selection()], false)
                .err()
                .unwrap();
            assert_eq!(rejected(&error), receipt == "rejected");
            let requests = server.join().unwrap();
            assert_eq!(requests[1]["op"], "answer");
        }
    }

    #[test]
    fn classifies_missing_question_and_invalid_cancel_as_preflight_rejections() {
        let fixture = Fixture::new();
        let server = fixture.serve(vec![fixture.response(None, None)]);
        let error = fixture
            .client
            .answer(NONCE, &[selection()], false)
            .err()
            .unwrap();
        assert!(rejected(&error));
        server.join().unwrap();
        fixture.no_dispatch();
        let error = fixture
            .client
            .answer(NONCE, &[selection()], true)
            .err()
            .unwrap();
        assert!(rejected(&error));
        fixture.no_dispatch();
    }

    #[test]
    fn rejects_malformed_and_unbounded_inspection_before_any_answer() {
        for bytes in [b"{not-json}\n".to_vec(), vec![b'x'; MAX_RESPONSE_BYTES + 1]] {
            let fixture = Fixture::new();
            let server = fixture.serve_bytes(vec![bytes]);
            assert!(fixture.client.answer(NONCE, &[selection()], false).is_err());
            server.join().unwrap();
            fixture.no_dispatch();
        }
        let fixture = Fixture::new();
        let mut question = question();
        question.questions[0].question = "q".repeat(MAX_QUESTION_BYTES);
        let server = fixture.serve(vec![fixture.response(Some(question), None)]);
        assert!(fixture.client.answer(NONCE, &[selection()], false).is_err());
        server.join().unwrap();
        fixture.no_dispatch();
    }

    #[test]
    fn rejects_insecure_paths_and_stale_processes_before_connecting() {
        let fixture = Fixture::new();
        fs::set_permissions(
            fixture.client.socket_path(),
            fs::Permissions::from_mode(0o660),
        )
        .unwrap();
        assert!(fixture.client.inspect().is_err());
        fixture.no_dispatch();
        fs::set_permissions(
            fixture.client.socket_path(),
            fs::Permissions::from_mode(0o600),
        )
        .unwrap();
        fs::set_permissions(&fixture.client.directory, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(fixture.client.inspect().is_err());
        fixture.no_dispatch();
        fs::set_permissions(&fixture.client.directory, fs::Permissions::from_mode(0o700)).unwrap();
        let mut stale = Client::new(&agent(), "0", fixture.client.directory.clone()).unwrap();
        assert!(stale.inspect().is_err());
        stale.identity.process_start = fixture.client.identity.process_start.clone();
        stale.identity.pid = 0;
        assert!(stale.inspect().is_err());
        fixture.no_dispatch();
        assert!(Client::new(&agent(), "../escape", fixture.client.directory.clone()).is_err());
    }

    #[test]
    fn distinguishes_absent_socket_from_symlink_or_regular_file() {
        let fixture = Fixture::new();
        let path = fixture.client.socket_path();
        fs::remove_file(&path).unwrap();
        assert!(fixture.client.inspect().unwrap().is_none());
        fs::write(&path, b"not a socket").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(fixture.client.inspect().is_err());
        fs::remove_file(&path).unwrap();
        symlink(fixture.client.directory.join("missing"), &path).unwrap();
        assert!(fixture.client.inspect().is_err());
        fs::remove_file(&path).unwrap();
        let real_directory = fixture.client.directory.with_extension("real");
        fs::rename(&fixture.client.directory, &real_directory).unwrap();
        symlink(&real_directory, &fixture.client.directory).unwrap();
        assert!(fixture.client.inspect().is_err());
        let mut unsupported = agent();
        unsupported.provider = Provider::Gemini;
        assert!(inspect(&unsupported, "invalid").unwrap().is_none());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn verifies_kernel_peer_pid_and_owner() {
        let fixture = Fixture::new();
        let (stream, _other) = UnixStream::pair().unwrap();
        let owner = muxscope_protocol::process::uid();
        assert!(verify_peer(&stream, &fixture.client.identity, owner).is_ok());
        assert!(verify_peer(&stream, &fixture.client.identity, owner.wrapping_add(1)).is_err());
        let mut identity = fixture.client.identity;
        identity.pid = identity.pid.wrapping_add(1);
        assert!(verify_peer(&stream, &identity, owner).is_err());
    }

    #[test]
    fn read_deadline_bounds_slow_partial_response() {
        let (mut reader, mut writer) = UnixStream::pair().unwrap();
        let deadline = Instant::now() + Duration::from_millis(30);
        let sender = thread::spawn(move || {
            for _ in 0..20 {
                if writer.write_all(b" ").is_err() {
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
        });
        let error = read_response(&mut reader, deadline, MAX_RESPONSE_BYTES)
            .err()
            .unwrap();
        assert!(matches!(
            error.kind(),
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
        ));
        drop(reader);
        sender.join().unwrap();
    }

    fn image() -> Image {
        Image::from_bytes(base64::engine::general_purpose::STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=").unwrap()).unwrap()
    }

    #[test]
    fn delivers_image_batches_and_caption_with_one_native_acknowledgement() {
        for count in [1, 2, 10] {
            let fixture = Fixture::new();
            let server = fixture.serve(vec![
                fixture.response(None, None),
                fixture.response(None, Some(true)),
            ]);
            let images: Vec<_> = (0..count)
                .map(|index| {
                    let mut bytes = image().bytes().to_vec();
                    bytes.push(index);
                    Image::from_bytes(bytes).unwrap()
                })
                .collect();
            fixture
                .client
                .send_image(&images, "Caption with \"quotes\"\nand Unicode é")
                .unwrap();
            let requests = server.join().unwrap();
            assert_eq!(requests.len(), 2);
            assert_eq!(requests[1]["op"], "image");
            assert!(requests[1].get("image").is_none());
            let submitted = requests[1]["images"].as_array().unwrap();
            assert_eq!(submitted.len(), images.len());
            for (payload, image) in submitted.iter().zip(&images) {
                assert_eq!(payload["mime_type"], image.mime());
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(payload["data"].as_str().unwrap())
                    .unwrap();
                assert_eq!(bytes, image.bytes());
            }
            assert_eq!(
                requests[1]["text"],
                "Caption with \"quotes\"\nand Unicode é"
            );
        }
    }

    #[test]
    fn interrupts_with_one_acknowledgement_and_never_over_a_question() {
        let fixture = Fixture::new();
        let server = fixture.serve(vec![
            fixture.response(None, None),
            fixture.response(None, Some(true)),
        ]);
        fixture.client.interrupt().unwrap();
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[1]["op"], "interrupt");
        assert_eq!(requests[1].as_object().unwrap().len(), 3);

        let fixture = Fixture::new();
        let server = fixture.serve(vec![fixture.response(Some(question()), None)]);
        let error = fixture.client.interrupt().unwrap_err();
        assert!(rejected(&error));
        assert_eq!(
            server.join().unwrap().len(),
            1,
            "nothing sent over a question"
        );

        let fixture = Fixture::new();
        let mut idle = fixture.response(None, None);
        idle["ok"] = json!(false);
        idle["rejected"] = json!(true);
        idle["error"] = json!("idle");
        let server = fixture.serve(vec![fixture.response(None, None), idle]);
        assert!(rejected(&fixture.client.interrupt().unwrap_err()));
        server.join().unwrap();

        let fixture = Fixture::new();
        let server = fixture.serve(vec![
            fixture.response(None, None),
            fixture.response(None, None),
        ]);
        let error = fixture.client.interrupt().unwrap_err();
        assert!(
            !rejected(&error),
            "an unacknowledged interrupt is uncertain"
        );
        server.join().unwrap();
    }

    #[test]
    fn rejects_invalid_image_batches_and_captions_before_dispatch() {
        let fixture = Fixture::new();
        let mut maximum = image().bytes().to_vec();
        maximum.resize(8 * 1024 * 1024, 0);
        for images in [
            vec![],
            (0..11).map(|_| image()).collect(),
            vec![
                Image::from_bytes(maximum.clone()).unwrap(),
                Image::from_bytes(maximum).unwrap(),
                image(),
            ],
        ] {
            assert!(rejected(
                &fixture.client.send_image(&images, "").unwrap_err()
            ));
        }
        assert!(rejected(
            &fixture
                .client
                .send_image(&[image()], &"x".repeat(64 * 1024 + 1))
                .unwrap_err()
        ));
        fixture.no_dispatch();
    }

    #[test]
    fn refuses_images_while_question_pending_or_capability_unavailable() {
        for pending in [true, false] {
            let fixture = Fixture::new();
            let mut response =
                fixture.response(if pending { Some(question()) } else { None }, None);
            response["images_supported"] = json!(pending);
            let server = fixture.serve(vec![response]);
            assert!(fixture.client.send_image(&[image()], "").is_err());
            server.join().unwrap();
            fixture.no_dispatch();
        }
        let fixture = Fixture::new();
        let server = fixture.serve(vec![
            fixture.response(None, None),
            fixture.response(None, None),
        ]);
        assert!(fixture.client.send_image(&[image(), image()], "").is_err());
        server.join().unwrap();
    }
}

#[cfg(test)]
mod todo_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn native_todos_enforce_complete_count_and_payload_boundaries() {
        let mut snapshot = TodoSnapshot {
            phases: vec![TodoPhase {
                name: String::new(),
                items: vec![
                    TodoItem {
                        text: String::new(),
                        status: TodoStatus::Pending
                    };
                    256
                ],
            }],
        };
        assert!(snapshot.validate().is_ok());
        snapshot.phases[0].items.push(TodoItem {
            text: "overflow".into(),
            status: TodoStatus::Blocked,
        });
        assert!(snapshot.validate().is_err());
        snapshot.phases[0].items.truncate(1);
        let overhead = serde_json::to_vec(&snapshot).unwrap().len();
        snapshot.phases[0].items[0].text = "x".repeat(64 * 1024 - overhead);
        assert!(snapshot.validate().is_ok());
        snapshot.phases[0].items[0].text.push('x');
        assert!(snapshot.validate().is_err());
        assert!(
            serde_json::from_value::<TodoSnapshot>(json!({
                "phases":[{"name":"phase","items":[{"text":"task","status":"completed"}]}]
            }))
            .is_err()
        );
    }

    #[test]
    fn native_todos_distinguish_missing_snapshot_from_explicit_clear() {
        let mut receipt = json!({
            "v":1,"identity":{"provider":"omp","pid":1,"process_start":"1","session_id":"session"},
            "ok":true,"images_supported":false,"supported":true
        });
        let missing: Response = serde_json::from_value(receipt.clone()).unwrap();
        assert!(missing.todos.is_none());
        receipt["todos"] = serde_json::Value::Null;
        let cleared: Response = serde_json::from_value(receipt.clone()).unwrap();
        assert!(matches!(cleared.todos, Some(None)));
        receipt["todos"] =
            json!({"phases":[{"name":"phase","items":[{"text":"task","status":"abandoned"}]}]});
        let populated: Response = serde_json::from_value(receipt).unwrap();
        assert!(matches!(
            populated.todos.unwrap().unwrap().phases[0].items[0].status,
            TodoStatus::Abandoned
        ));
    }
}
