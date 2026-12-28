//! A chat that lives at another computer by now: the one it left gives its waiting messages to
//! nobody and starts it no more, though it was off when the chat moved.

use super::reopen_elsewhere::{agent, gone, live};
use super::*;
use crate::control::methods::Control;
use vendetta_agents::agents::{history, message_log::inbox};
use vendetta_layers_testing::BRIDGED;
use vendetta_protocol::conversation_key;

/// The harness whose messages are saved: one for a chat that ended starts it, or tries to.
fn key(session: &str) -> String {
    conversation_key("", BRIDGED, 0, "", session)
}

/// Calls as the owner on one connection: an id is of that which listed it.
fn owner(tmux: &std::path::Path) -> Control {
    let host = vendetta_agents::terminals::terminal::open(Some(tmux.to_owned())).unwrap();
    Control::new(host).by_owner()
}

/// Writes to each of these past chats of `worker`, whose message waits after one try to start it.
fn written(worker: &Worker, sessions: &[&str]) {
    let entry = |(pid, session): (u32, &&str)| {
        json!({"provider": BRIDGED, "session_id": session, "pid": pid, "process_start": "1",
            "boot": "before", "server": "", "pane": "", "tmux_session": "p", "project": "p",
            "title": session, "cwd": "/", "state": "idle", "tab": "", "first_ms": 1,
            "updated_ms": chrono::Utc::now().timestamp_millis()})
    };
    let entries: Vec<Value> = (1..).zip(sessions).map(entry).collect();
    worker.0.run(|| {
        std::fs::create_dir_all(history::directory()).unwrap();
        let journal = history::directory().join("journal.json");
        vendetta_layers_testing::write_journal(&journal, &json!(entries).to_string());
    });
    for session in sessions {
        let sent = worker.0.run(|| {
            let mut owner = owner(&worker.0.dir.join("no-tmux"));
            let asked = json!({"conversation_key": key(session)});
            let listed = owner.call("list_history", asked).unwrap();
            let id = &listed["entries"][0]["id"];
            let message = json!({"id": id, "text": "words", "request": session});
            owner.call("send_message", message).unwrap()
        });
        assert_eq!(sent["delivery"], "waiting", "{sent}");
        wait(
            || format!("it is tried: {:?}", tries(worker, session)),
            || (tries(worker, session) == (inbox::State::Waiting, 1)).then_some(()),
        );
    }
}

/// How the message for `session` stands, and how often its chat was tried to be started.
fn tries(worker: &Worker, session: &str) -> (inbox::State, u8) {
    let message = worker.0.run(|| inbox::find(session));
    let message = message.unwrap().expect("saved");
    (
        message.state,
        message.kept.starts.map_or(0, |starts| starts.times),
    )
}

/// Starts `worker` again as [`crate::world::worker::Worker::leave`] left it: what waits is tried
/// again at once, and after three times refused.
fn back(worker: &mut Worker, next: std::sync::Arc<vendetta_instance::Instance>) {
    next.set_var("VENDETTA_TEST_INBOX_STARTED_MS", "0");
    worker.0.come_back(next).unwrap();
}

fn tried_on(worker: &Worker, session: &str) {
    wait(
        || format!("{session} is tried again: {:?}", tries(worker, session)),
        || (tries(worker, session).1 > 1).then_some(()),
    );
}

/// Asks the coordinator over `worker`'s link.
fn ask(worker: &Worker, method: &str, params: Value) -> Result<Value> {
    (worker.0).run(|| {
        vendetta_base::link::ask_coordinator(method, params, std::time::Duration::from_secs(10))
    })
}

/// Waits until the coordinator has a copy of `chat`, of which it can't tell whether it is whole, as
/// these harnesses do not say: how the owner has it moved all the same.
fn copied(by: &Worker, chat: &str, to: &str, term: i64) -> Value {
    let mut asked = json!({"chat": chat, "to": to, "term": term});
    wait(
        || "its copy is there".into(),
        || {
            let error = ask(by, "home_move", asked.clone()).unwrap_err();
            let error = format!("{error:#}");
            error.contains("copy_unclear: ").then_some(())
        },
    );
    asked["knowing"] = "copy_unclear".into();
    asked
}

