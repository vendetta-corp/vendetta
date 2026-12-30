//! What the message log takes from agy's records. `recorded.jsonl` is a session agy 1.6.3 wrote,
//! against a model made for it: commands, questions, two equal messages queued, a compaction, an
//! interrupt, and a rewind, after which agy goes on in the same file with step numbers it used.

use super::*;
use std::{collections::BTreeSet, fs, io::Write, path::Path};
use vendetta_harness::{
    Harness,
    served::Served,
    wire::{DecidedBy, LogPart, LogRead, LogRecord, LogSaid, Noted, SaidSince, SessionRef},
};

const RECORDED: &str = include_str!("recorded.jsonl");

/// A conversation in agy's folder, which its index has.
struct Conversation {
    id: String,
    path: PathBuf,
    _index: rusqlite::Connection,
}

impl Conversation {
    fn new(id: &str) -> Self {
        let data = index::data_dir(None).unwrap();
        let path = transcript(&data, id);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let index = index::fixture(&data);
        index::write(&index, id, "Title", r#"["file:///w"]"#);
        Self {
            id: id.into(),
            path,
            _index: index,
        }
    }

    fn part(&self, offset: u64, mark: u64) -> LogPart {
        let read = LogRead {
            session: SessionRef {
                session_id: self.id.clone(),
                hint: Some(self.path.clone()),
            },
            offset,
            mark,
        };
        Served::unguarded(&Agy).log_part(&read).unwrap().unwrap()
    }

    fn said(&self, records: &[Value]) -> Vec<LogRecord> {
        let lines: String = records.iter().map(|record| format!("{record}\n")).collect();
        fs::write(&self.path, lines).unwrap();
        self.part(0, 0).records
    }
}

fn prompts(records: &[LogRecord]) -> Vec<&str> {
    let said = records.iter().filter_map(|record| match &record.said {
        LogSaid::Prompt { text, .. } => Some(&**text),
        _ => None,
    });
    said.collect()
}

fn step(step: u64, kind: &str, more: Value) -> Value {
    let source = if kind == "SYSTEM_MESSAGE" {
        "SYSTEM"
    } else {
        "MODEL"
    };
    let mut record = json!({"step_index": step, "type": kind, "source": source, "status": "DONE",
        "created_at": "2026-12-28T01:05:32Z"});
    for (name, value) in more.as_object().unwrap() {
        record[name] = value.clone();
    }
    record
}

fn typed(at: u64, text: &str) -> Value {
    step(
        at,
        "USER_INPUT",
        json!({"source": "USER_EXPLICIT", "content": format!(
        "<USER_REQUEST>\n{text}\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nnow\n</ADDITIONAL_METADATA>")}),
    )
}

#[test]
fn a_recorded_session_is_read_once_and_the_same_however_it_grew() {
    let chat = Conversation::new("29b9e4ed-91ee-47ad-951b-2511b14712c5");
    fs::write(&chat.path, RECORDED).unwrap();
    let whole = chat.part(0, 0);
    // A name for each, though two steps after the rewind have a number used before.
    let names: BTreeSet<_> = (whole.records.iter())
        .map(|record| (record.source.clone(), record.part))
        .collect();
    assert_eq!(names.len(), whole.records.len());
    assert!(!(whole.records.iter()).any(|record| matches!(
        record.said,
        LogSaid::Notice {
            what: Noted::UnknownForm | Noted::Unreadable,
            ..
        }
    )));
    let texts = prompts(&whole.records);
    assert!(texts.contains(&"same\nsame") && texts.contains(&"same\nafter the rewind"));

    // Every call has its end, and each end is of a call.
    let mut calls = Vec::new();
    let mut ends = Vec::new();
    let mut answers = Vec::new();
    for record in &whole.records {
        match &record.said {
            LogSaid::Call { .. } => calls.push(record.source.clone()),
            LogSaid::Result {
                call,
                failed,
                answer,
                ..
            } => {
                ends.push(call.clone());
                answers.extend(answer.clone());
                assert!(!(*failed && answer.is_some()));
            }
            _ => {}
        }
    }
    assert!(calls.len() >= 9);
    assert_eq!(calls, ends);
    // One passed over was not answered.
    assert_eq!(answers, ["Blue", "color? Red\nsize? my own size"]);

    // Read as each line came, also with a part that begins at a step.
    fs::write(&chat.path, "").unwrap();
    let mut file = fs::File::options().append(true).open(&chat.path).unwrap();
    let (mut to, mut mark) = (0, 0);
    let mut grown = Vec::new();
    for line in RECORDED.lines() {
        writeln!(file, "{line}").unwrap();
        let part = chat.part(to, mark);
        assert_eq!(part.from, to);
        (to, mark) = (part.to, part.mark);
        grown.extend(part.records);
    }
    assert!(grown == whole.records);
}

#[test]
fn a_refusal_is_the_owners_and_a_step_cut_short_is_no_interrupt() {
    let chat = Conversation::new("73df303d-90e6-4e18-a680-0c6ca6a14546");
    let run = |name: &str| json!({"name": name, "args": {"CommandLine": "x"}});
    let refused = |error: &str| json!({"status": "ERROR", "error": error, "content": error});
    let records = chat.said(&[
        typed(0, "go"),
        step(
            1,
            "PLANNER_RESPONSE",
            json!({"tool_calls": [run("a"), run("b"), run("c"), run("d"), run("e")]}),
        ),
        step(
            2,
            "GENERIC",
            refused(
                "permission check failed for command \"echo hi\": user denied permission to run command:\necho hi",
            ),
        ),
        // The command's own words say it, a rule refused it.
        step(
            3,
            "GENERIC",
            refused(
                r#"permission check failed for command "x \": user denied permission": denied by your permission settings (x)"#,
            ),
        ),
        step(4, "GENERIC", json!({"status": "CANCELED"})),
        step(5, "GENERIC", json!({"exit_code": 1, "content": "A1: no"})),
        step(6, "GENERIC", json!({"exit_code": 0, "content": "A1: no"})),
    ]);
    let ends: Vec<_> = records
        .iter()
        .filter_map(|record| match &record.said {
            LogSaid::Result {
                failed,
                decided,
                answer,
                ..
            } => {
                assert_eq!(*answer, None);
                Some((*failed, decided.map(|end| (end.allowed, end.by))))
            }
            LogSaid::Notice { .. } => panic!("nothing is noted"),
            _ => None,
        })
        .collect();
    let owners = Some((false, DecidedBy::Owner));
    assert_eq!(
        ends,
        [
            (true, owners),
            (true, None),
            (true, None),
            (true, None),
            (false, None)
        ]
    );
}

#[test]
fn the_owners_words_are_whole_and_what_a_hook_adds_is_not_noted() {
    let chat = Conversation::new("8450c25d-669c-4a04-9749-d85544c1b90d");
    let words = [
        "<div>why?</div>",
        "<3 thanks",
        "what is </USER_REQUEST> for?",
        "[image: /tmp/a.png] this",
    ];
    let mut records: Vec<Value> = (0..).zip(words).map(|(at, text)| typed(at, text)).collect();
    let system = |at, content: &str| step(at, "SYSTEM_MESSAGE", json!({"content": content}));
    records.push(system(
        4,
        "The following system message was injected by a SessionStart hook:\nnote",
    ));
    records.push(system(5, &format!("[Message] timestamp=2026-12-28T09:00:00Z sender={ID}/task-1 priority=MESSAGE_PRIORITY_HIGH content=Task id \"{ID}/task-1\" finished with result: 0")));
    records.push(system(6, "sender=another says hello"));
    records.push(step(7, "PLANNER_RESPONSE", json!({"status": "CANCELED"})));
    records.push(step(8, "CHECKPOINT", json!({"content": "# Resuming"})));
    records.push(step(9, "SOMETHING_NEW", json!({"content": "words"})));
    let said = chat.said(&records);
    assert_eq!(prompts(&said), words);
    let noted: Vec<Noted> = (said.iter())
        .filter_map(|record| match record.said {
            LogSaid::Notice { what, .. } => Some(what),
            _ => None,
        })
        .collect();
    assert_eq!(
        noted,
        [
            Noted::FollowUp,
            Noted::Woken,
            Noted::Interrupted,
            Noted::UnknownForm
        ]
    );
}

/// A deleted chat stays deleted while nobody said anything to it; what may be words leaves it.
#[test]
fn only_what_is_surely_nobodys_words_is_no_use_of_a_chat() {
    let chat = Conversation::new("8450c25d-669c-4a04-9749-d85544c1b90e");
    let used = |later: &[Value]| {
        let mut records = vec![
            typed(0, "before"),
            step(
                1,
                "PLANNER_RESPONSE",
                json!({"tool_calls": [{"name": "ask_question",
                "args": {"questions": [{"question": "q", "options": ["a"]}]}}]}),
            ),
        ];
        records.extend(later.iter().cloned().map(|mut record| {
            record["created_at"] = json!("2026-12-28T02:00:00Z");
            record
        }));
        chat.said(&records);
        let at = chrono::DateTime::parse_from_rfc3339("2026-12-28T01:30:00Z").unwrap();
        Served::unguarded(&Agy).said_since(&SaidSince {
            session_id: chat.id.clone(),
            path: chat.path.clone(),
            at_ms: at.timestamp_millis(),
        })
    };
    let system = |content: &str| step(3, "SYSTEM_MESSAGE", json!({"content": content}));
    let call = json!({"tool_calls": [{"name": "run_command", "args": {}}]});
    let result = step(4, "GENERIC", json!({"content": "A1: a", "exit_code": 0}));
    let quiet = [
        step(3, "PLANNER_RESPONSE", call),
        result,
        step(5, "CHECKPOINT", json!({"content": "x"})),
        system(&format!(
            "[Message] timestamp=2026-12-28T09:00:00Z sender={ID}/task-1 priority=MESSAGE_PRIORITY_HIGH content=Task id \"{ID}/task-1\" finished with result: 0"
        )),
    ];
    assert!(!used(&quiet).unwrap());
    assert!(used(&[typed(2, "after")]).unwrap());
    assert!(used(&[step(2, "GENERIC", json!({"content": "A1: a"}))]).unwrap());
    assert!(used(&[system("sender=another says hello")]).is_err());
}

#[test]
fn a_conversations_files_are_its_transcript_plans_pictures_and_index_entry() {
    let chat = Conversation::new("8450c25d-669c-4a04-9749-d85544c1b90f");
    fs::write(&chat.path, format!("{}\n", typed(0, "go"))).unwrap();
    let folder = chat.path.ancestors().nth(3).unwrap().to_owned();
    for name in [
        "plan.md",
        "scratch/big.mp4",
        ".system_generated/logs/media/a.png",
        ".system_generated/logs/chunks/transcript_full/00000000.jsonl",
        ".system_generated/steps/1/output.txt",
    ] {
        let path = folder.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "x").unwrap();
    }
    let session = SessionRef {
        session_id: chat.id.clone(),
        hint: Some(chat.path.clone()),
    };
    let files = || {
        let files = Served::unguarded(&Agy).session_files(&session).unwrap();
        let files = files.unwrap().files;
        let mut named: Vec<_> = files
            .into_iter()
            .map(|file| (file.name, file.modified))
            .collect();
        named[1..].sort();
        named
    };
    let first = files();
    let names: Vec<&str> = first.iter().map(|(name, _)| &**name).collect();
    assert_eq!(
        names,
        [
            ".system_generated/logs/transcript_full.jsonl",
            ".system_generated/logs/media/a.png",
            "plan.md",
            "scratch/.vendetta-index.json",
        ]
    );
    assert_eq!(files(), first, "an entry that stays is not written again");
    let entry = fs::read(folder.join("scratch/.vendetta-index.json")).unwrap();
    let entry: Value = serde_json::from_slice(&entry).unwrap();
    assert_eq!(entry["conversation_id"], json!(chat.id));
    assert_eq!(entry["title"], "Title");
}

