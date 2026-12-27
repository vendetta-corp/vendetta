//! Workers' message logs, copied to the coordinator over their links: on after a cut, deleted with
//! the chat whoever was off, and nobody else's to write.

use super::*;
use std::path::Path;
use vendetta_message_log::{Copied, Log, Room, Row};

const ROOM: Room = Room {
    accept: 0,
    delete: 0,
};

/// An idle agent of `worker` that said `text`, and its conversation.
pub(super) fn agent(worker: &Worker, name: &str, text: &str) -> (crate::world::Agent, String) {
    let folder = worker.0.dir.join(name);
    std::fs::create_dir_all(folder.join(".git")).unwrap();
    let agent = worker.0.start_agent(&folder, name);
    worker.0.reply(&agent, text);
    worker.0.status(&agent, json!({"state": "idle"}));
    let conversation = wait(
        || format!("{name} listed idle"),
        || {
            let listed = worker.call("list_agents", json!({}));
            let mut agents = listed["agents"].as_array()?.iter();
            let own = agents.find(|one| one["worker"].is_null() && one["pid"] == agent.pid)?;
            (own["state"] == "idle").then_some(())?;
            own["conversation_key"].as_str().map(str::to_owned)
        },
    );
    (agent, conversation)
}

/// `/clear` in `agent`, whose process goes on as conversation `after`, which says `text`.
pub(super) fn clear(
    worker: &Worker,
    agent: &mut crate::world::Agent,
    after: &str,
    text: &str,
) -> String {
    let sessions = worker.0.agents_dir().join("fixture-home/sessions/fixture");
    let folder = worker.0.dir.join(&agent.session);
    let header = json!({"type": "session", "id": after, "cwd": folder});
    std::fs::write(
        sessions.join(format!("1_{after}.jsonl")),
        format!("{header}\n"),
    )
    .unwrap();
    agent.session = after.into();
    worker.0.reply(agent, text);
    let now = chrono::Utc::now().timestamp_millis();
    let status = json!({"session_id": after, "updated_ms": now});
    worker.0.status(agent, status);
    vendetta_protocol::conversation_key("", "fixture", 0, "", after)
}

/// A folder's files, copied: the log in it is open.
fn taken(from: &Path) -> tempfile::TempDir {
    let to = tempfile::tempdir().unwrap();
    let mut folders = vec![from.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let path = entry.path();
            let there = to.path().join(path.strip_prefix(from).unwrap());
            if path.is_dir() {
                std::fs::create_dir_all(&there).unwrap();
                folders.push(path);
            } else if let Ok(bytes) = std::fs::read(&path) {
                std::fs::write(there, bytes).unwrap();
            }
        }
    }
    to
}

/// What a log says, but for its change numbers, by the chats' conversations.
fn said(log: &Log) -> Option<Vec<(Option<String>, Vec<Row>)>> {
    let mut chats = log.chats().ok()?;
    chats.sort_by(|one, other| one.id.cmp(&other.id));
    let all = chats.into_iter().map(|chat| {
        let rows = log.page(&chat.id, None, 1000).ok()?.rows;
        Some((chat.conversation, rows))
    });
    all.collect()
}

pub(super) struct Copies<'a>(pub(super) &'a Coordinator);

