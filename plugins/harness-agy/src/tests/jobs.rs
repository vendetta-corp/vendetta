//! Background jobs, by records as agy 1.6.3 writes them, their words replaced.

use super::super::*;
use crate::jobs::{Jobs, running};
use serde_json::json;
use tempfile::TempDir;
use vendetta_harness::{
    status::BackgroundKind::{self, Shell, Subagent, Task},
    testing,
    wire::JobsTold,
};

const ID: &str = "8450c25d-669c-4a04-9749-d85544c1b90c";
const CHILD: &str = "5550c25d-669c-4a04-9749-d85544c1b90c";
const AT: &str = "Created At: 2026-12-28T11:00:00+02:00\n";

/// Conversations in agy's folder.
struct Data(TempDir);

impl Data {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    fn path(&self, id: &str) -> PathBuf {
        transcript(self.0.path(), id)
    }

    fn write(&self, id: &str, records: &[Value]) -> PathBuf {
        let path = self.path(id);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let lines: String = records.iter().map(|record| format!("{record}\n")).collect();
        std::fs::write(&path, lines).unwrap();
        path
    }

    /// The jobs a conversation of `records` runs.
    fn running(&self, records: &[Value]) -> Vec<(String, BackgroundKind)> {
        let running = running(&self.write(ID, records));
        running.into_iter().map(|job| (job.id, job.kind)).collect()
    }

    fn log(&self, name: &str) -> PathBuf {
        let tasks = self.0.path().join("brain").join(ID);
        let tasks = tasks.join(".system_generated/tasks");
        std::fs::create_dir_all(&tasks).unwrap();
        tasks.join(name)
    }

    fn told(&self, id: &str) -> JobsTold {
        let path = self.path(ID);
        // The hooks' record of its folder.
        let state = vendetta_protocol_rt::state_directory();
        std::fs::create_dir_all(&state).unwrap();
        let record = state.join(format!("7-{ID}.json"));
        std::fs::write(record, r#"{"cwd": "/w/app"}"#).unwrap();
        testing::jobs(harness(), ID, Some(&path), &[id], Some(id), None).unwrap()
    }
}

fn harness() -> &'static dyn vendetta_harness::Harness {
    static SERVED: std::sync::OnceLock<vendetta_harness::served::Served> =
        std::sync::OnceLock::new();
    SERVED.get_or_init(|| vendetta_harness::served::Served::new(&Agy))
}

fn record(step: u64, source: &str, kind: &str, content: String) -> Value {
    json!({"step_index": step, "source": source, "type": kind, "status": "DONE",
        "created_at": "2026-12-28T09:00:00Z", "content": content})
}

fn makes(step: u64, calls: &[(&str, Value)]) -> Value {
    let calls = calls
        .iter()
        .map(|(name, args)| json!({"name": name, "args": args}));
    json!({"step_index": step, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
        "created_at": "2026-12-28T09:00:00Z", "model": "gemini-4-hydrogen",
        "tool_calls": calls.collect::<Vec<_>>()})
}

fn answers(step: u64, text: &str) -> Value {
    let content = format!("{AT}Completed At: 2026-12-28T11:00:00+02:00\n{text}");
    record(step, "MODEL", "GENERIC", content)
}

fn begins(step: u64, what: &str) -> Value {
    let content = format!(
        "{AT}Tool is running as a background task with task id: {ID}/task-{step}\nTask Description: {what}\nTask logs are available at: file:///x/task-{step}.log"
    );
    record(step, "MODEL", "GENERIC", content)
}

fn spawned(step: u64) -> Value {
    let words = "The subagent will send you a message";
    let text = format!(
        "Created the following subagent:\n{{\n  \"conversationId\": \"{CHILD}\"\n}}\n{words}"
    );
    answers(step, &text)
}

fn sends(step: u64) -> Value {
    let input = json!({"Recipient": CHILD, "Message": "on"});
    makes(step, &[("send_message", input)])
}

