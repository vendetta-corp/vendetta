//! Tests for reading Claude's transcripts into the message log, deleting, and the comparison.

mod found;
mod given;
mod groups;
mod matched;
mod own;
mod rewritten;
mod sandboxes;
mod turns;

use super::*;
use serde_json::{Value, json};
use std::{io::Write, sync::Arc};
use vendetta_harness::served::Served;
use vendetta_harness_claude::Claude;
use vendetta_instance::Instance;
use vendetta_message_log::Row;

const SESSION: &str = "977e0895-9d0d-429f-976b-2241cf573f0a";
/// In every synthetic text, and in nothing printed.
const MARK: &str = "MARKED-WORDS";

struct Desk {
    folder: tempfile::TempDir,
    instance: Arc<Instance>,
    claude: Served,
}

impl Desk {
    fn new(name: &str) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let instance = Instance::new(name);
        instance.set_var("XDG_STATE_HOME", folder.path().join("state"));
        instance.set_var("VENDETTA_TEST_LOG_ROOM", "none");
        Self {
            folder,
            instance,
            claude: Served::unguarded(&Claude),
        }
    }

    fn transcript(&self) -> PathBuf {
        self.folder.path().join(format!("{SESSION}.jsonl"))
    }

    fn write(&self, records: &[Value]) {
        let mut file = fs::File::options();
        let mut file = file
            .create(true)
            .append(true)
            .open(self.transcript())
            .unwrap();
        for record in records {
            writeln!(file, "{record}").unwrap();
        }
    }

    fn record(&self, id: &str, role: &str, stop: &str, content: Value) -> Value {
        json!({
            "isSidechain": false, "type": role, "uuid": id, "parentUuid": null,
            "timestamp": "2026-10-13T17:31:26.830Z",
            "cwd": self.folder.path(), "sessionId": SESSION, "version": "2.1.226",
            "message": {"id": format!("msg-{id}"), "type": "message", "role": role,
                "content": content, "stop_reason": stop}
        })
    }

    /// A turn with a prompt, thinking, a tool that failed, and a reply.
    fn turn(&self, name: &str) -> Vec<Value> {
        let id = |part: &str| format!("{name}-{part}");
        vec![
            self.record(
                &id("prompt"),
                "user",
                "",
                json!(format!("{MARK} do {name}")),
            ),
            self.record(
                &id("think"),
                "assistant",
                "tool_use",
                json!([{"type": "thinking", "thinking": format!("{MARK} think {name}")}]),
            ),
            self.record(
                &id("call"),
                "assistant",
                "tool_use",
                json!([{"type": "tool_use", "id": id("tool"), "name": "Bash",
                    "input": {"command": format!("echo {MARK} {name}")}}]),
            ),
            self.record(
                &id("result"),
                "user",
                "",
                json!([{"type": "tool_result", "tool_use_id": id("tool"),
                    "is_error": true, "content": "no"}]),
            ),
            self.record(
                &id("reply"),
                "assistant",
                "end_turn",
                json!([{"type": "text", "text": format!("{MARK} done {name}")}]),
            ),
        ]
    }

    /// A conversation the history lists, of the fixture harness; its transcript.
    fn listed(&self) -> PathBuf {
        let transcript = self.folder.path().join("listed.jsonl");
        let lines = [
            json!({"type": "session", "id": "listed", "cwd": self.folder.path()}),
            json!({"type": "message", "id": "1", "message": {"role": "user", "content": MARK}}),
            json!({"type": "message", "id": "2", "message": {"role": "assistant",
            "content": [{"type": "text", "text": "done"}], "stopReason": "stop"}}),
        ];
        fs::write(&transcript, lines.map(|line| format!("{line}\n")).concat()).unwrap();
        let listed = json!([{
            "boot": vendetta_protocol_rt::process::boot_id(), "server": "", "pane": "%1", "tmux_session": "$1",
            "provider": "fixture", "pid": u32::MAX, "process_start": "99", "session_id": "listed",
            "state": "idle", "detail": "", "updated_ms": chrono::Utc::now().timestamp_millis(),
            "title": "Listed", "project": "work", "tab": "", "cwd": self.folder.path(),
            "session_file": transcript,
        }]);
        fs::create_dir_all(history::directory()).unwrap();
        vendetta_layers_testing::write_journal(
            &history::directory().join("journal.json"),
            &listed.to_string(),
        );
        transcript
    }

    /// Everything listed there, read and compared.
    fn until_idle(keeper: &mut Keeper) {
        let steps = (0..20).take_while(|_| {
            keeper.step().unwrap();
            keeper.reading || !keeper.queue.is_empty() || !keeper.checks.is_empty()
        });
        assert!(steps.count() < 20, "it comes to rest");
    }

    /// A worker's keeper, just started, that knows the one conversation.
    fn keeper(&self) -> Keeper {
        let room = Room {
            accept: 0,
            delete: 0,
        };
        let mut keeper = Keeper::new(Log::open(&directory(), room).unwrap()).unwrap();
        keeper.targets = self.targets_of(true);
        keeper
    }

    fn targets_of(&self, live: bool) -> BTreeMap<Key, Target> {
        let target = Target {
            path: Some(self.transcript()),
            project: "/project".into(),
            title: "Title".into(),
            updated_ms: 1,
            live,
            created_ms: None,
            later: false,
            process: None,
        };
        BTreeMap::from([(key(), target)])
    }

    fn read(&self, keeper: &mut Keeper) {
        while keeper.read_on(&self.claude, &key()).unwrap() {}
    }

    fn apps(&self) -> Vec<vendetta_harness::wire::HistoryEntry> {
        let read = check::whole(session(&key(), Some(&self.transcript())));
        self.claude.history(&read).unwrap().unwrap()
    }
}

fn key() -> Key {
    ("claude".into(), SESSION.into())
}

fn rows(keeper: &Keeper) -> Vec<Row> {
    let chat = &keeper.chats[&key()].id;
    keeper.log().page(chat, None, 1000).unwrap().rows
}

fn kinds(rows: &[Row]) -> Vec<Kind> {
    rows.iter().map(|row| row.kind).collect()
}

const TURN: [Kind; 4] = [Kind::Message, Kind::Thinking, Kind::Tool, Kind::Reply];

#[test]
fn a_transcript_is_read_on_after_a_restart_and_written_once() {
    let desk = Desk::new("log-restart");
    let _entered = desk.instance.enter();
    desk.write(&desk.turn("one"));
    let before = fs::read(desk.transcript()).unwrap();
    let mut keeper = desk.keeper();
    desk.read(&mut keeper);
    let first = rows(&keeper);
    assert_eq!(kinds(&first), TURN);
    assert_eq!(first[0].text, format!("{MARK} do one"));
    let tool: Value = serde_json::from_str(first[2].data.as_deref().unwrap()).unwrap();
    assert_eq!(first[2].text, "Bash");
    assert_eq!(tool["failed"], true);
    assert_eq!(tool["input"]["command"], format!("echo {MARK} one"));
    assert_eq!(tool["line"], format!("⏺ Bash(echo {MARK} one)"));
    let chat = keeper.chats[&key()].clone();
    assert_eq!(chat.title.as_deref(), Some("Title"));
    let read_to = |keeper: &Keeper| {
        let path = desk.transcript();
        keeper.log().read_to(&chat.id, &path.to_string_lossy())
    };
    assert_eq!(read_to(&keeper).unwrap().offset, before.len() as i64);
    drop(keeper);

    // The next worker finds the chat again and reads only what is new.
    desk.write(&desk.turn("two"));
    let mut keeper = desk.keeper();
    desk.read(&mut keeper);
    assert_eq!(keeper.chats[&key()], chat);
    let both = rows(&keeper);
    assert_eq!(both[..4], first[..]);
    assert_eq!(kinds(&both[4..]), TURN);

    // Read again from its start, it adds nothing.
    let whole = LogRead {
        session: session(&key(), Some(&desk.transcript())),
        offset: 0,
        mark: 0,
    };
    let part = desk.claude.log_part(&whole).unwrap().unwrap();
    part::keep(
        &mut keeper.log(),
        &chat.id,
        part.records,
        &part::Told::default(),
        None,
    )
    .unwrap();
    assert_eq!(rows(&keeper).len(), both.len());
    assert_eq!(kinds(&rows(&keeper)), kinds(&both));
    assert!(fs::read(desk.transcript()).unwrap().starts_with(&before));
}

