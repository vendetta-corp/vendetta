//! `vendetta-harness-agy hook`, which agy runs for each event of the plugin
//! `install` writes: it records what the event says of the agent's status,
//! and answers agy where Vendetta adds to a root conversation. A
//! conversation's start and each turn's first model call carry the owner's
//! note and workflows; a final reply whose `vendetta://` links open nothing is
//! sent back once; a `vendetta.toml` a tool wrote is checked. A subagent's
//! events are no status and get nothing. It never fails agy: any failure
//! prints nothing, which agy reads as no answer.

use crate::Agy;
use serde_json::{Value, json};
use std::{
    io::{Read, Seek, SeekFrom},
    path::Path,
    time::Duration,
};
use vendetta_harness::HookStatus;
use vendetta_protocol::{State, history::Activity};

/// What tells the owner's agents of Vendetta; the `vendetta` skill says the rest.
pub const OWNER_NOTE: &str = "The owner may follow and answer this session away from this terminal, from their phone or another host, through Vendetta (its app, web client, Telegram, or Discord). Read the `vendetta` skill before sending them an image, asking them a question, building a page, setting an alert or timer, or scheduling a follow-up.";

/// How long one call to the worker may take.
const WORKER_LIMIT: Duration = Duration::from_secs(3);
/// How far back from its end a transcript is read for the last reply.
const TAIL: u64 = 2 * 1024 * 1024;
/// Where the digest of the workflows a conversation was given is kept,
/// under its artifact folder, as agy's hook guide has hooks keep state.
const GIVEN: &str = "scratch/.vendetta-workflows";
/// Marks a Stop whose reply goes back for its links.
const CONTINUES: &str = "vendettaContinues";

pub fn run() {
    let mut raw = Vec::new();
    if std::io::stdin()
        .take(vendetta_harness::hooks::MAX_HOOK_INPUT as u64 + 1)
        .read_to_end(&mut raw)
        .is_err()
    {
        return;
    }
    let Ok(mut value) = serde_json::from_slice::<Value>(&raw) else {
        return;
    };
    if !root(&value) {
        return;
    }
    let answer = answer(&value);
    if answer
        .as_ref()
        .is_some_and(|answer| answer["decision"] == "continue")
    {
        value[CONTINUES] = json!(true);
    }
    if let Err(error) = record(&mut value) {
        eprintln!("{error:#}");
    }
    if let Some(answer) = answer {
        println!("{answer}");
    }
}

/// The event is the root conversation's, not a subagent's.
fn root(value: &Value) -> bool {
    let id = value["conversationId"].as_str().unwrap_or_default();
    let root = value["rootConversationId"].as_str().unwrap_or(id);
    !id.is_empty() && (root.is_empty() || root == id)
}

/// Writes the agent's status record, named as the harness SDK reads hooks.
fn record(value: &mut Value) -> anyhow::Result<()> {
    value["session_id"] = value["conversationId"].clone();
    value["hook_event_name"] = value["hookEventName"].clone();
    let raw = serde_json::to_vec(value)?;
    if let Some(mut record) = vendetta_harness::hooks::observe(&Agy, &raw)? {
        // Its questions are answered off its screen, never as native ones.
        record.question_pending = Some(false);
        record.write(&vendetta_protocol::state_directory())?;
    }
    Ok(())
}

