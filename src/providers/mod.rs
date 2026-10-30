//! Provider-specific knowledge. Each submodule owns one harness; this module
//! dispatches by provider so callers never match on provider names.

pub(crate) mod claude;
pub(crate) mod codex;
pub(crate) mod commands;
pub(crate) mod detect;
pub(crate) mod info;
pub(crate) mod omp;
pub(crate) mod opencode;
pub(crate) mod sessions;

pub(crate) use sessions::{provider_executable, recover_metadata, resolve_session_file};

use crate::mcp_messages::Message;
use anyhow::{Context, Result, bail, ensure};
use muxscope_protocol::Provider;
use serde_json::Value;
use std::{
    ffi::OsStr,
    fs::File,
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

/// Providers whose transcripts Muxscope can read, resolve, and resume exactly.
pub(crate) fn supports_transcripts(provider: Provider) -> bool {
    provider.has_transcripts()
}

/// Providers Muxscope starts itself; Gemini and Aider are only observed.
pub(crate) const LAUNCHABLE: [Provider; 4] = [
    Provider::Codex,
    Provider::Omp,
    Provider::Claude,
    Provider::OpenCode,
];

/// Providers that launch with and resume under a session capability profile.
pub(crate) fn supports_session_profiles(provider: Provider) -> bool {
    provider.has_session_profiles()
}

/// Providers whose native extension or Mod answers questions and delivers images.
pub(crate) fn supports_native_interaction(provider: Provider) -> bool {
    provider.has_native_interaction()
}

pub(crate) fn safe_session_id(id: &str) -> bool {
    id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.:".contains(&byte))
}

/// A transcript may be unsafe to name even when its text is a valid ID.
pub(crate) fn ensure_session_id(provider: Provider, id: &str) -> Result<()> {
    ensure!(safe_session_id(id), "Unsafe session ID");
    ensure!(
        provider != Provider::Claude || claude::is_session_id(id),
        "Invalid Claude session UUID"
    );
    Ok(())
}

pub(crate) fn session_roots(provider: Provider) -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    match provider {
        Provider::Codex => codex::session_roots(home.as_deref()),
        Provider::Omp => omp::session_roots(home.as_deref()),
        Provider::Claude => claude::session_roots(home.as_deref()),
        _ => Vec::new(),
    }
}

/// How a provider names and nests the transcript of one exact conversation.
pub(crate) struct SessionLayout {
    suffix: String,
    exact_name: bool,
    max_depth: usize,
    skip_directory: Option<&'static str>,
}

impl SessionLayout {
    pub(crate) fn descends(&self, depth: usize, name: &OsStr) -> bool {
        depth < self.max_depth && self.skip_directory.is_none_or(|skip| name != skip)
    }

    pub(crate) fn matches_file(&self, name: &str) -> bool {
        if self.exact_name {
            name == self.suffix
        } else {
            name.ends_with(&self.suffix)
        }
    }
}

pub(crate) fn session_layout(provider: Provider, id: &str) -> Option<SessionLayout> {
    match provider {
        Provider::Codex => Some(codex::session_layout(id)),
        Provider::Omp => Some(omp::session_layout(id)),
        Provider::Claude => Some(claude::session_layout(id)),
        _ => None,
    }
}

pub(crate) fn session_metadata(
    path: &Path,
    provider: Provider,
    id: &str,
) -> Option<(String, String)> {
    if provider == Provider::Claude && !claude::accepts_session_path(path, id) {
        return None;
    }
    let mut file = File::open(path).ok()?;
    session_metadata_file(&mut file, provider, id)
}

pub(crate) fn session_metadata_file(
    file: &mut File,
    provider: Provider,
    id: &str,
) -> Option<(String, String)> {
    file.seek(SeekFrom::Start(0)).ok()?;
    let mut reader = BufReader::new(file.take(2 * 1024 * 1024));
    match provider {
        Provider::Claude => claude::session_header(&mut reader, id),
        Provider::Omp => omp::session_header(&mut reader, id),
        Provider::Codex => codex::session_header(&mut reader, id),
        _ => None,
    }
}

/// A complete (newline-terminated) first line, or nothing.
fn complete_line(reader: &mut impl BufRead) -> Option<String> {
    let mut line = String::new();
    reader
        .read_line(&mut line)
        .ok()
        .filter(|length| *length > 0)?;
    line.ends_with('\n').then_some(line)
}