impl Copies<'_> {
    fn folder(&self) -> PathBuf {
        let state = vendetta_coordinator::coordinator::state_directory;
        self.0.world.run(state).join("message-logs")
    }

    /// Waits until the copy of `worker`, `id` there, says what its log does, with `texts` rows
    /// each once.
    pub(super) fn same(&self, worker: &Worker, id: &str, texts: &[&str]) {
        wait(
            || format!("the copy has {texts:?}"),
            || {
                let own = taken(&worker.state().join("log"));
                let own = said(&Log::open(own.path(), ROOM).ok()?)?;
                let copy = taken(&self.folder().join(id));
                let copy = said(Copied::open(copy.path(), ROOM).ok()?.log())?;
                let times = |text: &&str| {
                    let rows = copy.iter().flat_map(|(_, rows)| rows);
                    rows.filter(|row| row.text == **text).count()
                };
                (own == copy && texts.iter().all(|text| times(text) == 1)).then_some(())
            },
        );
    }

    /// Waits until the copy of `worker` has each transcript of its fixture agents, byte for byte,
    /// that `texts` are in.
    fn transcripts(&self, worker: &Worker, id: &str, texts: &[&str]) {
        let sessions = worker.0.run(|| {
            PathBuf::from(vendetta_instance::var_os("FIXTURE_AGENT_DIR").unwrap()).join("sessions")
        });
        let own: Vec<Vec<u8>> = files(&sessions)
            .into_iter()
            .filter(|bytes| texts.iter().any(|text| has(bytes, text)))
            .collect();
        assert!(!own.is_empty(), "{texts:?} were said");
        wait(
            || format!("the copy has the transcripts of {texts:?}"),
            || {
                let there = self.sessions(id)?;
                own.iter().all(|own| there.contains(own)).then_some(())
            },
        );
    }

    /// Every session file in the copy of worker `id`.
    fn sessions(&self, id: &str) -> Option<Vec<Vec<u8>>> {
        let copy = taken(&self.folder().join(id));
        let copy = Copied::open(copy.path(), ROOM).ok()?;
        let mut all = Vec::new();
        for chat in copy.log().chats().ok()? {
            for file in copy.session_files(&chat.id).ok()? {
                let mut bytes = Vec::new();
                copy.read_session(&chat.id, &file.name, &mut bytes).ok()?;
                all.push(bytes);
            }
        }
        Some(all)
    }

    /// Whether any session file there says `text`: packed, a search of the files finds none.
    fn session_says(&self, id: &str, text: &str) -> bool {
        self.sessions(id)
            .is_none_or(|all| all.iter().any(|bytes| has(bytes, text)))
    }

    /// Whether any file of the copies holds `text`.
    pub(super) fn holds(&self, text: &str) -> bool {
        holds(&self.folder(), text)
    }
}

fn has(bytes: &[u8], text: &str) -> bool {
    bytes
        .windows(text.len())
        .any(|part| part == text.as_bytes())
}

/// Every file in `folder`, and in those within.
fn files(folder: &Path) -> Vec<Vec<u8>> {
    let mut folders = vec![folder.to_owned()];
    let mut files = Vec::new();
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
            } else {
                files.extend(std::fs::read(&path));
            }
        }
    }
    files
}

pub(super) fn holds(folder: &Path, text: &str) -> bool {
    files(folder).iter().any(|bytes| has(bytes, text))
}

pub(super) fn gone(what: &str, holds: impl Fn() -> bool) {
    wait(|| format!("{what} is gone"), || (!holds()).then_some(()));
}

#[test]
fn a_worker_s_log_is_copied_on_after_a_cut_and_a_deletion_follows() {
    timers(&[("MESSAGE_LOG_CONSTANT", "1000")]);
    let coordinator = Coordinator::start("");
    let copies = Copies(&coordinator);
    let a = Worker::start("a", "");
    // Alone it keeps its log.
    let (one, _) = agent(&a, "one", "before-any-coordinator");
    let log = a.state().join("log");
    wait(
        || "its own log has it".into(),
        || holds(&log, "before-any-coordinator").then_some(()),
    );
    let id = a.join(&coordinator, "a");
    copies.same(&a, &id, &["before-any-coordinator"]);
    wait(
        || "the copy was compared with the log".into(),
        || {
            let found = std::fs::read(log.join("check.json")).ok()?;
            let found: Value = serde_json::from_slice(&found).ok()?;
            (found["copied"]["rev"].as_i64()? > 0).then_some(())
        },
    );
    a.0.reply(&one, "while-linked");
    copies.same(&a, &id, &["before-any-coordinator", "while-linked"]);

    // What is said and deleted while the coordinator is away follows, over a restart too.
    let (_two, second) = agent(&a, "two", "to-be-deleted");
    copies.same(&a, &id, &["to-be-deleted"]);
    copies.transcripts(&a, &id, &["while-linked", "to-be-deleted"]);
    coordinator.cut();
    a.0.reply(&one, "while-cut");
    let deleted = a.owner("delete_agent", json!({ "agent": second }));
    assert_eq!(deleted["deleted"], true, "{deleted}");
    gone("the deleted chat, here", || holds(&log, "to-be-deleted"));
    assert!(copies.holds("to-be-deleted"));
    let a = a.restart();
    coordinator.restore();
    copies.same(
        &a,
        &id,
        &["before-any-coordinator", "while-linked", "while-cut"],
    );
    gone("the deleted chat, there", || {
        copies.holds("to-be-deleted") || copies.session_says(&id, "to-be-deleted")
    });
    copies.transcripts(&a, &id, &["while-cut"]);

    // Another worker gets its own copy, an empty one; a batch not understood is not quoted.
    let other = StandIn::join(&coordinator, "other");
    let link = other.link(&coordinator, refuse_all());
    let own = link.call("log_at", json!({})).unwrap();
    assert!(own["at"].is_null(), "{own}");
    let odd = json!({"changes": {"to": "words-in-a-batch"}});
    let refused = link.call("log_copy", odd).unwrap_err();
    assert!(!format!("{refused:#}").contains("words-in-a-batch"));
}

