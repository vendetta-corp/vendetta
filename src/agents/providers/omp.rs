//! omp: session roots and headers, resume arguments, transcript records, and progress.

use super::info::{self, ContextUse, Info, Model, Records, Tokens};
use super::{
    ProgressBlocks, SessionLayout, TurnEvent, complete_line, header_identity, resume_session_file,
    safe_session_id,
};
use crate::agents::transcripts::{
    DIRECTORY, MAX_IMAGE_BASE64_BYTES, MAX_IMAGE_BYTES, MAX_IMAGES, MAX_MESSAGE_ID_BYTES,
    MAX_SCAN_BYTES, Message, MessageImage, NOFOLLOW, NONBLOCK, hash_bytes, same_blob_metadata,
};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
use vendetta_protocol::Provider;

pub(super) fn session_roots(home: Option<&Path>) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(root) = std::env::var_os("PI_CODING_AGENT_DIR").map(PathBuf::from) {
        roots.push(root.join("sessions"));
    }
    if let Some(home) = home {
        roots.push(home.join(".omp/agent/sessions"));
    }
    if let Some(root) = std::env::var_os("XDG_DATA_HOME") {
        roots.push(PathBuf::from(root).join("omp/sessions"));
    }
    roots
}

pub(super) fn session_layout(id: &str) -> SessionLayout {
    SessionLayout {
        suffix: format!("_{id}.jsonl"),
        exact_name: false,
        max_depth: 3,
        skip_directory: None,
    }
}

pub(super) fn session_header(reader: &mut impl BufRead, id: &str) -> Option<(String, String)> {
    let mut header: serde_json::Value = serde_json::from_str(&complete_line(reader)?).ok()?;
    if header["type"] == "title" {
        header = serde_json::from_str(&complete_line(reader)?).ok()?;
    }
    if header["type"] != "session" {
        return None;
    }
    header_identity(
        header["id"].as_str()?,
        header["cwd"].as_str()?,
        id,
        safe_session_id,
    )
}

pub(super) fn resume_arguments(entry: &crate::chooser::history::Entry) -> Result<Vec<&str>> {
    if entry.session_file.is_empty() {
        Ok(vec!["--resume", &entry.session_id])
    } else {
        resume_session_file(entry)
    }
}

/// The conversation title recorded in the exact header or its leading title record.
pub(crate) fn conversation_title(file: &mut File, id: &str) -> Option<String> {
    file.seek(SeekFrom::Start(0)).ok()?;
    let mut reader = BufReader::new(file.take(2 * 1024 * 1024));
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    if !line.ends_with('\n') {
        return None;
    }
    let record: serde_json::Value = serde_json::from_str(&line).ok()?;
    if record["type"] == "title" {
        line.clear();
        reader.read_line(&mut line).ok()?;
        if !line.ends_with('\n') {
            return None;
        }
        let header: serde_json::Value = serde_json::from_str(&line).ok()?;
        if header["type"] != "session" || header["id"].as_str() != Some(id) {
            return None;
        }
        Some(
            record["title"]
                .as_str()
                .filter(|title| !title.trim().is_empty())
                .or_else(|| header["title"].as_str())?
                .trim()
                .to_owned(),
        )
    } else if record["type"] == "session" && record["id"].as_str() == Some(id) {
        Some(record["title"].as_str()?.trim().to_owned())
    } else {
        None
    }
}

pub(super) fn parse_final(
    value: &Value,
    line_start: u64,
    line_hash: u64,
    blob_root: Option<&Path>,
    text_end: usize,
) -> Result<Option<Message>> {
    if value["type"] != "message" {
        return Ok(None);
    }
    let message = &value["message"];
    if message["role"] != "assistant"
        || !matches!(message["stopReason"].as_str(), Some("stop" | "length"))
    {
        return Ok(None);
    }
    parse_content(value, line_start, line_hash, blob_root, text_end, true)
}

