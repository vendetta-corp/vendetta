//! The server's control connections: one request's never holds up another's.

use super::plugin::{Reply, Worker, wait_for};
use super::*;

/// A worker that hangs on a few methods until told, and its socket.
fn hanging() -> (tempfile::TempDir, PathBuf, Arc<Worker>, Arc<AtomicBool>) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("control.sock");
    let released = Arc::new(AtomicBool::new(false));
    let hung = released.clone();
    let worker = Worker::serve(path.clone(), move |method, _| {
        let asked = ["list_projects", "page_state", "read_page", "ui_page"].contains(&method);
        while asked && !hung.load(Ordering::Acquire) {
            thread::sleep(Duration::from_millis(5));
        }
        Reply::Ok(json!({}))
    });
    (directory, path, worker, released)
}

#[test]
fn a_request_another_worker_leaves_hanging_holds_no_other() {
    let (_directory, path, worker, released) = hanging();
    let fixture = fixture_with(Some(path.to_str().unwrap()));
    let (mut socket, _, _) = pair(&fixture);
    let ask = |socket: &mut Client, action: &str, request: &str| {
        write(
            socket,
            json!({"type": "agents", "action": action, "request": request, "args": {}}),
        );
    };
    for hung in ["one", "two"] {
        ask(&mut socket, "projects", hung);
    }
    wait_for("both hang", || {
        (worker.called("list_projects").len() == 2).then_some(())
    });
    for request in ["a", "b", "c", "d"] {
        ask(&mut socket, "project_colors", request);
        let answer = next_of(&mut socket, "agents_result");
        assert_eq!(answer["request"], request, "{answer}");
    }
    released.store(true, Ordering::Release);
}

/// Pins, names and settings have the last value the owner gave, also when an
/// earlier change of theirs is slow or their phone went to sleep on it.
#[test]
fn one_devices_changes_run_in_the_order_they_were_made() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("control.sock");
    let held = Arc::new(Mutex::new(HashSet::from(["first"])));
    let gate = held.clone();
    let worker = Worker::serve(path.clone(), move |method, args| {
        let name = args["name"].as_str().unwrap_or_default().to_owned();
        while method == "project_set" && gate.lock().unwrap().contains(name.as_str()) {
            thread::sleep(Duration::from_millis(5));
        }
        Reply::Ok(json!({}))
    });
    let fixture = fixture_with(Some(path.to_str().unwrap()));
    let (mut socket, _, _) = pair(&fixture);
    let set = |socket: &mut Client, name: &str| {
        write(
            socket,
            json!({"type": "agents", "action": "project_set", "request": name,
                   "args": {"id": "one", "name": name}}),
        );
    };
    let begun = || -> Vec<String> {
        let calls = worker.called("project_set");
        let names = calls
            .iter()
            .map(|args| args["name"].as_str().unwrap().to_owned());
        names.collect()
    };
    set(&mut socket, "first");
    wait_for("the first change", || (begun().len() == 1).then_some(()));
    set(&mut socket, "second");
    // A read, and another device's change, wait for neither.
    let (mut other, _, _) = pair(&fixture);
    set(&mut other, "theirs");
    assert_eq!(next_of(&mut other, "agents_result")["request"], "theirs");
    write(
        &mut socket,
        json!({"type": "agents", "action": "project_colors", "request": "read", "args": {}}),
    );
    assert_eq!(next_of(&mut socket, "agents_result")["request"], "read");
    assert_eq!(begun(), ["first", "theirs"]);

    // It runs also when the device is gone by the time it may.
    drop(socket);
    wait_for("the device to be gone", || {
        (fixture.hub.lock().open.len() == 1).then_some(())
    });
    held.lock().unwrap().clear();
    wait_for("the second change", || (begun().len() == 3).then_some(()));
    assert_eq!(begun(), ["first", "theirs", "second"]);
}