fn message(step: u64, sender: &str, words: &str) -> Value {
    let content = format!(
        "The following is a <SYSTEM_MESSAGE> not actually sent by the user.\n\n<SYSTEM_MESSAGE>\n[Message] timestamp=2026-12-28T09:01:00Z sender={sender} priority=MESSAGE_PRIORITY_HIGH content={words}\n</SYSTEM_MESSAGE>"
    );
    record(step, "SYSTEM", "SYSTEM_MESSAGE", content)
}

fn task(step: u64) -> String {
    format!("{ID}/task-{step}")
}

fn timer(condition: Option<&str>) -> Value {
    let mut args = json!({"DurationSeconds": 25, "Prompt": "ping"});
    if let Some(condition) = condition {
        args["TimerCondition"] = condition.into();
    }
    args
}

#[test]
fn what_runs_is_what_started_and_has_no_end() {
    let data = Data::new();
    let calls = makes(
        1,
        &[
            ("run_command", json!({"CommandLine": "a"})),
            ("schedule", timer(None)),
            ("invoke_subagent", json!({"Role": "Look"})),
        ],
    );
    let all = [
        calls,
        begins(2, "a"),
        begins(3, "Timer: 25s, Prompt: ping"),
        spawned(4),
    ];
    let with = |more: &[Value]| data.running(&[&all[..], more].concat());
    let (shell, wait, child) = (
        (task(2), Shell),
        (task(3), Task),
        (CHILD.to_owned(), Subagent),
    );
    assert_eq!(with(&[]), [shell.clone(), wait.clone(), child.clone()]);
    let end = format!("Task id \"{}\" finished with result:\nok", task(2));
    assert_eq!(
        with(&[message(6, &task(2), &end)]),
        [wait.clone(), child.clone()]
    );
    // A timer's message is its prompt, and a sub-agent's its report.
    assert_eq!(
        with(&[message(6, &task(3), "ping")]),
        [shell.clone(), child.clone()]
    );
    assert_eq!(
        with(&[message(6, CHILD, "found")]),
        [shell.clone(), wait.clone()]
    );
    let still = "Background command is still running after 5m";
    assert_eq!(with(&[message(6, &task(2), still)]).len(), 3);
    // The agent's own doing.
    let killed = format!("Task \"{}\" cancelled.", task(3));
    assert_eq!(with(&[answers(6, &killed)]), [shell.clone(), child.clone()]);
    let missed = format!(
        "Task \"{}\" is not running (status: DONE); nothing to kill.",
        task(3)
    );
    assert_eq!(with(&[answers(6, &missed)]).len(), 3);
    let notice = "[Notice] All your subagents and background tasks have been stopped due to server restart. More";
    assert!(with(&[message(6, "system", notice)]).is_empty());
    // More work for a sub-agent that was over, once the message went out.
    let over = message(6, CHILD, "found");
    let send = sends(7);
    let went = answers(8, &format!("Message sent to \"{CHILD}\"."));
    let two = answers(8, &format!("Message sent to 2 subagents: {CHILD}, {ID}."));
    let ended = |status: &str| {
        let mut ended = went.clone();
        ended["status"] = status.into();
        ended
    };
    let without = [shell.clone(), wait.clone()];
    assert_eq!(with(&[over.clone(), send.clone()]), without);
    for status in ["ERROR", "CANCELED"] {
        let records = [over.clone(), send.clone(), ended(status)];
        assert_eq!(with(&records), without, "{status}");
    }
    let looked = makes(7, &[("run_command", json!({"CommandLine": "a"}))]);
    assert_eq!(with(&[over.clone(), looked, went.clone()]), without);
    for went in [went, two] {
        let records = [over.clone(), send.clone(), went];
        assert_eq!(with(&records), [shell.clone(), wait.clone(), child.clone()]);
    }
    // The agent ends them, by name or all.
    let killed = answers(
        8,
        "Successfully killed 1 subagent(s) and their descendants.",
    );
    for (input, left) in [
        (json!({"Action": "kill", "ConversationIds": [CHILD]}), 2),
        (json!({"Action": "kill", "ConversationIds": [ID]}), 3),
        (json!({"Action": "kill_all"}), 2),
    ] {
        let kills = makes(7, &[("manage_subagents", input)]);
        assert_eq!(with(&[kills, killed.clone()]).len(), left);
    }
}

