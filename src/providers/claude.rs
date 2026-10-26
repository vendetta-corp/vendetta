use super::{ProgressBlocks, SessionLayout, TurnEvent, complete_line, header_identity};
use crate::mcp_messages::{
    MAX_IMAGE_BASE64_BYTES, MAX_IMAGE_BYTES, MAX_IMAGES, MAX_MESSAGE_ID_BYTES, Message,
    MessageImage,
};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use muxscope_protocol::Provider;
use serde_json::Value;
use std::{
    fs,
    io::BufRead,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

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

/// Accept Claude Code's workspace trust dialog for a Muxscope launch, the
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
        let temporary = config.with_extension("json.muxscope");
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

pub(super) fn validate_resume(entry: &crate::history::Entry) -> Result<()> {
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
pub(crate) fn recover_metadata(entry: &mut crate::history::Entry) -> Result<()> {
    let hint = (!entry.session_file.is_empty()).then(|| Path::new(&entry.session_file));
    let path = crate::tmux::resolve_session_file(Provider::Claude, &entry.session_id, hint)?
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

/// Muxscope's mod continues a turn this many times after transient API errors
/// (integrations/claude/hooks/continuation.js); the error after that is shown.
pub(crate) const MAX_CONTINUATIONS: u8 = 3;

/// An API error that ended the turn but may clear on its own; the mod continues the turn.
pub(super) fn transient_error(value: &Value) -> bool {
    root(value)
        && value["type"] == "assistant"
        && value["isApiErrorMessage"] == true
        && matches!(value["error"].as_str(), Some("server_error" | "overloaded"))
}

/// The mod's own prompt that continues such a turn; not the user's input.
fn continuation(value: &Value) -> bool {
    let origin = &value["origin"];
    origin["kind"] == "plugin" && origin["name"] == "muxscope" && origin["asUser"] != true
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
        reminder_key: None,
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
pub(super) fn tool_calls(value: &Value) -> Vec<(&str, &Value)> {
    if !(root(value) && value["type"] == "assistant" && value["message"]["role"] == "assistant") {
        return Vec::new();
    }
    value["message"]["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|block| block["type"] == "tool_use")
        .filter_map(|block| Some((block["name"].as_str()?, &block["input"])))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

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
            "MUXSCOPE_SESSION_PROFILE=55d7d862-9829-456c-929d-09bcea736f52",
            "/home/u/.local/bin/claude",
            "--model=opus"
        ]));
        assert!(!launches(&["omp", "--provider", "claude"]));
        assert!(!launches(&["env", "A=1"]));
        assert!(!launches(&["env", "--", "A=1", "omp"]));
    }

    #[test]
    fn trust_marks_only_the_root_and_keeps_everything_else() {
        let directory = tempfile::tempdir().unwrap();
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
