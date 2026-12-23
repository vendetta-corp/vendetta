//! One tool call in full, found in a transcript by its line's key: what the
//! owner sees when they expand a tool line. Read back from the transcript's
//! end, within a byte and a time budget; nothing is kept of it.

use anyhow::{Context, Result, ensure};
use serde_json::{Map, Value};
use std::{
    fs::OpenOptions, ops::ControlFlow, os::unix::fs::OpenOptionsExt, path::Path, time::Duration,
};

use super::{Kit, back};
use vendetta_protocol::relayed::{
    DETAIL_INPUT_BYTES, DETAIL_OUTPUT_BYTES, DETAIL_OUTPUT_LINES, ToolDetail, ToolStatus,
};

/// How far back from the transcript's end a call is looked for.
const SCAN_BYTES: u64 = 64 * 1024 * 1024;
/// How long the look may take, below its call's deadline.
pub(crate) const SCAN_TIME: Duration = Duration::from_secs(2);

pub(crate) fn read_tool_detail(
    provider: &Kit,
    session_id: &str,
    hint: Option<&Path>,
    key: &str,
) -> Result<Option<ToolDetail>> {
    ensure!(
        provider.capabilities.transcripts,
        "unsupported: {provider} keeps no transcripts"
    );
    ensure!(
        !session_id.is_empty()
            && !key.is_empty()
            && key.len() <= 32
            && key.bytes().all(|byte| byte.is_ascii_alphanumeric()),
        "invalid: exact session and tool key required"
    );
    let path = provider
        .resolve(session_id, hint)?
        .context("Exact transcript is temporarily unavailable")?;
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path)
        .context("Exact transcript is temporarily unavailable")?;
    let metadata = file.metadata()?;
    ensure!(metadata.is_file(), "Transcript is not a regular file");
    ensure!(
        provider
            .session_metadata_file(&mut file, session_id)
            .is_some(),
        "Transcript header does not match this conversation"
    );
    let mut found = Found::default();
    // A call's result comes after it, so it is met first.
    let (search, len) = (back::For::Chat, metadata.len());
    back::search(search, &file, len, SCAN_BYTES, SCAN_TIME, |_, line| {
        if let Ok(value) = serde_json::from_slice::<Value>(line) {
            found.take(provider, &value, key);
        }
        match found.call {
            Some(_) => ControlFlow::Break(()),
            None => ControlFlow::Continue(()),
        }
    })?;
    Ok(found.detail(provider, key))
}

#[derive(Default)]
struct Found {
    /// The call: its name and whole input.
    call: Option<(String, Value)>,
    /// Its result: the text, and whether it failed.
    result: Option<(Option<String>, bool)>,
}

impl Found {
    fn take(&mut self, provider: &Kit, value: &Value, key: &str) {
        let plugin = provider.plugin;
        // The last result written is the first met.
        if self.result.is_none() {
            // Only a record that answers this call is read further.
            if let Some(id) = provider
                .answered(value)
                .into_iter()
                .find(|id| crate::edits::key_of(id) == key)
            {
                let failed = plugin.failed(value).contains(&id);
                self.result = Some((plugin.result_text(value, id), failed));
            }
        }
        let calls = plugin.full_calls(value);
        if calls.is_empty() {
            return;
        }
        let ids = plugin.call_ids(value);
        for (index, (own, name, input)) in calls.into_iter().enumerate() {
            let id = ids
                .get(index)
                .cloned()
                .flatten()
                .or_else(|| own.map(str::to_owned));
            if id.is_some_and(|id| crate::edits::key_of(&id) == key) {
                self.call = Some((
                    name.to_owned(),
                    provider.plugin.call_input(input).into_owned(),
                ));
            }
        }
    }

    fn detail(self, provider: &Kit, key: &str) -> Option<ToolDetail> {
        let (name, input) = self.call?;
        let (input, input_truncated) = render_input(&input);
        let (status, output) = match self.result {
            Some((text, true)) => (ToolStatus::Failed, text),
            Some((text, false)) => (ToolStatus::Ok, text),
            None if provider.plugin.records_results() => (ToolStatus::Running, None),
            None => (ToolStatus::Ok, None),
        };
        let (output, output_truncated) = match output {
            Some(text) => {
                let (text, cut) = tail(&text);
                (Some(text), cut)
            }
            None => (None, false),
        };
        Some(ToolDetail {
            key: key.to_owned(),
            name,
            status,
            input,
            input_truncated,
            output,
            output_truncated,
        })
    }
}