/// A run goes with what the owner last wrote in its schedule. What they change next waits for no
/// run, and for each change made before it: the last one stays.
#[test]
fn a_run_waits_for_the_changes_before_it_and_those_after_it_only_for_each_other() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("control.sock");
    let released = Arc::new(Mutex::new(HashSet::<String>::new()));
    let gate = released.clone();
    let worker = Worker::serve(path.clone(), move |method, args| {
        // An edit goes by its text, a run by its method.
        let held = match method {
            "update_schedule" => args["prompt"].as_str().unwrap().to_owned(),
            "run_schedule" => method.to_owned(),
            _ => return Reply::Ok(json!({})),
        };
        while !gate.lock().unwrap().contains(&held) {
            thread::sleep(Duration::from_millis(5));
        }
        Reply::Ok(json!({}))
    });
    let fixture = fixture_with(Some(path.to_str().unwrap()));
    let (mut socket, _, _) = pair(&fixture);
    let ask = |socket: &mut Client, kind: &str, action: &str, request: &str, args: Value| {
        write(
            socket,
            json!({"type": kind, "action": action, "request": request, "args": args}),
        );
    };
    let edit = |socket: &mut Client, prompt: &str| {
        let args = json!({"id": "one", "prompt": prompt});
        ask(socket, "schedule", "update", prompt, args);
    };
    // Answered after what was asked before it could have begun, had it not waited.
    let settled = |socket: &mut Client| {
        ask(socket, "agents", "project_colors", "read", json!({}));
        assert_eq!(next_of(socket, "agents_result")["ok"], true);
    };
    let edits = || -> Vec<String> {
        let edits = worker.called("update_schedule");
        let prompts = edits.iter().map(|args| args["prompt"].as_str().unwrap());
        prompts.map(str::to_owned).collect()
    };
    let runs = || worker.called("run_schedule").len();
    let release = |held: &str| released.lock().unwrap().insert(held.into());

    edit(&mut socket, "bread");
    wait_for("the first edit", || (edits().len() == 1).then_some(()));
    ask(&mut socket, "schedule", "run", "run", json!({"id": "one"}));
    edit(&mut socket, "milk");
    settled(&mut socket);
    assert_eq!((edits(), runs()), (vec!["bread".to_owned()], 0));

    release("bread");
    wait_for("the run", || (runs() == 1).then_some(()));
    wait_for("the second edit", || (edits().len() == 2).then_some(()));
    edit(&mut socket, "eggs");
    settled(&mut socket);
    assert_eq!(edits(), ["bread", "milk"]);
    release("milk");
    wait_for("the third edit", || (edits().len() == 3).then_some(()));
    assert_eq!(edits(), ["bread", "milk", "eggs"]);
    assert_eq!(runs(), 1);
    for held in ["eggs", "run_schedule"] {
        release(held);
    }
}

/// Starts that take minutes, on machines that hang, leave room for what the devices read.
#[test]
fn slow_changes_hold_up_no_read() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("control.sock");
    let released = Arc::new(AtomicBool::new(false));
    let hung = released.clone();
    let worker = Worker::serve(path.clone(), move |method, _| {
        while method == "run_schedule" && !hung.load(Ordering::Acquire) {
            thread::sleep(Duration::from_millis(5));
        }
        Reply::Ok(json!({}))
    });
    let fixture = fixture_with(Some(path.to_str().unwrap()));
    let (mut socket, _, _) = pair(&fixture);
    let runs = MAX_CALLS + 2;
    for run in 0..runs {
        let run = format!("run {run}");
        write(
            &mut socket,
            json!({"type": "schedule", "action": "run", "request": run, "args": {"id": run}}),
        );
    }
    let begun = || worker.called("run_schedule").len();
    wait_for("the runs", || (begun() == MAX_CHANGES).then_some(()));
    let (mut other, _, _) = pair(&fixture);
    for socket in [&mut socket, &mut other] {
        write(
            socket,
            json!({"type": "agents", "action": "project_colors", "request": "read", "args": {}}),
        );
        assert_eq!(next_of(socket, "agents_result")["request"], "read");
    }
    assert_eq!(begun(), MAX_CHANGES);
    released.store(true, Ordering::Release);
    wait_for("the rest", || (begun() == runs).then_some(()));
}