/// The saved ID and absolute working directory of a header, when they match.
fn header_identity(
    saved_id: &str,
    cwd: &str,
    id: &str,
    valid_id: fn(&str) -> bool,
) -> Option<(String, String)> {
    (valid_id(saved_id)
        && (id.is_empty() || saved_id == id)
        && Path::new(cwd).is_absolute()
        && !cwd.chars().any(char::is_control))
    .then(|| (saved_id.into(), cwd.into()))
}

/// Arguments that resume this exact archived conversation.
pub(crate) fn resume_arguments(entry: &crate::history::Entry) -> Result<Vec<&str>> {
    ensure!(entry.exited, "Only exited history can be restored");
    ensure!(entry.process_exited(), "This agent is still running");
    let provider = Provider::parse(&entry.provider).filter(|provider| {
        matches!(
            provider,
            Provider::Codex | Provider::Omp | Provider::Claude | Provider::OpenCode
        )
    });
    let Some(provider) = provider else {
        bail!("Cannot restore unknown provider: {}", entry.provider);
    };
    let id = &entry.session_id;
    if provider != Provider::Omp || entry.session_file.is_empty() {
        ensure!(
            safe_session_id(id),
            "This history has no safe session ID to resume"
        );
    }
    ensure!(
        !entry.cwd.is_empty()
            && Path::new(&entry.cwd).is_absolute()
            && !entry.cwd.chars().any(char::is_control)
            && Path::new(&entry.cwd).is_dir(),
        "The saved working directory is missing or unavailable: {}",
        entry.cwd
    );
    if provider == Provider::Claude {
        claude::validate_resume(entry)?;
    }
    match provider {
        Provider::Codex => Ok(codex::resume_arguments(id)),
        Provider::Omp => omp::resume_arguments(entry),
        Provider::Claude => resume_session_file(entry),
        _ => Ok(opencode::resume_arguments(id)),
    }
}

/// Resume from the saved transcript file: it must still be an absolute regular file.
fn resume_session_file(entry: &crate::history::Entry) -> Result<Vec<&str>> {
    ensure!(
        Path::new(&entry.session_file).is_absolute()
            && !entry.session_file.chars().any(char::is_control)
            && Path::new(&entry.session_file).is_file(),
        "The saved {} session file is missing or unavailable",
        entry.provider
    );
    Ok(vec!["--resume", &entry.session_file])
}

/// Position of one transcript record within the conversation's turns.
pub(crate) enum TurnEvent {
    None,
    Opened(String),
    Closed,
}

/// Where a record carries user-visible progress and how its blocks are typed.
pub(crate) struct ProgressBlocks<'a> {
    pub(crate) blocks: &'a [Value],
    pub(crate) text_type: &'static str,
    pub(crate) thinking_type: &'static str,
    pub(crate) thinking_field: &'static str,
    pub(crate) commentary: bool,
}

/// Position and size limits for parsing one record into a message.
pub(crate) struct ParseContext<'a> {
    pub(crate) line_start: u64,
    pub(crate) line_hash: u64,
    pub(crate) blob_root: Option<&'a Path>,
    pub(crate) text_end: usize,
}

pub(crate) fn fallback_id(provider: Provider, line_start: u64, line_hash: u64) -> String {
    format!("{provider}-line-{line_start:016x}-{line_hash:016x}")
}

/// OMP and Claude create the transcript only after the first input.
pub(crate) fn defers_baseline(provider: Provider) -> bool {
    matches!(provider, Provider::Omp | Provider::Claude)
}

/// OMP atomically rewrites earlier records during a live turn.
pub(crate) fn rewrites_transcripts(provider: Provider) -> bool {
    provider == Provider::Omp
}

/// Resume after an OMP rewrite only at one unchanged, already consumed record.
pub(crate) fn recover_offset(
    provider: Provider,
    file: &mut File,
    len: u64,
    expected: u64,
) -> Result<Option<u64>> {
    if rewrites_transcripts(provider) {
        omp::recover_offset(file, len, expected)
    } else {
        Ok(None)
    }
}

/// The exact blob store for transcript-referenced images, when the layout proves it.
pub(crate) fn blob_root(provider: Provider, session: &Path, cwd: &str) -> Option<PathBuf> {
    (provider == Provider::Omp)
        .then(|| omp::blob_root(session, cwd))
        .flatten()
}

/// Where the agent's local files live beside its transcript, when the provider has them.
pub(crate) fn local_root(provider: Provider, transcript: &Path) -> Option<PathBuf> {
    (provider == Provider::Omp)
        .then(|| omp::local_root(transcript))
        .flatten()
}

