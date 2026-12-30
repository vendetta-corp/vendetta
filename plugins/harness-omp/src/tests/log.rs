//! What the message log takes from omp's records, and the files it copies of a session.

use crate::Omp;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};
use vendetta_harness::wire::{
    DecidedBy, LogPart, LogRead, LogRecord, LogSaid, Noted, SaidSince, SessionRef,
};

const PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=";
const OLD: &str = "2026-12-14T14:00:00.000Z";

/// omp's folder, with one session where omp keeps them.
struct Home(tempfile::TempDir);

impl Home {
    fn new() -> Self {
        let home = Self(tempfile::tempdir().unwrap());
        fs::create_dir_all(home.transcript().parent().unwrap()).unwrap();
        fs::create_dir(home.0.path().join("blobs")).unwrap();
        home
    }

    fn transcript(&self) -> PathBuf {
        let cwd = self.0.path().to_str().unwrap().trim_start_matches('/');
        let project = format!("--{}--", cwd.replace(['/', '\\', ':'], "-"));
        self.0
            .path()
            .join("sessions")
            .join(project)
            .join("1_s.jsonl")
    }

    fn write(&self, records: &[Value]) {
        let header = json!({"type": "session", "version": 3, "id": "s", "cwd": self.0.path()});
        let lines = std::iter::once(&header).chain(records);
        let lines: String = lines.map(|line| format!("{line}\n")).collect();
        // As omp writes one anew: under another name first.
        let staged = self.transcript().with_extension("tmp");
        fs::write(&staged, lines).unwrap();
        fs::rename(staged, self.transcript()).unwrap();
    }

    fn blob(&self) -> String {
        let bytes = STANDARD.decode(PNG).unwrap();
        let hash = format!("{:x}", Sha256::digest(&bytes));
        fs::write(self.0.path().join("blobs").join(&hash), bytes).unwrap();
        hash
    }

    fn read(&self) -> anyhow::Result<LogPart> {
        self.read_from(0, 0)
    }

    fn read_from(&self, offset: u64, mark: u64) -> anyhow::Result<LogPart> {
        let read = LogRead {
            session: SessionRef {
                session_id: "s".into(),
                hint: Some(self.transcript()),
            },
            offset,
            mark,
        };
        let part = vendetta_harness::testing::harness(&Omp).log_part(&read)?;
        Ok(part.unwrap())
    }

    fn said(&self, records: &[Value]) -> Vec<LogRecord> {
        self.write(records);
        self.read().unwrap().records
    }
}

fn message(id: &str, message: Value) -> Value {
    json!({"type": "message", "id": id, "timestamp": OLD, "message": message})
}

fn custom(kind: &str, content: &str, details: Value) -> Value {
    json!({"type": "custom_message", "id": kind, "timestamp": OLD, "customType": kind,
        "content": content, "display": true, "details": details})
}

fn call(name: &str, arguments: Value) -> Value {
    message(
        "asks",
        json!({"role": "assistant", "stopReason": "toolUse", "content": [
            {"type": "toolCall", "id": "call", "name": name, "arguments": arguments}]}),
    )
}

fn result(name: &str, error: bool, text: &str, details: Value) -> Value {
    message(
        "result",
        json!({"role": "toolResult", "toolCallId": "call", "toolName": name, "isError": error,
            "content": [{"type": "text", "text": text}], "details": details}),
    )
}

fn commands(records: Vec<LogRecord>) -> Vec<(String, bool)> {
    let command = |record: LogRecord| match record.said {
        LogSaid::Prompt { text, command, .. } => Some((text, command)),
        _ => None,
    };
    records.into_iter().filter_map(command).collect()
}