/// The computer's log is lost before a deletion in it was copied, so nothing there says the copy
/// must go: the next Delete, which finds nothing left on the computer, does.
#[test]
fn a_repeated_delete_takes_the_copy_of_a_chat_whose_deletion_was_lost() {
    // What is deleted and still has its transcript is not read again.
    timers(&[("MESSAGE_LOG_LIST", "300")]);
    let coordinator = Coordinator::start("");
    let copies = Copies(&coordinator);
    let a = Worker::start("a", "");
    let id = a.join(&coordinator, "a");
    let (one, _) = agent(&a, "one", "stays-there");
    let (_two, second) = agent(&a, "two", "to-be-deleted");
    copies.same(&a, &id, &["stays-there", "to-be-deleted"]);
    coordinator.cut();
    let delete = |a: &Worker| a.owner("delete_agent", json!({ "agent": second }));
    let deleted = delete(&a);
    assert_eq!(deleted["deleted"], true, "{deleted}");
    let log = a.state().join("log");
    gone("the deleted chat, here", || holds(&log, "to-be-deleted"));

    a.0.stop_now().unwrap();
    std::fs::remove_dir_all(&log).unwrap();
    let a = a.restart();
    coordinator.restore();
    a.0.reply(&one, "after-the-loss");
    wait(
        || "the new log is copied".into(),
        || copies.holds("after-the-loss").then_some(()),
    );
    assert!(copies.holds("to-be-deleted"), "its deletion was not lost");
    let deleted = delete(&a);
    assert_eq!(deleted["deleted"], true, "{deleted}");
    gone("the deleted chat, there", || {
        copies.holds("to-be-deleted") || copies.session_says(&id, "to-be-deleted")
    });
    assert!(copies.holds("after-the-loss"));
}

/// A row is there soon after a client read its words, in a chat just begun too, and no look was due:
/// on a Mac 4 to 36 ms after its record was written, and 42 to 175 ms at the coordinator.
#[test]
fn what_a_client_reads_is_a_row_at_once_here_and_at_the_coordinator() {
    timers(&[
        ("MESSAGE_LOG_LOOK", "300000"),
        ("MESSAGE_LOG_UNLISTED", "100"),
    ]);
    reads_at_once();
}

#[test]
fn what_a_client_reads_is_a_row_at_once_also_just_after_the_worker_started() {
    timers(&[("MESSAGE_LOG_FIRST", "300000")]);
    reads_at_once();
}

fn reads_at_once() {
    let coordinator = Coordinator::start("");
    let copies = Copies(&coordinator);
    let a = Worker::start("a", "");
    let id = a.join(&coordinator, "a");
    let (one, _) = agent(&a, "one", "said-0");
    let listed = a.call("list_agents", json!({}));
    let mut agents = listed["agents"].as_array().unwrap().iter();
    let handle = agents.find(|agent| agent["pid"] == one.pid).unwrap()["id"].clone();
    let mut cursor = Value::Null;
    let mut read = || {
        let asked = json!({"id": handle, "cursor": cursor});
        cursor = a.call("read_agent_progress", asked)["cursor"].clone();
    };
    read();
    let log = a.state().join("log");
    wait(
        || "the first is a row".into(),
        || holds(&log, "said-0").then_some(()),
    );
    copies.same(&a, &id, &["said-0"]);
    for time in 1..=3 {
        let text = format!("said-{time}-now");
        a.0.reply(&one, &text);
        read();
        wait(|| "a row here".into(), || holds(&log, &text).then_some(()));
        wait(
            || "a row there".into(),
            || copies.holds(&text).then_some(()),
        );
    }
}