#[test]
fn a_timer_is_dropped_by_the_message_it_waits_for() {
    let data = Data::new();
    let other = task(2);
    for (condition, sender, left) in [
        (Some("any"), &*other, 0),
        (Some(&*other), &*other, 0),
        (Some(&*other), CHILD, 1),
        (None, &*other, 1),
    ] {
        let calls = makes(4, &[("schedule", timer(condition))]);
        let text = "Background command is still running after 5m";
        let records = [calls, begins(5, "Timer: 25s"), message(7, sender, text)];
        assert_eq!(data.running(&records).len(), left, "{condition:?} {sender}");
    }
}

#[test]
fn only_agys_own_words_start_and_end_a_job() {
    let data = Data::new();
    let quoted = format!("Tool is running as a background task with task id: {ID}/task-9\n");
    let mut asked = begins(2, "a");
    asked["source"] = "USER_EXPLICIT".into();
    let records = [
        // A command that prints a transcript.
        answers(2, &format!("Output:\n{quoted}")),
        record(3, "MODEL", "GENERIC", quoted.clone()),
        asked,
        answers(
            4,
            "Created the following subagent:\n{\"conversationId\": \"../../x\"}",
        ),
        record(
            5,
            "MODEL",
            "GENERIC",
            begins(5, "a")["content"]
                .as_str()
                .unwrap()
                .replace("task-5", "task-../5"),
        ),
    ];
    assert!(data.running(&records).is_empty());
    // One whose message quotes another's end does not end that one.
    let end = format!("Task id \"{}\" finished with result:", task(2));
    let records = [begins(2, "a"), message(6, &task(7), &end)];
    assert_eq!(data.running(&records), [(task(2), Shell)]);
}

#[test]
fn a_sub_agent_that_rests_is_over_without_a_report() {
    let data = Data::new();
    let call = makes(1, &[("invoke_subagent", json!({"Role": "Look"}))]);
    let parent = [call, spawned(2)];
    let reply = |at: &str| {
        let mut reply = record(9, "MODEL", "PLANNER_RESPONSE", "Done".into());
        reply["created_at"] = at.into();
        reply
    };
    let runs = |own: &[Value]| {
        data.write(CHILD, own);
        !data.running(&parent).is_empty()
    };
    assert!(runs(&[makes(3, &[("view_file", json!({}))])]));
    assert!(!runs(&[reply("2026-12-28T09:00:30Z")]));
    // From before it was given this, or with its own command running.
    assert!(runs(&[reply("2026-12-28T08:00:30Z")]));
    assert!(runs(&[begins(3, "a"), reply("2026-12-28T09:00:30Z")]));
    // Cut short in a step or a reply.
    for (kind, status, error) in [
        ("GENERIC", "CANCELED", ""),
        ("PLANNER_RESPONSE", "CANCELED", ""),
        ("PLANNER_RESPONSE", "ERROR", "context canceled by user"),
    ] {
        let mut cut = record(9, "MODEL", kind, String::new());
        (cut["status"], cut["error"]) = (status.into(), error.into());
        assert!(!runs(&[cut.clone()]), "{kind} {status}");
        cut["created_at"] = "2026-12-28T08:00:30Z".into();
        assert!(runs(&[cut]), "{kind} {status} before its work");
    }
}

