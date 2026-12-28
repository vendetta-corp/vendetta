//! A chat that lives at another computer by now: the one it left gives its waiting messages to
//! nobody and starts it no more, though it was off when the chat moved.

use super::reopen_elsewhere::{agent, gone, live};
use super::*;

const MOVED: &str = "words for the chat that moved";
const STAYS: &str = "words for the chat that stays";

/// `text` for `conversation`, whose agent is at work: it waits.
fn waits(worker: &Worker, agent: &crate::world::Agent, conversation: &str, text: &str) {
    worker
        .0
        .status(agent, json!({"state": "running", "detail": "Working"}));
    worker.0.seen_running(agent);
    let id = live(worker, conversation).unwrap()["id"].clone();
    let sent = worker.owner("send_message", json!({"id": id, "text": text}));
    assert_eq!(sent["delivery"], "waiting", "{sent}");
}

fn has(agent: &crate::world::Agent, text: &str) -> bool {
    agent.received().iter().any(|given| given.contains(text))
}

/// Asks the coordinator over `worker`'s link.
fn ask(worker: &Worker, method: &str, params: Value) -> Result<Value> {
    (worker.0).run(|| {
        vendetta_base::link::ask_coordinator(method, params, std::time::Duration::from_secs(10))
    })
}

fn awaits(worker: &Worker) -> bool {
    !worker.status()["awaits_homes_ms"].is_null()
}

#[test]
fn a_computer_that_was_off_gives_nothing_to_a_chat_that_moved() {
    timers(&[("COORDINATOR_POLL", "100"), ("AGENT_SCAN", "100")]);
    let coordinator = Coordinator::start("");
    let mut a = Worker::with_tmux("a", None, |_| String::new());
    let b = Worker::start("b", "");
    let a_id = a.join(&coordinator, "a");
    let b_id = b.join(&coordinator, "b");
    let (moved, there) = agent(&a, "moved");
    let (stays, here) = agent(&a, "stays");
    waits(&a, &moved, &there, MOVED);
    waits(&a, &stays, &here, STAYS);

    let next = a.0.leave(&[]).unwrap();
    let chat = vendetta_protocol::worker_key(&a_id, &there).unwrap();
    let home = ask(
        &b,
        "home_move",
        json!({"chat": chat, "to": b_id, "term": 1}),
    )
    .unwrap();
    assert_eq!(home["term"], 2, "{home}");
    coordinator.cut();
    a.0.come_back(next).unwrap();
    for agent in [&moved, &stays] {
        a.0.status(agent, json!({"state": "idle", "detail": "Done"}));
    }
    // Both could be given now, and it can't know of either.
    wait(
        || "both are idle".into(),
        || {
            let idle = |key: &str| live(&a, key).is_some_and(|agent| agent["state"] == "idle");
            (idle(&there) && idle(&here)).then_some(())
        },
    );
    assert!(awaits(&a), "{}", a.status());
    assert!(!has(&moved, MOVED) && !has(&stays, STAYS));

    coordinator.restore();
    wait(
        || format!("the chat that stays goes on: {:?}", stays.received()),
        || has(&stays, STAYS).then_some(()),
    );
    assert!(!awaits(&a), "{}", a.status());
    let id = live(&a, &there).unwrap()["id"].clone();
    for idle in [false, true] {
        let more = json!({"id": id, "text": "more", "require_idle": idle});
        let error = a.try_owner("send_message", more).unwrap_err();
        assert!(format!("{error:#}").contains("chat_moved"), "{error:#}");
    }

    // Ended, it is not started here again; the other is.
    moved.kill();
    stays.kill();
    gone(&[(&a, &there), (&a, &here)]);
    let resume = |key: &str| a.try_owner("resume_agent", json!({"id": key}));
    let error = resume(&there).unwrap_err();
    assert!(format!("{error:#}").contains("chat_moved"), "{error:#}");
    resume(&here).unwrap();
    assert!(!has(&moved, MOVED), "{:?}", moved.received());

    // Moved back, and settled, it goes on here: with what waited.
    let back = json!({"chat": chat, "to": a_id, "term": 2});
    let back = ask(&b, "home_move", back).unwrap();
    let settle = json!({"conversation": there, "term": back["term"]});
    assert!(ask(&b, "home_settle", settle.clone()).is_err());
    ask(&a, "home_settle", settle).unwrap();
    wait(
        || "it may start here again".into(),
        || resume(&there).ok().or_else(|| live(&a, &there)),
    );
}

#[test]
fn a_computer_whose_coordinator_stays_away_goes_on_by_itself() {
    timers(&[
        ("COORDINATOR_POLL", "100"),
        ("AGENT_SCAN", "100"),
        ("CHAT_HOMES_WORD", "1500"),
    ]);
    let coordinator = Coordinator::start("");
    let mut a = Worker::with_tmux("a", None, |_| String::new());
    a.join(&coordinator, "a");
    let (own, key) = agent(&a, "own");
    waits(&a, &own, &key, STAYS);
    let next = a.0.leave(&[]).unwrap();
    coordinator.cut();
    a.0.come_back(next).unwrap();
    a.0.status(&own, json!({"state": "idle", "detail": "Done"}));
    wait(
        || format!("it is given its message: {:?}", own.received()),
        || has(&own, STAYS).then_some(()),
    );
    assert!(!awaits(&a), "{}", a.status());
}
