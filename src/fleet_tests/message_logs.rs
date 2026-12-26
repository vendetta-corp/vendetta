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
fn agent(worker: &Worker, name: &str, text: &str) -> (crate::world::Agent, String) {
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

struct Copies<'a>(&'a Coordinator);

impl Copies<'_> {
    fn folder(&self) -> PathBuf {
        let state = vendetta_coordinator::coordinator::state_directory;
        self.0.world.run(state).join("message-logs")
    }

    /// Waits until the copy of `worker`, `id` there, says what its log does, with `texts` rows
    /// each once.
    fn same(&self, worker: &Worker, id: &str, texts: &[&str]) {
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
    fn holds(&self, text: &str) -> bool {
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

fn holds(folder: &Path, text: &str) -> bool {
    files(folder).iter().any(|bytes| has(bytes, text))
}

fn gone(what: &str, holds: impl Fn() -> bool) {
    wait(|| format!("{what} is gone"), || (!holds()).then_some(()));
}

#[test]
fn a_worker_s_log_is_copied_on_after_a_cut_and_a_deletion_follows() {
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

#[test]
fn the_owner_deletes_a_chat_of_a_computer_that_is_off() {
    let coordinator = Coordinator::start("");
    let copies = Copies(&coordinator);
    let a = Worker::start("a", "");
    let b = Worker::start("b", "");
    // A's link is not cut with B's.
    let code = coordinator.invite("a");
    a.0.enroll(&coordinator.direct, &code, Some("a"), &[])
        .unwrap();
    a.0.linked_to(&coordinator.world, "a");
    let id = b.join(&coordinator, "b");
    let (_first, first) = agent(&b, "first", "goes-while-off");
    let (_kept, kept) = agent(&b, "kept", "kept-after-all");
    b.owner("keep_agents", json!({"agents": [kept], "kept": true}));
    let (again, used) = agent(&b, "used", "before-the-delete");
    copies.same(
        &b,
        &id,
        &["goes-while-off", "kept-after-all", "before-the-delete"],
    );
    copies.transcripts(
        &b,
        &id,
        &["goes-while-off", "kept-after-all", "before-the-delete"],
    );

    coordinator.cut();
    wait(
        || "B is off".into(),
        || {
            let workers = coordinator.world.workers().unwrap();
            let b = workers.iter().find(|worker| worker.name == "b")?;
            (b.state != vendetta_protocol::rpc::coordinator::WorkerState::Linked).then_some(())
        },
    );
    let there = |key: &str| vendetta_protocol::worker_key(&id, key).unwrap();
    // An agent's word does not wait: only the owner's.
    let caller = a.0.start_agent(&a.0.dir, "a-caller");
    let asked = json!({"agent": there(&first)});
    let by_agent =
        a.0.as_agent(&caller, "delete_agent", asked.clone())
            .unwrap();
    assert_eq!(by_agent["rejected"], true, "{by_agent}");
    for key in [&first, &kept, &used] {
        let deleted = a.owner("delete_agent", json!({"agent": there(key)}));
        assert_eq!(deleted["deleted"], true, "{deleted}");
        assert!(deleted["continues"].as_str().unwrap().contains("is off"));
    }
    for text in ["goes-while-off", "kept-after-all", "before-the-delete"] {
        assert!(!copies.holds(text), "{text}");
    }
    assert_eq!(copies.sessions(&id).unwrap().len(), 0);
    let log = b.state().join("log");
    assert!(holds(&log, "goes-while-off"));
    // The owner goes on with one there.
    b.0.reply(&again, "after-the-delete");
    let now = chrono::Utc::now().timestamp_millis();
    b.0.status(&again, json!({"updated_ms": now}));
    wait(
        || "B lists it as used".into(),
        || {
            let listed = b.call("list_agents", json!({}));
            let mut agents = listed["agents"].as_array()?.iter();
            agents.find(|one| one["pid"] == again.pid && one["updated_ms"] == now)?;
            Some(())
        },
    );

    coordinator.restore();
    gone("the chat on B", || holds(&log, "goes-while-off"));
    // The owner keeps one of the others there, and used the other since: they stay, are copied
    // again, and the owner is told.
    copies.same(
        &b,
        &id,
        &["kept-after-all", "before-the-delete", "after-the-delete"],
    );
    wait(
        || "the owner is told".into(),
        || {
            let alerts = b.call("alerts", json!({})).to_string();
            let told = |why: &str| alerts.contains(&format!("is still there. {why}"));
            (told("It is kept") && told("It was used again")).then_some(())
        },
    );
    copies.transcripts(&b, &id, &["kept-after-all", "after-the-delete"]);
    assert!(!copies.holds("goes-while-off") && !copies.session_says(&id, "goes-while-off"));
    let waiting = std::fs::read_to_string(copies.folder().join("deletions.json")).unwrap();
    assert_eq!(waiting, "[]");
}

/// After `/clear` one process has run two conversations. Auto-delete takes the second once that
/// ended; the first is the owner's to keep, and stays on the computer and in the copy.
#[test]
fn auto_delete_leaves_a_kept_chat_its_process_ran_before() {
    timers(&[("AUTO_DELETE_FIRST", "500"), ("AUTO_DELETE_CHECK", "500")]);
    let coordinator = Coordinator::start("");
    let copies = Copies(&coordinator);
    let a = Worker::start("a", "[auto_delete]\nephemeral_after = \"1m\"\n");
    let id = a.join(&coordinator, "a");
    let (mut one, before) = agent(&a, "before", "kept-before-clear");
    a.owner("keep_agents", json!({"agents": [before], "kept": true}));

    one.session = "after".into();
    let sessions = a.0.agents_dir().join("fixture-home/sessions/fixture");
    let header = json!({"type": "session", "id": "after", "cwd": a.0.dir.join("before")});
    std::fs::write(sessions.join("1_after.jsonl"), format!("{header}\n")).unwrap();
    a.0.reply(&one, "goes-after-clear");
    let now = chrono::Utc::now().timestamp_millis();
    a.0.status(&one, json!({"session_id": "after", "updated_ms": now}));
    copies.same(&a, &id, &["kept-before-clear", "goes-after-clear"]);
    copies.transcripts(&a, &id, &["kept-before-clear", "goes-after-clear"]);
    let after = vendetta_protocol::conversation_key("", "fixture", 0, "", "after");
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
    copies.same(&a, &id, &["kept-before-clear"]);
    assert!(copies.session_says(&id, "kept-before-clear"));
    assert!(!copies.session_says(&id, "goes-after-clear"));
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