pub(super) fn parse_content(
    value: &Value,
    line_start: u64,
    line_hash: u64,
    blob_root: Option<&Path>,
    text_end: usize,
    is_final: bool,
) -> Result<Option<Message>> {
    let Some(content) = value["message"]["content"].as_array() else {
        return Ok(None);
    };
    let text = if is_final {
        content
            .iter()
            .filter(|block| block["type"] == "text")
            .filter_map(|block| block["text"].as_str())
            .collect::<String>()
    } else {
        // Tool text, arguments, paths and nested results are private. Only
        // explicit top-level image blocks are eligible for delivery.
        String::new()
    };
    let image_count = content
        .iter()
        .filter(|block| block["type"] == "image")
        .count();
    if text.trim().is_empty() && image_count == 0 {
        return Ok(None);
    }
    ensure!(
        image_count <= MAX_IMAGES,
        "OMP message exceeds the ten-image limit; cursor was not advanced"
    );
    // Resolve only on the final text fragment. Earlier continuations neither
    // read blobs nor emit images; v2 text-only cursors remain compatible.
    let images = if text_end != 0 && text.len() <= text_end {
        content
            .iter()
            .filter(|block| block["type"] == "image")
            .map(|block| read_image(block, blob_root))
            .collect::<Result<Vec<_>>>()?
    } else {
        Vec::new()
    };
    let id = value["id"]
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= MAX_MESSAGE_ID_BYTES)
        .map(str::to_owned)
        .unwrap_or_else(|| super::fallback_id(Provider::Omp, line_start, line_hash));
    Ok(Some(Message {
        id,
        text,
        images,
        image_refs: Vec::new(),
        final_reference: None,
        schedule_run: None,
    }))
}

pub(crate) fn read_image(block: &Value, blob_root: Option<&Path>) -> Result<MessageImage> {
    let mime = block["mimeType"]
        .as_str()
        .context("Final OMP image has no MIME type")?;
    let extension = match mime {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        _ => anyhow::bail!("Final OMP image must be JPEG, PNG, or WebP; cursor was not advanced"),
    };
    let data = block["data"]
        .as_str()
        .context("Final OMP image has no data")?;
    let data = if let Some(hash) = data.strip_prefix("blob:sha256:") {
        ensure!(
            hash.len() == 64
                && hash
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)),
            "Invalid OMP image blob reference; cursor was not advanced"
        );
        let root = blob_root.context("Cannot identify the exact OMP blob store for this session layout; cursor was not advanced")?;
        STANDARD.encode(read_blob(root, hash, extension)?)
    } else {
        ensure!(
            !data.is_empty() && data.len() <= MAX_IMAGE_BASE64_BYTES,
            "Final OMP image exceeds the 8 MiB safety limit or is empty; cursor was not advanced"
        );
        let bytes = STANDARD.decode(data).map_err(|_| {
            anyhow::anyhow!("Invalid final OMP image base64; cursor was not advanced")
        })?;
        ensure!(
            !bytes.is_empty() && bytes.len() <= MAX_IMAGE_BYTES,
            "Final OMP image exceeds the 8 MiB safety limit or is empty; cursor was not advanced"
        );
        data.to_owned()
    };
    Ok(MessageImage {
        mime_type: mime.to_owned(),
        data,
    })
}

// OMP 18.1.14 dirs.ts puts sessions/ and blobs/ under the same data root,
// including profiles and XDG. Its header does not record a blob root. Accept
// only the managed top-level layout verified against session-paths.ts and cwd;
// never guess the caller's config for a custom --session-dir or imported file.
pub(super) fn blob_root(session: &Path, cwd: &str) -> Option<PathBuf> {
    let project = session.parent()?;
    let sessions = project.parent()?;
    if sessions.file_name()? != "sessions" {
        return None;
    }
    let encode = |value: &str| value.replace(['/', '\\', ':'], "-");
    let legacy = format!("--{}--", encode(cwd.trim_start_matches(['/', '\\'])));
    let canonical = fs::canonicalize(cwd).ok()?;
    let home = std::env::var_os("HOME").and_then(|home| fs::canonicalize(home).ok());
    let temp = fs::canonicalize(std::env::temp_dir()).ok();
    let current = if let Some(relative) = home
        .as_ref()
        .and_then(|home| canonical.strip_prefix(home).ok())
    {
        format!("-{}", encode(relative.to_str()?))
    } else if let Some(relative) = temp
        .as_ref()
        .and_then(|temp| canonical.strip_prefix(temp).ok())
    {
        let relative = encode(relative.to_str()?);
        if relative.is_empty() {
            "-tmp".to_owned()
        } else {
            format!("-tmp-{relative}")
        }
    } else {
        format!(
            "--{}--",
            encode(canonical.to_str()?.trim_start_matches(['/', '\\']))
        )
    };
    let name = project.file_name()?.to_str()?;
    (name == current || name == legacy).then(|| sessions.parent().unwrap().join("blobs"))
}

