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

#[test]
fn an_agents_ask_is_answered_from_another_worker() {
    let coordinator = Coordinator::start("");
    let (a, b) = (Worker::start("a", ""), Worker::start("b", ""));
    a.join(&coordinator, "a");
    let b_id = b.join(&coordinator, "b");
    let agent = b.0.start_agent(&b.0.dir, "asks");
    let key = wait(
        || "B lists its agent".into(),
        || {
            let listed = b.call("list_agents", json!({}));
            let mut agents = listed["agents"].as_array()?.iter();
            let agent = agents.find(|listed| listed["pid"] == agent.pid)?;
            agent["conversation_key"].as_str().map(str::to_owned)
        },
    );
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