#[test]
fn connections_are_used_again_but_for_one_whose_worker_owes_an_answer() {
    let (_directory, path, worker, released) = hanging();
    let connections = Connections::new(path);
    let opened = || worker.called("hello").len();
    let short = Duration::from_millis(20);
    for _ in 0..5 {
        let client = connections.one().unwrap();
        client.call("pins", json!({})).unwrap();
    }
    assert_eq!(opened(), 1, "one after the other share one");

    let given_up = connections.one().unwrap();
    given_up
        .call_timeout("list_projects", json!({}), short)
        .unwrap_err();
    drop(given_up);
    let next = connections.one().unwrap();
    next.call_timeout("pins", json!({}), Duration::from_secs(10))
        .unwrap();
    drop(next);
    assert_eq!(opened(), 2);

    // As many as are used at once, and two of them kept.
    let all = |count: usize| -> Vec<_> { (0..count).map(|_| connections.one().unwrap()).collect() };
    drop(all(6));
    assert_eq!(opened(), 2 + 5);
    drop(all(3));
    assert_eq!(opened(), 2 + 5 + 1);

    // The history's is the one its handles belong to, unless it hangs.
    let history = connections.history().unwrap();
    assert!(Arc::ptr_eq(&history, &connections.history().unwrap()));
    history
        .call_timeout("list_projects", json!({}), short)
        .unwrap_err();
    assert!(!Arc::ptr_eq(&history, &connections.history().unwrap()));
    released.store(true, Ordering::Release);
}

/// A resume in a sandbox that starts for it takes a minute: the history is listed meanwhile, and
/// a second resume of the same entry waits for the first, which the worker then refuses.
#[test]
fn a_resume_holds_up_no_other_device_and_a_second_one_goes_where_the_first_did() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("control.sock");
    let released = Arc::new(AtomicBool::new(false));
    let hung = released.clone();
    let worker = Worker::serve(path.clone(), move |method, _| match method {
        "list_history" => Reply::Ok(json!({"entries": [
            {"id": "entry", "conversation_key": "talk", "process_key": "ended"},
            {"id": "other", "conversation_key": "walk", "process_key": "ended"}
        ]})),
        "resume_agent" => {
            while !hung.load(Ordering::Acquire) {
                thread::sleep(Duration::from_millis(5));
            }
            Reply::Ok(json!({}))
        }
        _ => Reply::Ok(json!({})),
    });
    let connections = Arc::new(Connections::new(path));
    connections.list_history(json!({})).unwrap();
    let resume = || {
        let connections = connections.clone();
        thread::spawn(move || connections.resume(json!({"id": "entry"})))
    };
    let first = resume();
    wait_for("the resume runs", || {
        (worker.called("resume_agent").len() == 1).then_some(())
    });
    // Every machine would have been asked for that, one that hangs too.
    assert_eq!(
        worker.called("list_history").len(),
        1,
        "its handle is known"
    );
    connections.list_history(json!({})).unwrap();
    let second = resume();
    released.store(true, Ordering::Release);
    first.join().unwrap().unwrap();
    second.join().unwrap().unwrap();
    assert_eq!(worker.called("hello").len(), 2, "both on the entry's own");

    // Once nothing runs where its handle is known, another's goes there too.
    let listed = worker.called("list_history").len();
    connections.resume(json!({"id": "other"})).unwrap();
    assert_eq!(worker.called("list_history").len(), listed);
    assert_eq!(worker.called("hello").len(), 2);
}