/// A keeper as a worker that starts has it.
fn anew() -> Keeper {
    let room = Room {
        accept: 0,
        delete: 0,
    };
    Keeper::new(Log::open(&directory(), room).unwrap()).unwrap()
}

/// Until then a turn that is not found may be in what was not read.
#[test]
fn a_chat_is_whole_once_its_transcript_was_read_as_it_came() {
    vendetta_layers_testing::serve();
    let desk = Desk::new("log-whole");
    let _entered = desk.instance.enter();
    let transcript = desk.listed();
    let named = ("fixture".to_owned(), "listed".to_owned());
    let is_whole = || is_whole(&named);
    let mut keeper = anew();
    assert!(!is_whole(), "nothing was read yet");
    Desk::until_idle(&mut keeper);
    assert!(is_whole());
    // It goes on while its agent works.
    let mut file = fs::File::options().append(true).open(&transcript).unwrap();
    writeln!(
        file,
        "{}",
        json!({"type": "message", "id": "3",
        "message": {"role": "user", "content": MARK}})
    )
    .unwrap();
    assert!(is_whole() && !is_read(&named));
    // It comes back from another computer.
    arrived(&named.0, &named.1);
    assert!(!is_whole());
    let read = (0..20).any(|_| {
        keeper.step().unwrap();
        is_whole() && is_read(&named)
    });
    assert!(read);
    // A log made anew has read nothing.
    drop(keeper);
    let _keeper = anew();
    assert!(!is_whole());
    // One without a transcript has said nothing.
    assert!(super::is_whole(&("fixture".into(), "another".into())));
}

/// Nothing more comes of it: whoever waits for what it says need not.
#[test]
fn a_transcript_that_is_gone_was_read() {
    vendetta_layers_testing::serve();
    let desk = Desk::new("log-gone-read");
    let _entered = desk.instance.enter();
    let transcript = desk.listed();
    let named = ("fixture".to_owned(), "listed".to_owned());
    let mut keeper = anew();
    Desk::until_idle(&mut keeper);
    fs::remove_file(&transcript).unwrap();
    assert!(!is_read(&named), "it may be written anew");
    said(&named.0, &named.1);
    Desk::until_idle(&mut keeper);
    assert!(is_read(&named) && is_whole(&named));
}

#[test]
fn a_question_has_its_answer_and_pictures_are_files() {
    let desk = Desk::new("log-question");
    let _entered = desk.instance.enter();
    let mut answered = desk.record(
        "answer",
        "user",
        "",
        json!([{"type": "tool_result", "tool_use_id": "ask", "content": "Blue"}]),
    );
    answered["toolUseResult"] = json!({"questions": [], "answers": {"Which?": "Blue"}});
    let picture = json!({"type": "image", "source":
        {"type": "base64", "media_type": "image/png", "data": "iVBORw0KGgo="}});
    desk.write(&[
        desk.record(
            "p",
            "user",
            "",
            json!([{"type": "text", "text": "look"}, picture]),
        ),
        desk.record(
            "q",
            "assistant",
            "tool_use",
            json!([{"type": "tool_use", "id": "ask", "name": "AskUserQuestion",
                "input": {"questions": [{"question": "Which?"}]}}]),
        ),
        answered,
    ]);
    let mut keeper = desk.keeper();
    desk.read(&mut keeper);
    let rows = rows(&keeper);
    assert_eq!(kinds(&rows), [Kind::Message, Kind::Question, Kind::Answer]);
    assert_eq!(rows[2].about.as_ref(), Some(&rows[1].key));
    assert_eq!(rows[2].text, "Blue");
    assert_eq!(rows[0].files.len(), 1);
}

#[test]
fn a_deleted_conversation_leaves_the_log_even_when_noted_before_a_crash() {
    let desk = Desk::new("log-delete");
    let _entered = desk.instance.enter();
    let conversation = vendetta_protocol::conversation_key("", "claude", 1, "", SESSION);
    // Without a log nothing is noted, nor its folder made.
    forget(std::slice::from_ref(&conversation)).unwrap();
    assert!(!directory().exists());

    desk.write(&desk.turn("one"));
    let mut keeper = desk.keeper();
    desk.read(&mut keeper);
    let chat = keeper.chats[&key()].id.clone();
    drop(keeper);
    // Its worker is gone before it deletes anything.
    forget(&[conversation]).unwrap();
    let mut keeper = desk.keeper();
    assert!(keeper.log().chat(&chat).is_ok());
    keeper.delete_noted().unwrap();
    assert!(matches!(keeper.log().chat(&chat), Err(Error::Gone)));
    assert!(keeper.chats.is_empty() && keeper.targets.is_empty());
    assert_eq!(fs::read_dir(notes()).unwrap().count(), 0);
    assert!(desk.transcript().exists());
    // Read in again it stays away, until its owner resumes it.
    keeper.targets = desk.targets_of(false);
    desk.read(&mut keeper);
    assert!(keeper.chats.is_empty());
    keeper.targets = desk.targets_of(true);
    desk.read(&mut keeper);
    assert_eq!(kinds(&rows(&keeper)), TURN);
    keeper.delete(&key()).unwrap();
    // No page of the log holds its words any longer.
    drop(keeper);
    for file in fs::read_dir(directory()).unwrap() {
        let path = file.unwrap().path();
        if path.is_file() {
            let bytes = fs::read(&path).unwrap();
            assert!(
                !bytes
                    .windows(MARK.len())
                    .any(|found| found == MARK.as_bytes())
            );
        }
    }
}

#[test]
fn a_chat_whose_transcript_is_gone_says_so_once() {
    let desk = Desk::new("log-gone");
    let _entered = desk.instance.enter();
    // Its folder is searched for the conversation.
    desk.instance
        .set_var("CLAUDE_CONFIG_DIR", desk.folder.path().join("claude"));
    let mut keeper = desk.keeper();
    keeper.targets.get_mut(&key()).unwrap().live = false;
    desk.read(&mut keeper);
    desk.read(&mut keeper);
    let rows = rows(&keeper);
    assert_eq!(kinds(&rows), [Kind::Notice]);
    assert!(rows[0].data.as_deref().unwrap().contains(HISTORY_GONE));
}

#[test]
fn the_log_agrees_with_the_apps_and_a_difference_shows_no_words() {
    let desk = Desk::new("log-check");
    let _entered = desk.instance.enter();
    desk.write(&desk.turn("one"));
    desk.write(&desk.turn("two"));
    let mut keeper = desk.keeper();
    desk.read(&mut keeper);
    let chat = keeper.chats[&key()].id.clone();
    let mut apps = desk.apps();
    assert_eq!(apps.len(), 6);
    assert_eq!(check::compare(&keeper.log(), &chat, &apps).unwrap(), None);
    keeper.check(&desk.claude, &key()).unwrap();
    assert!(found::of(findings::Kind::History).is_empty());

    // One the log has otherwise.
    apps[4].text.push_str(" more");
    let difference = check::compare(&keeper.log(), &chat, &apps)
        .unwrap()
        .unwrap();
    let said = difference.to_string();
    assert!(said.starts_with("the newest 1 agree, then the apps get a thinking of"));
    assert!(!said.contains(MARK));
}

#[test]
fn a_transcript_written_anew_is_read_from_its_start() {
    let desk = Desk::new("log-anew");
    let _entered = desk.instance.enter();
    desk.write(&desk.turn("one"));
    let mut keeper = desk.keeper();
    desk.read(&mut keeper);
    fs::remove_file(desk.transcript()).unwrap();
    // Longer than before, so only its mark tells.
    desk.write(&desk.turn("another"));
    desk.write(&desk.turn("one"));
    desk.read(&mut keeper);
    // Each has the place it has there.
    let texts: Vec<String> = rows(&keeper).into_iter().map(|row| row.text).collect();
    assert_eq!(texts.len(), 8);
    assert_eq!(texts[0], format!("{MARK} do another"));
    assert_eq!(texts[4], format!("{MARK} do one"));
}

