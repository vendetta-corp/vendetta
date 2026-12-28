//! Tests for a harness whose transcripts its Vendetta plugin writes (`plugin_transcripts`), as
//! OpenCode's.

use super::*;
use crate::agents::message_log::{Sending, given, inbox, own};
use crate::agents::prompts::Delivery;
use vendetta_harness_opencode::OpenCode;
use vendetta_message_log::State;

/// What the plugin wrote of a conversation with each kind of message (`tests/opencode.test.ts`).
const WRITTEN: &str = include_str!("../../../../../../tests/fixtures/opencode_transcript.jsonl");

vendetta_instance::instance_local! {
    /// The messages OpenCode took out of its queue unread.
    static CANCELLED: std::sync::Mutex<Vec<String>> = const { std::sync::Mutex::new(Vec::new()) };
}

struct Own {
    desk: Desk,
    opencode: Served,
}

fn session(id: &str) -> Key {
    ("opencode".into(), id.into())
}

impl Own {
    fn new(name: &str) -> Self {
        Self {
            desk: Desk::new(name),
            opencode: Served::unguarded(&OpenCode),
        }
    }

    fn path(id: &str) -> PathBuf {
        let folder = vendetta_protocol_rt::state_directory().join("transcripts/opencode");
        folder.join(format!("{id}.jsonl"))
    }

    /// As the plugin leaves them: the transcript, which begins with its conversation's id, and its
    /// pictures beside it.
    fn write(id: &str, text: &str) {
        let path = Self::path(id);
        fs::create_dir_all(path.with_extension("")).unwrap();
        fs::write(path.with_extension("").join("picture.png"), "x").unwrap();
        fs::write(path, text.replacen("ses_a", id, 1)).unwrap();
    }

    fn keeper(&self, ids: &[&str]) -> Keeper {
        let mut keeper = self.desk.keeper();
        let target = keeper.targets.remove(&key()).unwrap();
        for id in ids {
            let path = Some(Self::path(id));
            let target = Target {
                path,
                ..target.clone()
            };
            keeper.targets.insert(session(id), target);
        }
        keeper
    }

    fn read(&self, keeper: &mut Keeper, id: &str) {
        while keeper.read_on(&self.opencode, &session(id)).unwrap() {}
    }

    fn rows(keeper: &Keeper, id: &str) -> Vec<Row> {
        let page = keeper
            .log()
            .page(&keeper.chats[&session(id)].id, None, 1000);
        let page = page.unwrap();
        page.rows.into_iter().chain(page.waiting).collect()
    }
}

