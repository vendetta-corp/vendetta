//! The records known to be nobody's words to the agent. A chat deleted while its computer was off
//! goes only when all that came after that are, so what may be somebody's is not listed: no kind
//! nobody looked at, and no text that quotes the user.

use super::{given, interrupted, other_form, tool_block};
use serde_json::Value;
use vendetta_harness::OtherForm;

/// What Claude tells itself in tags of its own.
const TAGS: &[&str] = &[
    "task-notification",
    "local-command-stdout",
    "local-command-stderr",
    "local-command-caveat",
    "bash-stdout",
    "bash-stderr",
    "system-reminder",
];

pub(super) fn quiet(value: &Value) -> bool {
    let text = |value: &Value| value.as_str().is_some_and(tagged);
    match value["type"].as_str().unwrap_or_default() {
        "assistant" => true,
        // Of the session, not of what is said in it.
        "agent-name"
        | "ai-title"
        | "api-request"
        | "api-request-blob"
        | "api-request-route"
        | "api-request-shape"
        | "atis-latch"
        | "call-started"
        | "cost-state"
        | "custom-title"
        | "data-flow-records"
        | "derived-from"
        | "file-history-delta"
        | "file-history-snapshot"
        | "last-prompt"
        | "mode"
        | "permission-mode"
        | "pr-link"
        | "session-owner"
        | "summary"
        | "tools-used" => true,
        "queue-operation" => match value["operation"].as_str() {
            Some("dequeue" | "remove") => true,
            Some("enqueue") => text(&value["content"]),
            _ => false,
        },
        "system" => match value["subtype"].as_str() {
            Some("away_summary" | "compact_boundary" | "stop_hook_summary" | "turn_duration") => {
                true
            }
            Some("local_command") => text(&value["content"]),
            _ => false,
        },
        "attachment" => attachment(&value["attachment"]),
        "user" => user(value),
        _ => false,
    }
}

fn attachment(value: &Value) -> bool {
    match value["type"].as_str().unwrap_or_default() {
        "agent_listing_delta"
        | "auto_mode"
        | "compact_file_reference"
        | "critical_system_reminder"
        | "date"
        | "deferred_tools_delta"
        | "deferred_tools_record"
        | "edited_text_file"
        | "environment"
        | "instructions"
        | "mcp_instructions_delta"
        | "model"
        | "prompt_snapshot"
        | "remote_session_change"
        | "session_context"
        | "silent_turn_reminder"
        | "skill_listing"
        | "task_status" => true,
        // A finished task's notice, or a subagent's report.
        "queued_command" => {
            value["commandMode"] == "task-notification" || value["origin"]["handback"] == true
        }
        _ => false,
    }
}

fn user(value: &Value) -> bool {
    if matches!(other_form(value), Some(OtherForm::Reload)) {
        return true;
    }
    // What the owner sent through Vendetta is theirs, whatever it looks like.
    if given(value) {
        return false;
    }
    if value["isCompactSummary"] == true
        || value["origin"]["handback"] == true
        || interrupted(value)
    {
        return true;
    }
    match &value["message"]["content"] {
        Value::String(text) => {
            tagged(text)
                || (value["isMeta"] == true || value["isSynthetic"] == true)
                    && ["Stop hook feedback", "Base directory for this skill"]
                        .iter()
                        .any(|start| text.starts_with(start))
        }
        // A prompt that joined the turn is a block beside the results; headless
        // Claude also writes synthetic Stop hook feedback as an array of text blocks.
        Value::Array(blocks) => {
            !blocks.is_empty()
                && ((value["isSynthetic"] == true
                    && blocks.iter().all(|b| b["type"] == "text")
                    && blocks
                        .first()
                        .and_then(|b| b["text"].as_str())
                        .is_some_and(|t| t.starts_with("Stop hook feedback")))
                    || (value["toolUseResult"]["answers"].is_null()
                        && value["toolUseResult"]["userModified"] != true
                        && blocks.iter().all(result)))
        }
        _ => false,
    }
}

/// Whether a text is all in Claude's own tags.
fn tagged(text: &str) -> bool {
    let text = text.trim();
    let mut tags = TAGS.iter();
    let opens = |tag: &&str| text.starts_with(&format!("<{tag}>"));
    let closes = |tag: &&str| text.ends_with(&format!("</{tag}>"));
    tags.clone().any(opens) && tags.any(closes) && !text.to_lowercase().contains("the user sent")
}

/// A tool's result without words of the user: those that deny a tool, answer a question, or go
/// with an approval are in its text, and so is that they changed an edit first.
fn result(block: &Value) -> bool {
    let part = |part: &Value| match part["type"].as_str() {
        Some("text") => part["text"].as_str().map(str::to_lowercase),
        Some("image" | "tool_reference") => Some(String::new()),
        _ => None,
    };
    let texts = match &block["content"] {
        Value::Null => Some(Vec::new()),
        Value::String(text) => Some(vec![text.to_lowercase()]),
        Value::Array(parts) => parts.iter().map(part).collect(),
        _ => None,
    };
    let by_user = |text: &String| {
        if block["is_error"] == true {
            return text.contains("the user");
        }
        ["user has", "the user", "your questions"]
            .iter()
            .any(|start| text.trim_start().starts_with(start))
            || text.contains("user said")
            || text.contains("user modified")
            || text.contains("as the user edited it")
    };
    tool_block(block) && texts.is_some_and(|texts| !texts.iter().any(by_user))
}
