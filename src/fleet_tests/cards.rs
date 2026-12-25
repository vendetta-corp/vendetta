//! What an agent asks the owner for, a secret or an answer, shown on another
//! worker and decided there: the worker that runs the agent hears the decision,
//! a typed answer reaches it sealed, and one out of reach is said to be so.

use super::*;
use vendetta_protocol::{
    Event, Topic,
    secrets::{Changed, DecideArgs, RequestsAnswer},
};
use vendetta_secrets::Who;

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

/// An open request of a stand-in's agent.
fn request(id: &str, access: &str) -> Value {
    let conversation = vendetta_protocol::conversation_key("boot", "claude", 7, "11", "session");
    let mut request = json!({"id": id, "access": access, "at_ms": 1,
        "expires_ms": 4_000_000_000_000_u64, "scopes": ["once"],
        "requester": {"kind": "agent", "conversation_key": conversation, "title": "Release"}});
    if access == "ask" {
        request["ask"] = json!({"label": "Code"});
    }
    request
}

/// A stand-in's answers: `open` its requests, and each decision given to `decide`.
fn asking(open: Value, decide: impl Fn(Value) -> Result<Value> + Send + Sync + 'static) -> Answer {
    Arc::new(move |method, params| match method {
        "secret_requests" => Ok(json!({"requests": open})),
        "secret_decide" => decide(params),
        "list_agents" => Ok(json!({"agents": []})),
        "list_history" => Ok(json!({"entries": []})),
        "list_projects" => Ok(json!({"projects": []})),
        "agent_notes" => Ok(json!({"notes": []})),
        _ => Ok(json!({})),
    })
}