/// What a reader before this one left out: a prompt typed while Claude worked, here in the first
/// of several parts. Also where the history names no transcript, or one that is gone.
#[test]
fn a_chat_read_by_an_earlier_reader_gets_its_missing_words_in_their_place() {
    let desk = Desk::new("log-again");
    let _entered = desk.instance.enter();
    let mut typed = desk.record("typed", "user", "", json!(""));
    typed["type"] = json!("attachment");
    typed["attachment"] = json!({"type": "queued_command", "commandMode": "prompt",
        "origin": {"kind": "human"}, "prompt": format!("{MARK} typed")});
    let long = desk.record(
        "long",
        "assistant",
        "tool_use",
        json!([{"type": "text", "text": "x".repeat(1_200_000)}]),
    );
    // A call that ends in a later part.
    let call = json!([{"type": "tool_use", "id": "split", "name": "Bash", "input": {}}]);
    let call = desk.record("split-call", "assistant", "tool_use", call);
    let result = json!([{"type": "tool_result", "tool_use_id": "split", "content": "ok"}]);
    let result = desk.record("split-result", "user", "", result);
    desk.write(&[call]);
    desk.write(&desk.turn("one"));
    // Another agent's words and the owner's in one record, which it kept as one row.
    let steered = |text: &str| {
        json!({"type": "text", "text":
        format!("The user sent a new message while you were working:\n{text}")})
    };
    let theirs = format!("<agent-message>{MARK}");
    let pasted = format!("<pasted_content>{MARK}");
    let both = json!([{"type": "tool_result", "tool_use_id": "none", "content": "ok"},
        steered(&theirs), steered(&pasted)]);
    let both = desk.record("both", "user", "", both);
    desk.write(&[typed, both, long, result]);
    desk.write(&desk.turn("two"));
    let mut keeper = desk.keeper();
    desk.read(&mut keeper);
    let expected = rows(&keeper);
    assert_eq!(expected.len(), 13);

    // As the earlier reader left it: the prompt a notice with no words, or not there at all.
    let path = desk.transcript();
    let path = path.to_string_lossy();
    let config = desk.folder.path().join("config");
    let found = config.join("projects/-work");
    fs::create_dir_all(&found).unwrap();
    fs::copy(desk.transcript(), found.join(format!("{SESSION}.jsonl"))).unwrap();
    // The tests run in a process each.
    unsafe { std::env::set_var("CLAUDE_CONFIG_DIR", &config) };
    let gone = desk.folder.path().join("gone.jsonl");
    let named = Some(desk.transcript());
    for (there, named) in [
        (true, named.clone()),
        (false, named),
        (false, None),
        (false, Some(gone)),
    ] {
        let targets = |keeper: &mut Keeper| {
            keeper.targets.get_mut(&key()).unwrap().path = named.clone();
        };
        keeper.log().delete_conversation("claude", SESSION).unwrap();
        keeper.chats.clear();
        keeper.read.clear();
        let target = keeper.targets[&key()].clone();
        let chat = keeper.chat(&key(), &target, None).unwrap();
        let old = |row: &Row| {
            let mut entry = part::again(row.clone());
            if entry.source.id == "typed" {
                entry.kind = Kind::Notice;
                entry.content.text.clear();
                entry.content.data = Some(json!({"what": "told"}).to_string());
            }
            if entry.source.id == "both" {
                entry.kind = Kind::Message;
                entry.content.text = format!("{theirs}\n{pasted}");
                entry.content.data = Some(json!({"unshown": true}).to_string());
            }
            entry
        };
        let mut entries: Vec<_> = expected.iter().map(old).collect();
        entries.retain(|entry| entry.source.id != "both" || entry.source.part == 0);
        entries.retain(|entry| there || entry.source.id != "typed");
        let whole = LogRead {
            session: session(&key(), Some(&desk.transcript())),
            offset: 0,
            mark: 0,
        };
        let mut part = desk.claude.log_part(&whole).unwrap().unwrap();
        while part.more {
            let next = LogRead {
                offset: part.to,
                mark: part.mark,
                ..whole.clone()
            };
            part = desk.claude.log_part(&next).unwrap().unwrap();
        }
        let to = ReadTo {
            offset: part.to.cast_signed(),
            mark: part.mark.wrapping_sub(1).cast_signed(),
        };
        keeper
            .log()
            .append(&chat, &entries, Some((&path, to)))
            .unwrap();
        let lacking = check::wordless(&keeper.log(), &chat).unwrap();
        assert_eq!(lacking, i64::from(there));
        let revs = |rows: &[Row]| -> Vec<_> {
            let before = rows
                .iter()
                .take_while(|row| row.text != format!("{MARK} typed"));
            before.map(|row| row.rev).take(5).collect()
        };
        let untouched = revs(&rows(&keeper));
        targets(&mut keeper);

        // Cut short, it starts over; what is saved is only the end.
        assert!(keeper.read_on(&desk.claude, &key()).unwrap());
        assert_eq!(keeper.log().read_to(&chat, &path).unwrap(), to);
        drop(keeper);
        keeper = desk.keeper();
        targets(&mut keeper);
        desk.read(&mut keeper);
        assert_eq!(
            revs(&rows(&keeper)),
            untouched,
            "what is there is not written again"
        );
        let told = |rows: &[Row]| -> Vec<_> {
            rows.iter()
                .map(|row| (row.n, row.kind, row.text.clone(), row.data.clone()))
                .collect()
        };
        assert_eq!(told(&rows(&keeper)), told(&expected));
        assert_eq!(check::wordless(&keeper.log(), &chat).unwrap(), 0);
        assert!(keeper.again.is_empty());
        let at = keeper.log().position().unwrap();
        keeper.read.clear();
        desk.read(&mut keeper);
        assert_eq!(keeper.log().position().unwrap(), at, "read again only once");
    }
    keeper.check(&desk.claude, &key()).unwrap();
    assert!(found::of(findings::Kind::History).is_empty());
    assert_eq!(keeper.wordless[&key()], 0);
}

/// The keeper's own steps, over a harness's socket: what the history lists is read, a deleted
/// conversation goes with its words, and pictures a new database found go once all is read.
#[test]
fn it_reads_what_the_history_lists_until_it_is_deleted() {
    vendetta_layers_testing::serve();
    let desk = Desk::new("log-steps");
    let _entered = desk.instance.enter();
    let transcript = desk.listed();
    let found = directory().join("files").join("a".repeat(64));
    vendetta_safe_fs::write_private(&found, b"picture").unwrap();

    let room = Room {
        accept: 0,
        delete: 0,
    };
    let mut keeper = Keeper::new(Log::open(&directory(), room).unwrap()).unwrap();
    assert!(found.exists());
    Desk::until_idle(&mut keeper);
    let key = ("fixture".to_owned(), "listed".to_owned());
    let chat = keeper.chats[&key].clone();
    assert_eq!(chat.title.as_deref(), Some("Listed"));
    let page = keeper.log().page(&chat.id, None, 9).unwrap();
    assert_eq!(kinds(&page.rows), [Kind::Message, Kind::Reply]);
    assert!(keeper.checked.contains_key(&key));
    assert!(found::of(findings::Kind::History).is_empty());
    assert!(!found.exists());

    // As a deletion does: its entry goes, and then what Vendetta holds of it.
    fs::remove_file(history::directory().join("journal.json")).unwrap();
    let conversation = vendetta_protocol::conversation_key("", "fixture", 1, "", "listed");
    forget(&[conversation]).unwrap();
    keeper.step().unwrap();
    assert!(matches!(keeper.log().chat(&chat.id), Err(Error::Gone)));
    assert!(transcript.exists());
}