/// What a tool was given, as the owner would read it: a command as typed,
/// anything else as indented JSON. At most `DETAIL_INPUT_BYTES` of it.
fn render_input(input: &Value) -> (String, bool) {
    let text = match input {
        Value::String(text) => text.clone(),
        Value::Object(map) => match command(map) {
            Some((command, rest)) if rest.is_empty() => command,
            Some((command, rest)) => format!("{command}\n\n{}", pretty(&Value::Object(rest))),
            None => pretty(input),
        },
        other => pretty(other),
    };
    cut_end(text, DETAIL_INPUT_BYTES)
}

fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_default()
}

/// A shell call's command, and the arguments besides it.
fn command(map: &Map<String, Value>) -> Option<(String, Map<String, Value>)> {
    let key = ["command", "cmd"].into_iter().find(|key| {
        map.get(*key).is_some_and(|value| {
            value.is_string()
                || value
                    .as_array()
                    .is_some_and(|items| items.iter().all(Value::is_string))
        })
    })?;
    let text = match &map[key] {
        Value::String(text) => text.clone(),
        Value::Array(items) => items
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(" "),
        _ => return None,
    };
    let mut rest = map.clone();
    rest.remove(key);
    Some((text, rest))
}

/// `text` within `max` bytes, from its start.
fn cut_end(mut text: String, max: usize) -> (String, bool) {
    if text.len() <= max {
        return (text, false);
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    (text, true)
}

/// The end of `text`: its last lines within the line and byte caps.
fn tail(text: &str) -> (String, bool) {
    let text = text.trim_end_matches(['\n', '\r']);
    let lines: Vec<&str> = text.split('\n').collect();
    let mut cut = lines.len() > DETAIL_OUTPUT_LINES;
    let kept = lines[lines.len().saturating_sub(DETAIL_OUTPUT_LINES)..].join("\n");
    if kept.len() <= DETAIL_OUTPUT_BYTES {
        return (kept, cut);
    }
    cut = true;
    let mut start = kept.len() - DETAIL_OUTPUT_BYTES;
    while !kept.is_char_boundary(start) {
        start += 1;
    }
    (kept[start..].to_owned(), cut)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_command_reads_as_typed_and_other_arguments_as_json() {
        let (shell, cut) = render_input(&json!({"command": "cargo test\n--locked"}));
        assert_eq!((shell.as_str(), cut), ("cargo test\n--locked", false));
        let (mixed, _) = render_input(&json!({"command": "ls", "timeout": 5}));
        assert!(
            mixed.starts_with("ls\n\n{") && mixed.contains("\"timeout\": 5"),
            "{mixed}"
        );
        let (args, _) = render_input(&json!({"file_path": "/a", "limit": 3}));
        assert!(args.contains("\n  \"file_path\": \"/a\""), "{args}");
        let (argv, _) = render_input(&json!({"cmd": ["ls", "-la"]}));
        assert_eq!(argv, "ls -la");
    }

    #[test]
    fn a_long_input_keeps_its_start_and_a_long_output_its_end() {
        let (input, cut) = render_input(&json!({"command": "é".repeat(DETAIL_INPUT_BYTES)}));
        assert!(cut && input.len() <= DETAIL_INPUT_BYTES);
        let many: String = (0..100).map(|n| format!("line {n}\n")).collect();
        let (out, cut) = tail(&many);
        assert!(
            cut && out.starts_with("line 60") && out.ends_with("line 99"),
            "{out}"
        );
        let (short, cut) = tail("done\n");
        assert_eq!((short.as_str(), cut), ("done", false));
        let (wide, cut) = tail(&"x".repeat(DETAIL_OUTPUT_BYTES * 2));
        assert!(cut && wide.len() == DETAIL_OUTPUT_BYTES);
    }
}
