//! What omp's session records say, in the shape omp writes them: a user's
//! input, a finished reply, tool calls and their results, and the progress a
//! turn shows. The omp harness reads its transcripts with them, and the
//! worker's fixture harness, which writes the same records, does too.

use serde_json::Value;
use std::path::{Path, PathBuf};
use vendetta_harness::{ProgressBlocks, TurnEvent};

/// A transcript's local folder: `NAME/local` beside `NAME.jsonl`.
pub fn local_root(transcript: &Path) -> Option<PathBuf> {
    transcript
        .extension()
        .is_some_and(|extension| extension == "jsonl")
        .then(|| transcript.with_extension("").join("local"))
}

pub fn user(value: &Value) -> bool {
    value["type"] == "message"
        && value["message"]["role"] == "user"
        && value["message"]["synthetic"] != true
}

/// A finished assistant message (OMP rewrites earlier records, so only these close a turn).
fn completed(message: &Value) -> bool {
    message["role"] == "assistant"
        && matches!(message["stopReason"].as_str(), Some("stop" | "length"))
}

pub fn is_final(value: &Value) -> bool {
    completed(&value["message"])
}

pub fn is_tool_result(value: &Value) -> bool {
    value["type"] == "message" && value["message"]["role"] == "toolResult"
}

pub fn reminder_content(value: &Value) -> Option<&Value> {
    user(value).then(|| &value["message"]["content"])
}

/// Where a turn opens or closes; an opened turn's ID is `harness`'s, from
/// the record's offset.
pub fn turn_event(value: &Value, offset: u64, harness: &str) -> TurnEvent {
    if value["type"] != "message" {
        return TurnEvent::None;
    }
    let message = &value["message"];
    if user(value) {
        TurnEvent::Opened(format!("{harness}-user-{offset:016x}"))
    } else if completed(message) {
        TurnEvent::Closed
    } else {
        TurnEvent::None
    }
}

/// The tool call a tool-result record answers.
pub fn result_ids(value: &Value) -> Vec<&str> {
    if !is_tool_result(value) {
        return Vec::new();
    }
    value["message"]["toolCallId"]
        .as_str()
        .into_iter()
        .collect()
}

/// Tool calls of an assistant record as `(id, arguments)`.
pub fn call_inputs(value: &Value) -> Vec<(&str, &Value)> {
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

/// Tool calls of an assistant record with their arguments, or, for one with a stated
/// intent, the whole call, its intent beside its arguments.
pub fn calls(value: &Value) -> Vec<(Option<&str>, &str, &Value)> {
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
                block
            } else {
                &block["arguments"]
            };
            Some((block["id"].as_str(), block["name"].as_str()?, input))
        })
        .collect()
}

/// Assistant reasoning and tool-turn commentary. Tool calls appear only when
/// selected, and only as one-line summaries; tool output never does.
pub fn progress_blocks(value: &Value) -> Option<ProgressBlocks<'_>> {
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