/// The history is listed once a minute; the worker's list of its agents has a new chat's project
/// and title at once, and gets the log's name of the chat.
#[test]
fn a_chat_is_named_as_soon_as_its_agent_is() {
    vendetta_layers_testing::serve();
    let desk = Desk::new("log-named");
    let _entered = desk.instance.enter();
    let room = Room {
        accept: 0,
        delete: 0,
    };
    let mut keeper = Keeper::new(Log::open(&directory(), room).unwrap()).unwrap();
    Desk::until_idle(&mut keeper);
    desk.listed();
    let agent = |project: &str, title: &str| json!({"provider": "fixture", "session_id": "listed", "project": project, "title": title});
    let marked = || {
        let mut agents = [
            agent("", ""),
            json!({"provider": "fixture", "session_id": "other"}),
        ];
        let mut elsewhere = agent("", "");
        elsewhere["worker"] = "another".into();
        mark(&mut agents);
        mark(std::slice::from_mut(&mut elsewhere));
        assert!(agents[1]["log_chat"].is_null() && elsewhere["log_chat"].is_null());
        agents[0]["log_chat"].as_str().map(str::to_owned)
    };
    assert_eq!(marked(), None);

    // One the keeper has not heard of is looked for now, not at the next listing.
    listed(&[agent("desk", "")]);
    Desk::until_idle(&mut keeper);
    let key = ("fixture".to_owned(), "listed".to_owned());
    let chat = keeper.chats[&key].clone();
    assert_eq!(chat.project.as_deref(), Some("desk"));
    assert_eq!(chat.title.as_deref(), Some("Listed"));
    assert_eq!(marked(), Some(chat.id.clone()));

    // A title found after the last line needs no further one.
    let (rest, before) = (keeper.next_list, keeper.log().position().unwrap().rev);
    listed(&[agent("desk", "Named later")]);
    keeper.step().unwrap();
    assert_eq!(keeper.next_list, rest);
    let now = keeper.log().chat(&chat.id).unwrap();
    assert_eq!(now.title.as_deref(), Some("Named later"));
    assert!(keeper.log().position().unwrap().rev > before);

    // An empty name takes none away.
    listed(&[agent("", "")]);
    keeper.step().unwrap();
    assert_eq!(keeper.chats[&key].project.as_deref(), Some("work"));

    drop(keeper);
    let keeper = Keeper::new(Log::open(&directory(), room).unwrap()).unwrap();
    assert_eq!(marked(), Some(chat.id));
    let mut keeper = keeper;
    keeper.delete(&key).unwrap();
    assert_eq!(marked(), None);
}

/// Its files go to the copy as a turn ends, not line by line; without its worker seeing it work, too.
#[test]
fn a_running_chats_files_go_with_its_last_answer() {
    let desk = Desk::new("log-answered");
    let _entered = desk.instance.enter();
    let mut keeper = desk.keeper();
    let turn = desk.turn("one");
    let (last, before) = turn.split_last().unwrap();
    desk.write(before);
    desk.read(&mut keeper);
    assert_eq!(files::take_looks(), []);
    desk.write(std::slice::from_ref(last));
    desk.read(&mut keeper);
    assert_eq!(files::take_looks(), [key()]);
    // By these names a copy of the log and one of the transcript are compared.
    let transcript = fs::read_to_string(desk.transcript()).unwrap();
    for row in rows(&keeper) {
        let named = format!("\"{}\"", row.source.unwrap().id);
        assert!(transcript.contains(&named), "{named}");
    }

    let agent = |state: &str, at: i64| json!({"provider": "claude", "session_id": SESSION, "state": state, "updated_ms": at});
    let said = |state, at| {
        listed(&[agent(state, at)]);
        !std::mem::take(&mut noted().said).is_empty()
    };
    // The first listing is the worker's start.
    assert!(!said("idle", 1) && !said("idle", 1) && !said("running", 2));
    assert!(said("idle", 3) && !said("idle", 3) && said("idle", 5));
}

/// It has a transcript only once something is said in it.
#[test]
fn a_chat_listed_before_its_transcript_is_read_once_something_is_said() {
    vendetta_layers_testing::serve();
    let desk = Desk::new("log-begun");
    let _entered = desk.instance.enter();
    let mut keeper = desk.keeper();
    let begun = ("fixture".to_owned(), "listed".to_owned());
    let target = Target::unlisted(1, true);
    keeper.targets = BTreeMap::from([(begun.clone(), target)]);
    keeper.next_list = Instant::now() + CHECK;
    keeper.read_to_end(&begun, None);
    let transcript = desk.listed();
    keeper.look(|_, _| true);
    assert!(keeper.queue.is_empty());
    said(&begun.0, &begun.1);
    keeper.look_at_said(Instant::now()).unwrap();
    assert_eq!(keeper.queue, std::slice::from_ref(&begun));
    assert!(transcript.is_file());

    // One its worker lists before the history has it.
    keeper.targets.clear();
    keeper.queue.clear();
    keeper.unlisted.clear();
    let look = |keeper: &mut Keeper| {
        said(&begun.0, &begun.1);
        keeper.look_at_said(Instant::now()).unwrap();
        !keeper.queue.is_empty()
    };
    assert!(!look(&mut keeper));
    listed(&[json!({"provider": begun.0, "session_id": begun.1, "state": "idle"})]);
    assert!(look(&mut keeper));
}

/// Its worker lists it until its process is gone, and something may be said in it meanwhile.
#[test]
fn a_chat_just_deleted_is_not_found_again() {
    vendetta_layers_testing::serve();
    let desk = Desk::new("log-just-deleted");
    let _entered = desk.instance.enter();
    let mut keeper = desk.keeper();
    let begun = ("fixture".to_owned(), "listed".to_owned());
    assert!(desk.listed().is_file());
    listed(&[json!({"provider": begun.0, "session_id": begun.1, "state": "idle"})]);
    let mut found = || {
        keeper.targets.clear();
        keeper.queue.clear();
        keeper.next_list = Instant::now() + CHECK;
        said(&begun.0, &begun.1);
        keeper.look_at_said(Instant::now()).unwrap();
        keeper.targets.contains_key(&begun)
    };
    assert!(found());
    let deleted = json!([{"agent": ["", "fixture", 1, ""], "session_id": begun.1,
        "deleted_ms": chrono::Utc::now().timestamp_millis()}]);
    let journal = history::directory().join("deleted.json");
    fs::write(journal, deleted.to_string()).unwrap();
    assert!(!found());
}

/// The copy tells a made-up id by its form.
#[test]
fn an_id_a_reader_makes_up_is_known_as_one() {
    let id = vendetta_harness::fallback_id("codex", 70_000, u64::MAX);
    assert!(vendetta_message_log::is_made_up(&id), "{id}");
}

/// A message to a conversation makes its chat beside the keeper, which then has nothing to change in it.
#[test]
fn a_chat_made_for_a_message_is_marked_once_the_keeper_finds_it() {
    let desk = Desk::new("log-made");
    let _entered = desk.instance.enter();
    let mut keeper = desk.keeper();
    let key = ("fixture".to_owned(), "made".to_owned());
    let made = inbox::chat_for(&key, 100).unwrap();
    keeper.log().put_chat(&made).unwrap();
    let target = Target {
        path: None,
        project: String::new(),
        title: String::new(),
        updated_ms: 100,
        live: true,
        created_ms: None,
        later: false,
        process: None,
    };
    assert_eq!(keeper.chat(&key, &target, None).unwrap(), made.id);
    let mut agents = [json!({"provider": "fixture", "session_id": "made"})];
    mark(&mut agents);
    assert_eq!(agents[0]["log_chat"], made.id.as_str());
}

/// A full disk leaves the transcripts for later, so that deleting still has room; nothing is lost.
#[test]
fn a_full_disk_stops_the_reading_and_not_the_deleting() {
    vendetta_layers_testing::serve();
    let desk = Desk::new("log-full");
    let _entered = desk.instance.enter();
    let transcript = desk.listed();
    let keeper = |accept: u64| {
        let room = Room { accept, delete: 0 };
        Keeper::new(Log::open(&directory(), room).unwrap()).unwrap()
    };
    desk.write(&desk.turn("one"));
    let mut full = keeper(0);
    full.targets = desk.targets_of(true);
    desk.read(&mut full);
    let known = full.chats[&key()].id.clone();
    drop(full);

    let mut full = keeper(u64::MAX);
    for _ in 0..5 {
        full.step().unwrap();
    }
    assert_eq!((full.queue.len(), full.chats.len()), (1, 1));
    assert!(full.reading);
    let conversation = vendetta_protocol::conversation_key("", "claude", 1, "", SESSION);
    forget(&[conversation]).unwrap();
    // Nothing is due, so it rests.
    assert!(full.step().unwrap() > Duration::from_secs(1));
    assert!(matches!(full.log().chat(&known), Err(Error::Gone)));
    drop(full);

    let mut roomy = keeper(0);
    Desk::until_idle(&mut roomy);
    let chat = &roomy.chats[&("fixture".to_owned(), "listed".to_owned())];
    assert_eq!(roomy.log().page(&chat.id, None, 9).unwrap().rows.len(), 2);

    // A later start, with nothing new, compares nothing again.
    drop(roomy);
    let mut again = keeper(0);
    Desk::until_idle(&mut again);
    assert!(again.checked.is_empty());
    assert!(transcript.exists());
}

