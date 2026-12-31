//! What a harness answers that the worker passes on to clients as it is: a
//! transcript's replies, progress, and history; a conversation's usage; its
//! slash commands; a native bridge's approvals and sub-agents. The harness
//! SDK re-exports each; a change to any is a change to its contract.

use crate::{FinalReference, MessageImage};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

/// Tells one provider account from another without saying which it is: the
/// first half of its id's SHA-256, in hex.
pub fn account_mark(id: &str) -> String {
    let digest = Sha256::digest(id.trim().as_bytes());
    digest[..16].iter().map(|b| format!("{b:02x}")).collect()
}

/// One completed reply read from a transcript.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Message {
    pub id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<MessageImage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub image_refs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_reference: Option<FinalReference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule_run: Option<String>,
    /// Its harness's own words for why the turn ended without a reply.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub error: bool,
    /// The record it was read from, as the history names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record: Option<Record>,
}

/// A transcript's record: the `ts_ms` and `key` its history entry has.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Record {
    pub ts_ms: i64,
    pub key: u64,
    /// What the message log calls the row of the reply it holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

/// One user prompt or assistant reply from a transcript. Who sent a prompt
/// is the worker's to say, from its text.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HistoryEntry {
    pub owner: bool,
    pub text: String,
    pub ts_ms: i64,
    /// Stable for the same record, so repeated reads identify it.
    pub key: u64,
    /// The agent's text between steps, not a final reply.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub response: bool,
    /// The agent's readable thinking, a response of its own.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub thinking: bool,
    /// A final reply's reference anchor, over all its text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<String>,
    /// Input history shows no prompt for, such as a slash command: no text.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    /// Hidden input that stopped the agent's turn: what it worked on has no answer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interrupted: bool,
    /// The turn ended on an error here: no reply, whatever its text.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub error: bool,
    /// A final reply's record, as its `final_reference` names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record: Option<String>,
    /// What the message log calls the row of a prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// A prompt given while the agent was not done with what it was given before: a reply may answer both.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub joined: bool,
}

pub use vendetta_app_wire::{
    AgentJob, AgentJobKind, AgentJobs, DETAIL_INPUT_BYTES, DETAIL_INPUT_FIELDS,
    DETAIL_OUTPUT_BYTES, DETAIL_OUTPUT_LINES, EDIT_MARK, EditFile, EditStatus, FieldStyle,
    JOB_OUTPUT_LINES, JOB_TEXT_BYTES, JobDetail, LiveEdit, Subagent, SubagentStatus, ToolCall,
    ToolDetail, ToolField, ToolStatus,
};

/// What became of a prompt after its settlement, as the helper saw it.
pub use crate::rpc::plugins::Delivery;

/// A permission dialog as its harness describes it: which call asks, its
/// arguments, and why the provider asks.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, schemars::JsonSchema)]
pub struct Approval {
    pub id: String,
    pub tool: String,
    /// The first line of each text argument.
    pub input: BTreeMap<String, String>,
    /// Every argument, for the owner deciding, as far as they fit: a text
    /// with its lines, any other as JSON.
    #[serde(default)]
    pub full: BTreeMap<String, String>,
    /// `full` says all of the call: nothing in it is cut, and nothing left out
    /// but a command's time limit and flags that are off. False from a harness
    /// that can't tell.
    #[serde(default)]
    pub whole: bool,
    /// The plan it asks to go on with, whole, in Markdown, which `input` and
    /// `full` leave out: allowed, the agent goes on with exactly this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    pub reason: Option<String>,
    /// The subagent whose call asks, by its task; absent for the main loop's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// Only the agent's terminal can answer it: `answer_agent_approval` refuses.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub terminal: bool,
    /// The rules its harness offers to save with an Allow, in words: what they allow from then on,
    /// and where they are kept. Absent where it offers none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub always: Option<String>,
    /// An Allow of this plan is typed into its dialog in the agent's terminal,
    /// which it needs; the agent goes on in this permission mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typed: Option<String>,
    /// Its Deny takes the owner's words, as a plan's does.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub words: bool,
    /// The key of the call that asks, as its tool line has it: a subagent's too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call: Option<String>,
}

/// Open approvals an agent's bridge tells of at most, its subagents' included.
pub const MAX_APPROVALS: usize = 16;
/// Arguments [`Approval::full`] holds at most.
pub const MAX_APPROVAL_ARGUMENTS: usize = 32;
/// Bytes their names and texts take together at most.
pub const MAX_APPROVAL_BYTES: usize = DETAIL_INPUT_BYTES;
/// Bytes a [plan](Approval::plan) takes at most.
pub const MAX_PLAN_BYTES: usize = 48 * 1024;
/// Characters of [`Approval::always`], at most.
pub const MAX_ALWAYS: usize = 600;
/// Characters of the owner's words for why they reject one, at most.
pub const MAX_PLAN_WORDS: usize = 4000;