/// A send that comes again is answered with what became of it, or, from before what the server
/// knows, that it may have arrived; the owner's own word runs it.
#[test]
fn a_send_again_hears_its_outcome_or_that_it_may_have_arrived() {
    let fixture = fixture();
    let (mut socket, _, _) = pair(&fixture);
    let send = |id: &str, ago: Value| json!({"type": "send", "client_id": id, "topic": null, "text": "Hi", "ago_ms": ago});
    let first = sent_as(&mut socket, send("one", Value::Null));
    fixture
        .hub
        .lock()
        .send_ended(&first, wire::Outcome::Accepted);
    write(&mut socket, send("one", json!(5)));
    let again = next_of(&mut socket, "sent");
    assert_eq!(
        (&again["id"], &again["outcome"]),
        (&json!(first), &json!("accepted"))
    );
    let waiting = fixture.hub.lock().incoming.len();
    // Before this device was paired.
    write(&mut socket, send("two", json!(60 * 60 * 1000)));
    let unsure = next_of(&mut socket, "send_failed");
    assert_eq!(
        (&unsure["client_id"], &unsure["unsure"]),
        (&json!("two"), &json!(true))
    );
    assert_eq!(fixture.hub.lock().incoming.len(), waiting, "it ran nothing");
    let second = sent_as(&mut socket, send("two", Value::Null));
    assert_eq!(fixture.hub.lock().incoming.len(), waiting + 1);
    // Forgotten by the ledger, and still in its chat here.
    fixture.hub.lock().forget_commands();
    write(&mut socket, send("two", json!(60 * 60 * 1000)));
    assert_eq!(next_of(&mut socket, "sent")["id"], json!(second));
    assert_eq!(fixture.hub.lock().incoming.len(), waiting + 1);
}

/// A send a restart lost is known for longer than a day: its device, away since, sends it again
/// and it runs, though the chat still holds the lost copy.
#[test]
fn a_send_lost_more_than_a_day_ago_runs_when_its_device_comes_back() {
    const DAY: i64 = 24 * 60 * 60 * 1000;
    let fixture = fixture();
    let (mut socket, _, _) = pair(&fixture);
    let send = |id: &str, ago: Value| json!({"type": "send", "client_id": id, "topic": null, "text": "Hi", "ago_ms": ago});
    let lost = sent_as(&mut socket, send("away", Value::Null));
    {
        let mut state = fixture.hub.lock();
        assert!(state.send_lost("away", &lost, &None));
        state.age_commands(DAY + 60 * 60 * 1000);
    }
    // Whatever is recorded next lets go of what is a day old.
    sent_as(&mut socket, send("other", Value::Null));
    let waiting = fixture.hub.lock().incoming.len();
    let again = sent_as(&mut socket, send("away", json!(DAY + 60 * 60 * 1000)));
    assert_ne!(again, lost, "it ran");
    assert_eq!(fixture.hub.lock().incoming.len(), waiting + 1);
}

/// What a send asks of the worker is asked on its device's connection, whose
/// other frames, and watch, wait for it.
#[test]
fn a_frame_asks_a_worker_that_hangs_no_longer_than_its_time() {
    // SAFETY: each test runs in a process of its own, set before its threads.
    unsafe { std::env::set_var("VENDETTA_TEST_APP_FRAME_MS", "200") };
    let (_directory, path, _worker, released) = hanging();
    let fixture = fixture_with(Some(path.to_str().unwrap()));
    let (mut socket, _, _) = pair(&fixture);
    let asked = Instant::now();
    write(
        &mut socket,
        json!({"type": "send", "client_id": "marked", "text": "Look",
               "page_marks": [
                   {"number": 1, "plugin": "diff", "page": "one", "node": "n", "note": "Split"},
                   {"number": 2, "plugin": "diff", "page": "two", "node": "n", "note": "Join"}]}),
    );
    let answer = next_of(&mut socket, "send_failed");
    assert_eq!(answer["client_id"], "marked", "{answer}");
    assert!(asked.elapsed() < Duration::from_secs(10));
    released.store(true, Ordering::Release);
}