/// What one event says of the agent.
pub fn status(event: &str, value: &Value) -> Option<HookStatus> {
    let new = |state, detail: &str, activity| Some(HookStatus::new(state, detail, activity));
    match event {
        "SessionStart" => new(State::Idle, "Ready for a prompt", Activity::Started),
        "PreInvocation" | "PostInvocation" => new(State::Running, "Working", Activity::Working),
        "PreToolUse" => match value["toolCall"]["name"].as_str().unwrap_or_default() {
            "ask_question" => new(State::Input, "Question needs an answer", Activity::Input),
            "ask_permission" | "ask_custom_permission" => {
                new(State::Input, "Permission needed", Activity::Input)
            }
            tool => new(
                State::Running,
                &format!("Tool: {}", tool_name(tool)),
                Activity::Working,
            ),
        },
        "PostToolUse" => new(State::Running, "Tool complete", Activity::Working),
        "Stop" => {
            let error = value["error"]
                .as_str()
                .unwrap_or_default()
                .to_ascii_lowercase();
            if value[CONTINUES] == true {
                new(State::Running, "Working", Activity::Working)
            } else if value["terminationReason"] == "USER_CANCELED" {
                new(State::Idle, "Interrupted", Activity::Interrupted)
            } else if error.contains("resource_exhausted") || error.contains("quota") {
                new(State::Limited, "Usage limit reached", Activity::Limited)
            } else if value["terminationReason"] == "ERROR" {
                new(State::Input, "Agent error · ready for you", Activity::Error)
            } else if value["fullyIdle"] == false {
                // Work it started runs on: the turn ends with it (agy wakes the
                // agent when it does, and stops again fully idle).
                new(State::Running, "Background work running", Activity::Working)
            } else {
                new(
                    State::Input,
                    "Turn complete · ready for you",
                    Activity::Completed,
                )
            }
        }
        _ => None,
    }
}

/// A tool's name as a status shows it: agy's own names, nothing else.
fn tool_name(tool: &str) -> &str {
    if !tool.is_empty()
        && tool.len() <= 64
        && tool
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-.".contains(&byte))
    {
        tool
    } else {
        "a tool"
    }
}

/// What the hook prints for agy, if anything.
fn answer(value: &Value) -> Option<Value> {
    match value["hookEventName"].as_str()? {
        "SessionStart" => {
            let workflows = workflows();
            let mut text = OWNER_NOTE.to_owned();
            if let Some((digest, workflows)) = &workflows {
                remember(value, digest);
                if !workflows.is_empty() {
                    text = format!("{text}\n\n{workflows}");
                }
            }
            Some(system_message(&text))
        }
        "PreInvocation" if value["invocationNum"].as_u64() == Some(0) => {
            let (digest, text) = workflows()?;
            let given = given(value);
            if given.as_deref() == Some(digest.as_str()) {
                return None;
            }
            remember(value, &digest);
            // Nothing given yet and nothing to give: nothing to say.
            if given.is_none() && text.is_empty() {
                return None;
            }
            Some(system_message(&if text.is_empty() {
                "The owner's workflows given to this session earlier no longer apply.".to_owned()
            } else {
                format!(
                    "The owner's workflows for this session, in place of any given earlier:\n\n{text}"
                )
            }))
        }
        "Stop" => {
            let once = value["executionNum"].as_u64() == Some(0)
                && value["continuationActive"] != true
                && value["terminationReason"] == "NO_TOOL_CALL";
            if !once {
                return None;
            }
            let reply = last_reply(Path::new(value["transcriptPath"].as_str()?))?;
            let unresolved = broken_links(&reply);
            (!unresolved.is_empty())
                .then(|| json!({"decision": "continue", "reason": links_notice(&unresolved)}))
        }
        "PostToolUse" if value["error"].as_str().unwrap_or_default().is_empty() => {
            let path = project_file(value)?;
            let error = project_error(&path)?;
            Some(json!({"overwriteResult": format!(
                "Wrote {path}. Vendetta: this vendetta.toml does not check: {error}"
            )}))
        }
        _ => None,
    }
}

fn system_message(text: &str) -> Value {
    json!({"injectSteps": [{"systemMessage": {"systemMessage": text}}]})
}

/// A call to the worker this hook's agent runs under.
fn worker(method: &str, arguments: Value) -> Option<Value> {
    let socket = vendetta_protocol::socket_path().ok()?;
    let client = vendetta_protocol::Client::connect(&socket, "agy-hook").ok()?;
    client.call_timeout(method, arguments, WORKER_LIMIT).ok()
}