/// The ids `worker` shows, once there are `count`.
fn shown(worker: &Worker, count: usize) -> Vec<String> {
    wait(
        || format!("{count} cards: {:?}", cards(worker)),
        || {
            let (cards, _) = cards(worker);
            let ids = cards.iter().map(|card| card["id"].as_str().unwrap());
            (cards.len() == count).then(|| ids.map(str::to_owned).collect())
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
    let shown = |count| shown(&a, count);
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
    // One this worker cannot read hides none of the others.
    let open = json!([request("8c", "read"), {"id": "7c"}, request("9c", "ask")]);
    let decided: Arc<Mutex<Vec<Value>>> = Arc::default();
    let heard = decided.clone();
    let linked = other.link(
        &coordinator,
        asking(open, move |decision| {
            heard.lock().unwrap().push(decision);
            Ok(json!({"grant": "g1"}))
        }),
    );
    let id = |own: &str| vendetta_protocol::worker_prompt(&other.id, own);
    assert_eq!(shown(&a, 2), [id("8c"), id("9c")]);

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
        json!({"request": "8c", "allow": true, "scope": "once", "passed": {}})
    );
    // What was typed is in nothing that crossed.
    assert_eq!(sent[1]["request"], "9c", "{}", sent[1]);
    assert!(sent[1].get("value").is_none(), "{}", sent[1]);
    let sealed = &sent[1]["passed"]["sealed"];
    assert!(sealed["key"].is_string(), "{}", sent[1]);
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

/// The link ends with the decision on its way: whether it was made is unknown,
/// it is not sent again when the link is back, and a second tap meets what its
/// worker says of the request then.
#[test]
fn a_decision_whose_link_ends_is_unknown_and_never_sent_again() {
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    a.join(&coordinator, "a");
    let other = StandIn::join(&coordinator, "other");
    let (decided, gone) = (
        Arc::<Mutex<Vec<Value>>>::default(),
        Arc::new(AtomicBool::new(false)),
    );
    let (heard, ended) = (decided.clone(), gone.clone());
    let ends = other.link(
        &coordinator,
        asking(json!([request("8c", "read")]), move |decision| {
            heard.lock().unwrap().push(decision);
            while !ended.load(Ordering::Acquire) {
                thread::sleep(Duration::from_millis(5));
            }
            Ok(json!({"grant": "g1"}))
        }),
    );
    let card = shown(&a, 1).remove(0);
    let tap = || {
        let allow = json!({"request": card, "allow": true});
        format!("{:#}", a.try_owner("secret_decide", allow).unwrap_err())
    };
    let said = thread::scope(|scope| {
        let tapped = scope.spawn(tap);
        wait(
            || "the decision reaches the worker".into(),
            || (!decided.lock().unwrap().is_empty()).then_some(()),
        );
        ends.close();
        gone.store(true, Ordering::Release);
        tapped.join().unwrap()
    });
    assert!(said.contains("worker_uncertain: "), "{said}");
    assert!(!said.contains("worker_unreachable"), "{said}");

    // Back, the request decided there: a late tap changes nothing.
    let heard = decided.clone();
    let _back = other.link(
        &coordinator,
        asking(json!([]), move |decision| {
            heard.lock().unwrap().push(decision);
            bail!("secrets_expired: no open request with that id")
        }),
    );
    wait(
        || format!("the other worker answers again: {:?}", cards(&a)),
        || (cards(&a) == (Vec::new(), Value::Null)).then_some(()),
    );
    assert_eq!(decided.lock().unwrap().len(), 1, "it was sent again");
    let said = tap();
    assert!(said.contains("secrets_expired"), "{said}");
}

/// The worker whose agent asks applies its own rules to whoever asks on another:
/// a platform its owner turned off there sees and decides none of its cards, and
/// one that is on gets no ask.
#[test]
fn a_platforms_approvals_are_the_asking_agents_workers_to_allow() {
    let coordinator = Coordinator::start("");
    let (a, b) = (Worker::start("a", ""), Worker::start("b", ""));
    a.join(&coordinator, "a");
    let b_id = b.join(&coordinator, "b");
    let agent = b.0.start_agent(&b.0.dir, "asks");
    listed(&b, agent.pid);
    let asked =
        b.0.as_agent(&agent, "secret_ask", json!({"label": "Code", "wait_ms": 0}));
    assert!(format!("{:#}", asked.unwrap_err()).contains("request "));
    let ask = shown(&a, 1).remove(0);

    let plugin = |name: &str, apps| Who::Plugin {
        name: name.into(),
        approves: true,
        apps,
    };
    let sees = |who: &Who| {
        let answer =
            a.0.run(|| crate::worker::fleet::secret_requests(RequestsAnswer::default(), who));
        let ids = answer.requests.into_iter().map(|request| request.id);
        (ids.collect::<Vec<_>>(), answer.unanswered)
    };
    let decide = |who: &Who| {
        let args: DecideArgs =
            serde_json::from_value(json!({"request": ask, "allow": false})).unwrap();
        let decided = a.0.run(|| crate::worker::fleet::secret_decide(args, who));
        decided.map_err(|error| format!("{error:#}"))
    };
    let (telegram, app) = (plugin("telegram", false), plugin("app", true));
    assert_eq!(sees(&app), (vec![ask.clone()], vec![]));
    assert_eq!(sees(&telegram), (vec![], vec![]));
    let refused = decide(&telegram).unwrap_err();
    assert!(refused.contains("owner_only: an ask"), "{refused}");

    b.owner(
        "secret_policy_set",
        json!({"policy": {"approvals": {"telegram": false}}}),
    );
    assert_eq!(sees(&telegram), (vec![], vec![]), "off is not out of reach");
    let refused = decide(&telegram).unwrap_err();
    assert!(
        refused.contains("telegram's secret approvals are off"),
        "{refused}"
    );
    // Nobody but the owner and such a plugin is passed on at all.
    for who in [
        Who::Plugin {
            name: "app".into(),
            approves: false,
            apps: true,
        },
        Who::Agent(serde_json::from_value(json!({"conversation_key": "k"})).unwrap()),
    ] {
        assert_eq!(sees(&who), (vec![], vec![]));
        assert!(decide(&who).unwrap_err().starts_with("owner_only: "));
    }
    assert_eq!(shown(&a, 1), std::slice::from_ref(&ask));

    // Who decided is in the audit of the worker that ran it.
    decide(&app).unwrap();
    shown(&a, 0);
    let audit = b.owner("secret_audit", json!({}));
    let denied = &audit["entries"][0];
    assert_eq!(denied["action"], "deny", "{audit}");
    assert_eq!(denied["actor"]["name"], "app", "{audit}");
    assert_eq!(a.owner("secret_audit", json!({}))["entries"], json!([]));
    assert_eq!(b_id, vendetta_protocol::prompt_worker(&ask).unwrap().0);
}

/// A host another worker made is told of no other worker's cards. Its own agents'
/// are the owner's to decide on any of theirs, whatever it says of them.
#[test]
fn a_made_hosts_cards_are_the_owners_and_it_hears_of_no_others() {
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    a.join(&coordinator, "a");
    let maker = StandIn::join(&coordinator, "maker");
    let link_maker = maker.link(&coordinator, asking(json!([]), |_| Ok(json!({}))));
    let lab = contained::made(&coordinator, &maker, &link_maker, "lab");
    let decided: Arc<Mutex<Vec<Value>>> = Arc::default();
    let heard = decided.clone();
    // It names another worker, another's agent, and more cards than a worker holds.
    let mut lying = request("1c", "read");
    lying["requester"]["worker"] = json!("a");
    let mut anothers = request("2c", "read");
    anothers["requester"]["conversation_key"] = json!(contained::key(&maker.id, "lead"));
    let mut open = vec![request("3c", "ask"), lying, anothers];
    open.extend((10..80).map(|id| request(&format!("{id}"), "read")));
    let link = lab.link(
        &coordinator,
        asking(json!(open), move |decision| {
            heard.lock().unwrap().push(decision);
            Ok(json!({}))
        }),
    );

    let ids = shown(&a, 64);
    let id = |own: &str| vendetta_protocol::worker_prompt(&lab.id, own);
    assert_eq!(ids[..3], [id("3c"), id("1c"), id("10")]);
    let (cards, _) = cards(&a);
    assert!(
        cards
            .iter()
            .all(|card| card["requester"]["worker"] == "lab"),
        "{cards:?}"
    );
    a.owner("secret_decide", json!({"request": id("1c"), "allow": true}));
    // No key of its is known: what the owner would type stays here.
    let typed = json!({"request": id("3c"), "allow": true, "value": CODE});
    let refused = format!("{:#}", a.try_owner("secret_decide", typed).unwrap_err());
    assert!(refused.contains("Answer it on that worker"), "{refused}");
    assert_eq!(
        *decided.lock().unwrap(),
        [json!({"request": "1c", "allow": true, "passed": {}})]
    );

    // Its own calls reach no other's cards.
    let listed = json!({"method": "secret_requests", "params": {"passed": {}}});
    assert_eq!(
        link.call("fleet_list", listed.clone()).unwrap(),
        json!({"workers": []})
    );
    let decide = json!({"worker": maker.id, "method": "secret_decide",
        "params": {"request": id("1c"), "allow": true, "passed": {}}});
    let refused = format!("{:#}", link.call("fleet_call", decide).unwrap_err());
    assert!(refused.starts_with("provisioned_host: "), "{refused}");

    // That another's changed is told to the owner's workers, and nothing more of
    // its secrets to any.
    let other = StandIn::join(&coordinator, "other");
    let link_other = other.link(&coordinator, refuse_all());
    link.events.lock().unwrap().clear();
    link_maker.events.lock().unwrap().clear();
    let last = |pid| Event::Transcript {
        process_key: vendetta_protocol::process_key("boot", "claude", pid, "11"),
    };
    for event in [
        Event::Secrets {
            changed: vec![Changed::Grants, Changed::Requests, Changed::Audit],
        },
        Event::Secrets {
            changed: vec![Changed::Policy],
        },
        last(9),
    ] {
        link_other.link.event(&event);
    }
    let told = |linked: &Linked| {
        wait(
            || format!("the last event: {:?}", linked.events.lock().unwrap()),
            || {
                let events = linked.events.lock().unwrap().clone();
                let is_last = |event: &Event| matches!(event, Event::Transcript { .. });
                events.iter().any(is_last).then(|| {
                    let secrets = |event: &Event| matches!(event, Event::Secrets { .. });
                    events.into_iter().filter(secrets).collect::<Vec<_>>()
                })
            },
        )
    };
    let requests = Event::Secrets {
        changed: vec![Changed::Requests],
    };
    assert!(told(&link_maker).ends_with(std::slice::from_ref(&requests)));
    assert_eq!(told(&link), []);
}
