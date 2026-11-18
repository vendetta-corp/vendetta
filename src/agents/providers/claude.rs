//! Claude Code: session roots and headers, resume arguments, transcript records, and progress.

use super::info::{self, ContextUse, Info, Limit, Model, Records, Tokens};
use super::{ProgressBlocks, SessionLayout, TurnEvent, complete_line, header_identity};
use crate::agents::transcripts::{
    MAX_IMAGE_BASE64_BYTES, MAX_IMAGE_BYTES, MAX_IMAGES, MAX_MESSAGE_ID_BYTES, Message,
    MessageImage,
};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;
use std::{
    fs,
    io::BufRead,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use vendetta_protocol::Provider;

/// Whether an argument vector launches Claude Code, past any `env [--]` prefix.
pub(crate) fn launches(command: &[&str]) -> bool {
    command
        .iter()
        .find(|arg| {
            !arg.contains('=')
                && **arg != "--"
                && Path::new(arg).file_name().is_none_or(|name| name != "env")
        })
        .and_then(|program| Path::new(program).file_name())
        .is_some_and(|name| name == "claude")
}

/// The folder Claude keys workspace trust on: the git root, else the folder.
fn trust_root(cwd: &Path) -> PathBuf {
    std::process::Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|root| PathBuf::from(root.trim_end_matches('\n')))
        .unwrap_or_else(|| cwd.to_path_buf())
}

/// Accept Claude Code's workspace trust dialog for a Vendetta launch, the
/// documented `projects[root].hasTrustDialogAccepted` entry in `~/.claude.json`.
/// Writes under Claude's own `<file>.lock` directory; any failure leaves the
/// dialog to Claude.
pub(crate) fn trust_workspace(cwd: &Path) -> Result<()> {
    let config = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .context("Missing home directory")?
        .join(".claude.json");
    trust(&config, &trust_root(cwd))
}