#[test]
fn a_comparison_waits_for_its_harness() {
    let desk = Desk::new("log-no-harness");
    let _entered = desk.instance.enter();
    let mut keeper = desk.keeper();
    keeper.targets.clear();
    let later = Instant::now() + LIST;
    (keeper.next_list, keeper.next_look) = (later, later);
    keeper.reading = false;
    let key = ("nowhere".to_owned(), "one".to_owned());
    keeper.checks.insert(key.clone(), Instant::now());
    keeper.step().unwrap();
    assert!(keeper.checks[&key] > Instant::now());
    // The daily check of the database has its turn.
    keeper.next_whole = Instant::now();
    keeper.step().unwrap();
    assert!(keeper.next_whole > Instant::now());
    assert!(keeper.step().unwrap() > Duration::from_secs(1));
}

#[test]
fn what_a_client_just_read_is_read_into_the_log_at_once() {
    vendetta_layers_testing::serve();
    let desk = Desk::new("log-said");
    let _entered = desk.instance.enter();
    let transcript = desk.listed();
    let mut keeper = desk.keeper();
    keeper.targets.clear();
    Desk::until_idle(&mut keeper);
    let later = Instant::now() + LIST;
    (keeper.next_list, keeper.next_look) = (later, later);
    let chat = keeper.chats.values().next().unwrap().id.clone();
    let rows = |keeper: &Keeper| keeper.log().page(&chat, None, 50).unwrap().rows.len();
    let before = rows(&keeper);
    let more = json!({"type": "message", "id": "3", "message": {"role": "assistant",
        "content": [{"type": "text", "text": "and more"}], "stopReason": "stop"}});
    let mut file = fs::File::options().append(true).open(transcript).unwrap();
    writeln!(file, "{more}").unwrap();
    keeper.step().unwrap();
    assert!(keeper.idle);
    assert_eq!(rows(&keeper), before, "no look is due");
    said("fixture", "listed");
    let began = Instant::now();
    rest(LIST, keeper.idle);
    assert!(began.elapsed() < LIST, "it ends an idle rest");
    keeper.step().unwrap();
    assert_eq!(rows(&keeper), before + 1);

    // The rest after work, which bounds how much is done, is had whole.
    said("fixture", "listed");
    let began = Instant::now();
    rest(Duration::from_millis(50), false);
    assert!(began.elapsed() >= Duration::from_millis(50));
    keeper.step().unwrap();

    // One that no list has yet is listed for early, a few times.
    for time in 0..=UNLISTED {
        keeper.next_list = later;
        said("fixture", "just begun");
        keeper.step().unwrap();
        assert_eq!(keeper.next_list < later, time < UNLISTED, "{time}");
    }
}

/// The worker just started: what a client reads from is a row at once, all else waits, at rest.
#[test]
fn before_the_first_listing_only_what_a_client_read_from_is_read() {
    vendetta_layers_testing::serve();
    let desk = Desk::new("log-early");
    let _entered = desk.instance.enter();
    let transcript = desk.listed();
    let journal = history::directory().join("journal.json");
    let mut entries: Vec<Value> = serde_json::from_slice(&fs::read(&journal).unwrap()).unwrap();
    let other = desk.folder.path().join("other.jsonl");
    let words = fs::read_to_string(&transcript).unwrap();
    fs::write(&other, words.replace("listed", "other")).unwrap();
    let mut entry = entries[0].clone();
    (entry["session_id"], entry["session_file"]) = (json!("other"), json!(other));
    (entry["pid"], entry["pane"]) = (json!(u32::MAX - 1), json!("%2"));
    entries.push(entry);
    vendetta_layers_testing::write_journal(&journal, &json!(entries).to_string());

    let mut keeper = desk.keeper();
    keeper.targets.clear();
    keeper.early = Some(Instant::now() + LIST);
    let rests = |keeper: &mut Keeper| {
        assert!(keeper.step().unwrap() > LIST / 2 && keeper.idle);
        let began = Instant::now();
        rest(Duration::from_millis(50), keeper.idle);
        assert!(began.elapsed() >= Duration::from_millis(50), "it rests");
    };
    rests(&mut keeper);
    assert!(keeper.targets.is_empty() && keeper.chats.is_empty());

    said("fixture", "listed");
    let began = Instant::now();
    rest(LIST, keeper.idle);
    assert!(began.elapsed() < LIST, "it ends the rest");
    keeper.step().unwrap();
    let key = |session: &str| ("fixture".to_owned(), session.to_owned());
    let chat = keeper.chats[&key("listed")].clone();
    assert_eq!(chat.title.as_deref(), Some("Listed"));
    let page = keeper.log().page(&chat.id, None, 9).unwrap();
    assert_eq!(kinds(&page.rows), [Kind::Message, Kind::Reply]);
    assert_eq!(keeper.targets.len(), 1);

    // A deletion noted meanwhile waits too, and is not forgotten.
    let conversation = vendetta_protocol::conversation_key("", "fixture", 1, "", "listed");
    entries.remove(0);
    vendetta_layers_testing::write_journal(&journal, &json!(entries).to_string());
    forget(&[conversation]).unwrap();
    rests(&mut keeper);
    assert!(keeper.log().chat(&chat.id).is_ok());
    keeper.early = None;
    Desk::until_idle(&mut keeper);
    assert!(matches!(keeper.log().chat(&chat.id), Err(Error::Gone)));
    assert!(keeper.chats.contains_key(&key("other")));
}

#[test]
fn a_listing_with_a_journal_unread_deletes_no_chat() {
    vendetta_layers_testing::serve();
    let desk = Desk::new("log-unread");
    let _entered = desk.instance.enter();
    let transcript = desk.listed();
    let mut keeper = desk.keeper();
    keeper.targets.clear();
    Desk::until_idle(&mut keeper);
    let journal = history::directory().join("journal.json");
    let deleted = json!([{"agent": ["", "fixture", 1, ""], "session_id": "listed",
        "deleted_ms": chrono::Utc::now().timestamp_millis()}]);
    fs::write(
        history::directory().join("deleted.json"),
        deleted.to_string(),
    )
    .unwrap();
    // Deleted, then resumed: a journal that cannot be read now may say so.
    vendetta_layers_testing::write_journal(&journal, "[");
    keeper.targets.clear();
    keeper.next_list_all = Instant::now();
    keeper.list(Instant::now()).unwrap();
    assert_eq!(keeper.chats.len(), 1);
    // A whole listing without it.
    fs::remove_file(&journal).unwrap();
    keeper.list(Instant::now()).unwrap();
    assert!(keeper.chats.is_empty());
    assert!(transcript.exists());
}

/// The coordinator hears that a chat is deleted here only once it is, or is surely not here.
#[test]
fn a_chat_that_cannot_be_read_is_not_said_to_be_gone() {
    let folder = tempfile::tempdir().unwrap();
    let room = Room {
        accept: 0,
        delete: 0,
    };
    let gone = |chat: &str| vendetta_message_log::Gone {
        rev: -1,
        chat: chat.into(),
        harness: Some("claude".into()),
        conversation: Some(SESSION.into()),
    };
    let asked = [gone("never-here"), gone("a-chat-of-this-log")];
    let mut log = Log::open(folder.path(), room).unwrap();
    log.put_chat(&Chat {
        id: "a-chat-of-this-log".into(),
        home: "home".into(),
        term: 1,
        harness: "claude".into(),
        conversation: Some(SESSION.into()),
        project: None,
        title: None,
        created_ms: 1,
        read_n: 0,
        muted: false,
        moved_from: None,
    })
    .unwrap();
    assert_eq!(copier::known(&log, &asked).unwrap().len(), 1);
    drop(log);

    // The pages that name the chat are lost.
    let path = folder.path().join("log.db");
    let mut bytes = fs::read(&path).unwrap();
    for page in bytes.chunks_mut(4096).skip(1) {
        if page.windows(18).any(|part| part == b"a-chat-of-this-log") {
            page.fill(0xff);
        }
    }
    fs::write(&path, bytes).unwrap();
    let log = Log::open(folder.path(), room).unwrap();
    assert!(copier::known(&log, &asked).is_err());
}