#[test]
fn what_the_owner_ran_is_a_command_and_only_what_woke_the_agent_is_noted() {
    let home = Home::new();
    let skill = |details| custom("skill-prompt", "The skill's own words", details);
    let owners = home.said(&[
        message("typed", json!({"role": "user", "content": "Fix it"})),
        message(
            "shell",
            json!({"role": "bashExecution", "command": "ls -l", "output": "x"}),
        ),
        message(
            "python",
            json!({"role": "pythonExecution", "code": "1 + 1", "output": "2"}),
        ),
        skill(json!({"name": "review", "path": "/p", "args": "the last commit"})),
        skill(json!({"name": "review", "path": "/p", "prompt": "do /skill:review here"})),
    ]);
    assert!(owners.iter().all(|record| record.part == 0));
    assert_eq!(
        commands(owners),
        [
            ("Fix it".to_owned(), false),
            ("!ls -l".to_owned(), true),
            ("$1 + 1".to_owned(), true),
            ("/skill:review the last commit".to_owned(), true),
            ("do /skill:review here".to_owned(), true),
        ]
    );

    let noted = home.said(&[
        custom("some-hub.context", "beside a prompt", json!({})),
        custom("mid-run-todo-nudge", "in a turn", json!({})),
        custom("irc:incoming", "from another agent", json!({})),
        custom("async-result", "done", json!({"jobs": [{"jobId": "j"}]})),
        custom("goal-continuation", "go on", json!({})),
        message(
            "stopped",
            json!({"role": "assistant", "content": [], "stopReason": "aborted"}),
        ),
        message(
            "odd",
            json!({"role": "user", "content": [{"type": "video"}]}),
        ),
        message(
            "own",
            json!({"role": "user", "synthetic": true, "content": "omp's"}),
        ),
    ]);
    let noted: Vec<_> = noted
        .into_iter()
        .map(|record| match record.said {
            LogSaid::Notice { what, text } => (what, text),
            _ => panic!("another form"),
        })
        .collect();
    let none = String::new;
    assert_eq!(
        noted,
        [
            (Noted::Told, "from another agent".to_owned()),
            (Noted::FollowUp, none()),
            (Noted::Woken, none()),
            (Noted::Interrupted, none()),
            (Noted::UnknownForm, none()),
        ]
    );
}

#[test]
fn a_question_says_what_it_asks_and_what_the_owner_answered() {
    let home = Home::new();
    let question = |id: &str| {
        json!({"id": id, "question": format!("Which {id}?"), "options": [
            {"label": "One", "description": "the first"}, {"label": "Two"}]})
    };
    let asks = |arguments: Value, details: Value, error: bool| {
        let records = home.said(&[
            call("ask", arguments),
            result("ask", error, "For the model", details),
        ]);
        let [asked, ended] = &records[..] else {
            panic!("another form")
        };
        let LogSaid::Call { asks, asked, .. } = &asked.said else {
            panic!("another form")
        };
        assert_eq!(*asks, Some(vendetta_harness::wire::Asks::Question));
        let LogSaid::Result {
            call,
            failed,
            answer,
            decided: None,
        } = &ended.said
        else {
            panic!("another form")
        };
        // Whatever came of it, it is over.
        assert_eq!((call.as_str(), *failed), ("call", error));
        (asked.clone().unwrap(), answer.clone())
    };
    let one = json!({"questions": [question("way")]});
    let (asked, answer) = asks(
        one.clone(),
        json!({"question": "Which way?", "options": ["One", "Two"], "multi": true,
            "selectedOptions": ["One", "Two"], "customInput": "and a third", "note": "soon"}),
        false,
    );
    assert_eq!(asked, "**Which way?**\n\n- One: the first\n- Two");
    assert_eq!(answer.unwrap(), "One, Two\nand a third\nsoon");
    let (asked, answer) = asks(
        json!({"questions": [question("way"), question("day")]}),
        json!({"results": [
            {"id": "way", "question": "Which way?", "selectedOptions": ["Two"]},
            {"id": "day", "question": "Which day?", "selectedOptions": [], "customInput": "Monday"}]}),
        false,
    );
    assert!(asked.contains("- Two\n\n**Which day?**"));
    assert_eq!(answer.unwrap(), "Which way? Two\nWhich day? Monday");
    // Nobody answered these.
    for (details, error) in [
        (
            json!({"chatRedirect": true, "questions": ["Which way?"]}),
            false,
        ),
        (
            json!({"question": "Which way?", "selectedOptions": ["One"], "timedOut": true}),
            false,
        ),
        (json!({}), true),
    ] {
        assert_eq!(asks(one.clone(), details, error).1, None);
    }
    // omp 19's form.
    let (asked, answer) = asks(
        json!({"html": "<form><h2>Which  way?</h2><label><input type=\"radio\">One &amp; only</label></form>"}),
        json!({"answers": [{"name": "way", "question": "Which way?", "answer": "One & only"}],
            "notes": [{"name": "way", "question": "Which way?", "option": "Two", "unchosen": true,
                "text": "too slow"}]}),
        false,
    );
    assert_eq!(asked, "Which way?\n\nOne & only");
    assert_eq!(answer.unwrap(), "One & only\nTwo: too slow");
}

#[test]
fn a_denied_call_was_the_owner_s_decision_and_one_that_only_failed_is_none() {
    let home = Home::new();
    let decided = |text: &str| {
        let records = home.said(&[
            call("bash", json!({"command": "ls"})),
            result("bash", true, text, json!({})),
        ]);
        let LogSaid::Result { decided, .. } = &records[1].said else {
            panic!("another form")
        };
        decided.map(|decided| (decided.allowed, decided.by))
    };
    assert_eq!(
        decided("Tool call denied by user: bash"),
        Some((false, DecidedBy::Owner))
    );
    assert_eq!(decided("Tool call denied by user: bash\nmore output"), None);
    assert_eq!(decided("Tool call denied by user: write"), None);
}