/// Reject a record that cannot belong to this exact conversation.
pub(crate) fn validate_record(
    provider: Provider,
    value: Option<&Value>,
    session_id: &str,
) -> Result<()> {
    if provider != Provider::Claude {
        return Ok(());
    }
    claude::validate_record(
        value.context("Invalid Claude transcript record")?,
        session_id,
    )
}

/// The transcript's own identifier for a record, when it has one.
pub(crate) fn record_id(provider: Provider, value: &Value) -> Option<&str> {
    match provider {
        Provider::Codex => value["payload"]["id"]
            .as_str()
            .or_else(|| value["id"].as_str()),
        Provider::Claude => value["uuid"].as_str(),
        _ => value["id"].as_str(),
    }
}

/// Claude may repeat a final under the same UUID; this identifies it for dedupe.
pub(crate) fn final_uuid(provider: Provider, value: &Value) -> Option<&str> {
    (provider == Provider::Claude && claude::is_final(value))
        .then(|| value["uuid"].as_str())
        .flatten()
}

/// The content blocks of a final answer and the type of its text blocks.
pub(crate) fn final_text_blocks(provider: Provider, value: &Value) -> (&Value, &'static str) {
    if matches!(provider, Provider::Omp | Provider::Claude) {
        (&value["message"]["content"], "text")
    } else {
        (&value["payload"]["content"], "output_text")
    }
}

/// A user input record that appeared after a deferred baseline.
pub(crate) fn is_user_input(provider: Provider, value: &Value) -> bool {
    match provider {
        Provider::Omp => omp::user(value),
        Provider::Claude => claude::user(value),
        _ => false,
    }
}

/// An API error the agent's turn may be continued past.
pub(crate) fn is_transient_error(provider: Provider, value: &Value) -> bool {
    provider == Provider::Claude && claude::transient_error(value)
}

/// Muxscope's own prompt continuing a turn past a transient error.
pub(crate) fn is_continuation(provider: Provider, value: &Value) -> bool {
    provider == Provider::Claude
        && claude::root(value)
        && value["type"] == "user"
        && claude::continuation(value)
}

/// The content of the user record that may carry a scheduled-reminder key.
pub(crate) fn reminder_content(provider: Provider, value: &Value) -> Option<&Value> {
    match provider {
        Provider::Claude => claude::reminder_content(value),
        Provider::Omp => omp::reminder_content(value),
        Provider::Codex => codex::reminder_content(value),
        _ => None,
    }
}

/// An assistant record that completes the turn.
pub(crate) fn is_final_record(provider: Provider, value: &Value) -> bool {
    match provider {
        Provider::Omp => omp::is_final(value),
        Provider::Claude => claude::is_final(value),
        _ => codex::is_final(value),
    }
}

pub(crate) fn turn_event(provider: Provider, value: &Value, offset: u64) -> TurnEvent {
    match provider {
        Provider::Claude => claude::turn_event(value),
        Provider::Omp => omp::turn_event(value, offset),
        Provider::Codex => codex::turn_event(value),
        _ => TurnEvent::None,
    }
}

pub(crate) fn progress_blocks(provider: Provider, value: &Value) -> Option<ProgressBlocks<'_>> {
    match provider {
        Provider::Claude => claude::progress_blocks(value),
        Provider::Omp => omp::progress_blocks(value),
        Provider::Codex => codex::progress_blocks(value),
        _ => None,
    }
}

/// The tool calls a record makes, as `(name, input)`, for one-line summaries.
pub(crate) fn tool_calls(provider: Provider, value: &Value) -> Vec<(&str, &Value)> {
    calls(provider, value)
        .into_iter()
        .map(|(_, name, input)| (name, input))
        .collect()
}

/// A record's tool calls as `(id, name, input)`; the ID pairs each with the
/// record that answers it.
pub(crate) fn calls(provider: Provider, value: &Value) -> Vec<(Option<&str>, &str, &Value)> {
    match provider {
        Provider::Claude => claude::calls(value),
        Provider::Omp => omp::calls(value),
        Provider::Codex => codex::calls(value),
        _ => Vec::new(),
    }
}

/// The IDs of the tool calls a record answers.
pub(crate) fn answered(provider: Provider, value: &Value) -> Vec<&str> {
    match provider {
        Provider::Codex => codex::answered(value),
        _ => result_ids(provider, value),
    }
}

/// The tool-call IDs a tool-result record answers.
pub(crate) fn result_ids(provider: Provider, value: &Value) -> Vec<&str> {
    match provider {
        Provider::Claude => claude::result_ids(value),
        Provider::Omp => omp::result_ids(value),
        _ => Vec::new(),
    }
}

