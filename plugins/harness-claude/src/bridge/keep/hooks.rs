//! The checks and notes a Mod adds to a session, told to a headless Claude over its pipe: links
//! (`Stop`), project files (`PostToolUse`), and the owner's note and workflows
//! (`appendSystemPrompt` in `initialize`).

use super::Desk;
use serde_json::{Value, json};
use std::path::Path;
use vendetta_harness::native;

const STOP_HOOK: &str = "stop";
const POST_HOOK: &str = "post";

/// The `initialize` request for a headless Claude: registers the `Stop` and `PostToolUse` hooks
/// over the pipe and, at start (`workflows` is `Some`), appends the `vendetta` skill note and
/// the workflows that apply to the session.
pub(super) fn initialize(workflows: Option<&str>) -> Value {
    let mut request = json!({
        "subtype": "initialize",
        "hooks": {
            "Stop": [{"matcher": Value::Null, "hookCallbackIds": [STOP_HOOK], "timeout": 10}],
            "PostToolUse": [{"matcher": "Write|Edit|MultiEdit", "hookCallbackIds": [POST_HOOK], "timeout": 10}],
        },
    });
    if let Some(workflows) = workflows {
        request["appendSystemPrompt"] = json!(native::system_prompt(workflows));
    }
    request
}

pub(super) struct Hooks {
    /// The turn or prompt whose final reply was already checked for broken links.
    checked_turn: Option<String>,
    check_links: fn(&str) -> Vec<(String, String)>,
    check_project: fn(&str) -> Option<String>,
}

impl Default for Hooks {
    fn default() -> Self {
        Self {
            checked_turn: None,
            check_links: native::broken_links,
            check_project: native::project_file_error,
        }
    }
}

impl Hooks {
    #[cfg(test)]
    pub(super) fn with_checks(
        check_links: fn(&str) -> Vec<(String, String)>,
        check_project: fn(&str) -> Option<String>,
    ) -> Self {
        Self {
            checked_turn: None,
            check_links,
            check_project,
        }
    }

    /// For the next keeper ([`super`]): only the id of the turn already checked, never any words.
    pub(super) fn noted(&self) -> Value {
        match &self.checked_turn {
            Some(turn) => json!({"checked_turn": turn}),
            None => Value::Null,
        }
    }

    pub(super) fn restore(&mut self, _desk: &mut Desk, noted: &Value) {
        self.checked_turn = noted["checked_turn"].as_str().map(str::to_owned);
    }

    pub(super) fn rejoined(&mut self, _desk: &mut Desk, _claude: &Value) {}

    pub(super) fn heard(&mut self, _desk: &mut Desk, _line: &Value) {}

    /// Answers a `hook_callback` request from Claude; returns whether `Stop` sent the reply back.
    pub(super) fn callback(&mut self, desk: &mut Desk, request_id: &str, request: &Value) -> bool {
        let input = &request["input"];
        let (reply, sent_back) = match request["callback_id"].as_str().unwrap_or_default() {
            STOP_HOOK => self.stop(desk, input),
            POST_HOOK => (self.post_tool_use(input), false),
            _ => (json!({}), false),
        };
        desk.reply(request_id, reply);
        sent_back
    }

    fn stop(&mut self, desk: &mut Desk, input: &Value) -> (Value, bool) {
        if input["agent_id"].is_string() || input["stop_hook_active"] == true {
            return (json!({}), false);
        }
        let turn = input["prompt_id"]
            .as_str()
            .or(desk.snapshot().turn.as_deref())
            .map(str::to_owned);
        if turn.is_some() && self.checked_turn == turn {
            return (json!({}), false);
        }
        self.checked_turn = turn;
        let reply = input["last_assistant_message"].as_str().unwrap_or_default();
        if !reply.to_ascii_lowercase().contains("vendetta://") {
            return (json!({}), false);
        }
        let unresolved = (self.check_links)(reply);
        if unresolved.is_empty() {
            return (json!({}), false);
        }
        (
            json!({
                "decision": "block",
                "reason": native::links_notice(&unresolved),
            }),
            true,
        )
    }

    fn post_tool_use(&self, input: &Value) -> Value {
        let Some(path) = written_project_file(input) else {
            return json!({});
        };
        let Some(error) = (self.check_project)(path) else {
            return json!({});
        };
        json!({
            "hookSpecificOutput": {
                "hookEventName": "PostToolUse",
                "additionalContext": native::project_file_notice(path, &error),
            }
        })
    }
}

/// The `vendetta.toml` a Write or Edit call just wrote, by its absolute path.
fn written_project_file(input: &Value) -> Option<&str> {
    let tool = input["tool_name"].as_str()?;
    if !matches!(tool, "Write" | "Edit" | "MultiEdit") {
        return None;
    }
    let path = input["tool_input"]["file_path"].as_str()?;
    if !path.starts_with('/') {
        return None;
    }
    (Path::new(path).file_name().and_then(|name| name.to_str()) == Some("vendetta.toml"))
        .then_some(path)
}