fn open_blob_directory(root: &Path, owner: u32) -> Result<File> {
    ensure!(root.is_absolute(), "OMP blob store must be absolute");
    let mut directory = File::open("/")?;
    for component in root.components() {
        let std::path::Component::Normal(name) = component else {
            ensure!(
                matches!(component, std::path::Component::RootDir),
                "Invalid OMP blob store path"
            );
            continue;
        };
        // Each traversal is anchored to the already-open parent. The sole
        // intentional symlink is our own procfs fd, never a filesystem component.
        let path = vendetta_protocol::process::anchored(&directory)?.join(name);
        directory = OpenOptions::new()
            .read(true)
            .custom_flags(NOFOLLOW | NONBLOCK | DIRECTORY)
            .open(path)
            .context("Cannot safely open OMP blob store directory")?;
        let metadata = directory.metadata()?;
        let root_sticky = metadata.uid() == 0 && metadata.mode() & 0o1000 != 0;
        ensure!(
            metadata.is_dir()
                && (metadata.uid() == owner || metadata.uid() == 0)
                && (metadata.mode() & 0o022 == 0 || root_sticky),
            "OMP blob store has an unsafe directory ancestor"
        );
    }
    ensure!(
        directory.metadata()?.uid() == owner,
        "OMP blob store must be owned by the current user"
    );
    Ok(directory)
}

pub(crate) fn read_blob(root: &Path, hash: &str, extension: &str) -> Result<Vec<u8>> {
    let owner = vendetta_protocol::process::uid();
    let directory = open_blob_directory(root, owner)?;
    let prefix = vendetta_protocol::process::anchored(&directory)?;
    let open = |name: &str| {
        OpenOptions::new()
            .read(true)
            .custom_flags(NOFOLLOW | NONBLOCK)
            .open(prefix.join(name))
    };
    let mut file = open(hash).context("Cannot safely open final OMP image blob")?;
    let before = file.metadata()?;
    ensure!(
        before.is_file()
            && before.uid() == owner
            && before.mode() & 0o022 == 0
            && matches!(before.nlink(), 1 | 2),
        "OMP image blob must be an owned regular file with only its optional SDK display hardlink"
    );
    ensure!(
        before.len() > 0 && before.len() <= MAX_IMAGE_BYTES as u64,
        "Final OMP image blob exceeds the 8 MiB safety limit or is empty"
    );
    // OMP's putSync creates exactly this typed display hardlink. Requiring a
    // single link would reject ordinary SDK-persisted images.
    let sidecar = if before.nlink() == 2 {
        let file = open(&format!("{hash}.{extension}"))
            .context("Cannot verify OMP image blob display hardlink")?;
        ensure!(
            same_blob_metadata(&before, &file.metadata()?),
            "OMP image blob display hardlink does not match its canonical blob"
        );
        Some(file)
    } else {
        None
    };
    let mut bytes = Vec::with_capacity(before.len() as usize + 1);
    file.by_ref()
        .take(MAX_IMAGE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 == before.len()
            && same_blob_metadata(&before, &file.metadata()?)
            && same_blob_metadata(&before, &open(hash)?.metadata()?),
        "OMP image blob changed while being read"
    );
    if let Some(sidecar) = sidecar {
        ensure!(
            same_blob_metadata(&before, &sidecar.metadata()?)
                && same_blob_metadata(&before, &open(&format!("{hash}.{extension}"))?.metadata()?),
            "OMP image blob display hardlink changed while being read"
        );
    }
    ensure!(
        format!("{:x}", Sha256::digest(&bytes)) == hash,
        "OMP image blob SHA-256 mismatch; cursor was not advanced"
    );
    Ok(bytes)
}

