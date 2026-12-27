//! One whole call between workers (`fleet_call`): cut off on its way it is
//! asked again and runs once, each worker's request ids are its own, what
//! says who speaks arrives with it, and a worker too old for it says so.

use super::*;
use vendetta_protocol::rpc::coordinator::CALLS_PROTOCOL;

/// Worker `on`'s own agent in session `session`, by its process key.
fn process_of(on: &Worker, session: &str) -> String {
    wait(
        || format!("{session} is listed"),
        || {
            on.call("list_agents", json!({}))["agents"]
                .as_array()?
                .iter()
                .find(|agent| agent["session_id"] == session)
                .and_then(|agent| agent["process_key"].as_str().map(str::to_owned))
        },
    )
}

/// The commands `worker` remembers, by method, as its file has them.
fn remembered(worker: &Worker) -> Vec<Value> {
    let saved = std::fs::read(worker.state().join("requests.json")).unwrap_or_default();
    serde_json::from_slice(&saved).unwrap_or_default()
}

/// The link goes while B stops its agent for A: A asks again once both are
/// back, and hears of the stop it began, which B did once.
#[test]
fn a_call_cut_off_is_asked_again_and_runs_once() {
    timers(&[("CLOSE_EXIT", "15000")]);
    let coordinator = Coordinator::start("");
    let (a, b) = (Worker::start("a", ""), Worker::start("b", ""));
    a.join(&coordinator, "a");
    let b_id = b.join(&coordinator, "b");
    let agent = b.0.start_agent(&b.0.dir, "theirs");
    let id = wait(
        || "A lists B's agent".into(),
        || {
            a.call("list_agents", json!({}))["agents"]
                .as_array()?
                .iter()
                .find(|agent| agent["worker"]["id"] == *b_id && agent["session_id"] == "theirs")
                .map(|agent| agent["conversation_key"].clone())
        },
    );
    let pid = i32::try_from(agent.pid).unwrap();
    // It ends only once it runs again, so its stop is under way meanwhile.
    // SAFETY: the test's own agent.
    unsafe { libc::kill(pid, libc::SIGSTOP) };
    let closed = thread::scope(|scope| {
        let closing = scope.spawn(|| a.try_owner("close_agent", json!({"id": id})));
        wait(
            || "B began to stop it".into(),
            || {
                remembered(&b)
                    .iter()
                    .any(|one| one["method"] == "close_agent")
                    .then_some(())
            },
        );
        coordinator.cut();
        wait(
            || "A is not linked".into(),
            || (a.status()["state"] != "linked").then_some(()),
        );
        coordinator.restore();
        wait(
            || "both are linked again".into(),
            || {
                let linked = |worker: &Worker| worker.status()["state"] == "linked";
                (linked(&a) && linked(&b)).then_some(())
            },
        );
        // SAFETY: the test's own agent.
        unsafe { libc::kill(pid, libc::SIGCONT) };
        closing.join().unwrap().unwrap()
    });
    assert_eq!(closed["terminated"], true, "{closed}");
    let stops = remembered(&b);
    let stops: Vec<_> = stops
        .iter()
        .filter(|one| one["method"] == "close_agent")
        .collect();
    assert_eq!(stops.len(), 1, "{stops:?}");
}

/// B answers a call asked again as it did at first, though the agent it named
/// is gone; the same id of another worker's is another call.
#[test]
fn a_request_id_is_its_workers_own() {
    let coordinator = Coordinator::start("");
    let b = Worker::start("b", "");
    let b_id = b.join(&coordinator, "b");
    let (x, y) = (
        StandIn::join(&coordinator, "x"),
        StandIn::join(&coordinator, "y"),
    );
    let (from_x, from_y) = (
        x.link(&coordinator, refuse_all()),
        y.link(&coordinator, refuse_all()),
    );
    let _agent = b.0.start_agent(&b.0.dir, "theirs");
    let key = vendetta_protocol::worker_key(&b_id, &process_of(&b, "theirs")).unwrap();
    let close = json!({"key": key, "method": "close_agent", "params": {"id": ""},
        "request_id": "once"});
    let closed = from_x.call("fleet_call", close.clone()).unwrap();
    assert_eq!(closed["terminated"], true, "{closed}");
    assert_eq!(from_x.call("fleet_call", close.clone()).unwrap(), closed);
    let gone = format!("{:#}", from_y.call("fleet_call", close).unwrap_err());
    assert!(gone.contains("Agent closed or restarted"), "{gone}");
    // What a method not retried by its callers answers is in no file.
    let kept = |id: &str| json!({"key": key, "method": "mark", "params": {}, "request_id": id});
    let unknown = format!("{:#}", from_x.call("fleet_call", kept("two")).unwrap_err());
    assert!(unknown.contains("mark"), "{unknown}");
    // Refused there once, it is refused so again, and the file has no reason.
    let again = format!("{:#}", from_x.call("fleet_call", kept("two")).unwrap_err());
    assert_eq!(again, unknown);
    let marks = remembered(&b);
    let mut marks = marks.iter().filter(|one| one["method"] == "mark");
    assert_eq!(marks.next().unwrap()["outcome"], "running");
}