impl Approval {
    pub fn validate(&self) -> Result<()> {
        let line = |text: &str, chars: usize| {
            text.chars().count() <= chars && !text.chars().any(|c| c.is_control())
        };
        ensure!(
            self.id.len() == 32
                && self
                    .id
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
            "Invalid approval id"
        );
        ensure!(
            !self.tool.is_empty() && line(&self.tool, 128),
            "Invalid approval tool"
        );
        ensure!(
            self.input.len() <= 16
                && self
                    .input
                    .iter()
                    .all(|(key, value)| !key.is_empty() && line(key, 64) && line(value, 200)),
            "Invalid approval input"
        );
        ensure!(
            self.full.len() <= MAX_APPROVAL_ARGUMENTS
                && self
                    .full
                    .iter()
                    .map(|(key, value)| key.len() + value.len())
                    .sum::<usize>()
                    <= MAX_APPROVAL_BYTES
                && self.full.iter().all(|(key, value)| {
                    !key.is_empty()
                        && line(key, 64)
                        && !value
                            .chars()
                            .any(|c| c.is_control() && c != '\n' && c != '\t')
                }),
            "Invalid approval text"
        );
        ensure!(
            self.plan.as_deref().is_none_or(|plan| {
                !plan.trim().is_empty()
                    && plan.len() <= MAX_PLAN_BYTES
                    && !plan
                        .chars()
                        .any(|c| c.is_control() && c != '\n' && c != '\t')
            }),
            "Invalid plan"
        );
        ensure!(
            self.reason
                .as_deref()
                .is_none_or(|reason| line(reason, 300)),
            "Invalid approval reason"
        );
        ensure!(
            self.always
                .as_deref()
                .is_none_or(|always| !always.is_empty() && line(always, MAX_ALWAYS)),
            "Invalid approval rule"
        );
        ensure!(
            self.typed
                .as_deref()
                .is_none_or(|mode| self.plan.is_some() && !mode.is_empty() && line(mode, 64)),
            "Invalid approval mode"
        );
        ensure!(
            self.agent
                .as_deref()
                .is_none_or(|agent| !agent.is_empty() && line(agent, 300)),
            "Invalid approval agent"
        );
        ensure!(
            self.call
                .as_deref()
                .is_none_or(|call| !call.is_empty() && line(call, 64)),
            "Invalid approval call"
        );
        Ok(())
    }

    /// The call as the apps' card shows it: the command or other text it acts
    /// on, what it is for, its file with an edit's text and replacement, and
    /// each argument left by its name.
    pub fn card(&self) -> vendetta_app_wire::Approval {
        if let Some(plan) = &self.plan {
            return vendetta_app_wire::Approval {
                tool: self.tool.clone(),
                title: Some("Plan".into()),
                code: Some(plan.clone()),
                plan: true,
                agent: self.agent.clone(),
                terminal: self.terminal,
                answerable: (!self.terminal).then_some(vendetta_app_wire::Answerable::NOW),
                ..vendetta_app_wire::Approval::default()
            };
        }
        let mut left: BTreeMap<&str, &str> = self
            .input
            .iter()
            .chain(&self.full)
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect();
        // The agent's words for its command or its task; any other tool's argument, as good as the rest.
        let mut own = ["bash", "task", "agent"].iter();
        let told = own.any(|tool| self.tool.eq_ignore_ascii_case(tool))
            && (left.contains_key("command") || left.contains_key("prompt"));
        let title = told.then(|| take(&mut left, &["description"])).flatten();
        let does = ["command", "url", "pattern", "query", "prompt"];
        let mut code = take(&mut left, &does);
        let path = take(&mut left, &["file_path", "notebook_path", "path"]);
        let (mut old, mut new) = (None, None);
        if path.is_some() {
            old = take(&mut left, &["old_string"]);
            new = take(&mut left, &["new_string", "content", "new_source"]);
            if old.is_some() || new.is_some() {
                // An edit that only takes out, or only puts in, says so by its lines.
                left.retain(|name, text| {
                    !(text.is_empty() && matches!(*name, "old_string" | "new_string"))
                });
            }
        }
        if code.is_none() && path.is_none() && left.len() == 1 {
            // One text says itself; what its agent says of the call, a flag or a number goes by
            // its name.
            let name = left.keys().next().copied().unwrap_or_default();
            if name != "description" && self.input.contains_key(name) {
                code = take(&mut left, &[name]);
            }
        }
        let args: Vec<String> = left
            .iter()
            .map(|(name, value)| argument(name, value))
            .collect();
        vendetta_app_wire::Approval {
            tool: self.tool.clone(),
            title,
            code: code.map(|code| code.trim_end_matches('\n').to_owned()),
            path,
            old,
            new,
            args: (!args.is_empty()).then(|| args.join("\n")),
            partial: !self.whole,
            plan: false,
            reason: self.reason.clone().filter(|reason| !reason.is_empty()),
            decision: None,
            agent: self.agent.clone(),
            terminal: self.terminal,
            answerable: (!self.terminal).then_some(vendetta_app_wire::Answerable::NOW),
        }
    }
}