// OMP atomically rewrites earlier records during a live turn. Resume only after
// one unchanged, identified record already consumed in this exact conversation.
// Unknown replacements, duplicate records and out-of-budget history stay closed.
pub(super) fn recover_offset(file: &mut File, len: u64, expected: u64) -> Result<Option<u64>> {
    let start = len.saturating_sub(MAX_SCAN_BYTES);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(len - start).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 == len - start,
        "Transcript changed during cursor recovery"
    );
    let first = if start == 0 {
        0
    } else {
        bytes
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(bytes.len(), |index| index + 1)
    };
    let mut offset = start + first as u64;
    let mut found = None;
    for line in bytes[first..].split_inclusive(|byte| *byte == b'\n') {
        offset += line.len() as u64;
        if !line.ends_with(b"\n") {
            break;
        }
        if hash_bytes(line) == expected
            && let Ok(value) = serde_json::from_slice::<Value>(line)
            && value["type"].as_str().is_some_and(|kind| kind != "session")
            && value["id"]
                .as_str()
                .is_some_and(|id| !id.is_empty() && id.len() <= MAX_MESSAGE_ID_BYTES)
        {
            if found.is_some() {
                return Ok(None);
            }
            found = Some(offset);
        }
    }
    Ok(found)
}

pub(super) fn local_root(transcript: &Path) -> Option<PathBuf> {
    transcript
        .extension()
        .is_some_and(|extension| extension == "jsonl")
        .then(|| transcript.with_extension("").join("local"))
}

pub(super) fn user(value: &Value) -> bool {
    value["type"] == "message"
        && value["message"]["role"] == "user"
        && value["message"]["synthetic"] != true
}

/// A finished assistant message (OMP rewrites earlier records, so only these close a turn).
fn completed(message: &Value) -> bool {
    message["role"] == "assistant"
        && matches!(message["stopReason"].as_str(), Some("stop" | "length"))
}

pub(super) fn is_final(value: &Value) -> bool {
    completed(&value["message"])
}

pub(super) fn is_tool_result(value: &Value) -> bool {
    value["type"] == "message" && value["message"]["role"] == "toolResult"
}

pub(super) fn reminder_content(value: &Value) -> Option<&Value> {
    user(value).then(|| &value["message"]["content"])
}

pub(super) fn turn_event(value: &Value, offset: u64) -> TurnEvent {
    if value["type"] != "message" {
        return TurnEvent::None;
    }
    let message = &value["message"];
    if user(value) {
        TurnEvent::Opened(format!("omp-user-{offset:016x}"))
    } else if completed(message) {
        TurnEvent::Closed
    } else {
        TurnEvent::None
    }
}

/// The tool call a tool-result record answers.
pub(super) fn result_ids(value: &Value) -> Vec<&str> {
    if !is_tool_result(value) {
        return Vec::new();
    }
    value["message"]["toolCallId"]
        .as_str()
        .into_iter()
        .collect()
}

