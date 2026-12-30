//! `vendetta-harness-agy hook`, which agy runs for each event of the plugin
//! `install` writes: it records what the event says of the agent's status,
//! and answers agy where Vendetta adds to a root conversation. A
//! conversation's start and each turn's first model call carry the owner's
//! note and workflows; a final reply whose `vendetta://` links open nothing is
//! sent back once; a `vendetta.toml` a tool wrote is checked. A subagent's
//! events are no status and get nothing. It never fails agy: any failure
//! prints nothing, which agy reads as no answer.

use crate::Agy;
use crate::faults::{self, Fault};
use serde_json::{Value, json};
use std::{
    io::{BufRead, Read, Seek, SeekFrom},
    path::Path,
    time::Duration,
};
use vendetta_harness::{
    HookStatus, Plugin,
    status::{Background, BackgroundKind, MAX_BACKGROUND},
};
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
        if record.state == State::Limited
            && let Some(Fault::Limit(Some(after))) = used_up(value)
        {
            record.limit_resets_ms = Some(faults::resets_ms(after));
        }
        // The owner's prompt the turn answers, the same turn after a brief idle.
        record.turn = turn_of(value, record.state, record.turn.take());
        if ended_with_work(value) {
            record.background = value["transcriptPath"]
                .as_str()
                .map(|path| running_tasks(Path::new(path)))
                .unwrap_or_default();
            if record.background.is_empty() {
                record.background.push(Background {
                    id: "agy-background".into(),
                    kind: BackgroundKind::Task,
                    serving: false,
                    commands: Vec::new(),
                });
            }
        }
        record.write(&vendetta_protocol_rt::state_directory())?;
    }
    Ok(())
}