#[test]
fn a_prompt_has_its_pictures_and_waits_for_one_still_being_written() {
    let home = Home::new();
    let hash = home.blob();
    let prompt = |hash: &str, at: &str| {
        let image = json!({"type": "image", "mimeType": "image/png",
            "data": format!("blob:sha256:{hash}")});
        let mut record = message(
            "seen",
            json!({"role": "user", "content": [{"type": "text", "text": "Look"}, image]}),
        );
        record["timestamp"] = json!(at);
        record
    };
    let pictures = |records: &[LogRecord]| -> Vec<String> {
        match &records[0].said {
            LogSaid::Prompt { text, images, .. } => {
                assert_eq!(text, "Look");
                images.iter().map(|image| image.data.clone()).collect()
            }
            _ => panic!("another form"),
        }
    };
    let after = message("after", json!({"role": "user", "content": "Next"}));
    let seen = home.said(&[prompt(&hash, OLD), after.clone()]);
    assert_eq!(pictures(&seen), [PNG.to_owned()]);
    let lost = "0".repeat(64);
    let now = chrono::Utc::now().to_rfc3339();
    assert!(home.said(&[prompt(&lost, &now), after.clone()]).is_empty());
    // One that never came holds nothing up.
    let seen = home.said(&[prompt(&lost, OLD), after]);
    assert_eq!(pictures(&seen), Vec::<String>::new());
    assert_eq!(seen.len(), 2);
}

/// A few lines can name pictures of any size: together they count towards what one part holds.
#[test]
fn a_part_ends_once_its_pictures_are_large_and_the_next_reads_on() {
    let home = Home::new();
    let mut bytes = STANDARD.decode(PNG).unwrap();
    bytes.resize(1024 * 1024, 0);
    let hash = format!("{:x}", Sha256::digest(&bytes));
    fs::write(home.0.path().join("blobs").join(&hash), bytes).unwrap();
    let image = json!({"type": "image", "mimeType": "image/png",
        "data": format!("blob:sha256:{hash}")});
    let ids = ["a", "b", "c"];
    home.write(&ids.map(|id| message(id, json!({"role": "user", "content": [image]}))));
    let (mut offset, mut mark) = (0, 0);
    for id in ids {
        let part = home.read_from(offset, mark).unwrap();
        assert_eq!(part.from, offset);
        assert_eq!(part.records.len(), 1, "{id}");
        assert_eq!(part.records[0].source, id);
        match &part.records[0].said {
            LogSaid::Prompt { images, .. } => assert_eq!(images.len(), 1),
            _ => panic!("another form"),
        }
        assert_eq!(part.more, id != "c");
        (offset, mark) = (part.to, part.mark);
    }
}

/// omp marks no context in a user's record: words that begin as a tag are the owner's.
#[test]
fn a_prompt_that_begins_with_a_tag_is_the_owner_s() {
    let home = Home::new();
    let blocks = json!([{"type": "text", "text": "<div>hi</div> does not render"},
        {"type": "text", "text": "fix it"}]);
    let said = home.said(&[
        message("a", json!({"role": "user", "content": "<3 thanks"})),
        message("b", json!({"role": "user", "content": blocks})),
    ]);
    let texts: Vec<_> = said
        .iter()
        .map(|record| match &record.said {
            LogSaid::Prompt { text, .. } => (record.source.as_str(), text.as_str()),
            _ => panic!("another form"),
        })
        .collect();
    assert_eq!(
        texts,
        [
            ("a", "<3 thanks"),
            ("b", "<div>hi</div> does not render\nfix it")
        ]
    );
}

#[test]
fn the_transcripts_asked_for_longest_ago_are_forgotten_first() {
    let scan = |used| {
        let mut scan = crate::log::Scan::default();
        scan.used = used;
        scan
    };
    let mut scans = [("a", 2), ("b", 1), ("c", 3)]
        .map(|(path, used)| (PathBuf::from(path), scan(used)))
        .into();
    crate::log::drop_oldest(&mut scans, 2);
    let mut left: Vec<_> = scans.into_keys().collect();
    left.sort();
    assert_eq!(left, [PathBuf::from("a"), PathBuf::from("c")]);
}

/// omp gives the records of its oldest sessions ids when it loads one: until then the log would have
/// each twice.
#[test]
fn a_session_whose_records_have_no_ids_is_not_read_until_they_do() {
    let home = Home::new();
    let mut prompt = message("p", json!({"role": "user", "content": "Fix it"}));
    prompt.as_object_mut().unwrap().remove("id");
    let change = json!({"type": "model_change", "model": "a/b"});
    home.write(&[change.clone(), prompt.clone()]);
    assert!(home.read().is_err());
    prompt["id"] = json!("p");
    assert_eq!(home.said(&[change, prompt])[0].source, "p");
}