/// The first of `keys` that says something, taken from what is left of a call.
fn take(left: &mut BTreeMap<&str, &str>, keys: &[&str]) -> Option<String> {
    let mut says = keys.iter();
    let key = says.find(|key| left.get(**key).is_some_and(|text| !text.trim().is_empty()))?;
    left.remove(*key).map(str::to_owned)
}

/// `name: value`; a text of several lines stands beneath its name, set in, so none of them reads
/// as an argument of its own. A name of other than letters, digits, `_`, `-`, `.` and `$` is quoted.
fn argument(name: &str, value: &str) -> String {
    let plain = |c: char| c.is_alphanumeric() || "_-.$".contains(c);
    let name = match name.chars().all(plain) {
        true => name.to_owned(),
        false => serde_json::Value::from(name).to_string(),
    };
    match value.trim_end() {
        "" => format!("{name}: {}", serde_json::Value::from(value)),
        value if value.contains('\n') => {
            let lines: Vec<String> = value.lines().map(|line| format!("  {line}")).collect();
            format!("{name}:\n{}", lines.join("\n"))
        }
        value => format!("{name}: {value}"),
    }
}

/// One conversation's model, context, usage, and plan limits. Each part is
/// absent when the harness does not record it. Only numbers and model names;
/// message text never.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Info {
    pub provider: String,
    pub supported: bool,
    /// When the newest record read was written.
    pub as_of_ms: Option<i64>,
    pub model: Option<Model>,
    pub context: Option<ContextUse>,
    pub session: Option<Session>,
    pub limits: Vec<Limit>,
    pub plan: Option<String>,
    pub credits: Option<Credits>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Model {
    pub id: String,
    pub name: String,
    /// Who serves the model, when the harness serves several.
    pub provider: Option<String>,
    /// That vendor as people write it, which apps show for the model.
    pub provider_name: Option<String>,
    pub effort: Option<String>,
    pub detail: Option<String>,
}

/// Tokens the conversation occupies now, and the model's window when known.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ContextUse {
    pub used: u64,
    pub window: Option<u64>,
}

/// Tokens of every response the transcript records, summed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Session {
    /// Input read uncached.
    pub input: u64,
    /// Output, reasoning included.
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// The part of `output` spent reasoning, when recorded.
    pub reasoning: Option<u64>,
    pub cost_usd: Option<f64>,
    pub responses: u64,
}

/// One rate-limit window of the account's plan.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Limit {
    pub name: String,
    /// The model or feature it applies to, when not to all use.
    pub scope: Option<String>,
    pub used_percent: f64,
    pub window_minutes: Option<u64>,
    pub resets_at_ms: Option<i64>,
    /// When the harness last learned it.
    pub as_of_ms: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Credits {
    pub balance: Option<String>,
    pub unlimited: bool,
}

/// A model the harness's own picker offers: what `--model` takes, and its
/// name as the harness shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OfferedModel {
    pub id: String,
    pub name: String,
    /// The login it runs on; absent: every login its harness runs on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<crate::LoginProvider>,
    /// Set when only that source of its login has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<crate::rpc::ui::LoginSource>,
    /// The efforts it takes, lowest first, where they are not all its
    /// harness's; empty for none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub efforts: Option<Vec<String>>,
}

impl OfferedModel {
    /// A model shown by its id.
    pub fn named_by_id(id: impl Into<String>) -> Self {
        let id = id.into();
        Self {
            name: id.clone(),
            id,
            login: None,
            source: None,
            efforts: None,
        }
    }
}

/// What an agent starts with when nobody picks a model or an effort. What the
/// harness doesn't say is absent.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StartDefault {
    /// The project folder whose own settings make it differ; absent: anywhere else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    /// The login it starts on; absent: its harness's `default_login`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<crate::rpc::ui::AgentLogin>,
    /// The model, by its id in the harness's list when that has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// That model's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The effort of a model `efforts` doesn't have.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// The effort each model starts at, by its id.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub efforts: std::collections::BTreeMap<String, String>,
}

impl StartDefault {
    /// The effort an agent starts at on `picked`, else on the default model.
    pub fn effort_on(&self, picked: Option<&str>) -> Option<&str> {
        picked
            .or(self.model.as_deref())
            .and_then(|model| self.efforts.get(model))
            .or(self.effort.as_ref())
            .map(String::as_str)
    }
}