/// Whether a chat deleted while its computer was off was used since: anything said to it counts,
/// whoever said it, and nothing known to come by itself; of the rest it can't be told. The same of
/// what the log has read, and of what it has yet to.
#[test]
fn what_is_said_to_a_chat_after_the_delete_counts_as_use() {
    const DELETED: &str = "2026-10-13T18:00:00.000Z";
    const USED: Option<bool> = Some(true);
    const UNUSED: Option<bool> = Some(false);
    const LATER: &str = "2026-10-13T18:00:01.000Z";
    let asked_ms = chrono::DateTime::parse_from_rfc3339(DELETED).unwrap();
    let asked_ms = asked_ms.timestamp_millis();
    let shape = Desk::new("log-used-shapes");
    let user = |text: &str| shape.record("later", "user", "", json!(text));
    let with = |mut record: Value, more: Value| {
        let more = more.as_object().unwrap().clone();
        record.as_object_mut().unwrap().extend(more);
        record
    };
    let by_vendetta = json!({"origin": {"kind": "plugin", "name": "vendetta", "asUser": true}});
    let model = "<command-name>/model</command-name>\n<command-args>opus</command-args>";
    let result = |more: Value| {
        let content = json!([{"type": "tool_result", "tool_use_id": "asked", "content": "Blue"}]);
        with(shape.record("later", "user", "", content), more)
    };
    let steered = "The user sent a new message while you were working:\nAnd the tests";
    let queued = |mode: &str| {
        let queued = json!({"type": "queued_command", "prompt": "And that", "commandMode": mode});
        json!({"type": "attachment", "attachment": queued})
    };
    let system = |subtype: &str, content: &str| json!({"type": "system", "subtype": subtype, "content": content, "message": null});
    let peer = |handback: bool| {
        let origin = json!({"kind": "peer", "from": "a1", "handback": handback});
        with(
            user("From another session"),
            json!({"isMeta": true, "origin": origin}),
        )
    };
    let line = |line: &str| user(&format!("{line}\nGo on"));
    let denied = "The user doesn't want to proceed with this tool use. To tell you how to proceed, the user said:\nNo";
    let failed = |text: &str| {
        let result = json!([{"type": "tool_result", "tool_use_id": "asked", "is_error": true,
            "content": text}]);
        shape.record("later", "user", "", result)
    };
    let approved = |text: &str| {
        let result = json!([{"type": "tool_result", "tool_use_id": "asked", "content": text}]);
        shape.record("later", "user", "", result)
    };
    let queue =
        |text: &str| json!({"type": "queue-operation", "operation": "enqueue", "content": text});
    let cases = [
        ("the owner's prompt", USED, user("Go on")),
        (
            "a schedule's",
            USED,
            line("Vendetta: from the schedule \"Nightly\"."),
        ),
        (
            "a teammate's",
            USED,
            line("Vendetta: from the agent \"Lead\"."),
        ),
        (
            "a prompt by Vendetta's app",
            USED,
            with(user("Go on"), by_vendetta.clone()),
        ),
        (
            "one that looks like Claude's own",
            USED,
            with(
                user("<system-reminder>Go on</system-reminder>"),
                by_vendetta.clone(),
            ),
        ),
        (
            "one sent into a turn",
            USED,
            shape.record(
                "later",
                "user",
                "",
                json!([{"type": "tool_result", "tool_use_id": "asked", "content": "Blue"},
                    {"type": "text", "text": steered}]),
            ),
        ),
        (
            "one typed into a turn",
            USED,
            with(user(""), queued("prompt")),
        ),
        (
            "a skill",
            USED,
            user(
                "<command-message>review</command-message>\n<command-name>/review</command-name>\n<command-args>the diff</command-args>",
            ),
        ),
        ("a command", USED, user(model)),
        (
            "a command by Vendetta's app",
            USED,
            with(user(model), by_vendetta.clone()),
        ),
        (
            "a command kept as a system line",
            USED,
            with(
                user(""),
                system("local_command", "<command-name>/rename</command-name>"),
            ),
        ),
        ("a shell line", USED, user("<bash-input>ls</bash-input>")),
        (
            "an answer to a question",
            USED,
            result(json!({"toolUseResult": {"answers": {"Which?": "Blue"}}})),
        ),
        ("another session's message", USED, peer(false)),
        (
            "Vendetta's own command",
            UNUSED,
            with(
                user(
                    "<command-name>/reload-plugins</command-name>\n<command-args>--force</command-args>",
                ),
                by_vendetta,
            ),
        ),
        (
            "a shell line's output",
            UNUSED,
            user("<bash-stdout>a.txt</bash-stdout>"),
        ),
        (
            "a command's output",
            UNUSED,
            with(
                user(""),
                system(
                    "local_command",
                    "<local-command-stdout>Done</local-command-stdout>",
                ),
            ),
        ),
        (
            "a finished task's notice",
            UNUSED,
            user("<task-notification><tool-use-id>asked</tool-use-id></task-notification>"),
        ),
        (
            "one that came in a turn",
            UNUSED,
            with(user(""), queued("task-notification")),
        ),
        ("a subagent's report", UNUSED, peer(true)),
        (
            "a compaction's summary",
            UNUSED,
            with(user("So far"), json!({"isCompactSummary": true})),
        ),
        ("a tool's result", UNUSED, result(json!({}))),
        (
            "a stopped turn",
            UNUSED,
            shape.record(
                "later",
                "user",
                "",
                json!([{"type": "text", "text": "[Request interrupted by user]"}]),
            ),
        ),
        (
            "the end of a turn",
            UNUSED,
            shape.record(
                "later",
                "assistant",
                "end_turn",
                json!([{"type": "text", "text": "Done"}]),
            ),
        ),
        ("a tool that failed", UNUSED, failed("Exit code 1")),
        ("a tool denied with words", None, failed(denied)),
        (
            "a plan approved and edited",
            None,
            approved("Go on.\n\nThe plan as the user edited it:\nLess"),
        ),
        (
            "an edit changed before it was accepted",
            None,
            approved("Edited.\n\nThe user modified your proposed changes before accepting them."),
        ),
        (
            "one that only its record says was changed",
            None,
            result(json!({"toolUseResult": {"userModified": true}})),
        ),
        (
            "an edit accepted as it was",
            UNUSED,
            result(json!({"toolUseResult": {"userModified": false}})),
        ),
        (
            "a notice that waits",
            UNUSED,
            queue("<task-notification>Done</task-notification>"),
        ),
        ("words that wait", None, queue("Go on")),
        (
            "words after a reminder",
            None,
            user("<system-reminder>Be brief</system-reminder>\nGo on"),
        ),
        ("a kind nobody knows", None, json!({"type": "novel"})),
        (
            "a system line nobody knows",
            None,
            with(user(""), system("novel", "Go on")),
        ),
        (
            "an attachment nobody knows",
            None,
            json!({"type": "attachment", "attachment": {"type": "novel"}}),
        ),
        (
            "how long it took",
            UNUSED,
            with(user(""), system("turn_duration", "")),
        ),
    ];
    for (no, (what, counts, mut record)) in cases.into_iter().enumerate() {
        let desk = Desk::new(&format!("log-used-{no}"));
        let _entered = desk.instance.enter();
        desk.write(&desk.turn("before"));
        let ask =
            json!([{"type": "tool_use", "id": "asked", "name": "AskUserQuestion", "input": {}}]);
        desk.write(&[desk.record("ask", "assistant", "tool_use", ask)]);
        let mut keeper = desk.keeper();
        desk.read(&mut keeper);
        let told = || used::told(&desk.claude, &key(), asked_ms).ok();
        assert_eq!(told(), UNUSED, "before {what}");
        record["timestamp"] = json!(LATER);
        desk.write(&[record]);
        assert_eq!(told(), counts, "{what}, in the transcript");
        desk.read(&mut keeper);
        assert_eq!(told(), counts, "{what}, in the log");
    }
}