/// The apps wait 20 s for a page: its copy comes before that when its worker hangs.
#[test]
fn a_page_whose_worker_hangs_opens_from_its_copy_before_the_app_gives_up() {
    // SAFETY: each test runs in a process of its own, set before its threads.
    unsafe { std::env::set_var("VENDETTA_TEST_PAGE_HOME_MS", "200") };
    let (directory, path, _worker, released) = hanging();
    let fixture = fixture_with(Some(path.to_str().unwrap()));
    std::fs::write(
        directory.path().join("mini~plan.html"),
        "<title>Plan</title>",
    )
    .unwrap();
    {
        let mut state = fixture.hub.lock();
        state.pages = directory.path().to_owned();
        state.set_worker_names(vec!["b".into()], vec!["mini".into()]);
    }
    let (mut socket, _, _) = pair(&fixture);
    let asked = Instant::now();
    write(
        &mut socket,
        json!({"type": "page", "action": "open", "request": "o", "args": {"page": "mini~plan"}}),
    );
    let opened = next_of(&mut socket, "page_result");
    assert_eq!(opened["data"]["title"], "Plan", "{opened}");
    assert_eq!(opened["data"]["copy"], true, "{opened}");
    // What the page saved, too: the last value read there.
    std::fs::write(directory.path().join("mini~plan.state.json"), "{\"n\": 1}").unwrap();
    for action in ["load", "watch"] {
        write(
            &mut socket,
            json!({"type": "page", "action": action, "request": action,
                "args": {"blob": opened["data"]["blob"]}}),
        );
    }
    for _ in 0..2 {
        let state = next_of(&mut socket, "page_result");
        let state = match state["request"].as_str() {
            Some("watch") => state["data"]["state"].clone(),
            _ => state["data"].clone(),
        };
        assert_eq!(state, json!({"n": 1}));
    }
    assert!(asked.elapsed() < Duration::from_secs(10));
    released.store(true, Ordering::Release);
}

/// What is here of a sandbox's page is what a reply left: opening it by name reads
/// it in the sandbox, as its worker does for another worker's.
#[test]
fn a_sandboxes_page_opens_as_it_now_is_and_an_own_one_asks_nobody() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("control.sock");
    let worker = Worker::serve(path.clone(), move |method, args| match method {
        "read_page" => Reply::Ok(json!({"page": args["page"],
            "data": STANDARD.encode("<title>Now</title>")})),
        _ => Reply::Ok(json!({})),
    });
    let fixture = fixture_with(Some(path.to_str().unwrap()));
    for page in ["groceries--plan", "my--plan"] {
        std::fs::write(
            directory.path().join(format!("{page}.html")),
            "<title>Before</title>",
        )
        .unwrap();
    }
    {
        let mut state = fixture.hub.lock();
        state.pages = directory.path().to_owned();
        state.set_chats(vec![crate::app::BoundChat {
            topic: "t1".into(),
            conversation_key: "own-key".into(),
            local: true,
            sandbox: Some(wire::AgentSandbox {
                name: "groceries".into(),
                state: wire::SandboxState::Running,
            }),
            ..Default::default()
        }]);
    }
    let (mut socket, _, _) = pair(&fixture);
    for (page, title) in [("groceries--plan", "Now"), ("my--plan", "Before")] {
        write(
            &mut socket,
            json!({"type": "page", "action": "open", "request": page, "args": {"page": page}}),
        );
        let opened = next_of(&mut socket, "page_result");
        assert_eq!(opened["data"]["title"], title, "{opened}");
        assert_eq!(opened["data"].get("copy"), None, "{opened}");
    }
    assert_eq!(
        worker.called("read_page"),
        [json!({"page": "groceries--plan"})]
    );
}