/// Tool calls of an assistant record as `(id, arguments)`.
pub(super) fn call_inputs(value: &Value) -> Vec<(&str, &Value)> {
    if value["type"] != "message" || value["message"]["role"] != "assistant" {
        return Vec::new();
    }
    value["message"]["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|block| block["type"] == "toolCall")
        .filter_map(|block| Some((block["id"].as_str()?, &block["arguments"])))
        .collect()
}

/// Tool calls of an assistant record, summarized by their stated intent when
/// there is one.
pub(super) fn calls(value: &Value) -> Vec<(Option<&str>, &str, &Value)> {
    let message = &value["message"];
    if value["type"] != "message" || message["role"] != "assistant" {
        return Vec::new();
    }
    message["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|block| block["type"] == "toolCall")
        .filter_map(|block| {
            let input = if block["intent"].is_string() {
                &block["intent"]
            } else {
                &block["arguments"]
            };
            Some((block["id"].as_str(), block["name"].as_str()?, input))
        })
        .collect()
}

/// Assistant reasoning and tool-turn commentary. Tool calls appear only when
/// selected, and only as one-line summaries; tool output never does.
pub(super) fn progress_blocks(value: &Value) -> Option<ProgressBlocks<'_>> {
    if value["type"] != "message" {
        return None;
    }
    let message = &value["message"];
    let blocks = message["content"].as_array()?;
    if message["role"] != "assistant"
        || matches!(message["stopReason"].as_str(), Some("error" | "aborted"))
    {
        return None;
    }
    let completed = matches!(message["stopReason"].as_str(), Some("stop" | "length"));
    let commentary = !completed
        && (message["stopReason"] == "toolUse"
            || blocks.iter().any(|block| block["type"] == "toolCall"));
    if !completed && !commentary {
        return None;
    }
    Some(ProgressBlocks {
        blocks,
        text_type: "text",
        thinking_type: "thinking",
        thinking_field: "thinking",
        commentary,
    })
}

/// What an OMP session says about the model, context, and usage.
#[derive(Default)]
pub(super) struct Usage {
    provider: Option<String>,
    model: Option<String>,
    effort: Option<String>,
    tier: Option<String>,
    at: Option<i64>,
    context: Option<u64>,
    totals: Tokens,
    cost: Option<f64>,
    responses: u64,
}

impl Records for Usage {
    const MARKERS: &'static [&'static str] = &[
        "\"role\":\"assistant\"",
        "\"type\":\"model_change\"",
        "\"type\":\"thinking_level_change\"",
        "\"type\":\"model_usage\"",
    ];

    fn observe(&mut self, record: &Value, _: &str) {
        match record["type"].as_str() {
            Some("message") if record["message"]["role"] == "assistant" => {
                let message = &record["message"];
                if let Some(model) = info::label(&message["model"]) {
                    self.provider = info::label(&message["provider"]);
                    self.model = Some(model);
                }
                self.tier = info::label(&message["serviceTier"]);
                self.at = info::timestamp_ms(record).or(self.at);
                let usage = &message["usage"];
                if usage.is_object() {
                    self.spend(usage);
                    self.responses += 1;
                    // OMP measures context from its last complete response.
                    if !matches!(message["stopReason"].as_str(), Some("aborted" | "error")) {
                        self.context = Some(context_tokens(usage));
                    }
                }
            }
            Some("model_change") => {
                if let Some(changed) = info::label(&record["model"]) {
                    let (provider, model) = changed
                        .split_once('/')
                        .map_or((None, changed.as_str()), |(provider, model)| {
                            (Some(provider), model)
                        });
                    self.provider = provider.map(str::to_owned);
                    self.model = Some(model.to_owned());
                    self.tier = None;
                    self.at = info::timestamp_ms(record).or(self.at);
                }
            }
            Some("thinking_level_change") => self.effort = info::label(&record["thinkingLevel"]),
            // Side models the session called, such as for memory.
            Some("model_usage") if record["usage"].is_object() => self.spend(&record["usage"]),
            _ => {}
        }
    }

    fn info(&self, complete: bool, _: &Path) -> Info {
        let model = self.model.as_deref().map(|id| {
            let mut model = Model::new(id);
            model.provider = self.provider.clone();
            model.effort = self.effort.clone();
            model.detail = self
                .tier
                .as_deref()
                .filter(|tier| *tier != "default")
                .map(|tier| format!("{tier} tier"));
            model
        });
        Info {
            as_of_ms: self.at,
            model,
            // OMP's model windows live only in its SQLite model cache.
            context: self.context.map(|used| ContextUse { used, window: None }),
            session: complete.then(|| self.totals.session(self.responses, self.cost)),
            ..Info::default()
        }
    }
}

impl Usage {
    fn spend(&mut self, usage: &Value) {
        self.totals.add(Tokens {
            input: info::count(&usage["input"]),
            output: info::count(&usage["output"]),
            cache_read: info::count(&usage["cacheRead"]),
            cache_write: info::count(&usage["cacheWrite"]),
            reasoning: usage["reasoningTokens"].as_u64(),
        });
        if let Some(cost) = usage["cost"]["total"]
            .as_f64()
            .filter(|cost| cost.is_finite() && *cost >= 0.0)
        {
            *self.cost.get_or_insert(0.0) += cost;
        }
    }
}

/// The context a response leaves, as OMP counts it: its recorded context
/// tokens, else every token but orchestration's.
fn context_tokens(usage: &Value) -> u64 {
    if let Some(tokens) = usage
        .get("contextTokens")
        .filter(|tokens| tokens.is_number())
    {
        return info::count(tokens);
    }
    let total = match info::count(&usage["totalTokens"]) {
        0 => {
            info::count(&usage["input"])
                + info::count(&usage["output"])
                + info::count(&usage["cacheRead"])
                + info::count(&usage["cacheWrite"])
        }
        total => total,
    };
    let orchestration = &usage["orchestration"];
    total.saturating_sub(
        info::count(&orchestration["input"])
            + info::count(&orchestration["output"])
            + info::count(&orchestration["cacheRead"]),
    )
}