/// Whatever ran it again ended before the log looked, as while its worker was down.
#[test]
fn a_deleted_chat_that_ran_again_is_kept_again_with_its_receipt_there() {
    use crate::agents::lifecycle::{self, State};
    let desk = Desk::new("log-used-again");
    let _entered = desk.instance.enter();
    desk.write(&desk.turn("before"));
    let mut keeper = desk.keeper();
    desk.read(&mut keeper);
    let ran = |pid: u32, updated_ms: i64| {
        json!({"boot": "earlier", "server": "", "pane": "", "tmux_session": "",
            "provider": key().0, "pid": pid, "process_start": "99", "session_id": SESSION,
            "state": "idle", "detail": "", "updated_ms": updated_ms, "title": "", "project": "",
            "tab": "", "cwd": "", "session_file": desk.transcript()})
    };
    let folder = lifecycle::directory();
    let first = serde_json::from_value(ran(4_190_000, 1)).unwrap();
    let made = lifecycle::prepare(&folder, &[(first, Vec::new())]).unwrap();
    keeper.delete(&key()).unwrap();
    let mut kept = || {
        keeper.targets = desk.targets_of(false);
        keeper.read.clear();
        desk.read(&mut keeper);
        keeper.chats.contains_key(&key())
    };
    // Its rows alone went, or nothing ran it since.
    assert!(!kept());
    lifecycle::transition(&folder, &made[0].id, State::Prepared, State::Ready).unwrap();
    assert!(!kept());
    fs::create_dir_all(history::directory()).unwrap();
    let write = |ran: serde_json::Value| {
        let journal = history::directory().join("journal.json");
        vendetta_layers_testing::write_journal(&journal, &json!([ran]).to_string());
    };
    // One that had left it before has a record of it too.
    write(ran(4_190_001, 1));
    assert!(!kept());
    let later = chrono::Utc::now().timestamp_millis() + 1000;
    write(ran(4_190_001, later));
    assert!(kept());
}

/// Every transcript the history or the log names has to be there and be read to its end; one not
/// written since the Delete is, whatever its harness.
#[test]
fn whether_a_chat_was_used_is_told_by_every_transcript_named_or_not_at_all() {
    const DELETED: i64 = 1_800_000_000_000;
    let desk = Desk::new("log-used-named");
    let _entered = desk.instance.enter();
    // Nobody ran it from the default folder. The tests run in a process each.
    unsafe { std::env::set_var("CLAUDE_CONFIG_DIR", desk.folder.path().join("config")) };
    let told = || used::told(&desk.claude, &key(), DELETED);
    let file = desk.transcript();
    told().expect_err("nothing is known of it");
    let older = desk
        .folder
        .path()
        .join("older")
        .join(file.file_name().unwrap());
    fs::create_dir_all(older.parent().unwrap()).unwrap();
    let entries = [(&older, 1), (&file, 2)].map(|(path, at)| {
        json!({"boot": "earlier", "server": "", "pane": "%1", "tmux_session": "$1",
            "provider": key().0, "pid": 4_190_000 + at, "process_start": "99",
            "session_id": SESSION, "state": "idle", "detail": "", "updated_ms": at,
            "title": "", "project": "", "tab": "", "cwd": "", "session_file": path})
    });
    fs::create_dir_all(history::directory()).unwrap();
    fs::write(
        history::directory().join("journal.json"),
        json!(entries).to_string(),
    )
    .unwrap();
    let written = |path: &Path, at_ms: i64| {
        let at = SystemTime::UNIX_EPOCH + Duration::from_millis(at_ms.cast_unsigned());
        fs::File::options()
            .append(true)
            .open(path)
            .unwrap()
            .set_modified(at)
            .unwrap();
    };
    told().expect_err("neither is there");
    desk.write(&desk.turn("one"));
    fs::copy(&file, &older).unwrap();
    written(&older, DELETED - 1);
    written(&file, DELETED);
    assert!(!told().unwrap(), "all is from before");

    let whole = fs::read(&file).unwrap();
    let ends = |what: &str, bytes: &[u8], with: &[u8]| {
        fs::write(&file, [bytes, with].concat()).unwrap();
        written(&file, DELETED);
        told().expect_err(what);
    };
    ends("its last line has no end", &whole[..whole.len() - 1], b"");
    ends("a line is no record", &whole, b"{]\n");
    let long = vec![b' '; 16 * 1024 * 1024 + 1];
    ends("a line is too long", &whole, &[&long[..], b"\n"].concat());
    // Not written since, it says nothing later whatever is in it.
    written(&file, DELETED - 1);
    assert!(!told().unwrap());
    fs::remove_file(&older).unwrap();
    told().expect_err("the older one is gone");

    // As is one only the log names.
    fs::remove_dir_all(history::directory()).unwrap();
    fs::write(&file, &whole).unwrap();
    let mut keeper = desk.keeper();
    desk.read(&mut keeper);
    written(&file, DELETED - 1);
    assert!(!told().unwrap());
    fs::remove_file(&file).unwrap();
    told().expect_err("the log's is gone");
}

/// A refusal and who refused are in the result's record; that a dialog was allowed, and how a
/// subagent's ended, its bridge alone says.
#[test]
fn how_a_permission_was_decided_is_a_row_of_its_own() {
    let desk = Desk::new("log-decisions");
    let _entered = desk.instance.enter();
    let call = |id: &str| {
        let input = json!({"command": format!("echo {MARK}")});
        let call = json!([{"type": "tool_use", "id": id, "name": "Bash", "input": input}]);
        desk.record(&format!("{id}-call"), "assistant", "tool_use", call)
    };
    let result = |id: &str, words: &str, denied: Option<&str>| {
        let failed = denied.is_some();
        let block = json!([{"type": "tool_result", "tool_use_id": id, "is_error": failed, "content": words}]);
        let mut record = desk.record(&format!("{id}-result"), "user", "", block);
        if let Some(denied) = denied {
            record["toolDenialKind"] = json!(denied);
        }
        record
    };
    let approved = "The owner approved this call from Vendetta, but it has not run yet. Again.";
    let mut stopped = result("d", "No answer", Some("user-rejected"));
    stopped["toolDenialUnanswered"] = json!(true);
    desk.write(&[
        call("a"),
        result("a", "The user refused", Some("user-rejected")),
        call("b"),
        result("b", "Not allowed", Some("permission-rule")),
        call("c"),
        result("c", approved, Some("user-rejected")),
        call("d"),
        stopped,
        call("e"),
        result("e", "ok", None),
    ]);
    let mut keeper = desk.keeper();
    let start = crate::agents::discovery::process_start(std::process::id());
    keeper.targets.get_mut(&key()).unwrap().process = Some((std::process::id(), start));
    keeper.asks = |_, _| {
        let end = |call: &str, allowed, subagent, owner| vendetta_harness::native::DialogEnd {
            call: call.into(),
            tool: "Bash".into(),
            allowed,
            at_ms: 7,
            subagent,
            owner,
        };
        let dialog_ends = vec![
            end("e", true, false, true),
            end("not-read", true, false, true),
            end("s", false, true, false),
        ];
        Some(Told {
            fates: Vec::new(),
            rows: Vec::new(),
            dialog_ends,
        })
    };
    desk.read(&mut keeper);
    // Read again, nothing is written twice.
    desk.write(&desk.turn("after"));
    desk.read(&mut keeper);
    let all = rows(&keeper);
    let of = |call: &str| {
        let source = Source {
            id: call.into(),
            part: 0,
        };
        all.iter()
            .find(|row| row.source.as_ref() == Some(&source))
            .map(|row| row.key)
    };
    let decided: Vec<_> = (all.iter())
        .filter(|row| row.kind == Kind::Notice)
        .map(|row| {
            let data: Value = serde_json::from_str(row.data.as_deref().unwrap()).unwrap();
            assert_eq!((&data["what"], &*row.text), (&json!("decision"), "Bash"));
            assert!(
                !row.data.as_ref().unwrap().contains(MARK),
                "nothing of its input"
            );
            (row.about, data["allowed"].clone(), data["by"].clone())
        })
        .collect();
    let row = |call, allowed: bool, by: &str| (of(call), json!(allowed), json!(by));
    assert_eq!(
        decided,
        [
            row("a", false, "owner"),
            row("b", false, "rule"),
            row("c", true, "owner"),
            row("e", true, "owner"),
            (None, json!(false), json!("unknown")),
        ]
    );
}