/// `open` from a chat answers for the pages its agent may show, asking nobody for any other.
#[test]
fn a_page_opens_from_a_chat_whose_agent_may_show_it() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("control.sock");
    let worker = Worker::serve(path.clone(), move |method, args| match method {
        "read_page" => Reply::Ok(json!({"page": args["page"],
            "data": STANDARD.encode("<title>Now</title>")})),
        _ => Reply::Ok(json!({})),
    });
    let fixture = fixture_with(Some(path.to_str().unwrap()));
    std::fs::write(directory.path().join("plan.html"), "<title>Mine</title>").unwrap();
    let own = vendetta_protocol::conversation_key("", "claude", 0, "", "session");
    let sandbox = |name: &str| {
        Some(wire::AgentSandbox {
            name: name.into(),
            state: wire::SandboxState::Running,
        })
    };
    {
        let mut state = fixture.hub.lock();
        state.pages = directory.path().to_owned();
        let chat = |topic: &str, key: String, sandbox| crate::app::BoundChat {
            topic: topic.into(),
            conversation_key: key,
            local: true,
            sandbox,
            ..Default::default()
        };
        let inside = |name| vendetta_protocol::sandbox_key(name, &own).unwrap();
        state.set_chats(vec![
            chat("t1", inside("groceries"), sandbox("groceries")),
            chat("t2", inside("garden"), sandbox("garden")),
            chat("t3", own.clone(), None),
        ]);
    }
    let (mut socket, _, _) = pair(&fixture);
    for (topic, page, title) in [
        ("t1", "groceries--plan", Some("Now")),
        ("t1", "garden--plan", None),
        ("t1", "plan", None),
        ("t2", "groceries--plan", None),
        ("t3", "plan", Some("Mine")),
        ("t3", "groceries--plan", Some("Now")),
        ("unknown", "plan", None),
    ] {
        let args = json!({"page": page, "topic": topic});
        write(
            &mut socket,
            json!({"type": "page", "action": "open", "request": "o", "args": args}),
        );
        let answer = next_of(&mut socket, "page_result");
        assert_eq!(answer["ok"], title.is_some(), "{topic} {page} {answer}");
        match title {
            Some(title) => {
                assert_eq!(answer["data"]["title"], title, "{answer}");
                assert_eq!(answer["data"]["topic"], topic, "{answer}");
            }
            None if topic == "unknown" => assert_eq!(answer.get("reason"), None, "{answer}"),
            None => assert_eq!(
                answer["reason"], "page_not_shown",
                "{topic} {page} {answer}"
            ),
        }
    }
    let asked = json!({"page": "groceries--plan"});
    assert_eq!(worker.called("read_page"), [asked.clone(), asked]);
}

/// A copy is not written over by a page its worker says is another sandbox's.
#[test]
fn a_page_its_worker_says_is_anothers_does_not_open_from_a_chat() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("control.sock");
    let _worker = Worker::serve(path.clone(), move |method, args| match method {
        "read_page" => Reply::Ok(json!({"page": args["page"], "sandbox": "lab--x",
            "data": STANDARD.encode("<title>Theirs</title>")})),
        _ => Reply::Ok(json!({})),
    });
    let fixture = fixture_with(Some(path.to_str().unwrap()));
    let copy = directory.path().join("lab--x--plan.html");
    std::fs::write(&copy, "<title>Mine</title>").unwrap();
    let own = vendetta_protocol::conversation_key("", "claude", 0, "", "session");
    {
        let mut state = fixture.hub.lock();
        state.pages = directory.path().to_owned();
        state.set_page_sandboxes([(None, ["lab".to_owned()].into())]);
        state.set_page_people(Vec::new());
        state.set_chats(vec![crate::app::BoundChat {
            topic: "t1".into(),
            conversation_key: vendetta_protocol::sandbox_key("lab", &own).unwrap(),
            local: true,
            sandbox: Some(wire::AgentSandbox {
                name: "lab".into(),
                state: wire::SandboxState::Running,
            }),
            ..Default::default()
        }]);
    }
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type": "page", "action": "open", "request": "o",
            "args": {"page": "lab--x--plan", "topic": "t1"}}),
    );
    let answer = next_of(&mut socket, "page_result");
    assert_eq!(answer["reason"], "page_not_shown", "{answer}");
    assert_eq!(std::fs::read(&copy).unwrap(), b"<title>Mine</title>");
}

/// The chats it may show changed: a connected device takes them all anew.
#[test]
fn a_connected_device_takes_the_chats_anew_when_their_epoch_changes() {
    let fixture = fixture();
    let (mut socket, _, first) = pair(&fixture);
    fixture.hub.lock().epoch = "0011223344556677".into();
    fixture.hub.changed.notify_all();
    let snapshot = next_of(&mut socket, "snapshot");
    assert_ne!(snapshot["epoch"], first["epoch"]);
    assert_eq!(snapshot["epoch"], "0011223344556677");
}
