//! What an agent asks the owner for, a secret or an answer, shown on another
//! worker and decided there: the worker that runs the agent hears the decision,
//! a typed answer reaches it sealed, and one out of reach is said to be so.

use super::*;
use vendetta_protocol::{Event, Topic, secrets::Changed};

const CODE: &str = "fixture-code-4821";

/// The cards `worker`'s owner sees, and the workers that did not answer.
fn cards(worker: &Worker) -> (Vec<Value>, Value) {
    let listed = worker.owner("secret_requests", json!({}));
    let cards = listed["requests"].as_array().unwrap().clone();
    (cards, listed["unanswered"].clone())
}

/// The key of the agent `worker` runs as `pid`, once it lists it.
fn listed(worker: &Worker, pid: u32) -> String {
    wait(
        || format!("the worker lists agent {pid}"),
        || {
            let listed = worker.call("list_agents", json!({}));
            let mut agents = listed["agents"].as_array()?.iter();
            let agent = agents.find(|listed| listed["pid"] == pid)?;
            agent["conversation_key"].as_str().map(str::to_owned)
        },
    )
}

#[test]
fn an_agents_ask_is_answered_from_another_worker() {
    let coordinator = Coordinator::start("");
    let (a, b) = (Worker::start("a", ""), Worker::start("b", ""));
    a.join(&coordinator, "a");
    let b_id = b.join(&coordinator, "b");
    let agent = b.0.start_agent(&b.0.dir, "asks");
    let key = listed(&b, agent.pid);
    let ask = |args: Value| b.0.as_agent(&agent, "secret_ask", args);
    let router = a.0.subscribed(&[Topic::Secrets]);
    let pending = ask(json!({"label": "GitHub 2FA code", "wait_ms": 0})).unwrap_err();
    let request = format!("{pending:#}")
        .split("request ")
        .nth(1)
        .unwrap_or_else(|| panic!("{pending:#}"))
        .to_owned();

    // A hears of it, and shows it as B's agent's.
    wait(
        || "A hears of B's request".into(),
        || {
            let event = router.next_event(Duration::from_millis(200)).unwrap();
            (event
                == Some(Event::Secrets {
                    changed: vec![Changed::Requests],
                }))
            .then_some(())
        },
    );
    let (listed, unanswered) = cards(&a);
    assert_eq!((listed.len(), unanswered), (1, Value::Null), "{listed:?}");
    let card = &listed[0];
    let id = vendetta_protocol::worker_prompt(&b_id, &request);
    assert_eq!(card["id"], id.as_str(), "{card}");
    assert_eq!(card["requester"]["worker"], "b", "{card}");
    assert_eq!(
        card["requester"]["conversation_key"],
        vendetta_protocol::worker_key(&b_id, &key).unwrap(),
        "{card}"
    );
    // B's own list names no worker: it is there.
    let (own, _) = cards(&b);
    assert_eq!(own[0]["id"], request.as_str());
    assert!(own[0]["requester"]["worker"].is_null(), "{own:?}");

    // The owner's alone to see and answer.
    let caller = a.0.start_agent(&a.0.dir, "a-caller");
    let answer = json!({"request": id, "allow": true, "value": CODE});
    for (method, args) in [
        ("secret_requests", json!({})),
        ("secret_decide", answer.clone()),
    ] {
        let refused = a.0.as_agent(&caller, method, args).unwrap_err();
        assert!(
            format!("{refused:#}").contains("owner_only"),
            "{method}: {refused:#}"
        );
    }

    // Answered on A, B's agent takes the value, once.
    a.owner("secret_decide", answer.clone());
    let taken = ask(json!({"label": "GitHub 2FA code", "wait_ms": 0, "request": request}));
    assert_eq!(taken.unwrap(), json!({"value": CODE}));
    let again = a.try_owner("secret_decide", answer).unwrap_err();
    assert!(
        format!("{again:#}").contains("secrets_expired"),
        "{again:#}"
    );
    wait(
        || format!("the card is gone: {:?}", cards(&a)),
        || cards(&a).0.is_empty().then_some(()),
    );
}