#[test]
fn a_chat_from_another_computer_goes_on_from_its_database_alone() {
    use vendetta_harness::wire::SessionPlaced;
    use vendetta_protocol::rpc::homes::ChatState;
    // Placing asks the process where its home is, not this test's thread.
    let home = tempfile::tempdir().unwrap();
    // SAFETY: nextest runs each test in a process of its own, and no thread runs yet.
    unsafe { std::env::set_var("VENDETTA_TEST_AGY_HOME", home.path()) };
    // One of its own, by which any agy here reads that form.
    let own = Conversation::new("8450c25d-669c-4a04-9749-d85544c1b930");
    let data = own.path.ancestors().nth(5).unwrap().to_owned();
    assert!(data.starts_with(home.path()));
    let databases = data.join("conversations");
    fs::create_dir_all(&databases).unwrap();
    let database = |path: &Path| {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let made = rusqlite::Connection::open(path).unwrap();
        let form = "PRAGMA user_version = 1; CREATE TABLE steps (words);";
        made.execute_batch(form).unwrap();
    };
    database(&databases.join(format!("{}.db", own.id)));

    let id = "8450c25d-669c-4a04-9749-d85544c1b931";
    let copy = tempfile::tempdir().unwrap();
    let state = format!("conversations/{id}.db");
    let logs = copy.path().join(".system_generated/logs");
    fs::create_dir_all(&logs).unwrap();
    let said = format!("{}\n", typed(0, "go"));
    fs::write(logs.join(TRANSCRIPT), &said).unwrap();
    let mut placed = SessionPlaced {
        session_id: id.into(),
        own: copy.path().to_owned(),
        shared: None,
        project: "/here".into(),
        state: Some(ChatState {
            name: state.clone(),
            format: 1,
            version: String::new(),
            too_large: false,
        }),
    };
    let place = |placed: &SessionPlaced| Served::unguarded(&Agy).place_session(placed);
    let refused = place(&placed).unwrap_err().to_string();
    assert!(refused.contains("lacks what"), "{refused}");
    assert!(!data.join("brain").join(id).exists());

    database(&copy.path().join(&state));
    // What an older database here logged would be written into the one that comes.
    let log = databases.join(format!("{id}.db-wal"));
    fs::write(&log, "of before").unwrap();
    let transcript = place(&placed).unwrap();
    assert_eq!(fs::read_to_string(&transcript).unwrap(), said);
    let there = fs::read(data.join(&state)).unwrap();
    assert_eq!(there, fs::read(copy.path().join(&state)).unwrap());
    assert!(!log.exists());
    // agy's index has it only once it ran here.
    let mut first = fs::File::open(&transcript)
        .map(std::io::BufReader::new)
        .unwrap();
    let header = vendetta_harness::Plugin::session_header(&Agy, &mut first, id);
    assert_eq!(header, Some((id.to_owned(), String::new())));

    // While its log holds something a copy goes along, and the database itself is named beside it.
    let open = rusqlite::Connection::open(data.join(&state)).unwrap();
    open.execute_batch("PRAGMA journal_mode = WAL; INSERT INTO steps VALUES ('one');")
        .unwrap();
    let instance = vendetta_instance::Instance::new("agy-copies");
    let session = SessionRef {
        session_id: id.into(),
        hint: Some(transcript.clone()),
    };
    let found = instance.run(|| Served::unguarded(&Agy).session_files(&session));
    let found = found.unwrap().unwrap();
    let copy = found.files.iter().find(|file| file.name == state).unwrap();
    assert!(copy.path.ends_with(format!("transcripts/agy/{id}.db")));
    let own = found.state_path.unwrap().canonicalize().unwrap();
    assert_eq!(own, data.join(&state).canonicalize().unwrap());

    placed.state = None;
    assert!(place(&placed).is_err(), "nothing to go on from");
}

