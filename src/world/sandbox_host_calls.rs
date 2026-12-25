//! What a sandbox's worker asks of its host, across a restart of that worker:
//! an answer reaches the call it was given for or none, and a card whose call
//! went with the old worker keeps its answer for who picks it up.

use super::sandbox::{Host, PREFIX};
use super::wait;
use serde_json::{Value, json};
use std::time::Duration;
use vendetta_people::people::sandboxes::host_calls;

const NAME: &str = "demo";
/// As many as one sandbox's worker hands over at once, less the old one's card.
const NEW: usize = 12;

/// An ask made in the sandbox's worker, as `vendetta secret ask` there makes it.
fn ask(host: &Host, session: &str, args: Value) -> std::thread::JoinHandle<Result<Value, String>> {
    let key = vendetta_protocol::conversation_key("boot", "fixture", 7, "9", session);
    let payload = json!({"secret": "secret_ask", "args": args,
        "caller": {"conversation_key": key}});
    host.inside(NAME).run(|| {
        vendetta_instance::spawn(move || {
            host_calls::ask(payload, Duration::from_secs(60)).map_err(|e| format!("{e:#}"))
        })
    })
}

#[test]
fn host_calls_keep_apart_across_a_sandbox_workers_restart() {
    let host = Host::start("host", &[NAME], "");
    host.create(NAME);
    let owner = host.worker.owner();
    let cards = || {
        let listed = host
            .worker
            .as_agent(&owner, "secret_requests", json!({}))
            .unwrap();
        listed["requests"].as_array().unwrap().clone()
    };
    let answer = |card: &Value, value: &str| {
        let args = json!({"request": card["id"], "allow": true, "value": value});
        host.worker.as_agent(&owner, "secret_decide", args).unwrap();
    };

    let before = ask(
        &host,
        "before",
        json!({"label": "before", "wait_ms": 50_000}),
    );
    wait("the first card", || cards().len() == 1);
    let old = cards().remove(0);
    host.boxes
        .restart_worker(&format!("{PREFIX}{NAME}"))
        .unwrap();
    let ended = before.join().unwrap().unwrap_err();
    assert!(ended.starts_with("host_gone"), "{ended}");

    let label = |n: usize| format!("after {n}");
    let after: Vec<_> = (0..NEW)
        .map(|n| {
            ask(
                &host,
                "after",
                json!({"label": label(n), "wait_ms": 50_000}),
            )
        })
        .collect();
    wait("a card for each new call", || cards().len() == NEW + 1);
    // sleep-ok: the host's wait for the old call looks every 200 ms whether it ended, which shows nowhere
    std::thread::sleep(Duration::from_millis(500));
    answer(&old, "before's");
    // sleep-ok: no call ends in this window
    std::thread::sleep(Duration::from_millis(500));
    let early = after.iter().position(|call| call.is_finished());
    assert_eq!(early, None, "a call ended before its own answer");
    // Nobody took it: it waits for who asked.
    let picked = json!({"label": "before", "wait_ms": 1000, "request": old["id"]});
    let picked = ask(&host, "before", picked).join().unwrap();
    assert_eq!(picked, Ok(json!({"value": "before's"})));
    // Each new call has its own card still, and gets its own answer.
    let open = cards();
    assert_eq!(open.len(), NEW, "{open:?}");
    for card in &open {
        answer(card, card["ask"]["label"].as_str().unwrap());
    }
    for (n, call) in after.into_iter().enumerate() {
        assert_eq!(call.join().unwrap(), Ok(json!({"value": label(n)})));
    }
}