#[test]
fn a_whole_old_history_gets_its_own_times_and_a_line_written_twice_one_row() {
    let own = Own::new("log-own");
    let _entered = own.desk.instance.enter();
    // The log knows the chat before the terminal that shows it wrote its transcript.
    let mut keeper = own.keeper(&["ses_a"]);
    own.read(&mut keeper, "ses_a");
    Own::write("ses_a", WRITTEN);
    own.read(&mut keeper, "ses_a");
    let rows = Own::rows(&keeper, "ses_a");
    assert_eq!(rows.first().unwrap().text, "<b>go</b>");
    assert_eq!(rows.last().unwrap().text, "All done.");
    let day = 1_767_312_000_000;
    assert!(
        rows.iter()
            .all(|row| (day..day + 10_000).contains(&row.at_ms))
    );
    // A second terminal that shows it adds what the first did.
    let again: Vec<&str> = WRITTEN.lines().skip(1).collect();
    Own::write("ses_a", &format!("{WRITTEN}{}\n", again.join("\n")));
    own.read(&mut keeper, "ses_a");
    let ids = |rows: &[Row]| {
        rows.iter()
            .map(|row| (row.n, row.kind, row.text.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&Own::rows(&keeper, "ses_a")), ids(&rows));
}

#[test]
fn a_message_is_its_named_row_and_one_taken_out_of_the_queue_ends_cancelled() {
    let own = Own::new("log-own-cancelled");
    let _entered = own.desk.instance.enter();
    let mut keeper = own.keeper(&["ses_a", "ses_fork"]);
    keeper.asks = |_, _| {
        let ids = CANCELLED.lock().unwrap().clone();
        let fates = ids
            .into_iter()
            .map(|id| (id, Delivery::Cancelled))
            .collect();
        Some(Told {
            fates,
            rows: Vec::new(),
            dialog_ends: Vec::new(),
        })
    };
    given::open(true);
    inbox::opened(&keeper.log);
    let pid = std::process::id();
    let start = crate::agents::discovery::process_start(pid);
    let agent = crate::agents::prompts::session_agent("opencode", pid, "ses_a").unwrap();
    let ids = [0, 1].map(|_| {
        let mut send = Sending::default();
        let name = send.name(&agent, "same").unwrap();
        send.note(&agent, &start, "same", name).unwrap()
    });
    let now = chrono::Utc::now().to_rfc3339();
    let prompt = json!({"type": "message", "id": "msg_1", "timestamp": now, "vendetta": ids[1],
        "message": {"role": "user", "content": [{"type": "text", "text": "same"}]}});
    // A fork copies the message with its name.
    for id in ["ses_a", "ses_fork"] {
        let header = json!({"type": "session", "id": id, "cwd": own.desk.folder.path()});
        Own::write(id, &format!("{header}\n{prompt}\n"));
    }
    keeper.take_given().unwrap();
    own.read(&mut keeper, "ses_fork");
    own.read(&mut keeper, "ses_a");
    CANCELLED.lock().unwrap().push(ids[0].clone());
    keeper.follow_given().unwrap();
    let messages = |id| {
        let rows = Own::rows(&keeper, id).into_iter();
        let mut rows: Vec<_> = rows.map(|row| (row.request, row.state)).collect();
        rows.sort_by_key(|(request, _)| request.as_ref() != Some(&ids[1]));
        rows
    };
    let [cancelled, read] = ids.clone().map(Some);
    let read = (read, Some(State::Read));
    assert_eq!(
        messages("ses_a"),
        [read, (cancelled, Some(State::Cancelled))]
    );
    assert_eq!(messages("ses_fork")[0].0, None);
    assert!(!keeper.given.contains_key(&session("ses_a")));
}

#[test]
fn a_transcript_goes_with_its_chat_also_when_no_worker_saw_the_deletion() {
    let own = Own::new("log-own-deleted");
    let _entered = own.desk.instance.enter();
    // Where no log was ever kept.
    Own::write("ses_none", WRITTEN);
    let conversation = |id| vendetta_protocol::conversation_key("", "opencode", 1, "", id);
    forget(&[conversation("ses_none")]).unwrap();
    assert!(own::kept().is_empty());

    let ids = ["ses_a", "ses_b", "ses_missed", "ses_unread"];
    for id in ids {
        Own::write(id, WRITTEN);
    }
    let mut keeper = own.keeper(&["ses_a", "ses_b", "ses_missed"]);
    for id in ["ses_a", "ses_b", "ses_missed"] {
        own.read(&mut keeper, id);
    }
    drop(keeper);
    // With a note for the worker that starts next, and two by their history alone.
    forget(&[conversation("ses_a")]).unwrap();
    for (id, start) in [("ses_missed", "98"), ("ses_unread", "99")] {
        let entry = json!([{
            "boot": vendetta_protocol_rt::process::boot_id(), "server": "", "pane": "%1", "tmux_session": "$1",
            "provider": "opencode", "pid": u32::MAX, "process_start": start, "session_id": id,
            "state": "idle", "detail": "", "updated_ms": chrono::Utc::now().timestamp_millis(),
            "title": "", "project": "work", "tab": "", "cwd": own.desk.folder.path(),
            "session_file": "",
        }]);
        fs::create_dir_all(history::directory()).unwrap();
        vendetta_layers_testing::write_journal(
            &history::directory().join("journal.json"),
            &entry.to_string(),
        );
        let mut entry = history::recorded(&conversation(id)).pop().unwrap();
        entry.exited = true;
        history::delete(&entry).unwrap();
    }
    let mut keeper = own.keeper(&["ses_b"]);
    keeper.delete_noted().unwrap();
    keeper.delete_missed().unwrap();
    assert_eq!(own::kept(), BTreeSet::from([session("ses_b")]));
    assert!(!Own::path("ses_a").with_extension("").exists());
    let chats: Vec<_> = keeper.chats.keys().cloned().collect();
    assert_eq!(chats, [session("ses_b")]);

    // Of a terminal opened and closed while the worker was off: nothing else knows it.
    let old = std::time::SystemTime::now() - Duration::from_secs(25 * 60 * 60);
    for (id, old) in [
        ("ses_b", Some(old)),
        ("ses_lone", Some(old)),
        ("ses_new", None),
    ] {
        Own::write(id, WRITTEN);
        for path in [Own::path(id), Own::path(id).with_extension("")] {
            let file = fs::File::open(path).unwrap();
            if let Some(old) = old {
                file.set_modified(old).unwrap();
            }
        }
    }
    drop(keeper);
    let mut keeper = own.keeper(&[]);
    keeper.delete_missed().unwrap();
    let left = ["ses_b", "ses_new"].map(session);
    assert_eq!(own::kept(), BTreeSet::from(left));
}

/// OpenCode keeps what is queued when a turn is stopped, for its next prompt: unlike Codex, whose
/// stop alone drops it.
#[test]
fn a_message_still_queued_at_an_interrupt_waits_and_is_read_after_it() {
    let own = Own::new("log-own-interrupted");
    let _entered = own.desk.instance.enter();
    // What tells it from Codex is that its bridge tells of its messages.
    vendetta_layers_testing::serve();
    let key = (
        vendetta_layers_testing::BRIDGED.to_owned(),
        "ses_a".to_owned(),
    );
    let mut keeper = own.keeper(&["ses_a"]);
    let target = keeper.targets.remove(&session("ses_a")).unwrap();
    keeper.targets.insert(key.clone(), target);
    keeper.asks = |_, _| None;
    given::open(true);
    inbox::opened(&keeper.log);
    let pid = std::process::id();
    let start = crate::agents::discovery::process_start(pid);
    let agent = crate::agents::prompts::session_agent(&key.0, pid, "ses_a").unwrap();
    let mut send = Sending::default();
    let name = send.name(&agent, "queued").unwrap();
    let id = send.note(&agent, &start, "queued", name).unwrap();
    let at = |later| (chrono::Utc::now() + chrono::Duration::seconds(later)).to_rfc3339();
    let header = json!({"type": "session", "id": "ses_a", "cwd": own.desk.folder.path()});
    let stop = json!({"type": "message", "id": "msg_2", "timestamp": at(1),
        "message": {"role": "assistant", "content": [], "stopReason": "aborted"}});
    let written = format!("{header}\n{stop}\n");
    Own::write("ses_a", &written);
    while keeper.read_on(&own.opencode, &key).unwrap() {}
    keeper.follow_given().unwrap();
    let state = |keeper: &Keeper| keeper.log().sent(&id).unwrap().unwrap().state;
    assert_eq!(state(&keeper), Some(State::Given));
    let open = &keeper.given[&key].open;
    assert!(
        open.iter().all(|open| open.stopped.is_none()),
        "the stop was taken for its end"
    );
    let read = json!({"type": "message", "id": "msg_1", "timestamp": at(2), "vendetta": id,
        "message": {"role": "user", "content": [{"type": "text", "text": "queued"}]}});
    Own::write("ses_a", &format!("{written}{read}\n"));
    while keeper.read_on(&own.opencode, &key).unwrap() {}
    keeper.follow_given().unwrap();
    assert_eq!(state(&keeper), Some(State::Read));
}