/// As agy 1.6.3 records Esc while a reply is written.
#[test]
fn a_reply_stopped_as_it_was_written_keeps_its_words_and_says_so() {
    let chat = Conversation::new("8450c25d-669c-4a04-9749-d85544c1b910");
    let stopped = |at, content: &str| {
        let stopped = json!({"status": "ERROR", "error": "context canceled by user", "error_code": 2,
            "thinking": "Thinking first.", "content": content});
        step(at, "PLANNER_RESPONSE", stopped)
    };
    let records = [
        typed(0, "one"),
        stopped(1, "Partial words "),
        typed(2, "two"),
        stopped(3, ""),
        typed(4, "three"),
        step(5, "PLANNER_RESPONSE", json!({"content": "Done"})),
    ];
    let said = chat.said(&records);
    let said: Vec<String> = (said.iter())
        .map(|record| match &record.said {
            LogSaid::Prompt { text, .. } => text.clone(),
            LogSaid::Reply { text, interim, .. } => format!("{text} {interim}"),
            LogSaid::Notice { what, .. } => format!("{what:?}"),
            _ => panic!("nothing else was said"),
        })
        .collect();
    let expected = [
        "one",
        "Partial words true",
        "Interrupted",
        "two",
        "Interrupted",
        "three",
        "Done false",
    ];
    assert_eq!(said, expected);
    // What the apps get of the history without the log.
    let shown = vendetta_harness::testing::history_of(
        vendetta_harness::testing::harness(&Agy),
        &chat.id,
        Some(&chat.path),
        20,
        vendetta_harness::wire::HistoryContent {
            responses: true,
            reasoning: true,
            hidden: true,
        },
    );
    let shown = shown.unwrap().unwrap();
    let shown: Vec<(&str, bool)> = (shown.iter())
        .map(|entry| (&*entry.text, entry.interrupted))
        .collect();
    let expected = [
        ("one", false),
        ("Partial words", false),
        ("", true),
        ("two", false),
        ("", true),
        ("three", false),
        ("Done", false),
    ];
    assert_eq!(shown, expected);
}