/// The owner's workflows for this agent: their digest and text.
fn workflows() -> Option<(String, String)> {
    let answer = worker("agent_instructions", json!({}))?;
    let digest = answer["digest"].as_str()?.to_owned();
    let text = answer["text"]
        .as_str()
        .unwrap_or_default()
        .trim()
        .to_owned();
    Some((digest, text))
}

fn given(value: &Value) -> Option<String> {
    let folder = value["artifactDirectoryPath"].as_str()?;
    std::fs::read_to_string(Path::new(folder).join(GIVEN))
        .ok()
        .map(|digest| digest.trim().to_owned())
}

fn remember(value: &Value, digest: &str) {
    let Some(folder) = value["artifactDirectoryPath"].as_str() else {
        return;
    };
    let path = Path::new(folder).join(GIVEN);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(path, digest);
}

/// The conversation's last model reply with text, from its transcript's tail.
pub fn last_reply(transcript: &Path) -> Option<String> {
    let mut file = std::fs::File::open(transcript).ok()?;
    let length = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(length.saturating_sub(TAIL)))
        .ok()?;
    let mut tail = String::new();
    file.take(TAIL).read_to_string(&mut tail).ok()?;
    tail.lines().rev().find_map(|line| {
        let record: Value = serde_json::from_str(line).ok()?;
        if record["type"] == "USER_INPUT" {
            return Some(None);
        }
        (record["type"] == "PLANNER_RESPONSE")
            .then(|| {
                record["content"]
                    .as_str()
                    .filter(|text| !text.trim().is_empty())
            })
            .flatten()
            .map(|text| Some(text.to_owned()))
    })?
}

/// The reply's `vendetta://` links that open nothing, as the worker finds them.
fn broken_links(reply: &str) -> Vec<(String, String)> {
    if !reply.to_ascii_lowercase().contains("vendetta://") {
        return Vec::new();
    }
    let text: String = reply.chars().take(262_144).collect();
    worker("check_links", json!({"text": text}))
        .and_then(|answer| answer["unresolved"].as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|item| {
            Some((
                item["link"].as_str()?.to_owned(),
                item["reason"].as_str()?.to_owned(),
            ))
        })
        .take(32)
        .collect()
}

/// What the agent is told of them; begins as `LINKS_NOTICE` does.
pub fn links_notice(unresolved: &[(String, String)]) -> String {
    let mut text = format!("{}\n", vendetta_harness::native::LINKS_NOTICE);
    for (link, reason) in unresolved {
        text.push_str(&format!("- {link}: {reason}\n"));
    }
    text.push_str("Copy the right ones from what `vendetta agent list`, `messages`, `team`, or `vendetta diff list` print, or drop them, then end your turn with your whole reply again: only your last message reaches the owner.");
    text
}

/// The `vendetta.toml` a tool call wrote, by an absolute path.
fn project_file(value: &Value) -> Option<String> {
    let call = &value["toolCall"];
    let writes = matches!(
        call["name"].as_str()?,
        "write_to_file" | "replace_file_content" | "multi_replace_file_content" | "sed_file"
    );
    if !writes {
        return None;
    }
    let cwd = value["cwd"].as_str().unwrap_or("/");
    call["args"].as_object()?.values().find_map(|argument| {
        let named = argument.as_str()?;
        (named == "vendetta.toml" || named.ends_with("/vendetta.toml")).then(|| {
            if named.starts_with('/') {
                named.to_owned()
            } else {
                Path::new(cwd).join(named).to_string_lossy().into_owned()
            }
        })
    })
}