/// The asking worker's list, and B's own for a moment, can be older than a
/// restart in the agent's terminal: a call that changes something goes to the
/// process that runs now, also when that comes only while it waits. A read
/// waits for none, and `restart_agent` never goes to another process.
#[test]
fn a_call_reaches_an_agent_that_restarted_since_it_was_listed() {
    timers(&[("RUNS_AGAIN", "20000")]);
    let coordinator = Coordinator::start("");
    let b = Worker::start("b", "");
    let b_id = b.join(&coordinator, "b");
    let x = StandIn::join(&coordinator, "x");
    let from_x = x.link(&coordinator, refuse_all());
    let start = || b.0.start_agent(&b.0.dir, "theirs");
    let end = |agent: &crate::world::Agent| {
        // SAFETY: the test's own agent.
        unsafe { libc::kill(i32::try_from(agent.pid).unwrap(), libc::SIGKILL) };
        wait(|| "it ends".into(), || (!agent.alive()).then_some(()));
    };
    let first = start();
    let listed = vendetta_protocol::worker_key(&b_id, &process_of(&b, "theirs")).unwrap();
    let call = |method: &str, params: Value| {
        from_x.call(
            "fleet_call",
            json!({"key": listed, "method": method, "params": params}),
        )
    };
    let read = || call("read_agent_question", json!({"id": ""}));
    // Read first, B's listing on this link still names a process as it ends.
    read().unwrap();
    end(&first);
    let second = start();
    let closed = call("close_agent", json!({"id": ""})).unwrap();
    assert_eq!(closed["terminated"], true, "{closed}");
    assert!(!second.alive());

    let third = start();
    // Once B lists it.
    wait(|| "a read reaches it".into(), || read().ok());
    let restart = call("restart_agent", json!({"id": "", "force": true}));
    assert!(
        restart
            .as_ref()
            .map_or(true, |said| said["restarted"] == false),
        "{restart:?}"
    );
    assert!(third.alive());
    end(&third);
    let asked = std::time::Instant::now();
    assert!(read().is_err());
    assert!(asked.elapsed() < Duration::from_secs(10), "a read waited");
    // Nothing runs it as this one is asked.
    let fourth = thread::scope(|scope| {
        let asking = scope.spawn(|| call("close_agent", json!({"id": ""})));
        let fourth = start();
        let closed = asking.join().unwrap().unwrap();
        assert_eq!(closed["terminated"], true, "{closed}");
        fourth
    });
    assert!(!fourth.alive());
}

/// Who speaks is said by the worker that asks, and B's agent reads it so.
#[test]
fn a_calls_words_are_whose_the_asking_worker_says() {
    let coordinator = Coordinator::start("");
    let a = Worker::start("a", "");
    a.join(&coordinator, "a");
    let other = StandIn::join(&coordinator, "other");
    let heard: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
    let process = vendetta_protocol::process_key("boot", "claude", 7, "11");
    let conversation = vendetta_protocol::conversation_key("boot", "claude", 7, "11", "session");
    let _linked = other.link(&coordinator, {
        let (heard, process, conversation) = (heard.clone(), process.clone(), conversation.clone());
        Arc::new(move |method, params| match method {
            "list_agents" => Ok(json!({"agents": [{
                "id": "theirs", "process_key": process, "conversation_key": conversation,
                "provider": "claude", "project": "p", "cwd": "/p", "state": "idle",
                "pid": 7, "pane": "", "sessions": []}]})),
            "send_message" | "send_image" | "deliver_first" => {
                heard.lock().unwrap().push((method.to_owned(), params));
                Ok(json!({"id": "theirs", "submitted": true, "outcome": "sent"}))
            }
            _ => bail!("The stand-in serves no {method}"),
        })
    });
    let key = vendetta_protocol::worker_key(&other.id, &conversation).unwrap();
    wait(
        || "A lists the other's agent".into(),
        || {
            a.call("list_agents", json!({}))["agents"]
                .as_array()?
                .iter()
                .any(|agent| agent["conversation_key"] == key.as_str())
                .then_some(())
        },
    );
    let caller = a.0.start_agent(&a.0.dir, "a-caller");
    let last = || heard.lock().unwrap().last().cloned().unwrap().1;
    let message = json!({"id": key, "text": "hello"});
    a.0.as_agent(&caller, "send_message", message.clone())
        .unwrap();
    assert_eq!(last()["origin"]["kind"], "agent", "{}", last());
    a.owner("send_message", message);
    assert_eq!(last()["origin"]["kind"], "owner", "{}", last());
    // An agent's words that open as Vendetta's own are quoted there.
    let line = vendetta_protocol::prompt_lines::Own::TeamUpdate.line();
    let first = json!({"agent": key, "prompt": format!("{line}\nhello")});
    a.0.as_agent(&caller, "deliver_first", first).unwrap();
    assert_eq!(last()["prompt"], format!("> {line}\nhello"));
    let mut image = reach::naming("send_image", &["id"], &key);
    image["text"] = json!(format!("{line}\nlook"));
    a.0.as_agent(&caller, "send_image", image).unwrap();
    assert_eq!(last()["text"], format!("> {line}\nlook"));
    // Nobody signed these: never the owner's.
    let asker = StandIn::join(&coordinator, "asker").link(&coordinator, refuse_all());
    let unsigned = json!({"key": vendetta_protocol::worker_key(&other.id, &process),
        "method": "send_message",
        "params": {"id": "", "text": "hello", "origin": {"kind": "owner"}}});
    asker.call("fleet_call", unsigned).unwrap();
    assert_eq!(last()["origin"]["kind"], "unconfirmed", "{}", last());
}