/// Each reads its own folders, though one process runs both here.
#[test]
fn two_workers_each_keep_and_copy_their_own_agents_words() {
    timers(&[
        ("MESSAGE_LOG_LIST", "100"),
        ("MESSAGE_LOG_LOOK", "100"),
        ("MESSAGE_LOG_COPY", "20"),
    ]);
    let coordinator = Coordinator::start("");
    let copies = Copies(&coordinator);
    let workers = ["a", "b"].map(|name| {
        let worker = Worker::start(name, "");
        let id = worker.join(&coordinator, name);
        (worker, id, format!("said-on-{name}"))
    });
    let _agents = workers
        .each_ref()
        .map(|(worker, _, text)| agent(worker, "one", text));
    for (worker, id, text) in &workers {
        copies.same(worker, id, &[text]);
        for (_, _, other) in workers.iter().filter(|(_, _, other)| other != text) {
            assert!(!holds(&worker.state().join("log"), other), "{other}");
        }
    }
}

/// It may be at work there, which only it can say: whoever asks, and however, the chat stays whole
/// until the computer is back. Then both copies go.
#[test]
fn a_chat_of_a_computer_that_is_off_stays_until_it_is_back() {
    // What is deleted and still has its transcript is not read again.
    timers(&[("MESSAGE_LOG_LIST", "300")]);
    let coordinator = Coordinator::start("");
    let copies = Copies(&coordinator);
    let a = Worker::start("a", "");
    // A's link is not cut with B's.
    let code = coordinator.invite("a");
    a.0.enroll(&coordinator.direct, &code, Some("a"), &[])
        .unwrap();
    a.0.linked_to(&coordinator.world, "a");
    let b = Worker::start("b", "");
    let id = b.join(&coordinator, "b");
    let (one, conversation) = agent(&b, "one", "before-the-delete");
    let there = vendetta_protocol::worker_key(&id, &conversation).unwrap();
    let listed = |state: &str| {
        wait(
            || format!("A lists it {state}"),
            || {
                let listed = a.call("list_agents", json!({}));
                let mut agents = listed["agents"].as_array()?.iter();
                let own = agents.find(|one| one["conversation_key"] == there.as_str())?;
                (own["state"] == state).then(|| own["process_key"].clone())
            },
        )
    };
    b.0.prompt_record(&one, "a-long-task");
    b.0.status(&one, json!({"state": "running"}));
    let process = listed("running");
    copies.same(&b, &id, &["before-the-delete", "a-long-task"]);
    copies.transcripts(&b, &id, &["before-the-delete"]);
    coordinator.cut();
    wait(
        || "B is off".into(),
        || {
            let workers = coordinator.world.workers().unwrap();
            let b = workers.iter().find(|worker| worker.name == "b")?;
            (b.state != vendetta_protocol::rpc::coordinator::WorkerState::Linked).then_some(())
        },
    );
    for asked in [
        json!({"agent": there}),
        json!({"agent": there, "exited": true}),
    ] {
        let refused = format!("{:#}", a.try_owner("delete_agent", asked).unwrap_err());
        assert!(
            refused.contains("worker_unreachable: Its computer is off")
                && refused.contains("its chat stays"),
            "{refused}"
        );
    }
    assert!(copies.holds("before-the-delete") && copies.session_says(&id, "before-the-delete"));

    coordinator.restore();
    assert_eq!(listed("running"), process);
    copies.same(&b, &id, &["before-the-delete", "a-long-task"]);
    let working = a.owner("delete_agent", json!({ "agent": there }));
    assert_eq!(working["rejected"], true, "{working}");
    b.0.answer_record(&one, "done");
    b.0.status(&one, json!({"state": "idle"}));
    listed("idle");
    let deleted = a.owner("delete_agent", json!({ "agent": there }));
    assert_eq!(deleted["deleted"], true, "{deleted}");
    let log = b.state().join("log");
    gone("the chat, on both", || {
        holds(&log, "before-the-delete")
            || copies.holds("before-the-delete")
            || copies.session_says(&id, "before-the-delete")
    });
}