/// Why that file does not check, as the worker checks one.
fn project_error(path: &str) -> Option<String> {
    worker("check_project_file", json!({"path": path}))?["error"]
        .as_str()
        .map(|error| error.chars().take(4000).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(event: &str, value: Value) -> (State, String) {
        let status = status(event, &value).unwrap();
        (status.state, status.detail)
    }

    #[test]
    fn events_read_as_the_agents_state() {
        assert_eq!(state("SessionStart", json!({})).0, State::Idle);
        assert_eq!(
            state("PreInvocation", json!({"invocationNum": 0})).0,
            State::Running
        );
        assert_eq!(
            state(
                "PreToolUse",
                json!({"toolCall": {"name": "run_command", "args": {"CommandLine": "secret"}}})
            ),
            (State::Running, "Tool: run_command".into())
        );
        assert_eq!(
            state("PreToolUse", json!({"toolCall": {"name": "ask_question"}})).0,
            State::Input
        );
        assert_eq!(state("PostToolUse", json!({})).0, State::Running);
        let stop = |extra: Value| {
            let mut value =
                json!({"terminationReason": "NO_TOOL_CALL", "fullyIdle": true, "error": ""});
            value
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            state("Stop", value)
        };
        assert_eq!(
            stop(json!({})),
            (State::Input, "Turn complete · ready for you".into())
        );
        assert_eq!(stop(json!({"fullyIdle": false})).0, State::Running);
        assert_eq!(
            stop(json!({"terminationReason": "USER_CANCELED"})).0,
            State::Idle
        );
        assert_eq!(
            stop(json!({"terminationReason": "ERROR", "error": "RESOURCE_EXHAUSTED: quota"})).0,
            State::Limited
        );
        assert_eq!(
            stop(json!({"terminationReason": "ERROR", "error": "boom"})).0,
            State::Input
        );
        assert_eq!(stop(json!({CONTINUES: true})).0, State::Running);
        assert!(status("Notification", &json!({})).is_none());
    }

    #[test]
    fn a_tools_name_is_shown_and_nothing_else() {
        assert_eq!(tool_name("run_command"), "run_command");
        assert_eq!(tool_name("rm -rf /"), "a tool");
        assert_eq!(tool_name(""), "a tool");
    }

    #[test]
    fn a_subagents_events_are_not_the_roots() {
        assert!(root(
            &json!({"conversationId": "a", "rootConversationId": "a"})
        ));
        assert!(root(&json!({"conversationId": "a"})));
        assert!(!root(
            &json!({"conversationId": "b", "rootConversationId": "a"})
        ));
        assert!(!root(&json!({})));
    }

    #[test]
    fn the_last_reply_is_the_current_turns() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.jsonl");
        let lines = [
            json!({"type": "USER_INPUT", "content": "hi"}),
            json!({"type": "PLANNER_RESPONSE", "content": "see vendetta://x"}),
            json!({"type": "PLANNER_RESPONSE", "tool_calls": [{"name": "run_command"}]}),
            json!({"type": "PLANNER_RESPONSE", "content": "done"}),
        ];
        let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
        std::fs::write(&path, &text).unwrap();
        assert_eq!(last_reply(&path).as_deref(), Some("done"));
        std::fs::write(
            &path,
            format!(
                "{text}{}\n",
                json!({"type": "USER_INPUT", "content": "again"})
            ),
        )
        .unwrap();
        assert_eq!(last_reply(&path), None);
    }

    #[test]
    fn a_written_project_file_is_found_by_its_path() {
        let value = |name: &str, path: &str| json!({"cwd": "/repo", "toolCall": {"name": name, "args": {"TargetFile": path, "CodeContent": "x"}}});
        assert_eq!(
            project_file(&value("write_to_file", "/repo/vendetta.toml")).as_deref(),
            Some("/repo/vendetta.toml")
        );
        assert_eq!(
            project_file(&value("replace_file_content", "vendetta.toml")).as_deref(),
            Some("/repo/vendetta.toml")
        );
        assert_eq!(
            project_file(&value("write_to_file", "/repo/other.toml")),
            None
        );
        assert_eq!(
            project_file(&value("view_file", "/repo/vendetta.toml")),
            None
        );
    }

    #[test]
    fn the_links_notice_sends_the_reply_back() {
        let notice = links_notice(&[("vendetta://x".into(), "no such agent".into())]);
        assert!(vendetta_harness::native::sends_back(&notice));
        assert!(notice.contains("- vendetta://x: no such agent"));
    }
}