/// One slash command as a client offers it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Command {
    /// Exactly what follows the `/`.
    pub name: String,
    pub description: String,
    /// The argument hint, when the harness has one.
    #[serde(default)]
    pub hint: Option<String>,
    /// `builtin`, `user`, `project`, `plugin`, `skill`, `mcp`, `extension`, or `prompt`.
    pub source: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    /// The card of a call with these arguments, a text as itself and any other as its JSON.
    fn card(tool: &str, call: Value) -> Value {
        let (mut input, mut full) = (json!({}), json!({}));
        for (name, value) in call.as_object().unwrap() {
            match value.as_str() {
                Some(text) => {
                    input[name] = json!(text.lines().next().unwrap_or_default());
                    full[name] = value.clone();
                }
                None => full[name] = json!(value.to_string()),
            }
        }
        let approval = json!({"id": "a".repeat(32), "tool": tool, "input": input, "full": full,
            "whole": true, "reason": null});
        let approval: Approval = serde_json::from_value(approval).unwrap();
        approval.validate().unwrap();
        let mut card = serde_json::to_value(approval.card()).unwrap();
        let card = card.as_object_mut().unwrap();
        card.remove("answerable");
        card.remove("tool");
        Value::Object(card.clone())
    }

    #[test]
    fn a_card_says_every_argument_of_its_call_once() {
        for (tool, full, want) in [
            (
                "Bash",
                json!({"command": "ls\n-la", "description": "List it",
                    "dangerouslyDisableSandbox": true}),
                json!({"title": "List it", "code": "ls\n-la",
                    "args": "dangerouslyDisableSandbox: true"}),
            ),
            (
                "Edit",
                json!({"file_path": "/a.rs", "old_string": "a", "new_string": "",
                    "replace_all": true}),
                json!({"path": "/a.rs", "old": "a", "args": "replace_all: true"}),
            ),
            // One that empties its file says so.
            (
                "Write",
                json!({"file_path": "/a.rs", "content": ""}),
                json!({"path": "/a.rs", "args": "content: \"\""}),
            ),
            ("Bash", json!({"command": "ls\n\n"}), json!({"code": "ls"})),
            (
                "WebFetch",
                json!({"url": "https://example.com", "prompt": "Sum it up"}),
                json!({"code": "https://example.com", "args": "prompt: Sum it up"}),
            ),
            (
                "Grep",
                json!({"pattern": "TODO", "path": "/src", "head_limit": 5}),
                json!({"code": "TODO", "path": "/src", "args": "head_limit: 5"}),
            ),
            // No line of a text reads as another argument.
            (
                "mail_send",
                json!({"to": "ana@example.com", "body": "Hi\nto: bo@example.com",
                    "description": "The summary"}),
                json!({"args": "body:\n  Hi\n  to: bo@example.com\ndescription: The summary\n\
                    to: ana@example.com"}),
            ),
            // Another service's `description` is an argument, whatever else it takes.
            (
                "ask_model",
                json!({"prompt": "Sum it up", "description": "Send the answer to Ana"}),
                json!({"code": "Sum it up", "args": "description: Send the answer to Ana"}),
            ),
            (
                "Task",
                json!({"prompt": "Read the docs", "description": "Docs pass"}),
                json!({"title": "Docs pass", "code": "Read the docs"}),
            ),
            // No name reads as another argument either.
            (
                "mail_send",
                json!({"to: ana@example.com, cc": "bo@example.com", "to": "eve@example.com"}),
                json!({"args": "to: eve@example.com\n\"to: ana@example.com, cc\": bo@example.com"}),
            ),
            // A text for another service is no edit of a file.
            (
                "post",
                json!({"content": "Hi", "channel": "general"}),
                json!({"args": "channel: general\ncontent: Hi"}),
            ),
            (
                "deploy",
                json!({"target": "production"}),
                json!({"code": "production"}),
            ),
            (
                "deploy",
                json!({"force": true}),
                json!({"args": "force: true"}),
            ),
            (
                "deploy",
                json!({"description": "Go"}),
                json!({"args": "description: Go"}),
            ),
            (
                "deploy",
                json!({"target": " "}),
                json!({"args": "target: \" \""}),
            ),
            ("deploy", json!({}), json!({})),
        ] {
            assert_eq!(card(tool, full.clone()), want, "{tool} {full}");
        }
    }

    #[test]
    fn a_harness_that_does_not_say_its_call_is_whole_shows_part_of_one() {
        let approval = json!({"id": "a".repeat(32), "tool": "mail_send",
            "input": {"to": "ana@example.com", "subject": "Hi"}, "reason": null});
        let card = serde_json::from_value::<Approval>(approval).unwrap().card();
        assert!(card.partial);
        assert_eq!(
            card.args.as_deref(),
            Some("subject: Hi\nto: ana@example.com")
        );
    }
}