#[test]
fn an_index_entry_that_is_no_plain_file_is_neither_read_nor_written() {
    use std::os::unix::fs::symlink;
    let away = tempfile::tempdir().unwrap();
    let kept = away.path().join(".vendetta-index.json");
    fs::write(&kept, "another's").unwrap();
    let put = [
        |folder: &Path, _: &Path| {
            fs::create_dir(folder.join("scratch")).unwrap();
            let pipe = folder.join("scratch/.vendetta-index.json");
            let made = std::process::Command::new("mkfifo").arg(pipe).status();
            assert!(made.unwrap().success());
        },
        |folder: &Path, away: &Path| {
            fs::create_dir(folder.join("scratch")).unwrap();
            let entry = folder.join("scratch/.vendetta-index.json");
            symlink(away.join(".vendetta-index.json"), entry).unwrap();
        },
        |folder: &Path, away: &Path| symlink(away, folder.join("scratch")).unwrap(),
    ];
    let chat = Conversation::new("8450c25d-669c-4a04-9749-d85544c1b920");
    fs::write(&chat.path, format!("{}\n", typed(0, "go"))).unwrap();
    let folder = chat.path.ancestors().nth(3).unwrap();
    let session = SessionRef {
        session_id: chat.id.clone(),
        hint: Some(chat.path.clone()),
    };
    for (at, put) in put.into_iter().enumerate() {
        put(folder, away.path());
        let found = Served::unguarded(&Agy).session_files(&session).unwrap();
        assert_eq!(found.unwrap().files.len(), 1, "the transcript alone");
        assert_eq!(fs::read_to_string(&kept).unwrap(), "another's");
        assert_eq!(fs::read_dir(away.path()).unwrap().count(), 1);
        let used = folder.join(format!(".system_generated/used-{at}"));
        fs::rename(folder.join("scratch"), used).unwrap();
    }
}