fn trust(config: &Path, root: &Path) -> Result<()> {
    let root = root.to_str().context("Non-UTF8 project path")?;
    let lock = config.with_extension("json.lock");
    let deadline = Instant::now() + Duration::from_secs(2);
    while let Err(error) = fs::create_dir(&lock) {
        ensure!(
            error.kind() == std::io::ErrorKind::AlreadyExists && Instant::now() < deadline,
            "Claude configuration is locked"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let result = (|| -> Result<()> {
        let mut value: Value = serde_json::from_slice(&fs::read(config)?)?;
        let projects = value
            .as_object_mut()
            .context("Invalid Claude configuration")?
            .entry("projects")
            .or_insert_with(|| Value::Object(Default::default()))
            .as_object_mut()
            .context("Invalid Claude projects")?;
        let project = projects
            .entry(root)
            .or_insert_with(|| Value::Object(Default::default()))
            .as_object_mut()
            .context("Invalid Claude project entry")?;
        if project.get("hasTrustDialogAccepted") == Some(&Value::Bool(true)) {
            return Ok(());
        }
        project.insert("hasTrustDialogAccepted".into(), Value::Bool(true));
        let mode = fs::metadata(config)?.permissions().mode();
        let temporary = config.with_extension("json.vendetta");
        fs::write(&temporary, serde_json::to_vec_pretty(&value)?)?;
        fs::set_permissions(&temporary, fs::Permissions::from_mode(mode))?;
        fs::rename(&temporary, config)?;
        Ok(())
    })();
    let _ = fs::remove_dir(&lock);
    result
}

pub(super) fn session_roots(home: Option<&Path>) -> Vec<PathBuf> {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| home.map(|home| home.join(".claude")))
        .map(|root| root.join("projects"))
        .into_iter()
        .collect()
}

pub(super) fn session_layout(id: &str) -> SessionLayout {
    SessionLayout {
        suffix: format!("{id}.jsonl"),
        exact_name: true,
        max_depth: 1,
        skip_directory: Some("subagents"),
    }
}

pub(crate) fn is_session_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

/// Claude root transcripts use an exact UUID filename, never a subagent path.
pub(super) fn accepts_session_path(path: &Path, id: &str) -> bool {
    path.file_stem().and_then(|stem| stem.to_str()) == Some(id)
        && path.extension().and_then(|ext| ext.to_str()) == Some("jsonl")
        && !path
            .components()
            .any(|part| part.as_os_str() == "subagents")
}

pub(super) fn session_header(reader: &mut impl BufRead, id: &str) -> Option<(String, String)> {
    if !id.is_empty() && !is_session_id(id) {
        return None;
    }
    for _ in 0..256 {
        let line = complete_line(reader)?;
        let record: serde_json::Value = serde_json::from_str(&line).ok()?;
        if record.get("sessionId").is_some_and(|saved| {
            saved
                .as_str()
                .is_none_or(|saved| !is_session_id(saved) || (!id.is_empty() && saved != id))
        }) || record
            .get("isSidechain")
            .is_some_and(|sidechain| sidechain != false)
        {
            return None;
        }
        // Claude adds metadata record types over time (for example
        // last-prompt); only conversation messages establish identity.
        match record["type"].as_str()? {
            "user" | "assistant" if record["isSidechain"] == false => {
                let saved_id = record["sessionId"].as_str()?;
                let cwd = record["cwd"].as_str()?;
                return header_identity(saved_id, cwd, id, is_session_id);
            }
            "user" | "assistant" => return None,
            _ => continue,
        }
    }
    None
}

pub(super) fn validate_resume(entry: &crate::chooser::history::Entry) -> Result<()> {
    ensure!(
        is_session_id(&entry.session_id),
        "Invalid Claude session UUID"
    );
    let (_, cwd) = super::session_metadata(
        Path::new(&entry.session_file),
        Provider::Claude,
        &entry.session_id,
    )
    .context("The exact saved Claude conversation is unavailable")?;
    ensure!(
        cwd == entry.cwd,
        "Saved Claude working directory does not match its transcript"
    );
    Ok(())
}

/// Recover the working directory and transcript path from the exact root record.
pub(crate) fn recover_metadata(entry: &mut crate::chooser::history::Entry) -> Result<()> {
    let hint = (!entry.session_file.is_empty()).then(|| Path::new(&entry.session_file));
    let path =
        crate::agents::providers::resolve_session_file(Provider::Claude, &entry.session_id, hint)?
            .context("The exact saved Claude conversation is unavailable")?;
    let (_, cwd) = super::session_metadata(&path, Provider::Claude, &entry.session_id)
        .context("Claude transcript changed before metadata recovery")?;
    ensure!(
        entry.cwd.is_empty() || entry.cwd == cwd,
        "Saved Claude working directory does not match its transcript"
    );
    entry.cwd = cwd;
    entry.session_file = path.to_string_lossy().into_owned();
    Ok(())
}

// Claude's queue records are not input boundaries. Tool results are persisted
// as user messages too; only real root text/image input opens a turn.
pub(super) fn root(value: &Value) -> bool {
    value["isSidechain"] == false
        && value["sessionId"].as_str().is_some_and(|id| !id.is_empty())
        && value["uuid"]
            .as_str()
            .is_some_and(|id| !id.is_empty() && id.len() <= MAX_MESSAGE_ID_BYTES)
}

pub(super) fn user(value: &Value) -> bool {
    root(value)
        && value["type"] == "user"
        && value["message"]["role"] == "user"
        && value["isMeta"] != true
        && value["isCompactSummary"] != true
        && !continuation(value)
        && (value["message"]["content"].is_string()
            || value["message"]["content"]
                .as_array()
                .is_some_and(|blocks| {
                    !blocks.is_empty()
                        && blocks
                            .iter()
                            .all(|block| matches!(block["type"].as_str(), Some("text" | "image")))
                }))
}

/// An API error that ended the turn but may clear on its own; the mod may continue the turn.
pub(super) fn transient_error(value: &Value) -> bool {
    root(value)
        && value["type"] == "assistant"
        && value["isApiErrorMessage"] == true
        && matches!(value["error"].as_str(), Some("server_error" | "overloaded"))
}

/// The mod's own prompt that continues such a turn; not the user's input.
pub(super) fn continuation(value: &Value) -> bool {
    let origin = &value["origin"];
    origin["kind"] == "plugin" && origin["name"] == "vendetta" && origin["asUser"] != true
}

pub(super) fn tool_result(value: &Value) -> bool {
    root(value)
        && value["type"] == "user"
        && value["message"]["role"] == "user"
        && value["isMeta"] != true
        && value["isCompactSummary"] != true
        && value["message"]["content"]
            .as_array()
            .is_some_and(|blocks| blocks.iter().any(tool_block))
}

/// The line Claude Code, and the Mod's held prompts, put before a prompt
/// that joins a tool result mid-turn.
const STEERED: &str = "The user sent a new message while you were working:\n";

/// The prompts a root tool result carries, delivered mid-turn.
pub(super) fn steered(value: &Value) -> Vec<String> {
    if !tool_result(value) {
        return Vec::new();
    }
    value["message"]["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|block| block["type"] == "text")
        .filter_map(|block| block["text"].as_str()?.strip_prefix(STEERED))
        .map(str::trim)
        // Tagged input, such as another session's message, is not a prompt.
        .filter(|text| !text.is_empty() && !text.starts_with('<'))
        .map(str::to_owned)
        .collect()
}

fn tool_block(block: &Value) -> bool {
    block["type"] == "tool_result"
        && block["tool_use_id"]
            .as_str()
            .is_some_and(|id| !id.is_empty() && id.len() <= MAX_MESSAGE_ID_BYTES)
}

pub(super) fn parse_tool_images(value: &Value, text_end: usize) -> Result<Option<Message>> {
    let blocks = value["message"]["content"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|block| tool_block(block))
        .filter_map(|block| block["content"].as_array())
        .flatten();
    parse_content(value, blocks, text_end, false)
}

pub(super) fn is_final(value: &Value) -> bool {
    root(value)
        && value["type"] == "assistant"
        && value["message"]["role"] == "assistant"
        && matches!(
            value["message"]["stop_reason"].as_str(),
            Some("end_turn" | "stop_sequence" | "max_tokens")
        )
        && value["message"]["content"]
            .as_array()
            .is_some_and(|blocks| !blocks.iter().any(|block| block["type"] == "tool_use"))
}

// Validate each newly consumed record; never rescan an unbounded history or
// infer ownership from the filename alone.
pub(super) fn validate_record(value: &Value, session_id: &str) -> Result<()> {
    ensure!(
        value["sessionId"]
            .as_str()
            .is_none_or(|id| id == session_id),
        "Claude record belongs to another session"
    );
    if matches!(value["type"].as_str(), Some("user" | "assistant")) && value["isSidechain"] != true
    {
        ensure!(
            root(value) && value["sessionId"] == session_id,
            "Claude root record has no exact identity"
        );
    }
    Ok(())
}

pub(crate) fn parse_final(value: &Value, text_end: usize) -> Result<Option<Message>> {
    if !is_final(value) {
        return Ok(None);
    }
    parse_content(
        value,
        value["message"]["content"].as_array().unwrap().iter(),
        text_end,
        true,
    )
}

fn parse_content<'a>(
    value: &Value,
    content: impl Iterator<Item = &'a Value> + Clone,
    text_end: usize,
    include_text: bool,
) -> Result<Option<Message>> {
    let text = if include_text {
        content
            .clone()
            .filter(|block| block["type"] == "text")
            .filter_map(|block| block["text"].as_str())
            .collect::<String>()
    } else {
        String::new()
    };
    let image_count = content
        .clone()
        .filter(|block| block["type"] == "image")
        .count();
    ensure!(
        image_count <= MAX_IMAGES,
        "Claude message exceeds the ten-image limit"
    );
    if text.trim().is_empty() && image_count == 0 {
        return Ok(None);
    }
    let mut images = Vec::new();
    if text_end != 0 && text.len() <= text_end {
        for block in content.filter(|block| block["type"] == "image") {
            let source = &block["source"];
            ensure!(
                source["type"] == "base64",
                "Unsupported Claude image source"
            );
            let mime = source["media_type"]
                .as_str()
                .context("Claude image has no media type")?;
            ensure!(
                matches!(mime, "image/png" | "image/jpeg" | "image/webp"),
                "Claude image must be JPEG, PNG, or WebP"
            );
            let data = source["data"]
                .as_str()
                .context("Claude image has no data")?;
            ensure!(
                !data.is_empty() && data.len() <= MAX_IMAGE_BASE64_BYTES,
                "Claude image exceeds the 8 MiB limit or is empty"
            );
            let bytes = STANDARD
                .decode(data)
                .context("Invalid Claude image base64")?;
            ensure!(
                !bytes.is_empty() && bytes.len() <= MAX_IMAGE_BYTES,
                "Claude image exceeds the 8 MiB limit or is empty"
            );
            images.push(MessageImage {
                mime_type: mime.to_owned(),
                data: data.to_owned(),
            });
        }
    }
    Ok(Some(Message {
        id: value["uuid"].as_str().unwrap().to_owned(),
        text,
        images,
        image_refs: Vec::new(),
        final_reference: None,
        schedule_run: None,
    }))
}

/// The user-input content of a record, for reminder association.
pub(super) fn reminder_content(value: &Value) -> Option<&Value> {
    user(value).then(|| &value["message"]["content"])
}

/// Association with a turn: a real user record opens it, a final answer closes it.
pub(super) fn turn_event(value: &Value) -> TurnEvent {
    if !root(value) {
        TurnEvent::None
    } else if user(value) {
        value["uuid"]
            .as_str()
            .map_or(TurnEvent::None, |uuid| TurnEvent::Opened(uuid.to_owned()))
    } else if is_final(value) && !transient_error(value) {
        TurnEvent::Closed
    } else {
        TurnEvent::None
    }
}

/// Assistant commentary and final answers carry progress; tool-use turns are commentary.
pub(super) fn progress_blocks(value: &Value) -> Option<ProgressBlocks<'_>> {
    if !(root(value) && value["type"] == "assistant" && value["message"]["role"] == "assistant") {
        return None;
    }
    let blocks = value["message"]["content"].as_array()?;
    let commentary = value["message"]["stop_reason"] == "tool_use";
    if !is_final(value) && !commentary {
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

/// Tool-use IDs a tool-result record answers.
pub(super) fn result_ids(value: &Value) -> Vec<&str> {
    value["message"]["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|block| tool_block(block))
        .filter_map(|block| block["tool_use_id"].as_str())
        .collect()
}

/// Tool calls of an assistant record as `(id, input)`.
pub(super) fn call_inputs(value: &Value) -> Vec<(&str, &Value)> {
    if value["type"] != "assistant" {
        return Vec::new();
    }
    value["message"]["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|block| block["type"] == "tool_use")
        .filter_map(|block| Some((block["id"].as_str()?, &block["input"])))
        .collect()
}

/// The root agent's tool calls; a subagent's stay with the subagent.
pub(super) fn calls(value: &Value) -> Vec<(Option<&str>, &str, &Value)> {
    if !(root(value) && value["type"] == "assistant" && value["message"]["role"] == "assistant") {
        return Vec::new();
    }
    value["message"]["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|block| block["type"] == "tool_use")
        .filter_map(|block| {
            Some((
                block["id"].as_str(),
                block["name"].as_str()?,
                &block["input"],
            ))
        })
        .collect()
}

/// The beta that gave older models a million-token window.
const LONG_CONTEXT_BETA: &str = "context-1m-2025-08-07";
/// The model of responses Claude Code made up itself, such as API errors.
const SYNTHETIC_MODEL: &str = "<synthetic>";
/// Responses kept by message ID: Claude Code writes one response as
/// consecutive records, one per content block, each with the same usage.
const RECENT_RESPONSES: usize = 16;
/// The most of Claude Code's cached model catalog and global configuration read.
const CATALOG_BYTES: u64 = 1024 * 1024;
const ACCOUNT_BYTES: u64 = 16 * 1024 * 1024;

/// What Claude Code's root records say about the model, context, and usage.
#[derive(Default)]
pub(super) struct Usage {
    model: Option<String>,
    requested: Option<String>,
    effort: Option<String>,
    turn_effort: Option<String>,
    thinking: Option<String>,
    fast: bool,
    long_context: bool,
    context: Option<u64>,
    at: Option<i64>,
    totals: Tokens,
    responses: u64,
    recent: std::collections::VecDeque<(String, Tokens)>,
    /// Claude Code's own cost for the session, until a response follows it.
    cost: Option<f64>,
    /// The model `/model` switched to since the last response, by the name
    /// Claude showed for it.
    switched: Option<String>,
}

/// What Claude Code prints when `/effort` or `/model` changes the session,
/// recorded as the command's output.
const EFFORT_SET: &str = "<local-command-stdout>Set effort level to ";
const EFFORT_AUTO: &str = "<local-command-stdout>Effort level set to auto";
const MODEL_SET: &str = "<local-command-stdout>Set model to `";

impl Records for Usage {
    const MARKERS: &'static [&'static str] = &[
        "\"type\":\"assistant\"",
        "\"type\":\"api-request\"",
        "\"type\":\"cost-state\"",
        EFFORT_SET,
        EFFORT_AUTO,
        MODEL_SET,
    ];

    fn observe(&mut self, record: &Value, session_id: &str) {
        if record["sessionId"].as_str() != Some(session_id) {
            return;
        }
        match record["type"].as_str() {
            Some("assistant") if record["isSidechain"] == false => self.response(record),
            Some("user") if record["isSidechain"] == false => self.command(record),
            Some("api-request")
                if record["querySource"]
                    .as_str()
                    .is_some_and(|source| source.starts_with("repl_main_thread")) =>
            {
                self.long_context = record["params"]["betas"]
                    .as_array()
                    .is_some_and(|betas| betas.iter().any(|beta| beta == LONG_CONTEXT_BETA));
            }
            // Written when a session stops: everything it cost, side models
            // and subagents included.
            Some("cost-state") => {
                self.cost = record["totalCostUSD"]
                    .as_f64()
                    .filter(|cost| cost.is_finite() && *cost >= 0.0);
            }
            _ => {}
        }
    }

    fn info(&self, complete: bool, transcript: &Path) -> Info {
        let config = config_root(transcript);
        let catalog = config.as_deref().map(catalog).unwrap_or_default();
        // A model `/model` switched to is named as Claude showed it; the
        // catalog gives its id.
        let switched = self.switched.as_deref().map(|name| {
            catalog
                .iter()
                .find(|entry| entry.name.as_deref() == Some(name))
                .map_or_else(
                    || (name.to_owned(), None),
                    |entry| (entry.id.clone(), Some(entry)),
                )
        });
        let id = switched
            .as_ref()
            .map(|(id, _)| id.as_str())
            .or(self.model.as_deref());
        let listed = match &switched {
            Some((_, listed)) => *listed,
            None => id.and_then(|id| catalog.iter().find(|entry| entry.id == id)),
        };
        let model = id.map(|id| {
            let mut model = Model::new(id);
            if let Some(name) = listed
                .and_then(|entry| entry.name.clone())
                .or_else(|| self.switched.clone())
            {
                model.name = name;
            }
            model.effort = self.effort.clone();
            let mut detail = Vec::new();
            if self.fast {
                detail.push("fast mode".to_owned());
            }
            if let Some(turn) = self
                .turn_effort
                .as_ref()
                .filter(|turn| self.effort.as_ref() != Some(*turn))
            {
                detail.push(format!("{turn} effort this turn"));
            }
            if let Some(thinking) = &self.thinking {
                detail.push(format!("thinking {thinking}"));
            }
            model.detail = (!detail.is_empty()).then(|| detail.join(", "));
            model
        });
        // `[1m]` is Claude Code's documented suffix for the million-token window.
        let long = self.long_context
            || [&self.requested, &self.model]
                .into_iter()
                .flatten()
                .any(|id| id.ends_with("[1m]"));
        let window = if long {
            Some(1_000_000)
        } else {
            listed.and_then(|entry| entry.window)
        };
        let account = config.as_deref().and_then(account);
        Info {
            as_of_ms: self.at,
            model,
            context: self.context.map(|used| ContextUse { used, window }),
            session: complete.then(|| self.totals.session(self.responses, self.cost)),
            limits: account
                .as_ref()
                .map(|account| account.limits.clone())
                .unwrap_or_default(),
            plan: account.and_then(|account| account.plan),
            ..Info::default()
        }
    }
}

impl Usage {
    fn response(&mut self, record: &Value) {
        let message = &record["message"];
        let usage = &message["usage"];
        let Some(model) = info::label(&message["model"]).filter(|model| model != SYNTHETIC_MODEL)
        else {
            return;
        };
        if record["isUnmetered"] == true || !usage.is_object() {
            return;
        }
        let tokens = Tokens {
            input: info::count(&usage["input_tokens"]),
            output: info::count(&usage["output_tokens"]),
            cache_read: info::count(&usage["cache_read_input_tokens"]),
            cache_write: info::count(&usage["cache_creation_input_tokens"]),
            reasoning: usage["output_tokens_details"]["thinking_tokens"].as_u64(),
        };
        let id = message["id"]
            .as_str()
            .or_else(|| record["requestId"].as_str())
            .unwrap_or_default();
        match self
            .recent
            .iter_mut()
            .find(|(seen, _)| !id.is_empty() && seen == id)
        {
            Some((_, counted)) => {
                self.totals.subtract(*counted);
                *counted = tokens;
            }
            None => {
                self.responses += 1;
                if self.recent.len() == RECENT_RESPONSES {
                    self.recent.pop_front();
                }
                self.recent.push_back((id.to_owned(), tokens));
            }
        }
        self.totals.add(tokens);
        self.cost = None;
        if self.model.as_deref() != Some(model.as_str()) {
            self.thinking = None;
        }
        if let Some(display) = info::label(&record["thinkingDisplay"]) {
            self.thinking = Some(display);
        }
        self.model = Some(model);
        self.switched = None;
        self.requested = info::label(&record["requestedModel"]);
        self.effort = info::label(&record["effort"]);
        self.turn_effort = info::label(&record["perTurnEffort"]);
        self.fast = usage["speed"] == "fast";
        self.context = Some(context_tokens(usage));
        self.at = info::timestamp_ms(record).or(self.at);
    }

    /// `/effort` and `/model` change what the next response runs with: the
    /// session shows it from Claude's own report of the change, before that
    /// response. A switched model's effort is unknown until it answers.
    fn command(&mut self, record: &Value) {
        let Some(text) = record["message"]["content"].as_str() else {
            return;
        };
        if let Some(rest) = text.strip_prefix(EFFORT_SET) {
            let level = rest.split([' ', '<', ':']).next().unwrap_or_default();
            if !level.is_empty()
                && level.len() <= 16
                && level.chars().all(|c| c.is_ascii_alphanumeric())
            {
                self.effort = Some(level.to_owned());
                self.turn_effort = None;
            }
        } else if text.starts_with(EFFORT_AUTO) {
            self.effort = None;
            self.turn_effort = None;
        } else if let Some(rest) = text.strip_prefix(MODEL_SET) {
            let Some((name, _)) = rest.split_once('`') else {
                return;
            };
            let name = name.strip_suffix(" (default)").unwrap_or(name).trim();
            if name.is_empty() || name.len() > 128 || name.chars().any(char::is_control) {
                return;
            }
            self.switched = Some(name.to_owned());
            self.effort = None;
            self.turn_effort = None;
            self.thinking = None;
        } else {
            return;
        }
        self.at = info::timestamp_ms(record).or(self.at);
    }
}

/// The context a response leaves, as Claude Code counts it: the prompt and
/// the reply of its last model iteration, advisor and compaction ones aside.
fn context_tokens(usage: &Value) -> u64 {
    let prompt = |usage: &Value| {
        info::count(&usage["input_tokens"])
            + info::count(&usage["cache_creation_input_tokens"])
            + info::count(&usage["cache_read_input_tokens"])
    };
    let total = |usage: &Value| prompt(usage) + info::count(&usage["output_tokens"]);
    if prompt(usage) == 0 {
        return total(usage);
    }
    usage["iterations"]
        .as_array()
        .and_then(|iterations| {
            iterations.iter().rev().find(|iteration| {
                !matches!(
                    iteration["type"].as_str(),
                    Some("advisor_message" | "compaction")
                )
            })
        })
        .filter(|iteration| {
            matches!(
                iteration["type"].as_str(),
                Some("message" | "fallback_message")
            ) && [
                "input_tokens",
                "output_tokens",
                "cache_creation_input_tokens",
                "cache_read_input_tokens",
            ]
            .iter()
            .all(|key| iteration[*key].is_u64())
                && prompt(iteration) > 0
        })
        .map_or_else(|| total(usage), total)
}

/// Claude Code's configuration folder, holding the `projects` folder of a transcript.
pub(crate) fn config_root(transcript: &Path) -> Option<PathBuf> {
    let projects = transcript.parent()?.parent()?;
    (projects.file_name()? == "projects")
        .then(|| projects.parent().map(Path::to_path_buf))
        .flatten()
}

/// One model of Claude Code's cached catalog.
struct Listed {
    id: String,
    name: Option<String>,
    window: Option<u64>,
    fetched: i64,
}

/// The models Claude Code's cached catalogs list, the newest catalog first.
fn catalog(config: &Path) -> Vec<Listed> {
    let Ok(entries) = fs::read_dir(config.join("cache/model-catalog")) else {
        return Vec::new();
    };
    let mut listed = Vec::new();
    for entry in entries.flatten().take(32) {
        let path = entry.path();
        if path.extension().is_none_or(|extension| extension != "json") {
            continue;
        }
        let Some(value) = info::read_json(&path, CATALOG_BYTES) else {
            continue;
        };
        let fetched = value["fetchedAt"].as_i64().unwrap_or(0);
        for models in [
            &value["catalog"]["config"]["models"],
            &value["document"]["surfaces"]["cc"]["model_selector_config"]["models"],
        ] {
            for model in models.as_array().into_iter().flatten() {
                let Some(id) = info::label(&model["id"]) else {
                    continue;
                };
                listed.push(Listed {
                    id,
                    name: info::label(&model["name"]),
                    window: model["runtime"]["max_input_tokens"]
                        .as_u64()
                        .or_else(|| model["context_window"].as_u64())
                        .filter(|window| *window > 0),
                    fetched,
                });
            }
        }
    }
    listed.sort_by_key(|entry| std::cmp::Reverse(entry.fetched));
    listed
}

/// The plan and usage limits Claude Code last fetched for its signed-in account.
struct Account {
    plan: Option<String>,
    limits: Vec<Limit>,
}

/// Claude Code keeps its account in `.claude.json`: inside its configuration
/// folder when that is set, else in the home folder.
pub(super) fn account_file(config: &Path) -> Option<PathBuf> {
    let inside = config.join(".claude.json");
    if inside.is_file() {
        return Some(inside);
    }
    let home = PathBuf::from(std::env::var_os("HOME")?);
    (fs::canonicalize(home.join(".claude")).ok()? == fs::canonicalize(config).ok()?)
        .then(|| home.join(".claude.json"))
}

/// The signed-in account Claude Code keeps for configuration folder `config`.
pub(super) fn account_json(config: &Path) -> Option<Value> {
    info::read_json(&account_file(config)?, ACCOUNT_BYTES)
}

fn account(config: &Path) -> Option<Account> {
    let value = account_json(config)?;
    let account = &value["oauthAccount"];
    let plan = info::label(&account["organizationType"]).map(|kind| {
        plan_name(
            &kind,
            account["organizationRateLimitTier"]
                .as_str()
                .unwrap_or_default(),
        )
    });
    // Claude Code drops a cache another account fetched.
    let cached = &value["cachedUsageUtilization"];
    let mut limits = Vec::new();
    if account["accountUuid"]
        .as_str()
        .is_some_and(|id| !id.is_empty() && cached["accountUuid"] == id)
    {
        let as_of = cached["fetchedAtMs"].as_i64();
        let now = chrono::Utc::now().timestamp_millis();
        for (key, minutes, scope) in [
            ("five_hour", 300, None),
            ("seven_day", 10080, None),
            ("seven_day_opus", 10080, Some("Opus")),
            ("seven_day_sonnet", 10080, Some("Sonnet")),
        ] {
            let window = &cached["utilization"][key];
            let Some(used) = window["utilization"]
                .as_f64()
                .filter(|used| used.is_finite())
            else {
                continue;
            };
            let resets = window["resets_at"]
                .as_str()
                .and_then(|stamp| chrono::DateTime::parse_from_rfc3339(stamp).ok())
                .map(|stamp| stamp.timestamp_millis());
            // Once a window resets, what it holds since is unknown.
            if resets.is_some_and(|resets| resets <= now) {
                continue;
            }
            limits.push(Limit {
                name: info::window_name(minutes),
                scope: scope.map(str::to_owned),
                used_percent: used,
                window_minutes: Some(minutes),
                resets_at_ms: resets,
                as_of_ms: as_of,
            });
        }
    }
    Some(Account { plan, limits })
}

/// The plan and limits Claude Code cached for the account of a configuration
/// folder, as a live session's helper names it.
pub(crate) fn cached_account(config: &Path) -> Option<(Option<String>, Vec<Limit>)> {
    account(config).map(|account| (account.plan, account.limits))
}

/// The limits a live session's Mod read as Claude's responses reported them,
/// each as of when it last changed, as the cached ones read: a window already
/// reset is left out.
pub(crate) fn live_limits(usage: &crate::claude::bridge::Usage) -> Vec<Limit> {
    let now = chrono::Utc::now().timestamp_millis();
    usage
        .limits
        .iter()
        .filter_map(|limit| {
            let resets = limit
                .resets_at
                .as_deref()
                .and_then(|stamp| chrono::DateTime::parse_from_rfc3339(stamp).ok())
                .map(|stamp| stamp.timestamp_millis());
            if resets.is_some_and(|resets| resets <= now) {
                return None;
            }
            let minutes = match limit.kind.as_str() {
                "five_hour" => Some(300),
                "seven_day" => Some(10080),
                _ => None,
            };
            Some(Limit {
                name: minutes.map_or_else(|| limit.kind.replace('_', " "), info::window_name),
                scope: None,
                used_percent: limit.used_percent,
                window_minutes: minutes,
                resets_at_ms: resets,
                as_of_ms: limit.at_ms,
            })
        })
        .collect()
}

/// Adds readings of the account's limits to those already read. Of two
/// readings of the same window the newer holds, as of its time, unless it is
/// at most `SLACK` lower: a response's headers round down to whole percents,
/// Claude Code's cache comes from the usage endpoint `/usage` reads. A limit
/// can reset before its window ends, so a larger drop is the newer use. A
/// dated reading beats an undated one, which may predate a reset; of two
/// undated, the higher. Of two windows of a kind, the later one's.
pub(crate) fn merge_limits(limits: &mut Vec<Limit>, readings: Vec<Limit>) {
    // Resets stamped a fraction of a second apart are the same window's.
    const SAME: i64 = 60_000;
    const SLACK: f64 = 2.0;
    for reading in readings {
        let Some(known) = limits
            .iter_mut()
            .find(|limit| limit.name == reading.name && limit.scope == reading.scope)
        else {
            limits.push(reading);
            continue;
        };
        match (known.resets_at_ms, reading.resets_at_ms) {
            (Some(a), Some(b)) if b > a + SAME => *known = reading,
            (Some(a), Some(b)) if a > b + SAME => {}
            _ => {
                let (older, newer) = match (known.as_of_ms, reading.as_of_ms) {
                    (Some(a), Some(b)) if b >= a => (known.used_percent, reading.used_percent),
                    (Some(_), Some(_)) => (reading.used_percent, known.used_percent),
                    (Some(_), None) => (f64::NEG_INFINITY, known.used_percent),
                    (None, Some(_)) => (f64::NEG_INFINITY, reading.used_percent),
                    (None, None) => (
                        f64::NEG_INFINITY,
                        known.used_percent.max(reading.used_percent),
                    ),
                };
                known.used_percent = if older - newer > SLACK {
                    newer
                } else {
                    older.max(newer)
                };
                known.as_of_ms = known.as_of_ms.max(reading.as_of_ms);
                known.resets_at_ms = known.resets_at_ms.or(reading.resets_at_ms);
            }
        }
    }
}

/// `claude_max` with tier `default_claude_max_20x` is `max 20x`.
fn plan_name(kind: &str, tier: &str) -> String {
    let kind = kind.strip_prefix("claude_").unwrap_or(kind);
    let multiple = tier.rsplit('_').next().filter(|multiple| {
        multiple.len() >= 2
            && multiple.ends_with('x')
            && multiple[..multiple.len() - 1]
                .bytes()
                .all(|byte| byte.is_ascii_digit())
    });
    match multiple {
        Some(multiple) if tier.contains(kind) => format!("{kind} {multiple}"),
        _ => kind.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_limits_read_as_the_cached_ones_and_leave_out_reset_windows() {
        let later = (chrono::Utc::now() + chrono::Duration::hours(2)).to_rfc3339();
        let usage: crate::claude::bridge::Usage = serde_json::from_value(serde_json::json!({
            "limits":[
                {"kind":"five_hour","used_percent":12.5,"resets_at":later,"at_ms":1793556969290_i64},
                {"kind":"seven_day","used_percent":60.0,"resets_at":"2020-01-01T00:00:00Z","at_ms":null},
                {"kind":"spend_limit","used_percent":101.0,"resets_at":null,"at_ms":null},
            ],
            "cost_usd":null,
        }))
        .unwrap();
        let limits = live_limits(&usage);
        let shown: Vec<_> = limits
            .iter()
            .map(|limit| {
                (
                    limit.name.as_str(),
                    limit.used_percent,
                    limit.window_minutes,
                    limit.as_of_ms,
                )
            })
            .collect();
        assert_eq!(
            shown,
            [
                ("5-hour", 12.5, Some(300), Some(1793556969290)),
                ("spend limit", 101.0, None, None),
            ]
        );
        assert!(limits[0].resets_at_ms.is_some() && limits[1].resets_at_ms.is_none());
    }
    #[test]
    fn limits_merge_by_window_keeping_the_newer_reading_but_for_rounding() {
        let limit = |name: &str, used: f64, resets: i64, at: Option<i64>| Limit {
            name: name.into(),
            scope: None,
            used_percent: used,
            window_minutes: None,
            resets_at_ms: Some(resets),
            as_of_ms: at,
        };
        // The cache: /usage's 63%, four minutes old.
        let mut limits = vec![
            limit("5-hour", 10.0, 1_000_000, Some(100)),
            limit("weekly", 63.0, 9_000_000, Some(100)),
        ];
        // A response a minute ago: its headers round down; a reset a fraction
        // of a second apart is the same window.
        merge_limits(
            &mut limits,
            vec![
                limit("5-hour", 9.0, 1_000_182, Some(400)),
                limit("weekly", 62.0, 9_000_182, Some(400)),
            ],
        );
        // An undated reading, which may predate a reset, loses to a dated one.
        merge_limits(&mut limits, vec![limit("weekly", 97.0, 9_000_000, None)]);
        // The 5-hour window reset: the new one's reading replaces the old's.
        merge_limits(
            &mut limits,
            vec![limit("5-hour", 1.0, 1_000_000 + 18_000_000, Some(500))],
        );
        // A reading of the window before that changes nothing.
        merge_limits(
            &mut limits,
            vec![limit("5-hour", 30.0, 1_000_000, Some(600))],
        );
        // A window the cache lacks joins.
        merge_limits(
            &mut limits,
            vec![limit("spend limit", 5.0, 9_000_000, Some(400))],
        );
        let shown: Vec<_> = limits
            .iter()
            .map(|limit| (limit.name.as_str(), limit.used_percent, limit.as_of_ms))
            .collect();
        assert_eq!(
            shown,
            [
                ("5-hour", 1.0, Some(500)),
                ("weekly", 63.0, Some(400)),
                ("spend limit", 5.0, Some(400)),
            ]
        );
    }
    #[test]
    fn a_newer_lower_reading_of_the_same_window_replaces_an_early_reset_one() {
        let limit = |used: f64, at: i64| Limit {
            name: "weekly".into(),
            scope: None,
            used_percent: used,
            window_minutes: Some(10080),
            resets_at_ms: Some(9_000_000),
            as_of_ms: Some(at),
        };
        // An idle session's headers from before the reset, then the cache after.
        let mut limits = vec![limit(97.0, 100)];
        merge_limits(&mut limits, vec![limit(3.0, 400)]);
        assert_eq!(
            (limits[0].used_percent, limits[0].as_of_ms),
            (3.0, Some(400))
        );
        // Read the other way round, the newer still holds.
        let mut limits = vec![limit(3.0, 400)];
        merge_limits(&mut limits, vec![limit(97.0, 100)]);
        assert_eq!(
            (limits[0].used_percent, limits[0].as_of_ms),
            (3.0, Some(400))
        );
        // An idle session's undated 97% loses to a dated 3%, in either order.
        let undated = Limit {
            as_of_ms: None,
            ..limit(97.0, 0)
        };
        for mut limits in [vec![limit(3.0, 400)], vec![undated.clone()]] {
            let other = if limits[0].as_of_ms.is_some() {
                undated.clone()
            } else {
                limit(3.0, 400)
            };
            merge_limits(&mut limits, vec![other]);
            assert_eq!(
                (limits[0].used_percent, limits[0].as_of_ms),
                (3.0, Some(400))
            );
        }
    }
    #[test]
    fn plans_read_as_claude_code_names_them() {
        assert_eq!(plan_name("claude_max", "default_claude_max_20x"), "max 20x");
        assert_eq!(plan_name("claude_max", "default_claude_max_5x"), "max 5x");
        assert_eq!(plan_name("claude_pro", "default_claude_pro"), "pro");
        assert_eq!(plan_name("claude_team", ""), "team");
        assert_eq!(plan_name("claude_pro", "default_claude_max_20x"), "pro");
    }

    #[test]
    fn launches_detects_claude_past_env_prefixes() {
        assert!(launches(&["claude", "--resume", "x"]));
        assert!(launches(&[
            "/usr/bin/env",
            "A=1",
            "/home/u/.local/bin/claude"
        ]));
        // Profile and harness-environment launches, as `append_command` builds them.
        assert!(launches(&[
            "env",
            "--",
            "VENDETTA_SESSION_PROFILE=55d7d862-9829-456c-929d-09bcea736f52",
            "/home/u/.local/bin/claude",
            "--model=opus"
        ]));
        assert!(!launches(&["omp", "--provider", "claude"]));
        assert!(!launches(&["env", "A=1"]));
        assert!(!launches(&["env", "--", "A=1", "omp"]));
    }

    #[test]
    fn trust_marks_only_the_root_and_keeps_everything_else() {
        let directory = crate::test_support::tempdir().unwrap();
        let config = directory.path().join(".claude.json");
        fs::write(&config, r#"{"other":1,"projects":{"/a":{"x":2}}}"#).unwrap();
        fs::set_permissions(&config, fs::Permissions::from_mode(0o600)).unwrap();
        trust(&config, Path::new("/a")).unwrap();
        trust(&config, Path::new("/b")).unwrap();
        let value: Value = serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
        assert_eq!(value["other"], 1);
        assert_eq!(value["projects"]["/a"]["x"], 2);
        assert_eq!(value["projects"]["/a"]["hasTrustDialogAccepted"], true);
        assert_eq!(value["projects"]["/b"]["hasTrustDialogAccepted"], true);
        assert_eq!(
            fs::metadata(&config).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(!config.with_extension("json.lock").exists());
        // While Claude holds its lock, the dialog is left to Claude.
        fs::create_dir(config.with_extension("json.lock")).unwrap();
        assert!(trust(&config, Path::new("/c")).is_err());
    }
}