#[test]
fn a_question_and_a_plan_say_what_they_ask() {
    let desk = Desk::new("log-asked");
    let _entered = desk.instance.enter();
    let ask = json!({"questions": [
        {"question": "Which color?", "options": [{"label": "Red", "description": "Warm"}, {"label": "Blue"}]},
        {"question": "Why?", "options": []},
    ]});
    let calls = json!([
        {"type": "tool_use", "id": "ask", "name": "AskUserQuestion", "input": ask},
        {"type": "tool_use", "id": "plan", "name": "ExitPlanMode", "input": {"plan": "# First this"}},
    ]);
    desk.write(&[desk.record("calls", "assistant", "tool_use", calls)]);
    let mut keeper = desk.keeper();
    desk.read(&mut keeper);
    let asked: Vec<Value> = (rows(&keeper).iter())
        .map(|row| {
            serde_json::from_str::<Value>(row.data.as_deref().unwrap()).unwrap()["asked"].clone()
        })
        .collect();
    let question = "**Which color?**\n\n- Red: Warm\n- Blue\n\n**Why?**";
    assert_eq!(asked, [json!(question), json!("# First this")]);
}

/// A prompt of another agent's says nothing of who sent it: the worker remembers, and what it
/// forgot since the row has.
#[test]
fn a_prompt_somebody_else_sent_names_its_sender_also_when_read_again() {
    use crate::agents::prompts::{Origin, OriginKind};
    let desk = Desk::new("log-senders");
    let _entered = desk.instance.enter();
    desk.write(&desk.turn("one"));
    let mut keeper = desk.keeper();
    desk.read(&mut keeper);
    let chat = keeper.chats[&key()].id.clone();
    let read_again = |senders: &part::Senders| {
        let whole = LogRead {
            session: session(&key(), Some(&desk.transcript())),
            offset: 0,
            mark: 0,
        };
        let part = desk.claude.log_part(&whole).unwrap().unwrap();
        let told = part::Told {
            senders,
            ..Default::default()
        };
        part::keep(&mut keeper.log(), &chat, part.records, &told, None).unwrap();
        rows(&keeper)[0].clone()
    };
    assert_eq!(read_again(&|_, _| Vec::new()).sender, None);
    let origin = Origin::of(OriginKind::Agent, Some("Tester".into()));
    for sent in [vec![(origin, 0)], Vec::new()] {
        let row = read_again(&|_, _| sent.clone());
        let data: Value = serde_json::from_str(row.data.as_deref().unwrap()).unwrap();
        assert_eq!(row.sender.as_deref(), Some("agent"));
        assert_eq!(data["origin"]["name"], "Tester");
    }
}

/// A sending names one message: the owner's own with the same words is nobody else's, in the same
/// part or a later one.
#[test]
fn the_same_words_again_are_not_the_one_s_who_sent_them_before() {
    use crate::agents::prompts::{Origin, OriginKind};
    let desk = Desk::new("log-same-words");
    let _entered = desk.instance.enter();
    desk.write(&desk.turn("one"));
    let mut keeper = desk.keeper();
    desk.read(&mut keeper);
    let chat = keeper.chats[&key()].id.clone();
    let agent = |name: &str| Origin::of(OriginKind::Agent, Some(name.into()));
    // Both noted a moment after the harness stored theirs.
    let sent = [(agent("Second"), 200_100), (agent("First"), 100_100)];
    let keep = |messages: &[(&str, i64)]| {
        let records = messages
            .iter()
            .map(|(source, ts_ms)| vendetta_harness::wire::LogRecord {
                source: (*source).into(),
                part: 0,
                ts_ms: *ts_ms,
                said: vendetta_harness::wire::LogSaid::Prompt {
                    text: "continue".into(),
                    images: Vec::new(),
                    command: false,
                    unshown: false,
                    given: false,
                    name: None,
                },
            });
        let told = part::Told {
            senders: &|_, at_ms| {
                let sent = sent.iter().filter(|(_, sent_ms)| *sent_ms <= at_ms + 5_000);
                sent.cloned().collect()
            },
            ..Default::default()
        };
        part::keep(&mut keeper.log(), &chat, records.collect(), &told, None).unwrap();
        let all = rows(&keeper);
        let named = all.iter().filter(|row| row.text == "continue").map(|row| {
            let data: Option<Value> =
                (row.data.as_deref()).map(|it| serde_json::from_str(it).unwrap());
            data.and_then(|data| Some(data["origin"]["name"].as_str()?.to_owned()))
        });
        named.collect::<Vec<_>>()
    };
    let names = [Some("First".to_owned()), Some("Second".to_owned()), None];
    let messages = [("a", 100_000), ("b", 200_000), ("c", 900_000)];
    assert_eq!(keep(&messages[..2]), names[..2]);
    assert_eq!(keep(&messages[2..]), names);
    // All read again at once, as after an update.
    assert_eq!(keep(&messages), names);
}

/// What the log itself made a row of names nobody else, also noted long after: it may wait for hours.
#[test]
fn a_message_the_log_has_for_somebody_names_no_other_however_late_it_was_noted() {
    use crate::agents::prompts::{Origin, OriginKind};
    let desk = Desk::new("log-noted-late");
    let _entered = desk.instance.enter();
    desk.write(&desk.turn("one"));
    let mut keeper = desk.keeper();
    desk.read(&mut keeper);
    let chat = keeper.chats[&key()].id.clone();
    let agent = Origin::of(OriginKind::Agent, Some("Tester".into()));
    let message = vendetta_message_log::Message {
        request: "device-1".into(),
        why: None,
        content: part::prompt(100_000, "continue".into(), Some(agent.clone())),
    };
    keeper.log().accept(&chat, &message).unwrap();
    let typed = vendetta_harness::wire::LogRecord {
        source: "typed".into(),
        part: 0,
        ts_ms: 7_300_000,
        said: vendetta_harness::wire::LogSaid::Prompt {
            text: "continue".into(),
            images: Vec::new(),
            command: false,
            unshown: false,
            given: false,
            name: None,
        },
    };
    let told = part::Told {
        senders: &|_, _| vec![(agent.clone(), 7_200_000)],
        ..Default::default()
    };
    part::keep(&mut keeper.log(), &chat, vec![typed], &told, None).unwrap();
    let source = Source {
        id: "typed".into(),
        part: 0,
    };
    let row = keeper.log().find(&chat, &source).unwrap().unwrap();
    assert_eq!((row.sender, row.data), (None, None));
}

/// A bridge that does not answer is waited for once in a reading, however many parts that has.
#[test]
fn a_bridge_that_does_not_answer_is_asked_once_in_a_reading() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static ASKED: AtomicUsize = AtomicUsize::new(0);
    let desk = Desk::new("log-silent");
    let _entered = desk.instance.enter();
    desk.write(&desk.turn("one"));
    let mut keeper = desk.keeper();
    desk.read(&mut keeper);
    let start = crate::agents::discovery::process_start(std::process::id());
    keeper.targets.get_mut(&key()).unwrap().process = Some((std::process::id(), start));
    keeper.asks = |_, _| {
        ASKED.fetch_add(1, Ordering::Relaxed);
        None
    };
    let long = |n: usize| {
        let said = json!([{"type": "text", "text": "word ".repeat(150_000)}]);
        desk.record(&format!("long-{n}"), "assistant", "end_turn", said)
    };
    for reading in 1..=2 {
        desk.write(&(0..4).map(|n| long(reading * 10 + n)).collect::<Vec<_>>());
        keeper.queue.push_back(key());
        desk.read(&mut keeper);
        keeper.leave_first();
        assert_eq!(ASKED.load(Ordering::Relaxed), reading);
    }
}

#[test]
fn where_no_log_is_kept_none_is_waited_for() {
    let instance = Instance::new("log-nowhere");
    instance.set_var("VENDETTA_TEST_MESSAGE_LOG_OPEN_MS", "60000");
    let _entered = instance.enter();
    let began = Instant::now();
    assert!(matches!(inbox::unsettled(), Err(inbox::Error::InUse)));
    assert!(
        began.elapsed() < Duration::from_secs(30),
        "it was waited for"
    );
}