#[test]
fn a_sub_agent_left_in_the_middle_is_over_once_its_parent_was_stopped() {
    let data = Data::new();
    let at = |mut record: Value, second: u64| {
        record["created_at"] = format!("2026-12-28T09:00:{second:02}Z").into();
        record
    };
    let call = makes(1, &[("invoke_subagent", json!({"Role": "Look"}))]);
    let cut = |kind: &str| {
        let mut cut = at(record(4, "MODEL", kind, String::new()), 20);
        cut["status"] = "CANCELED".into();
        cut
    };
    let runs = |more: &[Value]| {
        let records = [&[call.clone(), spawned(2)], more].concat();
        !data.running(&records).is_empty()
    };
    let calls = at(makes(3, &[("view_file", json!({}))]), 10);
    let failed = at(record(3, "SYSTEM", "ERROR_MESSAGE", String::new()), 10);
    let next = at(makes(5, &[("view_file", json!({}))]), 21);
    let prompt = at(record(5, "USER_EXPLICIT", "USER_INPUT", "on".into()), 30);
    let more = at(makes(6, &[("view_file", json!({}))]), 31);
    for last in [calls, failed] {
        data.write(CHILD, &[last]);
        assert!(runs(&[]), "quiet says nothing");
        assert!(!runs(&[cut("PLANNER_RESPONSE")]));
        assert!(!runs(&[cut("GENERIC")]));
        // A step agy cancelled itself: the turn went on.
        assert!(runs(&[cut("GENERIC"), next.clone()]));
        // The next turn takes nothing back.
        assert!(!runs(&[cut("GENERIC"), prompt.clone(), more.clone()]));
        // Given work after the stop.
        let went = at(answers(8, &format!("Message sent to \"{CHILD}\".")), 40);
        assert!(runs(&[cut("GENERIC"), prompt.clone(), sends(7), went]));
    }
    // It went on after the stop.
    data.write(CHILD, &[at(makes(4, &[("view_file", json!({}))]), 25)]);
    assert!(runs(&[cut("PLANNER_RESPONSE")]));
}

#[test]
fn a_sub_agents_transcript_is_a_regular_file_of_its_own() {
    use std::os::unix::ffi::OsStrExt;
    let data = Data::new();
    let call = makes(1, &[("invoke_subagent", json!({"Role": "Look"}))]);
    let path = data.write(ID, &[call, spawned(2)]);
    let mut reply = record(9, "MODEL", "PLANNER_RESPONSE", "Done".into());
    reply["created_at"] = "2026-12-28T09:00:30Z".into();
    let own = data.write(CHILD, &[reply]);
    assert!(running(&path).is_empty() && Agy.subagents(ID, &path).is_empty());
    let other = data.0.path().join("other.jsonl");
    std::fs::rename(&own, &other).unwrap();
    std::os::unix::fs::symlink(&other, &own).unwrap();
    let told_nothing = || {
        assert_eq!(running(&path).len(), 1);
        let shown = Agy.subagents(ID, &path);
        assert!(shown[0].model.is_none() && shown[0].tools.is_empty());
    };
    told_nothing();
    std::fs::remove_file(&own).unwrap();
    let pipe = std::ffi::CString::new(own.as_os_str().as_bytes()).unwrap();
    // SAFETY: a valid path, ended by a zero.
    assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
    told_nothing();
}