/// Shown and decided on another worker, a card keeps the rules of the one whose
/// agent asks: a repeat waits on the card no call waits on, a call beside a
/// waiting one has its own card and answer, and one agent has 16 at most.
#[test]
fn cards_answered_from_another_worker_keep_their_limits_and_their_calls() {
    let coordinator = Coordinator::start("");
    let (a, b) = (Worker::start("a", ""), Worker::start("b", ""));
    a.join(&coordinator, "a");
    b.join(&coordinator, "b");
    let agent = b.0.start_agent(&b.0.dir, "asks");
    listed(&b, agent.pid);
    let ask = |label: &str, wait_ms: u64| {
        b.0.as_agent(
            &agent,
            "secret_ask",
            json!({"label": label, "wait_ms": wait_ms}),
        )
    };
    // The cards A shows once there are `count`, by id.
    let shown = |count: usize| {
        wait(
            || format!("A shows {count} cards: {:?}", cards(&a)),
            || {
                let (cards, _) = cards(&a);
                let ids = cards.iter().map(|card| card["id"].as_str().unwrap());
                (cards.len() == count).then(|| ids.map(str::to_owned).collect::<Vec<_>>())
            },
        )
    };
    let decide = |id: &str, value: Option<&str>| {
        let mut args = json!({"request": id, "allow": value.is_some()});
        if let Some(value) = value {
            args["value"] = json!(value);
        }
        a.owner("secret_decide", args)
    };

    // The same asked by two calls at once: each gets what its own card was given.
    std::thread::scope(|scope| {
        let first = scope.spawn(|| ask("Code", 60_000));
        let one = shown(1).remove(0);
        let second = scope.spawn(|| {
            let args = json!({"label": "Code", "wait_ms": 60_000});
            b.0.as_agent_beside(&agent, "secret_ask", args)
        });
        let two = shown(2).into_iter().find(|id| *id != one).unwrap();
        decide(&two, Some("for-the-second"));
        decide(&one, Some("for-the-first"));
        let value = |call: std::thread::ScopedJoinHandle<'_, Result<Value>>| {
            call.join().unwrap().unwrap()["value"].clone()
        };
        assert_eq!(value(first), "for-the-first");
        assert_eq!(value(second), "for-the-second");
    });
    shown(0);

    // Asked again once nothing waits on its card: the same card.
    let pending = |label: &str| format!("{:#}", ask(label, 0).unwrap_err());
    let asked = pending("Label 0");
    let card = shown(1);
    assert_eq!(pending("Label 0"), asked);
    assert_eq!(shown(1), card);

    for number in 1..16 {
        pending(&format!("Label {number}"));
    }
    let full = shown(16);
    let refused = pending("One more");
    assert!(
        refused.contains("too many requests wait for the owner"),
        "{refused}"
    );
    assert_eq!(pending("Label 0"), asked, "a repeat needs no new card");
    assert_eq!(shown(16), full);
    // B's agent takes no place of A's, and one denied on A makes room on B.
    let other = a.0.start_agent(&a.0.dir, "asks-too");
    listed(&a, other.pid);
    let theirs = json!({"label": "Of A", "wait_ms": 0});
    let own = a.0.as_agent(&other, "secret_ask", theirs).unwrap_err();
    assert!(format!("{own:#}").contains("request "), "{own:#}");
    shown(17);
    decide(&card[0], None);
    shown(16);
    let again = pending("One more");
    assert!(!again.contains("too many"), "{again}");
    shown(17);
}

#[test]
fn a_decision_crosses_sealed_and_a_worker_out_of_reach_is_never_read_as_done() {
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    a.join(&coordinator, "a");
    let other = StandIn::join(&coordinator, "other");
    let conversation = vendetta_protocol::conversation_key("boot", "claude", 7, "11", "session");
    let request = |id: &str, access: &str| {
        json!({"id": id, "access": access, "at_ms": 1, "expires_ms": 4_000_000_000_000_u64,
            "requester": {"kind": "agent", "conversation_key": conversation, "title": "Release"},
            "scopes": ["once"]})
    };
    let mut asks = request("9c", "ask");
    asks["ask"] = json!({"label": "Code"});
    // One this worker cannot read hides none of the others.
    let open = json!({"requests": [request("8c", "read"), {"id": "7c"}, asks]});
    let decided: Arc<Mutex<Vec<Value>>> = Arc::default();
    let heard = decided.clone();
    let answer: Answer = Arc::new(move |method, params| {
        Ok(match method {
            "secret_requests" => open.clone(),
            "secret_decide" => {
                heard.lock().unwrap().push(params);
                json!({"grant": "g1"})
            }
            "list_agents" => json!({"agents": []}),
            "list_history" => json!({"entries": []}),
            "list_projects" => json!({"projects": []}),
            "agent_notes" => json!({"notes": []}),
            _ => json!({}),
        })
    });
    let linked = other.link(&coordinator, answer);
    let id = |own: &str| vendetta_protocol::worker_prompt(&other.id, own);
    let shown = wait(
        || format!("A shows the other worker's cards: {:?}", cards(&a)),
        || {
            let (shown, _) = cards(&a);
            (!shown.is_empty()).then_some(shown)
        },
    );
    let ids: Vec<&str> = shown
        .iter()
        .map(|card| card["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [id("8c"), id("9c")]);

    let allow = json!({"request": id("8c"), "allow": true, "scope": "once"});
    assert_eq!(
        a.owner("secret_decide", allow.clone()),
        json!({"grant": "g1"})
    );
    a.owner(
        "secret_decide",
        json!({"request": id("9c"), "allow": true, "value": CODE}),
    );
    let sent = decided.lock().unwrap().clone();
    assert_eq!(
        sent[0],
        json!({"request": "8c", "allow": true, "scope": "once"})
    );
    // What was typed is in nothing that crossed.
    assert_eq!(sent[1]["request"], "9c", "{}", sent[1]);
    assert!(sent[1].get("value").is_none(), "{}", sent[1]);
    assert!(sent[1]["sealed"]["key"].is_string(), "{}", sent[1]);
    assert!(!sent[1].to_string().contains(CODE), "{}", sent[1]);

    // Gone: its cards may be open still, and nothing is decided.
    drop(linked);
    wait(
        || format!("the other worker is unanswered: {:?}", cards(&a)),
        || (cards(&a) == (Vec::new(), json!([other.id]))).then_some(()),
    );
    let refused = |args: Value| format!("{:#}", a.try_owner("secret_decide", args).unwrap_err());
    let error = refused(allow.clone());
    assert!(
        error.contains("worker_unreachable: other is not linked to the coordinator now"),
        "{error}"
    );
    coordinator.cut();
    wait(
        || "A is not linked".into(),
        || (a.status()["state"] != "linked").then_some(()),
    );
    assert_eq!(cards(&a), (Vec::new(), json!([other.id])));
    let error = refused(allow);
    assert!(error.contains("worker_unreachable: "), "{error}");
    assert_eq!(decided.lock().unwrap().len(), 2);
}