fn refused(answer: Result<Value>) {
    let error = format!("{:#}", answer.unwrap_err());
    assert!(error.contains("chat_moved"), "{error}");
}

fn awaits(worker: &Worker) -> bool {
    !worker.status()["awaits_homes_ms"].is_null()
}

#[test]
fn a_computer_that_was_off_gives_nothing_to_a_chat_that_moved() {
    timers(&[("COORDINATOR_POLL", "100"), ("INBOX_AGAIN", "100")]);
    let coordinator = Coordinator::start("");
    let mut a = Worker::start("a", "");
    let b = Worker::start("b", "");
    let a_id = a.join(&coordinator, "a");
    let b_id = b.join(&coordinator, "b");
    // The first to be tried is the one that moves.
    written(&a, &["moved", "stays"]);

    let chat = vendetta_protocol::worker_key(&a_id, &key("moved")).unwrap();
    let knowing = copied(&b, &chat, &b_id, 1);
    let next = a.0.leave(&[]).unwrap();
    let home = ask(&b, "home_move", knowing).unwrap();
    assert_eq!(
        (&home["term"], &home["state"]),
        (&json!(2), &json!("moving"))
    );
    coordinator.cut();
    back(&mut a, next);
    // It can't know of either, and looks at them all the same: 100 ms apart, and at each change.
    assert!(awaits(&a), "{}", a.status());
    for _ in 0..5 {
        a.0.run(inbox::changed);
        a.call("list_agents", json!({}));
    }
    for session in ["moved", "stays"] {
        assert_eq!(tries(&a, session), (inbox::State::Waiting, 1), "{session}");
    }

    coordinator.restore();
    tried_on(&a, "stays");
    assert!(!awaits(&a), "{}", a.status());
    assert_eq!(tries(&a, "moved"), (inbox::State::Waiting, 1));

    // It stands also where the coordinator can't be asked.
    let next = a.0.leave(&[]).unwrap();
    coordinator.cut();
    next.set_var("VENDETTA_TEST_CHAT_HOMES_WORD_MS", "1");
    back(&mut a, next);
    a.0.run(inbox::changed);
    wait(
        || "it waits for no word any more".into(),
        || (!awaits(&a)).then_some(()),
    );
    a.call("list_agents", json!({}));
    assert_eq!(tries(&a, "moved"), (inbox::State::Waiting, 1));

    // Given up, it goes on here with what waited.
    coordinator.restore();
    let back = json!({"chat": chat, "to": a_id, "term": 2});
    let back = wait(
        || "it is linked again".into(),
        || ask(&b, "home_move", back.clone()).ok(),
    );
    assert_eq!(
        (&back["term"], &back["state"]),
        (&json!(3), &json!("settled"))
    );
    let late = json!({"conversation": key("moved"), "term": 2});
    refused(ask(&b, "home_settle", late));
    tried_on(&a, "moved");
}

#[test]
fn a_computer_whose_coordinator_stays_away_goes_on_by_itself() {
    timers(&[("COORDINATOR_POLL", "100"), ("INBOX_AGAIN", "100")]);
    let coordinator = Coordinator::start("");
    let mut a = Worker::start("a", "");
    a.join(&coordinator, "a");
    written(&a, &["own"]);
    let next = a.0.leave(&[]).unwrap();
    coordinator.cut();
    next.set_var("VENDETTA_TEST_CHAT_HOMES_WORD_MS", "1500");
    back(&mut a, next);
    tried_on(&a, "own");
    assert!(!awaits(&a), "{}", a.status());
}