/// Tool calls of a record as `(id, input)`.
pub(crate) fn call_inputs(provider: Provider, value: &Value) -> Vec<(&str, &Value)> {
    match provider {
        Provider::Claude => claude::call_inputs(value),
        Provider::Omp => omp::call_inputs(value),
        _ => Vec::new(),
    }
}

/// A Claude Code style line for one tool call, such as `⏺ Bash(cargo test)`.
pub(crate) fn tool_line(name: &str, input: &Value) -> String {
    match tool_call(name, input) {
        (title, Some(detail)) => format!("⏺ {title}({detail})"),
        (title, None) => format!("⏺ {title}"),
    }
}

/// One tool call's shown name and detail: only the most telling input field
/// survives, as a single shortened line.
pub(crate) fn tool_call(name: &str, input: &Value) -> (String, Option<String>) {
    const LIMIT: usize = 100;
    const KEYS: [&str; 14] = [
        "command",
        "cmd",
        "file_path",
        "pattern",
        "query",
        "url",
        "path",
        "description",
        "intent",
        "prompt",
        "notebook_path",
        "skill",
        "subject",
        "input",
    ];
    let shown = |value: &Value| -> Option<String> {
        match value {
            Value::String(text) => Some(text.clone()),
            Value::Array(items) if items.iter().all(Value::is_string) && !items.is_empty() => Some(
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" "),
            ),
            _ => None,
        }
    };
    let detail = match input {
        Value::Object(fields) => KEYS
            .iter()
            .find_map(|key| fields.get(*key).and_then(shown))
            .or_else(|| fields.values().find_map(shown)),
        other => shown(other),
    };
    let mut title: String = name.chars().take(40).collect();
    if let Some(first) = title.chars().next().filter(char::is_ascii_lowercase) {
        title.replace_range(..1, &first.to_ascii_uppercase().to_string());
    }
    let Some(detail) = detail else {
        return (title, None);
    };
    let mut detail = detail
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .to_owned();
    if let Ok(home) = std::env::var("HOME")
        && !home.is_empty()
    {
        detail = detail.replace(&home, "~");
    }
    if detail.chars().count() > LIMIT {
        detail = detail.chars().take(LIMIT - 1).collect::<String>() + "…";
    }
    (title, Some(detail).filter(|detail| !detail.is_empty()))
}

/// Tool results persist as records of their own; only their images are exported.
pub(crate) fn is_tool_result(provider: Provider, value: &Value) -> bool {
    match provider {
        Provider::Omp => omp::is_tool_result(value),
        Provider::Claude => claude::tool_result(value),
        _ => false,
    }
}

/// The final-answer message of a record.
pub(crate) fn parse_final(
    provider: Provider,
    value: &Value,
    context: &ParseContext<'_>,
) -> Result<Option<Message>> {
    match provider {
        Provider::Omp => omp::parse_final(
            value,
            context.line_start,
            context.line_hash,
            context.blob_root,
            context.text_end,
        ),
        Provider::Codex => Ok(codex::parse_final(
            value,
            context.line_start,
            context.line_hash,
        )),
        Provider::Claude => claude::parse_final(value, context.text_end),
        _ => Ok(None),
    }
}

/// Images from a tool-result record, carrying no tool text or arguments.
pub(crate) fn parse_tool_images(
    provider: Provider,
    value: &Value,
    context: &ParseContext<'_>,
) -> Result<Option<Message>> {
    match provider {
        Provider::Omp => omp::parse_content(
            value,
            context.line_start,
            context.line_hash,
            context.blob_root,
            context.text_end,
            false,
        ),
        Provider::Claude => claude::parse_tool_images(value, context.text_end),
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tool_line_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tool_lines_read_like_claude_code() {
        assert_eq!(
            tool_line("Bash", &json!({"command":"cargo test\nmore","timeout":5})),
            "⏺ Bash(cargo test)"
        );
        assert_eq!(
            tool_line("Read", &json!({"file_path":"/x/src/a.rs","limit":3})),
            "⏺ Read(/x/src/a.rs)"
        );
        assert_eq!(
            tool_line("Grep", &json!({"pattern":"fn main","path":"src"})),
            "⏺ Grep(fn main)"
        );
        assert_eq!(
            tool_line("TodoWrite", &json!({"todos":[{"content":"a"}]})),
            "⏺ TodoWrite"
        );
        assert_eq!(tool_line("exec", &json!(["ls", "-la"])), "⏺ Exec(ls -la)");
        let long = tool_line("Bash", &json!({"command":"x".repeat(300)}));
        assert_eq!(long.chars().count(), "⏺ Bash()".chars().count() + 100);
        assert!(long.ends_with("…)"));
    }
}
