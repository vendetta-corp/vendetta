use super::{
    ProgressBlocks, SessionLayout, TurnEvent, complete_line, header_identity, safe_session_id,
};
use crate::{
    mcp_messages::{MAX_MESSAGE_ID_BYTES, Message},
    titles::Titles,
};
use muxscope_protocol::Provider;
use serde_json::Value;
use std::{
    collections::HashMap,
    io::BufRead,
    path::{Path, PathBuf},
};

pub(super) fn session_roots(home: Option<&Path>) -> Vec<PathBuf> {
    std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| home.map(|home| home.join(".codex")))
        .into_iter()
        .flat_map(|root| [root.join("sessions"), root.join("archived_sessions")])
        .collect()
}

pub(super) fn session_layout(id: &str) -> SessionLayout {
    SessionLayout {
        suffix: format!("-{id}.jsonl"),
        exact_name: false,
        max_depth: 3,
        skip_directory: None,
    }
}

pub(super) fn session_header(reader: &mut impl BufRead, id: &str) -> Option<(String, String)> {
    let header: serde_json::Value = serde_json::from_str(&complete_line(reader)?).ok()?;
    if header["type"] != "session_meta" {
        return None;
    }
    let metadata = &header["payload"];
    header_identity(
        metadata["id"].as_str()?,
        metadata["cwd"].as_str()?,
        id,
        safe_session_id,
    )
}

pub(super) fn resume_arguments(id: &str) -> Vec<&str> {
    vec!["resume", id]
}

/// The Codex thread name for this exact ID, from the session index beside `sessions/`.
pub(crate) fn conversation_title(
    path: &Path,
    id: &str,
    indexes: &mut HashMap<PathBuf, Option<Titles>>,
) -> Option<String> {
    let root = path
        .ancestors()
        .find(|ancestor| {
            ancestor
                .file_name()
                .is_some_and(|name| name == "sessions" || name == "archived_sessions")
        })?
        .parent()?;
    // This map belongs to one history refresh, never to a global or
    // persistent cache. Failed reads are shared within that refresh too.
    if !indexes.contains_key(root) {
        let mut titles = Titles::default();
        let loaded = titles
            .refresh(&root.join("session_index.jsonl"))
            .ok()
            .map(|()| titles);
        indexes.insert(root.to_owned(), loaded);
    }
    Some(indexes.get(root)?.as_ref()?.get(id)?.trim().to_owned())
}

pub(super) fn parse_final(value: &Value, line_start: u64, line_hash: u64) -> Option<Message> {
    if value["type"] != "response_item" {
        return None;
    }
    let payload = &value["payload"];
    if payload["type"] != "message"
        || payload["role"] != "assistant"
        || payload["phase"] != "final_answer"
    {
        return None;
    }
    let text = payload["content"]
        .as_array()?
        .iter()
        .filter(|block| block["type"] == "output_text")
        .filter_map(|block| block["text"].as_str())
        .collect::<String>();
    if text.trim().is_empty() {
        return None;
    }
    let id = payload["id"]
        .as_str()
        .or_else(|| value["id"].as_str())
        .filter(|id| !id.is_empty() && id.len() <= MAX_MESSAGE_ID_BYTES)
        .map(str::to_owned)
        .unwrap_or_else(|| super::fallback_id(Provider::Codex, line_start, line_hash));
    Some(Message {
        id,
        text,
        images: Vec::new(),
        image_refs: Vec::new(),
        final_reference: None,
        reminder_key: None,
    })
}

pub(super) fn reminder_content(value: &Value) -> Option<&Value> {
    if value["type"] == "response_item"
        && value["payload"]["type"] == "message"
        && value["payload"]["role"] == "user"
    {
        Some(&value["payload"]["content"])
    } else if value["type"] == "event_msg" && value["payload"]["type"] == "user_message" {
        Some(&value["payload"]["message"])
    } else {
        None
    }
}

pub(super) fn is_final(value: &Value) -> bool {
    value["payload"]["role"] == "assistant" && value["payload"]["phase"] == "final_answer"
}

pub(super) fn turn_event(value: &Value) -> TurnEvent {
    let payload = &value["payload"];
    if value["type"] == "turn_context"
        || (value["type"] == "event_msg"
            && matches!(
                payload["type"].as_str(),
                Some("task_started" | "turn_started")
            ))
    {
        payload["turn_id"]
            .as_str()
            .filter(|id| !id.is_empty() && id.len() <= MAX_MESSAGE_ID_BYTES)
            .map_or(TurnEvent::None, |id| TurnEvent::Opened(id.to_owned()))
    } else if (value["type"] == "event_msg"
        && matches!(
            payload["type"].as_str(),
            Some("task_complete" | "task_completed" | "turn_completed" | "turn_aborted")
        ))
        || (value["type"] == "response_item"
            && payload["type"] == "message"
            && payload["role"] == "assistant"
            && payload["phase"] == "final_answer")
    {
        TurnEvent::Closed
    } else {
        TurnEvent::None
    }
}

/// A record that is itself a tool call: function, custom tool, or local shell.
pub(super) fn tool_calls(value: &Value) -> Vec<(&str, &Value)> {
    let call = &value["payload"];
    if value["type"] != "response_item" {
        return Vec::new();
    }
    match call["type"].as_str() {
        Some("function_call") => call["name"].as_str().map(|name| (name, &call["arguments"])),
        Some("custom_tool_call") => call["name"].as_str().map(|name| (name, &call["input"])),
        Some("local_shell_call") => Some(("shell", &call["action"]["command"])),
        _ => None,
    }
    .into_iter()
    .collect()
}

/// Readable reasoning summaries and commentary messages; encrypted reasoning is never eligible.
pub(super) fn progress_blocks(value: &Value) -> Option<ProgressBlocks<'_>> {
    if value["type"] != "response_item" {
        return None;
    }
    let message = &value["payload"];
    if message["type"] == "reasoning" {
        Some(ProgressBlocks {
            blocks: message["summary"].as_array()?,
            text_type: "",
            thinking_type: "summary_text",
            thinking_field: "text",
            commentary: false,
        })
    } else if message["type"] == "message"
        && message["role"] == "assistant"
        && message["phase"] == "commentary"
    {
        Some(ProgressBlocks {
            blocks: message["content"].as_array()?,
            text_type: "output_text",
            thinking_type: "",
            thinking_field: "text",
            commentary: true,
        })
    } else {
        None
    }
}
