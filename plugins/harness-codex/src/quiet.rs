//! The records known to be nobody's words to the agent. A chat deleted while its computer was off
//! goes only when all that came after that are, so what may be somebody's is not listed: no kind
//! nobody looked at, no answer to a question, and no message of another agent.

use crate::questions;
use serde_json::Value;
use vendetta_harness::Plugin;

/// What Codex tells the agent as a user message, in tags of its own. A shell line of the owner's
/// has one too, and is theirs.
const TAGS: &[&str] = &[
    "<codex_internal_context",
    "<environment_context",
    "<hook_prompt",
    "<subagent_notification",
    "<turn_aborted",
];

pub(crate) fn quiet(value: &Value) -> bool {
    let payload = &value["payload"];
    let kind = payload["type"].as_str().unwrap_or_default();
    match value["type"].as_str().unwrap_or_default() {
        "compacted"
        | "inter_agent_communication_metadata"
        | "session_meta"
        | "token_usage_record"
        | "turn_context"
        | "world_state" => true,
        "event_msg" => match kind {
            "agent_message"
            | "agent_reasoning"
            | "context_compacted"
            | "exec_command_end"
            | "mcp_tool_call_end"
            | "patch_apply_end"
            | "sub_agent_activity"
            | "task_complete"
            | "task_started"
            | "thread_settings_applied"
            | "token_count"
            | "turn_aborted"
            | "view_image_tool_call"
            | "web_search_end" => true,
            "item_completed" => match payload["item"]["type"].as_str().unwrap_or_default() {
                // The owner's `!` line runs as one, whose words are in a message of its own.
                "CommandExecution" => payload["item"]["source"] != "user_shell",
                "AgentMessage"
                | "CollabAgentToolCall"
                | "ContextCompaction"
                | "FileChange"
                | "ImageView"
                | "McpToolCall"
                | "Plan"
                | "Reasoning"
                | "SubAgentActivity" => true,
                _ => false,
            },
            _ => false,
        },
        "response_item" => match kind {
            "custom_tool_call" | "function_call" | "reasoning" | "tool_search_call"
            | "tool_search_output" | "web_search_call" => true,
            "custom_tool_call_output" | "function_call_output" => {
                let text = |id| crate::Codex.result_text(value, id);
                let text = payload["call_id"].as_str().and_then(text);
                text.is_some_and(|text| !questions::holds_answers(&text))
            }
            "message" => match payload["role"].as_str() {
                Some("assistant" | "developer") => true,
                Some("user") => payload["content"].as_array().is_some_and(|blocks| {
                    let own = |block: &Value| {
                        let text = block["text"].as_str().unwrap_or_default();
                        TAGS.iter().any(|tag| text.starts_with(tag))
                            || text.starts_with("# AGENTS.md instructions")
                    };
                    !blocks.is_empty() && blocks.iter().all(own)
                }),
                _ => false,
            },
            _ => false,
        },
        _ => false,
    }
}