#[test]
fn a_chat_that_moved_is_neither_written_to_nor_started_where_it_was() {
    let coordinator = Coordinator::start("");
    let a = Worker::with_tmux("a", None, |_| String::new());
    let b = Worker::start("b", "");
    let a_id = a.join(&coordinator, "a");
    let b_id = b.join(&coordinator, "b");
    let (moved, there) = agent(&a, "moved");
    let (stays, here) = agent(&a, "stays");
    let chat = vendetta_protocol::worker_key(&a_id, &there).unwrap();
    ask(&b, "home_move", copied(&b, &chat, &b_id, 1)).unwrap();
    wait(
        || "it hears of it".into(),
        || {
            let told = std::fs::read_to_string(a.state().join("chat-homes.json"));
            told.ok()?.contains(&b_id).then_some(())
        },
    );
    a.0.run(|| {
        let mut owner = owner(a.tmux_socket());
        let listed = owner.call("list_agents", json!({})).unwrap();
        let mut agents = listed["agents"].as_array().unwrap().iter();
        let id = &agents
            .find(|agent| agent["conversation_key"] == there.as_str())
            .unwrap()["id"];
        for idle in [false, true] {
            let message = json!({"id": id, "text": "words", "require_idle": idle});
            refused(owner.call("send_message", message));
        }
    });

    moved.kill();
    stays.kill();
    gone(&[(&a, &there), (&a, &here)]);
    let resume = |key: &str| a.try_owner("resume_agent", json!({"id": key}));
    refused(resume(&there));
    resume(&here).unwrap();
    wait(|| "the other goes on".into(), || live(&a, &here));
    assert!(live(&a, &there).is_none());
}

/// What `worker` fetched of chats that move to it.
fn fetched(worker: &Worker) -> usize {
    let folders = std::fs::read_dir(worker.state().join("moves"));
    folders.map_or(0, |folders| folders.count())
}

/// Its computer may be off: what the other gets is the coordinator's copy, as long as it moves.
#[test]
fn only_the_computer_a_chat_moves_to_gets_its_copy_and_keeps_it_no_longer() {
    use vendetta_agents::agents::{homes, message_log::fetch::OWN};
    let coordinator = Coordinator::start("");
    let [a, b, c] = ["a", "b", "c"].map(|name| Worker::start(name, ""));
    let [a_id, b_id, _] =
        [(&a, "a"), (&b, "b"), (&c, "c")].map(|(w, name)| w.join(&coordinator, name));
    let (agent, own) = super::message_logs::agent(&a, "one", "said-at-a");
    let chat = vendetta_protocol::worker_key(&a_id, &own).unwrap();
    super::message_logs::Copies(&coordinator).transcripts(&a, &a_id, &["said-at-a"]);
    let fetch = |worker: &Worker| {
        (worker.0).run(|| {
            let mut ask = |method: &str, params: Value| {
                vendetta_base::link::ask_coordinator(method, params, Duration::from_secs(20))
            };
            let (place, whole) = homes::fetch(&mut ask, &own)?;
            assert!(!whole.files.is_empty() && !whole.is_whole());
            let texts = whole.files.iter().map(|file| {
                std::fs::read_to_string(place.path().join(OWN).join(&file.name)).unwrap()
            });
            Ok(texts.collect::<String>())
        })
    };
    let of = json!({"conversation": own});
    for worker in [&a, &b, &c] {
        refused(ask(worker, "log_copy_of", of.clone()));
        refused(fetch(worker).map(Value::from));
    }

    let mut asked = copied(&b, &chat, &b_id, 1);
    let mut moves = || {
        let home = ask(&b, "home_move", asked.clone()).unwrap();
        asked["term"] = json!(home["term"].as_i64().unwrap() + 1);
        let text = wait(|| "b fetches it".into(), || fetch(&b).ok());
        assert!(text.contains("said-at-a"), "{text}");
        assert_eq!(fetched(&b), 1);
        for worker in [&a, &c] {
            for method in ["log_copy_of", "log_copy_pieces", "log_copy_part"] {
                refused(ask(worker, method, of.clone()));
            }
        }
        home["term"].clone()
    };
    let over = |why: &str| {
        wait(
            || format!("{why}: b has {} of it", fetched(&b)),
            || (fetched(&b) == 0).then_some(()),
        );
        refused(ask(&b, "log_copy_of", of.clone()));
        refused(fetch(&b).map(Value::from));
    };
    let term = moves();
    ask(
        &c,
        "home_move",
        json!({"chat": chat, "to": a_id, "term": term}),
    )
    .unwrap();
    over("given up");

    moves();
    agent.kill();
    gone(&[(&a, &own)]);
    let deleted = a.owner("delete_agent", json!({"agent": own, "exited": true}));
    assert_eq!(deleted["deleted"], true, "{deleted}");
    over("deleted");
}