/// The used-up quota a Stop's error tells of.
fn used_up(value: &Value) -> Option<Fault> {
    faults::limit(value["error"].as_str()?)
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
            let limited = used_up(value).is_some();
            if value[CONTINUES] == true {
                new(State::Running, "Working", Activity::Working)
            } else if value["terminationReason"] == "USER_CANCELED" {
                new(State::Idle, "Interrupted", Activity::Interrupted)
            } else if limited {
                new(State::Limited, "Usage limit reached", Activity::Limited)
            } else if value["terminationReason"] == "ERROR" {
                new(State::Input, "Agent error · ready for you", Activity::Error)
            } else {
                // A turn that leaves work running ends all the same: its record
                // names that work (`ended_with_work`), which keeps it shown
                // running until agy wakes it as the work ends.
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

/// A Stop whose turn ended with work agy started still running (`fullyIdle`
/// false), as `status` reads it a finished turn.
fn ended_with_work(value: &Value) -> bool {
    value["hookEventName"] == "Stop"
        && value["fullyIdle"] == false
        && status("Stop", value).is_some_and(|status| status.activity == Activity::Completed)
}

/// What agy writes as a background task starts, before its id.
const TASK_STARTED: &str = "Tool is running as a background task with task id: ";
/// What its message as a task ends (finished, canceled) says before the
/// task's quoted id.
const TASK_ENDED: &str = "content=Task id ";
/// How far back a transcript is read for its running tasks.
const TASKS_TAIL: u64 = 16 * 1024 * 1024;

/// The background task a step's record says it started.
pub fn task_started(record: &Value) -> Option<&str> {
    let (_, rest) = record["content"].as_str()?.split_once(TASK_STARTED)?;
    rest.split_whitespace().next()
}

/// The background tasks a system message says ended.
pub fn tasks_ended(record: &Value) -> impl Iterator<Item = &str> {
    let content = record["content"].as_str().unwrap_or_default();
    let named = content.split(TASK_ENDED).skip(1);
    named.filter_map(|rest| rest.strip_prefix('"')?.split('"').next())
}

/// The background tasks agy's transcript shows started and not yet ended,
/// oldest first: each start's record names its id, and the system message
/// agy wakes the agent with as it ends names it again.
pub fn running_tasks(transcript: &Path) -> Vec<Background> {
    let Ok(mut file) = std::fs::File::open(transcript) else {
        return Vec::new();
    };
    let length = file.metadata().map(|meta| meta.len()).unwrap_or(0);
    if file
        .seek(SeekFrom::Start(length.saturating_sub(TASKS_TAIL)))
        .is_err()
    {
        return Vec::new();
    }
    let mut running: Vec<String> = Vec::new();
    for line in std::io::BufReader::new(file.take(TASKS_TAIL)).split(b'\n') {
        let Ok(line) = line else { break };
        let line = String::from_utf8_lossy(&line);
        if !line.contains(TASK_STARTED) && !line.contains(TASK_ENDED) {
            continue;
        }
        let Ok(record) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if record["type"] == "SYSTEM_MESSAGE" {
            for id in tasks_ended(&record) {
                running.retain(|task| task != id);
            }
        } else if let Some(id) = task_started(&record)
            && !running.iter().any(|task| task == id)
        {
            running.push(id.to_owned());
        }
    }
    let tasks: Vec<Background> = running
        .into_iter()
        .map(|id| Background {
            id,
            kind: BackgroundKind::Shell,
            serving: false,
            commands: Vec::new(),
        })
        .filter(Background::valid)
        .collect();
    tasks[tasks.len().saturating_sub(MAX_BACKGROUND)..].to_vec()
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
    let socket = vendetta_protocol_rt::socket_path().ok()?;
    let client = vendetta_protocol_rt::Client::connect(&socket, "agy-hook").ok()?;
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

/// How much of a transcript's end is read back for its last prompt, in
/// chunks, never twice.
const PROMPT_CHUNK: usize = 256 * 1024;
/// The longest line read whole: a prompt or a cancelled step is short, and a
/// longer one names no turn.
const PROMPT_LINE: usize = 1024 * 1024;
/// Where a conversation's last ended turn is noted, under its artifact folder.
const ENDED: &str = "scratch/.vendetta-turn-ended";

/// The turn a hook's record belongs to: the transcript's last prompt, or what
/// the payload names. A turn a `Stop` ended is noted, and nothing that wakes
/// the agent after it (background work, a timer, an error stop) runs under it
/// again: only the owner's next prompt names another.
fn turn_of(value: &Value, state: State, payload: Option<String>) -> Option<String> {
    let turn = value["transcriptPath"]
        .as_str()
        .filter(|_| value["hookEventName"] != "SessionStart")
        .and_then(|path| last_prompt(Path::new(path)))
        .or(payload)?;
    let marker = value["artifactDirectoryPath"]
        .as_str()
        .filter(|folder| !folder.is_empty())
        .map(|folder| Path::new(folder).join(ENDED));
    // A turn already ended names none again, on a woken turn's Stop as on any record.
    let ended = marker
        .as_ref()
        .and_then(|marker| std::fs::read_to_string(marker).ok());
    if ended.as_deref() == Some(turn.as_str()) {
        return None;
    }
    if value["hookEventName"] == "Stop"
        && state != State::Running
        && let Some(marker) = marker
    {
        if let Some(parent) = marker.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(marker, &turn);
    }
    Some(turn)
}

/// The id of the conversation's current turn: its last explicit prompt's
/// step, as `Agy::turn_event` names it, read back from the transcript's end.
/// None when a cancelled step comes after it, or when it is further back than
/// `TASKS_TAIL`: no id, never an old one. A line longer than `PROMPT_LINE` is a
/// tool's output, no prompt or cancelled step, and is skipped.
pub fn last_prompt(transcript: &Path) -> Option<String> {
    let mut file = std::fs::File::open(transcript).ok()?;
    let length = file.metadata().ok()?.len();
    let floor = length.saturating_sub(TASKS_TAIL);
    let mut end = length;
    // The text after the chunk read next: the rest of the line its first piece starts.
    let mut pending: Vec<u8> = Vec::new();
    // Inside a line longer than `PROMPT_LINE`: skipped back to where it begins.
    let mut skipping = false;
    let mut chunk = vec![0u8; PROMPT_CHUNK];
    while end > floor {
        let start = end.saturating_sub(PROMPT_CHUNK as u64).max(floor);
        let size = (end - start) as usize;
        file.seek(SeekFrom::Start(start)).ok()?;
        file.read_exact(&mut chunk[..size]).ok()?;
        let mut data = &chunk[..size];
        if skipping {
            match data.iter().rposition(|byte| *byte == b'\n') {
                // The long line began after the last newline: the lines before it are read.
                Some(newline) => {
                    data = &data[..=newline];
                    skipping = false;
                }
                None => {
                    if start <= floor {
                        return None;
                    }
                    end = start;
                    continue;
                }
            }
        }
        let mut joined = Vec::with_capacity(data.len() + pending.len());
        joined.extend_from_slice(data);
        joined.append(&mut pending);
        let mut pieces = joined.split(|byte| *byte == b'\n');
        // Whole lines but the first, which this chunk may have cut.
        let first = pieces.next()?;
        let whole: Vec<&[u8]> = pieces.collect();
        for line in whole.into_iter().rev() {
            if let Some(found) = classify(line) {
                return found;
            }
        }
        if start == 0 {
            return classify(first).flatten();
        }
        if start == floor {
            return None;
        }
        if first.len() > PROMPT_LINE {
            skipping = true;
        } else {
            pending = first.to_vec();
        }
        end = start;
    }
    None
}

/// What one transcript line says of the turn, read backwards: `Some(Some(id))`
/// the owner's prompt that opened it, `Some(None)` a cancelled step that ended
/// it, `None` neither. Judged on the parsed record, never on text it holds.
fn classify(line: &[u8]) -> Option<Option<String>> {
    let text = std::str::from_utf8(line).ok()?;
    let prompt = text.contains("\"USER_INPUT\"") && text.contains("\"USER_EXPLICIT\"");
    let stopped = text.contains("\"CANCELED\"") || text.contains("canceled by user");
    if !prompt && !stopped {
        return None;
    }
    let record: Value = serde_json::from_str(text).ok()?;
    if record["status"] == "CANCELED" || crate::log::stopped(&record) {
        return Some(None);
    }
    Agy.is_user_input(&record)
        .then(|| {
            record["step_index"]
                .as_u64()
                .map(|step| format!("step-{step}"))
        })
        .flatten()
        .map(Some)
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
        // Work left running ends the turn all the same; its record names the work.
        assert_eq!(
            stop(json!({"fullyIdle": false})),
            (State::Input, "Turn complete · ready for you".into())
        );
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

    /// agy 1.5.30's records as a background task starts and ends: the
    /// tool's step names its id, and the system message it wakes the agent
    /// with names it again, finished or canceled.
    #[test]
    fn running_tasks_are_those_started_and_not_ended() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.jsonl");
        let id = "537a8452-7b66-4777-818d-aaf01222928d";
        let started = |step: u32| {
            json!({"step_index": step, "source": "MODEL", "type": "GENERIC", "status": "RUNNING",
            "content": format!("Created At: 2026-12-14T13:52:14+02:00\nTool is running as a background task with task id: {id}/task-{step}\nTask Description: ./tests/slot --light bash -c 'cd web && bun run test'\nLog output:\n")})
        };
        let ended = |step: u32, how: &str| {
            json!({"step_index": step + 2, "source": "SYSTEM", "type": "SYSTEM_MESSAGE", "status": "DONE",
            "content": format!("The following is a <SYSTEM_MESSAGE> not actually sent by the user.\n\n<SYSTEM_MESSAGE>\n[Message] timestamp=2026-12-14T11:52:55Z sender={id}/task-{step} priority=MESSAGE_PRIORITY_HIGH content=Task id \"{id}/task-{step}\" {how} with result:\nDuration: 41s\n</SYSTEM_MESSAGE>")})
        };
        let write = |lines: &[Value]| {
            let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
            std::fs::write(&path, text).unwrap();
        };
        let ids = || -> Vec<String> {
            running_tasks(&path)
                .into_iter()
                .map(|work| work.id)
                .collect()
        };
        write(&[
            started(96),
            ended(96, "finished"),
            started(182),
            started(348),
        ]);
        assert_eq!(ids(), [format!("{id}/task-182"), format!("{id}/task-348")]);
        write(&[
            started(182),
            started(348),
            ended(182, "was canceled"),
            ended(348, "finished"),
        ]);
        assert!(ids().is_empty());
        assert!(running_tasks(&dir.path().join("missing.jsonl")).is_empty());
        let work = &{
            write(&[started(348)]);
            running_tasks(&path)
        }[0];
        assert_eq!((work.kind, work.serving), (BackgroundKind::Shell, false));
    }

    /// A Stop with work running records that work, so the worker shows the
    /// ended turn running (`background_shown`) and its managers hear it ended.
    #[test]
    fn a_turn_ended_with_work_running_is_shown_running() {
        let value = json!({"hookEventName": "Stop", "terminationReason": "NO_TOOL_CALL", "fullyIdle": false, "error": ""});
        assert!(ended_with_work(&value));
        assert!(!ended_with_work(
            &json!({"hookEventName": "Stop", "terminationReason": "NO_TOOL_CALL", "fullyIdle": true})
        ));
        assert!(!ended_with_work(
            &json!({"hookEventName": "Stop", "terminationReason": "USER_CANCELED", "fullyIdle": false})
        ));
        let status = status("Stop", &value).unwrap();
        let shown = vendetta_harness::status::shown_state(
            status.state,
            false,
            &status.detail,
            &[Background {
                id: "a/task-1".into(),
                kind: BackgroundKind::Shell,
                serving: false,
                commands: Vec::new(),
            }],
        );
        assert_eq!(shown, State::Running);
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
    fn the_turn_is_the_last_explicit_prompts_step() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.jsonl");
        let line = |kind: &str, source: &str, step: u64| {
            format!(
                "{}\n",
                json!({"type": kind, "source": source, "step_index": step})
            )
        };
        let user = |step| line("USER_INPUT", "USER_EXPLICIT", step);
        let reply = |step| line("PLANNER_RESPONSE", "MODEL", step);
        std::fs::write(&path, [user(0), reply(1)].concat()).unwrap();
        assert_eq!(last_prompt(&path).as_deref(), Some("step-0"));
        // Another prompt is another turn.
        std::fs::write(&path, [user(0), reply(1), user(4), reply(5)].concat()).unwrap();
        assert_eq!(last_prompt(&path).as_deref(), Some("step-4"));
        // A system's USER_INPUT step mid-turn is no prompt of the owner's.
        std::fs::write(
            &path,
            [user(0), reply(1), line("USER_INPUT", "SYSTEM", 2), reply(3)].concat(),
        )
        .unwrap();
        assert_eq!(last_prompt(&path).as_deref(), Some("step-0"));
        std::fs::write(&path, reply(1)).unwrap();
        assert_eq!(last_prompt(&path), None);
        assert_eq!(last_prompt(&dir.path().join("none")), None);
    }

    fn prompt(step: u64) -> String {
        format!(
            "{}\n",
            json!({"type": "USER_INPUT", "source": "USER_EXPLICIT", "step_index": step})
        )
    }

    #[test]
    fn a_cancelled_step_ends_the_turn_whatever_text_it_holds() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.jsonl");
        let record = |value: Value| format!("{value}\n");
        let done = record(json!({"type": "PLANNER_RESPONSE", "status": "DONE",
            "content": "all done", "tool_calls": []}));
        // A final reply is no end of its own: a links continuation runs on in the same turn.
        std::fs::write(&path, format!("{}{done}", prompt(4))).unwrap();
        assert_eq!(last_prompt(&path).as_deref(), Some("step-4"));
        // A cancelled step ends it, even one that names USER_INPUT in its own text.
        for cancelled in [
            json!({"type": "PLANNER_RESPONSE", "status": "CANCELED"}),
            json!({"type": "PLANNER_RESPONSE", "status": "CANCELED",
                "tool_calls": [{"name": "grep", "args": {"Query": "USER_INPUT"}}]}),
            json!({"type": "USER_INPUT", "source": "SYSTEM", "status": "CANCELED"}),
            json!({"type": "USER_INPUT", "source": "USER_EXPLICIT", "status": "CANCELED",
                "step_index": 7}),
        ] {
            std::fs::write(
                &path,
                format!(
                    "{}{}{}",
                    prompt(4),
                    record(cancelled),
                    record(json!({"type": "SYSTEM_MESSAGE"}))
                ),
            )
            .unwrap();
            assert_eq!(last_prompt(&path), None);
        }
        // A string mentioning a prompt in a step that is no prompt names no turn.
        let mention =
            record(json!({"type": "TOOL", "content": "\"USER_INPUT\" \"USER_EXPLICIT\""}));
        std::fs::write(&path, format!("{}{mention}", prompt(4))).unwrap();
        assert_eq!(last_prompt(&path).as_deref(), Some("step-4"));
        // The owner's next prompt after a cancel is a turn again.
        let cancelled = record(json!({"type": "PLANNER_RESPONSE", "status": "CANCELED"}));
        std::fs::write(&path, format!("{}{cancelled}{}", prompt(4), prompt(9))).unwrap();
        assert_eq!(last_prompt(&path).as_deref(), Some("step-9"));
    }

    #[test]
    fn a_turn_a_stop_ended_is_not_the_turn_of_what_wakes_the_agent_after() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.jsonl");
        let artifacts = dir.path().join("brain");
        std::fs::write(&path, prompt(4)).unwrap();
        let event = |name: &str| {
            json!({"hookEventName": name, "transcriptPath": path,
                "artifactDirectoryPath": artifacts})
        };
        let turn = |name: &str, state| turn_of(&event(name), state, None);
        assert_eq!(
            turn("PreInvocation", State::Running).as_deref(),
            Some("step-4")
        );
        // A Stop that continues the turn (a links retry) is no end.
        assert_eq!(turn("Stop", State::Running).as_deref(), Some("step-4"));
        assert_eq!(
            turn("PreInvocation", State::Running).as_deref(),
            Some("step-4")
        );
        // A Stop that ends it (done, an error, a quota) still names it...
        assert_eq!(turn("Stop", State::Input).as_deref(), Some("step-4"));
        // ...and a wake-up with no prompt of the owner's names none.
        assert_eq!(turn("PreInvocation", State::Running), None);
        assert_eq!(turn("PreToolUse", State::Running), None);
        // The owner's next prompt is another turn.
        std::fs::write(&path, format!("{}{}", prompt(4), prompt(9))).unwrap();
        assert_eq!(
            turn("PreInvocation", State::Running).as_deref(),
            Some("step-9")
        );
    }

    #[test]
    fn a_woken_turns_stop_names_no_ended_turn() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.jsonl");
        std::fs::write(&path, prompt(4)).unwrap();
        let event = |name: &str, folder: &str| json!({"hookEventName": name, "transcriptPath": path, "artifactDirectoryPath": folder});
        let folder = dir.path().join("brain");
        let folder = folder.to_str().unwrap();
        assert_eq!(
            turn_of(&event("Stop", folder), State::Input, None).as_deref(),
            Some("step-4")
        );
        // Woken with no prompt of the owner's, it runs and stops with none to name.
        assert_eq!(
            turn_of(&event("PreInvocation", folder), State::Running, None),
            None
        );
        assert_eq!(turn_of(&event("Stop", folder), State::Input, None), None);
        // No artifact folder, or an empty one, notes nothing and reads nothing in the working folder.
        assert_eq!(
            turn_of(&event("Stop", ""), State::Input, None).as_deref(),
            Some("step-4")
        );
        assert!(!Path::new("scratch/.vendetta-turn-ended").exists());
    }

    #[test]
    fn a_hooks_turn_falls_back_to_its_payload_and_skips_the_transcript_at_start() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.jsonl");
        std::fs::write(&path, prompt(4)).unwrap();
        let payload = || Some("payload-1".to_owned());
        let with = |name: &str, transcript: Option<&Path>| json!({"hookEventName": name, "transcriptPath": transcript});
        // No transcript, or no prompt in it: the payload's own id.
        assert_eq!(
            turn_of(&with("PreInvocation", None), State::Running, payload()).as_deref(),
            Some("payload-1")
        );
        std::fs::write(&path, "").unwrap();
        assert_eq!(
            turn_of(
                &with("PreInvocation", Some(&path)),
                State::Running,
                payload()
            )
            .as_deref(),
            Some("payload-1")
        );
        // A session's start reads no transcript.
        std::fs::write(&path, prompt(4)).unwrap();
        assert_eq!(
            turn_of(&with("SessionStart", Some(&path)), State::Idle, None),
            None
        );
        assert_eq!(
            turn_of(
                &with("PreInvocation", Some(&path)),
                State::Running,
                payload()
            )
            .as_deref(),
            Some("step-4")
        );
    }

    #[test]
    fn a_prompt_line_across_a_chunk_boundary_is_found_whole() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.jsonl");
        let user = prompt(2);
        // The boundary, counted from the end, lands at each point of the prompt line.
        for offset in 0..=user.len() {
            let room = PROMPT_CHUNK - offset;
            let content = "x".repeat(room - r#"{"type":"TOOL","content":""}"#.len() - 1);
            let tail = format!("{}\n", json!({"type": "TOOL", "content": content}));
            assert_eq!(tail.len(), room);
            let head = format!("{}\n", json!({"type": "TOOL", "content": "h".repeat(999)}));
            std::fs::write(&path, format!("{head}{user}{tail}")).unwrap();
            assert_eq!(last_prompt(&path).as_deref(), Some("step-2"), "{offset}");
        }
    }

    #[test]
    fn a_line_longer_than_the_limit_is_skipped_not_the_turn_lost() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.jsonl");
        let big = format!(
            "{}\n",
            json!({"type": "TOOL", "content": "x".repeat(2 * PROMPT_LINE + 777)})
        );
        let cancelled = format!(
            "{}\n",
            json!({"type": "PLANNER_RESPONSE", "status": "CANCELED"})
        );
        // A tool's huge output mid-turn: the prompt before it still names the turn.
        std::fs::write(&path, format!("{}{big}{big}", prompt(2))).unwrap();
        assert_eq!(last_prompt(&path).as_deref(), Some("step-2"));
        std::fs::write(&path, format!("{}{big}{}", prompt(2), prompt(3))).unwrap();
        assert_eq!(last_prompt(&path).as_deref(), Some("step-3"));
        // A cancelled step after it still ends the turn; one before it too.
        std::fs::write(&path, format!("{}{big}{cancelled}", prompt(2))).unwrap();
        assert_eq!(last_prompt(&path), None);
        std::fs::write(&path, format!("{}{cancelled}{big}", prompt(2))).unwrap();
        assert_eq!(last_prompt(&path), None);
        // With no prompt before it, nothing is known.
        std::fs::write(&path, &big).unwrap();
        assert_eq!(last_prompt(&path), None);
    }

    #[test]
    fn a_long_turns_prompt_is_found_past_the_first_window() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.jsonl");
        let filler = format!(
            "{}\n",
            json!({"type": "PLANNER_RESPONSE", "content": "x".repeat(4096)})
        );
        let mut text = format!(
            "{}\n",
            json!({"type": "USER_INPUT", "source": "USER_EXPLICIT", "step_index": 9})
        );
        // Past 256 KiB and 2 MiB of the turn's own records.
        text.push_str(&filler.repeat(600));
        std::fs::write(&path, &text).unwrap();
        assert_eq!(last_prompt(&path).as_deref(), Some("step-9"));
        // Past every window: no id, never another turn's.
        let long =
            format!("{}{}", text.lines().next().unwrap(), "\n").to_string() + &filler.repeat(4_200);
        std::fs::write(&path, long).unwrap();
        assert_eq!(last_prompt(&path), None);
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