/// After `/clear` one process has run two conversations. Auto-delete takes the second once that
/// ended; the first stays on the computer and in the copy until the owner deletes it.
#[test]
fn auto_delete_leaves_the_chat_its_process_ran_before() {
    timers(&[("AUTO_DELETE_FIRST", "500"), ("AUTO_DELETE_CHECK", "500")]);
    let coordinator = Coordinator::start("");
    let copies = Copies(&coordinator);
    let a = Worker::start("a", "[auto_delete]\nephemeral_after = \"1m\"\n");
    let id = a.join(&coordinator, "a");
    let (mut one, before) = agent(&a, "before", "stays-from-before");

    let after = clear(&a, &mut one, "after", "goes-after-clear");
    copies.same(&a, &id, &["stays-from-before", "goes-after-clear"]);
    copies.transcripts(&a, &id, &["stays-from-before", "goes-after-clear"]);
    a.owner(
        "ephemeral_agents",
        json!({"agents": [after], "ephemeral": true}),
    );
    one.kill();
    wait(
        || "it ended".into(),
        || {
            let history = a.call("list_history", json!({"limit": 20}));
            let mut entries = history["entries"].as_array()?.iter();
            entries
                .any(|entry| entry["session_id"] == "after" && entry["exited"] == true)
                .then_some(())
        },
    );
    // Some minutes ago, as its history has it.
    for file in std::fs::read_dir(a.state().join("history")).unwrap() {
        let path = file.unwrap().path();
        if path.extension().is_none_or(|end| end != "json") || path.ends_with("deleted.json") {
            continue;
        }
        let mut entries: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        for entry in entries.as_array_mut().unwrap() {
            entry["updated_ms"] = json!(entry["updated_ms"].as_i64().unwrap() - 5 * 60_000);
        }
        std::fs::write(&path, entries.to_string()).unwrap();
    }

    let log = a.state().join("log");
    gone("the chat after /clear", || {
        holds(&log, "goes-after-clear") || copies.holds("goes-after-clear")
    });
    copies.same(&a, &id, &["stays-from-before"]);
    assert!(copies.session_says(&id, "stays-from-before"));
    assert!(!copies.session_says(&id, "goes-after-clear"));
    let deleted = a.owner("delete_agent", json!({ "agent": before }));
    assert_eq!(deleted["deleted"], true, "{deleted}");
    gone("the chat before /clear", || {
        holds(&log, "stays-from-before")
            || copies.holds("stays-from-before")
            || copies.session_says(&id, "stays-from-before")
    });
}

#[test]
fn a_full_coordinator_takes_no_rows_and_the_owner_hears_of_it_once() {
    let full = u64::MAX.to_string();
    let coordinator = Coordinator::start_with("", &[("VENDETTA_TEST_LOG_ROOM", &full)]);
    let copies = Copies(&coordinator);
    let a = Worker::start("a", "");
    let (one, _) = agent(&a, "one", "waits-for-room");
    let id = a.join(&coordinator, "a");
    let told = || {
        let alerts = a.call("alerts", json!({})).to_string();
        alerts.matches("The coordinator has").count()
    };
    wait(
        || "the owner is told".into(),
        || (told() == 1).then_some(()),
    );
    let noted = copies.folder().join("disk-warned");
    wait(|| "that is noted".into(), || noted.exists().then_some(()));
    // Linked again it copies nothing still, and everything else goes on.
    coordinator.cut();
    a.0.reply(&one, "waits-too");
    coordinator.restore();
    a.0.linked_to(&coordinator.world, "a");
    assert_eq!(
        a.call("list_agents", json!({}))["agents"][0]["pid"],
        one.pid
    );
    let answer = wait(
        || "its copy is there".into(),
        || Copied::open(taken(&copies.folder().join(&id)).path(), ROOM).ok(),
    );
    assert_eq!(answer.log().chats().unwrap(), []);
    assert!(!copies.holds("waits-for-room"));
    assert_eq!(told(), 1);
}

/// The last room is the messages': session files are turned away first, and that holds up none.
#[test]
fn messages_go_on_when_there_is_no_more_room_for_session_files() {
    let disk = rustix::fs::statvfs(std::env::temp_dir()).unwrap();
    let room = (disk.f_bavail * disk.f_frsize / 4 * 3).to_string();
    let coordinator = Coordinator::start_with("", &[("VENDETTA_TEST_LOG_ROOM", &room)]);
    let copies = Copies(&coordinator);
    let a = Worker::start("a", "");
    let (one, _) = agent(&a, "one", "with-little-room-0");
    let id = a.join(&coordinator, "a");
    let mut texts = vec!["with-little-room-0"];
    copies.same(&a, &id, &texts);
    // Each time its files are tried, or wait for their next turn.
    for text in [
        "with-little-room-1",
        "with-little-room-2",
        "with-little-room-3",
    ] {
        a.0.reply(&one, text);
        texts.push(text);
        copies.same(&a, &id, &texts);
    }
    assert_eq!(copies.sessions(&id).unwrap().len(), 0);
}