/// One that slept through an update links for it alone: it is in the list as
/// what it is, and calls to it and of its own say why they are refused.
#[test]
fn a_worker_older_than_the_call_needs_the_update() {
    let coordinator = Coordinator::start("");
    let other = StandIn::join(&coordinator, "other");
    let old = StandIn::join(&coordinator, "old");
    let asks = other.link(&coordinator, refuse_all());
    let slept = old.link_speaking(&coordinator, CALLS_PROTOCOL - 1, refuse_all());
    let state = |name: &str| {
        let listed = asks.call("list_workers", json!({})).unwrap();
        let mut workers = listed["workers"].as_array().unwrap().iter();
        workers.find(|one| one["name"] == name).unwrap()["state"].clone()
    };
    assert_eq!(
        (state("old"), state("other")),
        (json!("needs_update"), json!("linked"))
    );
    let calls = [
        json!({"worker": "old", "method": "jobs", "params": {}}),
        json!({"worker": old.id, "method": "read_final", "params": {}}),
        json!({"key": contained::key(&old.id, "agent"), "method": "agent_info", "params": {}}),
    ];
    for call in calls {
        let refused = format!("{:#}", asks.call("fleet_call", call).unwrap_err());
        assert!(
            refused.starts_with("worker_unreachable: old needs the update"),
            "{refused}"
        );
    }
    let listing = json!({"method": "list_agents", "params": {}});
    let listed = asks.call("fleet_list", listing.clone()).unwrap();
    assert_eq!(listed, json!({"workers": []}));
    let own = format!("{:#}", slept.call("fleet_list", listing).unwrap_err());
    assert!(own.contains("old needs the update"), "{own}");
    // Updated, it is one of the fleet again.
    drop(slept);
    let _linked = old.link(&coordinator, refuse_all());
    assert_eq!(state("old"), "linked");
}

/// What the coordinator asks one worker for its plugins goes to one that
/// reaches the others, though an older one enrolled first.
#[test]
fn plugins_go_to_a_worker_that_needs_no_update_first() {
    let coordinator = Coordinator::start("");
    let (asked, heard) = std::sync::mpsc::channel();
    let answers = |name: &'static str| -> Answer {
        let asked = Mutex::new(asked.clone());
        Arc::new(move |method, _| match method {
            "delete_bound_chats" => {
                asked.lock().unwrap().send(name)?;
                Ok(json!({"topics": 0, "left": []}))
            }
            _ => bail!("The stand-in serves no {method}"),
        })
    };
    let old = StandIn::join(&coordinator, "old");
    let new = StandIn::join(&coordinator, "new");
    let _slept = old.link_speaking(&coordinator, CALLS_PROTOCOL - 1, answers("old"));
    let linked = new.link(&coordinator, answers("new"));
    let key = vendetta_protocol::conversation_key("", "fixture", 0, "", "gone");
    let gone = json!({"deleted": [{"conversation": key, "processes": []}]});
    linked.call("fleet_chats_deleted", gone).unwrap();
    assert_eq!(heard.recv_timeout(WAIT).unwrap(), "new");
}