#[test]
fn a_jobs_words_are_its_calls_and_its_output_its_own_log() {
    let data = Data::new();
    let calls = makes(
        1,
        &[
            (
                "run_command",
                json!({"CommandLine": "\"make  all\"", "toolSummary": "Build it"}),
            ),
            ("schedule", timer(None)),
        ],
    );
    data.write(
        ID,
        &[calls, begins(2, "x"), begins(3, "Timer: 25s, Prompt: ping")],
    );
    std::fs::write(data.log("task-2.log"), "one\ntwo\n").unwrap();
    let told = data.told(&task(2));
    let (job, open) = (&told.jobs[0], told.open.as_ref().unwrap());
    assert_eq!(job.title.as_deref(), Some("Build it"));
    assert_eq!(job.started_ms, Some(1_798_448_400_000));
    assert_eq!(open.command.as_deref(), Some("make  all"));
    assert_eq!(open.output.as_deref(), Some("one\ntwo"));
    assert!(!open.ended);
    // A timer prints nothing, and no command says what it is.
    std::fs::write(data.log("task-3.log"), "").unwrap();
    let told = data.told(&task(3));
    assert_eq!(told.jobs[0].title.as_deref(), Some("Timer, 25 s: ping"));
    let open = told.open.unwrap();
    assert_eq!((open.command, open.output), (None, Some(String::new())));

    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(data.path(ID))
        .unwrap();
    use std::io::Write;
    writeln!(file, "{}", message(6, &task(3), "ping")).unwrap();
    assert!(data.told(&task(3)).jobs[0].ended);
}

#[test]
fn an_id_leads_to_no_file_but_its_own_conversations() {
    let data = Data::new();
    let path = data.write(ID, &[begins(2, "a")]);
    let output = |id: &str| crate::jobs::output(id, &path);
    assert!(output(&task(2)).is_some());
    let other = format!("{CHILD}/task-2");
    let up = format!("{ID}/task-2/../../x");
    let long = format!("{ID}/task-{}", "1".repeat(30));
    for id in [
        &*other,
        &*up,
        &*long,
        ID,
        "../x/task-2",
        "task-2",
        &format!("{ID}/task-"),
        &format!("{ID}/2"),
    ] {
        assert!(output(id).is_none(), "{id}");
    }
    // Its log, or the folder of logs, as a link out.
    let secret = data.0.path().join("secret");
    std::fs::create_dir(&secret).unwrap();
    std::fs::write(secret.join("task-2.log"), "private").unwrap();
    let log = data.log("task-2.log");
    std::os::unix::fs::symlink(secret.join("task-2.log"), &log).unwrap();
    assert_eq!(data.told(&task(2)).open.unwrap().output, None);
    std::fs::remove_file(&log).unwrap();
    std::fs::remove_dir(log.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&secret, log.parent().unwrap()).unwrap();
    assert_eq!(data.told(&task(2)).open.unwrap().output, None);
}

#[test]
fn what_is_remembered_is_bounded() {
    let mut jobs = Jobs::default();
    for step in 0..500 {
        jobs.read(&begins(step, "a"));
    }
    let most = vendetta_harness::status::MAX_BACKGROUND;
    assert_eq!(jobs.running().len(), most);
    assert!(jobs.runs(&task(499)) && !jobs.runs(&task(0)));
}

#[test]
fn a_sub_agent_is_listed_with_what_it_does_until_it_is_over() {
    let data = Data::new();
    let call = makes(
        1,
        &[(
            "invoke_subagent",
            json!({"Role": "Look  around", "TypeName": "self"}),
        )],
    );
    let path = data.write(ID, &[call.clone(), spawned(2)]);
    let looks = makes(3, &[("run_command", json!({"CommandLine": "ls"}))]);
    data.write(CHILD, std::slice::from_ref(&looks));
    let list = || Agy.subagents(ID, &path);
    let shown = list();
    assert_eq!(shown.len(), 1);
    let one = &shown[0];
    assert!(one.valid());
    assert_eq!(
        (&*one.id, &*one.description, one.kind.as_deref()),
        (CHILD, "Look around", Some("self"))
    );
    assert_eq!(one.model.as_deref(), Some("gemini-4-hydrogen"));
    assert_eq!(one.started_ms, Some(1_798_448_400_000));
    assert_eq!((one.tools.len(), one.tools[0].done), (1, false));
    data.write(CHILD, &[looks, answers(4, "a file")]);
    assert!(list()[0].tools[0].done);
    data.write(ID, &[call, spawned(2), message(5, CHILD, "found")]);
    assert!(list().is_empty());
}
