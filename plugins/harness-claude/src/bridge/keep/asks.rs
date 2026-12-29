//! What a headless Claude asks the owner: here its permission dialogs, answered once. Questions,
//! plans and forms are declined with the reason, so that no turn waits for an answer nobody can give.

use super::super::MAX_FATES;
use super::super::wire::{Settlement, fitting};
use super::Desk;
use super::turns::plain;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use vendetta_harness::edits::key_of;
use vendetta_harness::native::{Approval, DialogEnd, MAX_APPROVAL_ARGUMENTS, MAX_APPROVAL_BYTES};

const NO_QUESTION: &str = "The owner can't be asked this way: this agent runs without a terminal. Put the question in your reply and end your turn; they answer with a message.";
const NO_PLAN: &str = "A plan can't be approved this way: this agent runs without a terminal. Put the plan in your reply and end your turn; the owner answers with a message.";
const REFUSED: &str =
    "The owner declined this call from Vendetta. Don't make it again unless they ask for it.";

/// A dialog Claude waits on.
struct Open {
    request: String,
    call: String,
    input: Value,
    shown: Approval,
}

#[derive(Default)]
pub(super) struct Asks {
    /// Oldest first.
    open: Vec<Open>,
}

impl Asks {
    /// For the next keeper ([`super`]): nothing, as Claude itself says again what is open.
    pub(super) fn noted(&self) -> Value {
        Value::Null
    }
    pub(super) fn restore(&mut self, _desk: &mut Desk, _noted: &Value) {}
    pub(super) fn rejoined(&mut self, _desk: &mut Desk, _claude: &Value) {}

    pub(super) fn heard(&mut self, desk: &mut Desk, line: &Value) {
        // Answered another way, or its turn was interrupted.
        if line["type"] == "control_cancel_request" {
            self.open.retain(|open| line["request_id"] != open.request);
            self.show(desk);
        }
        if line["type"] == "system"
            && let Some(mode) = line["permissionMode"].as_str()
        {
            desk.snapshot().permission_mode = Some(mode.to_owned());
        }
    }

    fn show(&self, desk: &mut Desk) {
        let shown = self.open.iter().map(|open| open.shown.clone());
        // The rest show as these are answered.
        desk.snapshot().approvals = fitting(shown);
    }

    /// Claude asks whether a tool may run.
    pub(super) fn tool(&mut self, desk: &mut Desk, request_id: &str, request: &Value) {
        // Said again to a new keeper that read it already.
        if self.open.iter().any(|open| open.request == request_id) {
            return;
        }
        let tool = request["tool_name"].as_str().unwrap_or_default();
        let no = match tool {
            "AskUserQuestion" => Some(NO_QUESTION),
            "ExitPlanMode" => Some(NO_PLAN),
            _ => None,
        };
        if let Some(message) = no {
            let answer = json!({"behavior": "deny", "message": message});
            return desk.reply(request_id, answer);
        }
        let shown = approval(request_id, tool, request);
        if shown.validate().is_err() {
            let message = "Vendetta can't show the owner this call, so it was not run.";
            let answer = json!({"behavior": "deny", "message": message});
            return desk.reply(request_id, answer);
        }
        self.open.push(Open {
            request: request_id.to_owned(),
            call: request["tool_use_id"].as_str().unwrap_or_default().into(),
            input: request["input"].clone(),
            shown,
        });
        self.show(desk);
    }

    /// An MCP server asks for a form.
    pub(super) fn form(&mut self, desk: &mut Desk, request_id: &str) {
        desk.reply(request_id, json!({"action": "decline"}));
    }

    /// The owner's answer to one of them.
    pub(super) fn approve(&mut self, desk: &mut Desk, command: &Value) {
        let id = &command["approval_id"];
        let Some(at) = self.open.iter().position(|open| *id == open.shown.id) else {
            return desk.refuse("That permission dialog is no longer open.");
        };
        let open = self.open.remove(at);
        let allowed = command["allow"] == true;
        let answer = match allowed {
            true => json!({"behavior": "allow", "updatedInput": open.input}),
            false => json!({"behavior": "deny", "message": REFUSED}),
        };
        desk.reply(&open.request, answer);
        let ends = &mut desk.host.dialog_ends;
        if ends.len() >= MAX_FATES {
            ends.pop_front();
        }
        ends.push_back(DialogEnd {
            call: open.call,
            tool: open.shown.tool,
            allowed,
            at_ms: chrono::Utc::now().timestamp_millis(),
            subagent: open.shown.agent.is_some(),
            owner: true,
        });
        desk.host.finish(Settlement::Accepted, None, None);
        self.show(desk);
    }
}

/// `text` as one line of at most `most` characters.
fn line(text: &str, most: usize) -> String {
    let first = text.lines().map(str::trim).find(|line| !line.is_empty());
    first
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(most)
        .collect()
}

/// An argument as the owner reads it: a text with its lines, anything else as JSON, a control
/// character by its code.
fn argument(value: &Value) -> String {
    let text = match value.as_str() {
        Some(text) => text.replace("\r\n", "\n"),
        None => value.to_string(),
    };
    let mut said = String::with_capacity(text.len());
    for c in text.chars() {
        match c.is_control() && !matches!(c, '\n' | '\t') {
            true => said += &format!("\\x{:02x}", c as u32),
            false => said.push(c),
        }
    }
    said
}

/// Every argument as far as they fit, the shortest first, and whether that is all of them.
fn arguments(input: &Map<String, Value>) -> (BTreeMap<String, String>, bool) {
    let mut said: Vec<_> = input
        .iter()
        .map(|(name, value)| (name, argument(value)))
        .collect();
    said.sort_by_key(|(_, text)| text.len());
    let (mut full, mut whole, mut left) = (BTreeMap::new(), true, MAX_APPROVAL_BYTES);
    for (name, mut text) in said {
        let nameable =
            !name.is_empty() && name.chars().count() <= 64 && !name.contains(char::is_control);
        // Room for the name, and for the mark of a cut.
        let room = left.saturating_sub(name.len());
        if !nameable || full.len() >= MAX_APPROVAL_ARGUMENTS || room <= 3 {
            whole = false;
            continue;
        }
        if text.len() > room {
            whole = false;
            text.truncate(text.floor_char_boundary(room - 3));
            text.push('…');
        }
        left -= name.len() + text.len();
        full.insert(name.clone(), text);
    }
    (full, whole)
}

fn approval(request_id: &str, tool: &str, request: &Value) -> Approval {
    let none = Map::new();
    let input = request["input"].as_object().unwrap_or(&none);
    let (full, whole) = arguments(input);
    let lines = input.iter().filter_map(|(name, value)| {
        let plain = full.contains_key(name);
        Some((name.clone(), line(value.as_str().filter(|_| plain)?, 200)))
    });
    Approval {
        id: plain(request_id),
        tool: tool.to_owned(),
        input: lines.take(16).collect(),
        full,
        whole,
        plan: None,
        reason: request["decision_reason"]
            .as_str()
            .map(|reason| line(reason, 300))
            .filter(|reason| !reason.is_empty()),
        agent: request["agent_id"].is_string().then(|| "Sub-agent".into()),
        terminal: false,
        call: request["tool_use_id"].as_str().map(key_of),
    }
}
