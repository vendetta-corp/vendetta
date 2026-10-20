use crate::{codex::Agent, media::Image};
use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::Engine;
use muxscope_protocol::Provider;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    io::{self, BufWriter, Read, Write},
    os::unix::{
        fs::{FileTypeExt, MetadataExt},
        net::UnixStream,
    },
    path::{Component, Path, PathBuf},
    time::{Duration, Instant},
};

const MAX_QUESTION_BYTES: usize = 64 * 1024;
const MAX_RESPONSE_BYTES: usize = 128 * 1024;
const MAX_REQUEST_BYTES: usize = 24 * 1024 * 1024;
const MAX_ANSWER_TEXT: usize = 16 * 1024;
const MAX_ID_BYTES: usize = 4096;
const TIMEOUT: Duration = Duration::from_secs(3);

// These types intentionally do not implement Debug: dialogs and replies are private.
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Question {
    pub id: String,
    pub questions: Vec<QuestionItem>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct QuestionItem {
    pub id: String,
    pub question: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    pub options: Vec<QuestionOption>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub multi: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended: Option<usize>,
    #[serde(default = "is_true", skip_serializing_if = "is_true_value")]
    pub custom: bool,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct QuestionOption {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Answer {
    pub id: String,
    pub selected_options: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_input: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Inspection {
    pub question: Option<Question>,
    pub images_supported: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_submit: Option<bool>,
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
        serde_json::to_writer(
            SizeLimit {
                written: 0,
                maximum: 64 * 1024,
            },
            self,
        )
        .map_err(|_| anyhow!("Native todo payload exceeds limit"))?;
        Ok(())
    }
}

fn is_false(value: &bool) -> bool {
    !value
}
fn is_true() -> bool {
    true
}
fn is_true_value(value: &bool) -> bool {
    *value
}

fn valid_nonce(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

impl Question {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(valid_nonce(&self.id), "Invalid native question identity");
        ensure!(
            (1..=16).contains(&self.questions.len()),
            "Invalid native question count"
        );
        let mut ids = HashSet::with_capacity(self.questions.len());
        for item in &self.questions {
            ensure!(
                !item.id.is_empty() && item.id.len() <= MAX_ID_BYTES && ids.insert(&item.id),
                "Invalid native question item identity"
            );
            ensure!(
                item.question.len() <= MAX_QUESTION_BYTES
                    && item
                        .header
                        .as_ref()
                        .is_none_or(|s| s.len() <= MAX_QUESTION_BYTES),
                "Native question text exceeds limit"
            );
            ensure!(
                item.options.len() <= 16,
                "Native question has too many options"
            );
            ensure!(
                item.recommended
                    .is_none_or(|index| index < item.options.len()),
                "Invalid native recommended option"
            );
            ensure!(
                item.custom || !item.options.is_empty() || item.multi,
                "Native question has no available answer"
            );
            let mut labels = HashSet::with_capacity(item.options.len());
            for option in &item.options {
                ensure!(
                    !option.label.is_empty()
                        && option.label.chars().count() <= 128
                        && labels.insert(&option.label),
                    "Invalid native question option"
                );
                ensure!(
                    option
                        .description
                        .as_ref()
                        .is_none_or(|s| s.len() <= MAX_QUESTION_BYTES)
                        && option
                            .preview
                            .as_ref()
                            .is_none_or(|s| s.len() <= MAX_QUESTION_BYTES),
                    "Native option text exceeds limit"
                );
            }
        }
        let mut size = SizeLimit {
            written: 0,
            maximum: MAX_QUESTION_BYTES,
        };
        serde_json::to_writer(&mut size, self)
            .map_err(|_| anyhow!("Native question exceeds serialized limit"))?;
        Ok(())
    }

    pub(crate) fn validate_answers(&self, answers: &[Answer]) -> Result<()> {
        self.validate()?;
        ensure!(
            answers.len() == self.questions.len(),
            "Answer every native question exactly once"
        );
        let mut ids = HashSet::with_capacity(answers.len());
        for answer in answers {
            ensure!(ids.insert(&answer.id), "Duplicate native answer identity");
            let item = self
                .questions
                .iter()
                .find(|item| item.id == answer.id)
                .ok_or_else(|| anyhow!("Unknown native answer identity"))?;
            ensure!(
                answer.selected_options.len() <= item.options.len(),
                "Too many selected native options"
            );
            let mut labels = HashSet::with_capacity(answer.selected_options.len());
            for label in &answer.selected_options {
                ensure!(
                    labels.insert(label)
                        && item.options.iter().any(|option| option.label == *label),
                    "Invalid selected native option"
                );
            }
            if let Some(custom) = &answer.custom_input {
                ensure!(
                    item.custom && !custom.trim().is_empty() && custom.len() <= MAX_ANSWER_TEXT,
                    "Invalid native custom answer"
                );
            }
            ensure!(
                answer.note.is_none()
                    || !answer.selected_options.is_empty()
                    || answer.custom_input.is_some(),
                "Native answer note needs an answer"
            );
            ensure!(
                answer
                    .note
                    .as_ref()
                    .is_none_or(|note| note.len() <= MAX_ANSWER_TEXT),
                "Native answer note exceeds limit"
            );
            ensure!(
                item.multi
                    || answer.selected_options.len() + usize::from(answer.custom_input.is_some())
                        == 1,
                "Select exactly one native answer"
            );
        }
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
    can_submit: Option<bool>,
    #[serde(default)]
    submitted: Option<bool>,
    #[serde(default)]
    rejected: Option<bool>,
    #[serde(default)]
    supported: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_todos")]
    todos: Option<Option<TodoSnapshot>>,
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
    Submit {
        text: &'a str,
        require_idle: bool,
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

pub(crate) fn send_text(
    agent: &Agent,
    process_start: &str,
    text: &str,
    require_idle: bool,
) -> Result<()> {
    let client = directory()
        .and_then(|directory| Client::new(agent, process_start, directory))
        .map_err(|_| rejection("Native text target is unavailable"))?;
    let preflight = || -> Result<()> {
        ensure!(
            agent.provider == Provider::Claude,
            "Native text is unsupported"
        );
        ensure!(
            !text.trim().is_empty() && text.len() <= MAX_QUESTION_BYTES,
            "Invalid native text"
        );
        let inspection = client
            .inspect()?
            .context("Native text target is unavailable")?;
        ensure!(
            inspection.can_submit == Some(true) && inspection.question.is_none(),
            "Native text is not ready"
        );
        Ok(())
    };
    preflight().map_err(|_| rejection("Native text preflight was rejected"))?;
    let response = client
        .exchange(Operation::Submit { text, require_idle })?
        .context("Native text outcome is unknown")?;
    ensure!(
        response.submitted == Some(true),
        "Native text was not acknowledged"
    );
    Ok(())
}

pub(crate) fn send_image(agent: &Agent, start: &str, images: &[Image], text: &str) -> Result<()> {
    directory()
        .and_then(|directory| Client::new(agent, start, directory))
        .map_err(|_| rejection("Native image target is unavailable"))?
        .send_image(images, text)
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
        }))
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
                size: SizeLimit {
                    written: 0,
                    maximum: MAX_REQUEST_BYTES,
                },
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
        let body = read_response(&mut stream, deadline)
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
    let owner = fs::metadata("/proc/self")
        .map_err(|_| anyhow!("Cannot determine native socket owner"))?
        .uid();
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

#[cfg(target_os = "linux")]
fn verify_peer(stream: &UnixStream, identity: &Identity, owner: u32) -> Result<()> {
    use std::os::fd::AsRawFd;
    #[repr(C)]
    struct Credentials {
        pid: i32,
        uid: u32,
        gid: u32,
    }
    unsafe extern "C" {
        fn getsockopt(
            fd: i32,
            level: i32,
            option: i32,
            value: *mut std::ffi::c_void,
            length: *mut u32,
        ) -> i32;
    }
    let mut credentials = Credentials {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut length = std::mem::size_of::<Credentials>() as u32;
    // Linux SO_PEERCRED is available on connected AF_UNIX streams. The kernel writes
    // at most the supplied buffer length; no peer-controlled pointer is dereferenced.
    let result = unsafe {
        getsockopt(
            stream.as_raw_fd(),
            1,
            17,
            (&mut credentials as *mut Credentials).cast(),
            &mut length,
        )
    };
    ensure!(
        result == 0
            && length as usize == std::mem::size_of::<Credentials>()
            && credentials.pid > 0
            && (credentials.pid as u32 == identity.pid && identity.provider != Provider::Claude
                || identity.provider == Provider::Claude
                    && crate::claude_bridge::verify_helper(
                        credentials.pid as u32,
                        identity.pid,
                        &identity.process_start
                    )
                    .is_ok())
            && credentials.uid == owner,
        "Native socket peer identity does not match"
    );
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn verify_peer(_: &UnixStream, _: &Identity, _: u32) -> Result<()> {
    Ok(())
}

struct SizeLimit {
    written: usize,
    maximum: usize,
}
impl Write for SizeLimit {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.maximum - self.written {
            return Err(io::Error::other("Native protocol size limit"));
        }
        self.written += bytes.len();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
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
    size: SizeLimit,
}
impl Write for DeadlineWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.size.maximum - self.size.written {
            return Err(io::Error::other("Native protocol size limit"));
        }
        self.stream
            .set_write_timeout(Some(remaining(self.deadline)?))?;
        let written = self.stream.write(bytes)?;
        self.size.written += written;
        Ok(written)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn read_response(stream: &mut UnixStream, deadline: Instant) -> io::Result<Vec<u8>> {
    let mut body = Vec::with_capacity(8192);
    let mut chunk = [0; 8192];
    loop {
        stream.set_read_timeout(Some(remaining(deadline)?))?;
        let capacity = chunk.len().min(MAX_RESPONSE_BYTES + 1 - body.len());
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
        if body.len() + read > MAX_RESPONSE_BYTES {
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
    use muxscope_protocol::Provider;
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
            let directory = tempfile::Builder::new().prefix("mi-").tempdir().unwrap();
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
        let owner = fs::metadata("/proc/self").unwrap().uid();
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
        let error = read_response(&mut reader, deadline).err().unwrap();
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