#[test]
fn a_deleted_session_was_used_again_only_by_what_somebody_said() {
    let home = Home::new();
    let used = |records: &[Value]| {
        home.write(records);
        vendetta_harness::testing::harness(&Omp).said_since(&SaidSince {
            session_id: "s".into(),
            path: home.transcript(),
            at_ms: 1,
        })
    };
    let own = [
        json!({"type": "model_change", "id": "m", "timestamp": OLD, "model": "a/b"}),
        custom("async-result", "done", json!({})),
        call("read", json!({"path": "a"})),
        result("read", false, "text", json!({})),
        json!({"type": "custom", "id": "x", "timestamp": OLD, "customType": "session_exit"}),
    ];
    assert!(!used(&own).unwrap());
    for said in [
        message("p", json!({"role": "user", "content": "Go on"})),
        message(
            "b",
            json!({"role": "bashExecution", "command": "ls", "output": ""}),
        ),
        custom("skill-prompt", "words", json!({"name": "review"})),
        custom("irc:incoming", "from another", json!({})),
        result(
            "ask",
            false,
            "x",
            json!({"question": "Which?", "selectedOptions": ["One"]}),
        ),
    ] {
        let mut records = own.to_vec();
        records.push(said);
        assert!(used(&records).unwrap(), "{records:?}");
    }
    // Neither of these can be told.
    for odd in [
        json!({"type": "news", "id": "n", "timestamp": OLD}),
        result("bash", true, "Tool call denied by user: bash", json!({})),
    ] {
        assert!(used(&[odd]).is_err());
    }
}

#[test]
fn a_session_goes_with_its_folder_and_the_pictures_it_names_and_no_others() {
    let home = Home::new();
    let named = |hash: &str| {
        message(
            "i",
            json!({"role": "user", "content": [{"type": "image",
            "mimeType": "image/png", "data": format!("blob:sha256:{hash}")}]}),
        )
    };
    let hash = |digit: &str| digit.repeat(64);
    for digit in ["a", "b", "c", "d"] {
        fs::write(home.0.path().join("blobs").join(hash(digit)), digit).unwrap();
    }
    let own = home.transcript().with_extension("");
    fs::create_dir_all(own.join("Task")).unwrap();
    fs::write(own.join("0.bash.log"), "output").unwrap();
    let files = || {
        let session = SessionRef {
            session_id: "s".into(),
            hint: Some(home.transcript()),
        };
        let files = vendetta_harness::testing::harness(&Omp)
            .session_files(&session)
            .unwrap()
            .unwrap();
        assert_eq!(files.left_out, 0);
        let mut names: Vec<_> = files.files.into_iter().map(|file| file.name).collect();
        names.sort();
        names
    };
    let folder = own.strip_prefix(home.0.path()).unwrap().to_owned();
    let is = |blobs: &[&str], beside: &[&str]| {
        let name = |path: &Path| path.to_str().unwrap().to_owned();
        let mut all = vec![name(&folder.with_extension("jsonl"))];
        all.extend(beside.iter().map(|file| name(&folder.join(file))));
        all.extend(blobs.iter().map(|digit| format!("blobs/{}", hash(digit))));
        all.sort();
        all
    };
    home.write(&[named(&hash("a"))]);
    assert_eq!(files(), is(&["a"], &["0.bash.log"]));
    // It grew, and so did a subagent's.
    let mut text = fs::read_to_string(home.transcript()).unwrap();
    text += &format!("{}\n", named(&hash("b")));
    fs::write(home.transcript(), text).unwrap();
    fs::write(own.join("Task/1.jsonl"), format!("{}\n", named(&hash("c")))).unwrap();
    assert_eq!(
        files(),
        is(&["a", "b", "c"], &["0.bash.log", "Task/1.jsonl"])
    );
    // Written anew without one.
    home.write(&[named(&hash("b"))]);
    assert_eq!(files(), is(&["b", "c"], &["0.bash.log", "Task/1.jsonl"]));
}

#[test]
fn a_call_with_a_stated_intent_reads_as_it_and_keeps_its_arguments() {
    let home = Home::new();
    let mut asks = call("bash", json!({"command": "cd /x && ls"}));
    asks["message"]["content"][0]["intent"] = json!("Listing the files");
    let records = home.said(&[asks]);
    let [
        LogRecord {
            said: LogSaid::Call { line, input, .. },
            ..
        },
    ] = records.as_slice()
    else {
        panic!("one call");
    };
    assert_eq!(line, "⏺ Bash “Listing the files”");
    assert_eq!(input["command"], "cd /x && ls");
}
