//! Integration tests for the worker control socket server and auth.

use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use vendetta_base::conduit;
use vendetta_plugins::Manifest;
use vendetta_protocol_rt::Client;

fn server() -> (tempfile::TempDir, Server) {
    let directory = vendetta_layers_testing::tempdir().unwrap();
    let control = directory.path().join("control");
    let server = Server::bind(
        control.join("test.sock"),
        directory.path().join("no-tmux"),
        Supervision::default(),
    )
    .unwrap();
    (directory, server)
}

#[test]
fn heartbeats_do_not_count_as_status_changes() {
    let directory = vendetta_layers_testing::tempdir().unwrap();
    let folders = [directory.path().to_path_buf()];
    let path = directory.path().join("claude-native-1-1-2-2.json");
    let write = |state: &str, heartbeat: i64| {
        fs::write(
            &path,
            json!({"provider":"claude","pid":1,"process_start":"1","session_id":"s",
                       "state":state,"detail":"d","updated_ms":5,"heartbeat_ms":heartbeat})
            .to_string(),
        )
        .unwrap();
    };
    let mut read = Read::new();
    write("idle", 10);
    let idle = status_stamp(&mut read, &folders);
    write("idle", 200);
    assert_eq!(status_stamp(&mut read, &folders), idle);
    write("running", 300);
    assert_ne!(status_stamp(&mut read, &folders), idle);
}

#[test]
fn a_status_stamp_from_the_records_written_matches_a_full_read() {
    // Hooks' records in the state root, native bridges' in memory.
    let state = vendetta_layers_testing::tempdir().unwrap();
    let memory = vendetta_layers_testing::tempdir().unwrap();
    let folders = [state.path().to_path_buf(), memory.path().to_path_buf()];
    let mut read = Read::new();
    let write = |path: &Path, state: &str, heartbeat: i64| {
        fs::write(
            path,
            json!({"provider":"omp","pid":1,"process_start":"1","session_id":"s",
                       "state":state,"detail":"d","updated_ms":5,"heartbeat_ms":heartbeat})
            .to_string(),
        )
        .unwrap();
    };
    let (one, two, three) = (
        memory.path().join("1.json"),
        state.path().join("2.json"),
        memory.path().join("3.json"),
    );
    let paths = |list: &[&PathBuf]| list.iter().map(|path| path.to_path_buf()).collect();
    write(&one, "idle", 1);
    write(&two, "idle", 1);
    fs::write(state.path().join("projects.json"), "[]").unwrap();
    let idle = status_stamp(&mut read, &folders);
    // A heartbeat alone: the same stamp.
    write(&one, "idle", 20);
    assert_eq!(status_stamp_of(&mut read, &paths(&[&one])), idle);
    // A turn starts: what a full read finds.
    write(&one, "running", 30);
    let running = status_stamp_of(&mut read, &paths(&[&one]));
    assert_ne!(running, idle);
    assert_eq!(status_stamp(&mut read, &folders), running);
    // Its model or effort changed, and nothing else.
    let mut record: Value = serde_json::from_slice(&fs::read(&one).unwrap()).unwrap();
    record["choice_ms"] = json!(7);
    fs::write(&one, record.to_string()).unwrap();
    let switched = status_stamp_of(&mut read, &paths(&[&one]));
    assert_ne!(switched, running);
    // It compacts its conversation, and nothing else.
    record["compacting_ms"] = json!(8);
    fs::write(&one, record.to_string()).unwrap();
    let compacts = status_stamp_of(&mut read, &paths(&[&one]));
    assert_ne!(compacts, switched);
    // A job in the background, another in its place, and that one starts to serve.
    let mut before = compacts;
    for job in [
        json!({"id": "a", "kind": "shell"}),
        json!({"id": "b", "kind": "shell"}),
        json!({"id": "b", "kind": "shell", "serving": true}),
    ] {
        record["background"] = json!([job]);
        fs::write(&one, record.to_string()).unwrap();
        let now = status_stamp_of(&mut read, &paths(&[&one]));
        assert_ne!(now, before, "{job}");
        before = now;
    }
    // A record removed, and one added.
    fs::remove_file(&two).unwrap();
    write(&three, "idle", 1);
    let after = status_stamp_of(&mut read, &paths(&[&two, &three]));
    assert_ne!(after, before);
    assert_eq!(status_stamp(&mut read, &folders), after);
}

#[test]
fn a_heartbeat_between_agent_scans_reads_only_the_record_written() {
    use vendetta_base::file_wake::Written;
    vendetta_protocol_rt::keep_state_private().unwrap();
    let records = vendetta_protocol_rt::records_directory();
    assert_ne!(records, vendetta_protocol_rt::state_directory());
    assert!(vendetta_agents::agents::hooks::directories().contains(&records));
    let mut observed = Observed::default();
    let write = |name: &str, state: &str, heartbeat: i64| {
        let path = records.join(name);
        fs::write(
            &path,
            json!({"provider":"omp","pid":1,"process_start":"1","session_id":"s",
                       "state":state,"detail":"d","updated_ms":5,"heartbeat_ms":heartbeat})
            .to_string(),
        )
        .unwrap();
        path
    };
    let beating = write("scan-beat-1.json", "idle", 1);
    let quiet = write("scan-beat-2.json", "idle", 1);
    let idle = tick_statuses(&mut observed, Some(&Written::default()), false);
    observed.statuses = Some(idle);
    // A record the wake did not name is not read between agent scans: no
    // folder is listed for a heartbeat.
    write("scan-beat-2.json", "running", 2);
    let beat = Written {
        paths: [beating.clone()].into(),
        lost: false,
    };
    write("scan-beat-1.json", "idle", 2);
    assert_eq!(tick_statuses(&mut observed, Some(&beat), false), idle);
    // Lost events, or an agent scan due, list every folder.
    let running = tick_statuses(&mut observed, None, false);
    assert_ne!(running, idle);
    observed.statuses = Some(running);
    write("scan-beat-2.json", "idle", 3);
    assert_ne!(tick_statuses(&mut observed, Some(&beat), true), running);
    let _ = fs::remove_file(beating);
    let _ = fs::remove_file(quiet);
}

#[test]
fn a_heartbeat_event_does_not_trigger_a_full_rescan() {
    use vendetta_base::file_wake::Written;
    vendetta_layers_testing::serve();
    vendetta_protocol_rt::keep_state_private().unwrap();
    let records = vendetta_protocol_rt::records_directory();
    let path = records.join("claude-native-1-1-2-2.json");
    let write = |state: &str, heartbeat: i64| {
        fs::write(
            &path,
            json!({"provider":"claude","pid":1,"process_start":"1","session_id":"s",
                       "state":state,"detail":"claude-native-idle","updated_ms":5,"heartbeat_ms":heartbeat})
            .to_string(),
        )
        .unwrap();
    };
    write("idle", 10);
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let host =
        vendetta_agents::terminals::terminal::open(Some(dir.path().join("no-tmux"))).unwrap();
    let mut control = Control::new(host.clone());
    let mut observed = Observed::default();
    observed.statuses = Some(status_stamp(
        &mut observed.status_records,
        &vendetta_agents::agents::hooks::directories(),
    ));
    let before_scans = crate::control::methods::scan_generation_for_test();
    write("idle", 200);
    let beat = Written {
        paths: [path.clone()].into(),
        lost: false,
    };
    let events = status_events(&mut control, host.as_ref(), &mut observed, Some(&beat));
    assert!(events.is_empty(), "heartbeat emitted events: {events:?}");
    assert_eq!(
        crate::control::methods::scan_generation_for_test(),
        before_scans
    );
    assert!(control.scanned_processes().is_none());
    let _ = fs::remove_file(path);
}

#[test]
fn socket_is_private_singleton_and_removed_on_drop() {
    vendetta_layers_testing::serve();
    let (directory, server) = server();
    let path = server.path().to_path_buf();
    assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
    assert_eq!(
        fs::metadata(path.parent().unwrap()).unwrap().mode() & 0o777,
        0o700
    );
    assert!(
        Server::bind(
            path.clone(),
            directory.path().join("no-tmux"),
            Supervision::default()
        )
        .is_err()
    );
    drop(server);
    assert!(!path.exists());
    // A stale socket file from a crashed worker is replaced. A fork
    // elsewhere in the test binary can hold the listener until it execs.
    UnixListener::bind(&path).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    let server = loop {
        match Server::bind(
            path.clone(),
            directory.path().join("no-tmux"),
            Supervision::default(),
        ) {
            Ok(server) => break server,
            Err(error) => {
                assert!(std::time::Instant::now() < deadline, "{error:#}");
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
    };
    Client::connect(server.path(), "test").unwrap();
}

#[test]
fn a_client_that_stops_reading_loses_its_connection_by_the_reply_deadline() {
    use std::io::Write;
    vendetta_layers_testing::serve();
    let instance = vendetta_instance::Instance::new("unread replies");
    instance.set_var("VENDETTA_TEST_CONTROL_REPLY_MS", "300");
    let _entered = instance.enter();
    let (_directory, server) = server();
    let stream = UnixStream::connect(server.path()).unwrap();
    let limit = std::time::Duration::from_secs(10);
    stream.set_read_timeout(Some(limit)).unwrap();
    // Requests whose replies fill the socket, none of them read.
    let mut requests = format!(
        "{{\"type\":\"request\",\"id\":0,\"method\":\"hello\",\"params\":{{\"plugin\":\"test\",\"protocol\":{PROTOCOL}}}}}\n"
    );
    for id in 1..40_000 {
        requests.push_str(&format!(
            "{{\"type\":\"request\",\"id\":{id},\"method\":\"hello\"}}\n"
        ));
    }
    let writer = stream.try_clone().unwrap();
    let (sent, written) = std::sync::mpsc::channel();
    let flood = std::thread::spawn(move || {
        let _ = sent.send((&writer).write_all(requests.as_bytes()));
    });
    // The worker takes no more once its replies fill the socket, and shuts
    // both ways once one waited past the deadline: the write ends there.
    let written = written.recv_timeout(limit);
    let error = written.expect("the connection outlived its reply deadline");
    assert!(error.is_err(), "every request was taken");
    // What was answered is there to read, and then the end: a reset where it
    // closed with requests unread.
    if let Err(error) = std::io::copy(&mut &stream, &mut std::io::sink()) {
        assert_eq!(error.kind(), std::io::ErrorKind::ConnectionReset, "{error}");
    }
    drop(stream);
    flood.join().unwrap();
}

#[test]
fn calls_reach_a_per_connection_control_and_errors_stay_certain() {
    vendetta_layers_testing::serve();
    let (directory, server) = server();
    let client = Client::connect(server.path(), "test").unwrap();
    assert_eq!(
        client.welcome().tmux_socket,
        directory.path().join("no-tmux")
    );
    let error = client
        .call("read_agent", json!({"id":"missing"}))
        .unwrap_err();
    assert!(!vendetta_protocol_rt::uncertain(&error));
    assert!(client.call("hello", json!({})).is_err());
    assert!(client.call("no_such_tool", json!({})).is_err());
    // Agent lifecycle events are for supervised plugins.
    assert!(client.subscribe(&[Topic::AgentLifecycle]).is_err());
    client.subscribe(&[Topic::Agents]).unwrap();
    assert!(client.subscribe(&[Topic::Agents]).is_err());
    // The connection keeps serving after errors.
    assert!(client.call("read_agent", json!({"id":"missing"})).is_err());
}

#[test]
fn protocol_mismatch_and_missing_hello_are_rejected() {
    let (_directory, server) = server();
    for first in [
        Frame::Request {
            id: 1,
            method: "hello".into(),
            params: json!({"plugin":"x","protocol":PROTOCOL + 1}),
        },
        Frame::Request {
            id: 1,
            method: "list_agents".into(),
            params: json!({}),
        },
    ] {
        let stream = UnixStream::connect(server.path()).unwrap();
        let mut writer = stream.try_clone().unwrap();
        vendetta_protocol::write_frame(&mut writer, &first).unwrap();
        let mut reader = BufReader::new(stream);
        let Some(Frame::Response {
            error: Some(_),
            result: None,
            ..
        }) = vendetta_protocol::read_frame(&mut reader).unwrap()
        else {
            panic!("expected an error response");
        };
        assert_eq!(vendetta_protocol::read_frame(&mut reader).unwrap(), None);
    }
}

#[test]
fn subscribers_get_their_topics_in_order_and_resync_after_overflow() {
    let mut hub = Hub::default();
    // The events writer starts once the queue overflowed.
    let outgoing = Arc::new(Outgoing::default());
    let (left, right) = UnixStream::pair().unwrap();
    let conduit = Conduit::new(&left, &outgoing).unwrap();
    hub.subscribers.insert(
        1,
        Subscriber {
            pid: None,
            topics: [Topic::History, Topic::Resync].into(),
            sink: Sink::Conduit(conduit.clone()),
        },
    );
    hub.publish(&Event::Agents);
    for _ in 0..QUEUE {
        hub.publish(&Event::History);
    }
    assert_eq!(conduit.written.queued.load(Ordering::Acquire), QUEUE as u64);
    hub.publish(&Event::History);
    let writer = outgoing.start("control-subscriber").unwrap();
    conduit.written.wait(Duration::from_secs(5));
    assert_eq!(*conduit.written.done.lock().unwrap(), QUEUE as u64);
    drop(hub);
    conduit.close();
    outgoing.stop();
    writer.join().unwrap();
    drop((conduit, left));
    let mut reader = BufReader::new(right);
    let mut frames = Vec::new();
    while let Some(frame) = vendetta_protocol::read_frame(&mut reader).unwrap() {
        frames.push(frame);
    }
    assert_eq!(
        frames,
        [Frame::Event {
            seq: 1,
            event: Event::Resync
        }]
    );
}

#[test]
fn a_stuck_subscriber_holds_up_no_other_and_its_answers_still_go() {
    let mut hub = Hub::default();
    let outgoing = Arc::new(Outgoing::default());
    let writer = outgoing.start("control-subscriber").unwrap();
    let (stuck_near, stuck_far) = UnixStream::pair().unwrap();
    let (quick_near, quick_far) = UnixStream::pair().unwrap();
    let stuck = Conduit::new(&stuck_near, &outgoing).unwrap();
    let quick = Conduit::new(&quick_near, &outgoing).unwrap();
    for (key, conduit) in [(1, &stuck), (2, &quick)] {
        hub.subscribers.insert(
            key,
            Subscriber {
                pid: None,
                topics: [Topic::Ui, Topic::Resync].into(),
                sink: Sink::Conduit(conduit.clone()),
            },
        );
    }
    // Events far past what the stuck reader's socket holds, which it never reads.
    let plugin = "p".repeat(4096);
    let mut quick_reader = BufReader::new(quick_far);
    for round in 0..400 {
        hub.publish(&Event::Ui {
            plugin: plugin.clone(),
        });
        let Some(Frame::Event { seq, .. }) =
            vendetta_protocol::read_frame(&mut quick_reader).unwrap()
        else {
            panic!("expected an event");
        };
        assert_eq!(seq, round + 1);
    }
    assert!(stuck.written.queued.load(Ordering::Acquire) > 0);
    // An answer on the stuck connection still goes once its reader reads,
    // after the event it began, whole.
    let answering = {
        let stuck = stuck.clone();
        thread::spawn(move || {
            let mut buf = Reply::default();
            conduit::respond(&stuck, &mut buf, 7, Ok(json!({"ok": true}))).unwrap();
        })
    };
    let mut stuck_reader = BufReader::new(stuck_far);
    let mut answered = false;
    while !answered {
        match vendetta_protocol::read_frame(&mut stuck_reader).unwrap() {
            Some(Frame::Response { id: 7, .. }) => answered = true,
            Some(Frame::Event { .. }) => {}
            other => panic!("unexpected {other:?}"),
        }
    }
    answering.join().unwrap();
    drop(hub);
    stuck.close();
    quick.close();
    outgoing.stop();
    writer.join().unwrap();
}

#[test]
fn a_watcher_that_is_behind_still_gets_every_listing() {
    let mut hub = Hub::default();
    let (sender, listings) = mpsc::channel();
    hub.watchers.push(sender);
    for state in 0..64 {
        hub.deliver(&Arc::new(vec![json!({"state": state})]));
    }
    let seen: Vec<_> = listings
        .try_iter()
        .map(|one| one[0]["state"].clone())
        .collect();
    assert_eq!(seen, (0..64).map(|state| json!(state)).collect::<Vec<_>>());
    drop(listings);
    hub.deliver(&Arc::new(Vec::new()));
    assert!(hub.watchers.is_empty());
}

#[test]
fn lifecycle_events_tell_of_this_sandboxes_agents_starting_and_exiting() {
    let mut hub = Hub::default();
    let (queue, events) = mpsc::sync_channel(16);
    hub.subscribers.insert(
        1,
        Subscriber {
            pid: None,
            topics: [Topic::AgentLifecycle].into(),
            sink: Sink::Channel {
                queue,
                overflowed: Arc::new(AtomicBool::new(false)),
            },
        },
    );
    let boot = vendetta_protocol_rt::process::boot_id();
    let entry = |pid: u32, start: &str, pane: &str| {
        json!({"process_key": vendetta_protocol::process_key(boot, "codex", pid, start),
            "conversation_key": format!("c{pid}"), "cwd": "/work", "project": "work",
            "pane": pane, "server_key": "tmux-1"})
    };
    let own = std::process::id();
    let start = vendetta_protocol_rt::process::process_start(own);
    let mut child = vendetta_instance::command("sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let child_start = vendetta_protocol_rt::process::process_start(child.id());
    // Another host's process, or a recycled pid, is never told of.
    hub.deliver(&Arc::new(vec![
        entry(own, &start, "%1"),
        entry(child.id(), &child_start, ""),
        entry(own, "1", "%2"),
    ]));
    let started: Vec<_> = events.try_iter().collect();
    let Event::AgentStarted(agent) = &started[0] else {
        panic!("{started:?}");
    };
    assert_eq!(started.len(), 2, "{started:?}");
    assert_eq!(
        (
            agent.pid,
            agent.start_time.as_str(),
            agent.terminal.as_str()
        ),
        (own, start.as_str(), "tmux-1")
    );
    assert_eq!(
        (agent.cwd.as_str(), agent.project.as_str()),
        ("/work", "work")
    );
    assert!(matches!(&started[1], Event::AgentStarted(agent) if agent.terminal.is_empty()));
    // Unlisted while it runs: no exit; listed again: no second start.
    hub.deliver(&Arc::new(vec![entry(own, &start, "%1")]));
    hub.deliver(&Arc::new(vec![
        entry(own, &start, "%1"),
        entry(child.id(), &child_start, ""),
    ]));
    assert_eq!(events.try_iter().count(), 0);
    child.kill().unwrap();
    child.wait().unwrap();
    hub.deliver(&Arc::new(vec![entry(own, &start, "%1")]));
    let exited: Vec<_> = events.try_iter().collect();
    assert!(
        matches!(&exited[..], [Event::AgentExited(agent)] if agent.pid == child.id()),
        "{exited:?}"
    );
}

#[test]
fn only_registered_live_processes_are_supervised_and_report_health() {
    vendetta_layers_testing::serve();
    let directory = vendetta_layers_testing::tempdir().unwrap();
    let supervision = Supervision::default();
    let server = Server::bind(
        directory.path().join("control/test.sock"),
        directory.path().join("no-tmux"),
        supervision.clone(),
    )
    .unwrap();
    let pid = std::process::id();
    let start = vendetta_agents::agents::discovery::process_start(pid);
    let connect = || Client::connect(server.path(), "messaging").unwrap();
    let denied = connect()
        .call("report_health", json!({"state":"running"}))
        .unwrap_err();
    assert!(denied.to_string().contains("supervised"), "{denied}");
    assert!(connect().call("deletions_list", json!({})).is_err());
    // A pid with the wrong start time is a different process.
    supervision.trust(
        "messaging",
        vendetta_plugins::Manifest::default(),
        pid,
        format!("{start}0"),
    );
    assert!(
        connect()
            .call("report_health", json!({"state":"running"}))
            .is_err()
    );
    supervision.trust(
        "messaging",
        vendetta_plugins::Manifest::default(),
        pid,
        start.clone(),
    );
    let client = connect();
    client
        .call("report_health", json!({"state":"running"}))
        .unwrap();
    assert_eq!(supervision.health("messaging").as_deref(), Some("running"));
    for bad in [
        json!({"state":"healthy"}),
        json!({"state":"running","plugin":"x"}),
    ] {
        assert!(client.call("report_health", bad).is_err());
    }
    assert_eq!(supervision.health("messaging").as_deref(), Some("running"));
    supervision.revoke(pid, &start);
    assert!(
        connect()
            .call("report_health", json!({"state":"unavailable"}))
            .is_err()
    );
    supervision.forget_health("messaging");
    assert_eq!(supervision.health("messaging"), None);
}

#[test]
fn plugins_reach_a_plugins_service_through_the_worker_and_a_caller_leaving_cancels() {
    vendetta_layers_testing::serve();
    let directory = vendetta_layers_testing::tempdir().unwrap();
    let supervision = Supervision::default();
    let server = Server::bind(
        directory.path().join("control/test.sock"),
        directory.path().join("no-tmux"),
        supervision.clone(),
    )
    .unwrap();
    let connect = || Client::connect(server.path(), "messaging").unwrap();
    let call = |client: &Client, method: &str| {
        client.call(
            "service_call",
            json!({"service": "speech", "method": method, "args": {}}),
        )
    };
    let none = call(&connect(), "offer").unwrap_err();
    assert!(none.to_string().contains("service_unknown"), "{none}");
    let pid = std::process::id();
    supervision.trust(
        "messaging",
        vendetta_plugins::Manifest::default(),
        pid,
        vendetta_agents::agents::discovery::process_start(pid),
    );
    let none = call(&connect(), "offer").unwrap_err();
    assert!(none.to_string().contains("service_unknown"), "{none}");
    // A stand-in speech plugin: answers offer, holds transcribe.
    let plugin = connect();
    plugin.subscribe(&[Topic::ServiceCalls]).unwrap();
    plugin
        .call(
            "set_services",
            json!({"services": [{"name": "speech", "methods": [
                {"name": "offer", "callers": ["plugin"]},
                {"name": "transcribe", "callers": ["plugin"], "deadline_ms": 30000},
            ]}]}),
        )
        .unwrap();
    // Only the callers its methods name: an unsupervised process is refused.
    supervision.revoke(pid, &vendetta_agents::agents::discovery::process_start(pid));
    let refused = call(&connect(), "offer").unwrap_err();
    assert!(refused.to_string().contains("service_refused"), "{refused}");
    supervision.trust(
        "messaging",
        vendetta_plugins::Manifest::default(),
        pid,
        vendetta_agents::agents::discovery::process_start(pid),
    );
    let (seen, events) = std::sync::mpsc::channel();
    let (took, taken) = std::sync::mpsc::channel();
    thread::scope(|scope| {
        vendetta_instance::scoped(scope, || {
            while let Ok(Some(event)) = plugin.next_event(Duration::from_secs(10)) {
                match event {
                    Event::ServiceCall { call, .. } => {
                        let taken = plugin.call("service_take", json!({"call": call})).unwrap();
                        if taken["method"] == "offer" {
                            plugin
                                .call(
                                    "service_reply",
                                    json!({"call": call, "result": {"caller": taken["caller"]}}),
                                )
                                .unwrap();
                        } else {
                            took.send(()).unwrap();
                        }
                    }
                    Event::ServiceCancelled { call } => {
                        seen.send(call).unwrap();
                        return;
                    }
                    _ => {}
                }
            }
        });
        let offered = call(&connect(), "offer").unwrap();
        assert_eq!(
            offered["caller"],
            json!({"kind": "plugin", "plugin": "messaging"})
        );
        let caller = Arc::new(connect());
        let waiting = {
            let caller = caller.clone();
            vendetta_instance::scoped(scope, move || call(&caller, "transcribe"))
        };
        taken
            .recv_timeout(Duration::from_secs(10))
            .expect("the plugin took the call");
        caller.close();
        assert!(waiting.join().unwrap().is_err());
        events
            .recv_timeout(Duration::from_secs(10))
            .expect("the plugin heard its call was cancelled");
    });
}

#[test]
fn plugins_offer_actions_that_end_with_them() {
    vendetta_layers_testing::serve();
    let directory = vendetta_layers_testing::tempdir().unwrap();
    let supervision = Supervision::default();
    let server = Server::bind(
        directory.path().join("control/test.sock"),
        directory.path().join("no-tmux"),
        supervision.clone(),
    )
    .unwrap();
    let connect = |name| Client::connect(server.path(), name).unwrap();
    let offered = json!({"actions": [{"name": "dictation:toggle",
            "run": ["/bin/vendetta-dictation", "toggle"], "description": "Toggle dictation"}]});
    // Only a plugin the worker started offers actions; anyone may read them.
    assert!(
        connect("dictation")
            .call("set_actions", offered.clone())
            .is_err()
    );
    server.offer_actions(vec![vendetta_protocol::Action {
        name: "vendetta:chooser".into(),
        run: vec!["/bin/vendetta".into(), "shortcut".into(), "chooser".into()],
        description: "Vendetta: chooser".into(),
    }]);
    let binder = connect("shortcuts");
    binder.subscribe(&[Topic::Actions]).unwrap();
    let pid = std::process::id();
    supervision.trust(
        "dictation",
        vendetta_plugins::Manifest::default(),
        pid,
        vendetta_agents::agents::discovery::process_start(pid),
    );
    let plugin = connect("dictation");
    plugin.call("set_actions", offered.clone()).unwrap();
    assert_eq!(
        binder.next_event(Duration::from_secs(5)).unwrap(),
        Some(Event::Actions)
    );
    let listed = binder.call("actions", json!({})).unwrap();
    // The worker's own come first.
    assert_eq!(listed["actions"][0]["name"], "vendetta:chooser");
    assert_eq!(listed["actions"][0]["plugin"], "vendetta");
    assert_eq!(listed["actions"][1]["plugin"], "dictation");
    assert_eq!(listed["actions"][1]["run"][1], "toggle");
    for bad in [
        json!({"actions": [{"name": "toggle", "run": ["x"], "description": ""}]}),
        json!({"actions": [{"name": "dictation:toggle", "run": [], "description": ""}]}),
        json!({"actions": [{"name": "dictation:toggle", "run": ["x"], "description": "a\nb"}]}),
        json!({"actions": [{"name": "dictation:toggle", "key": "alt+s", "run": ["x"], "description": ""}]}),
    ] {
        assert!(plugin.call("set_actions", bad).is_err());
    }
    // A plugin's actions end with it; the worker's stay.
    drop(plugin);
    assert_eq!(
        binder.next_event(Duration::from_secs(5)).unwrap(),
        Some(Event::Actions)
    );
    let listed = binder.call("actions", json!({})).unwrap();
    assert_eq!(listed["actions"].as_array().unwrap().len(), 1);
}

#[test]
fn alerts_wait_for_a_plugin_that_shows_replies_until_it_reports_the_chat() {
    vendetta_layers_testing::serve();
    let directory = vendetta_layers_testing::tempdir().unwrap();
    let supervision = Supervision::default();
    let server = Server::bind(
        directory.path().join("control/test.sock"),
        directory.path().join("no-tmux"),
        supervision.clone(),
    )
    .unwrap();
    let connect = |name| Client::connect(server.path(), name).unwrap();
    let report =
        |updated_ms: i64| json!({"conversation_key": "conversation-a", "updated_ms": updated_ms});
    let stranger = connect("stranger");
    assert!(stranger.call("hold_alerts", json!({})).is_err());
    assert!(stranger.call("report_shown", report(2000)).is_err());
    assert_eq!(server.shown("conversation-a", 2000), None);
    let pid = std::process::id();
    supervision.trust(
        "messaging",
        vendetta_plugins::Manifest::default(),
        pid,
        vendetta_agents::agents::discovery::process_start(pid),
    );
    let app = connect("messaging");
    app.call("hold_alerts", json!({})).unwrap();
    assert_eq!(server.shown("conversation-a", 2000), Some(false));
    app.call("report_shown", report(1000)).unwrap();
    assert_eq!(server.shown("conversation-a", 2000), Some(false));
    app.call("report_shown", report(2000)).unwrap();
    assert_eq!(server.shown("conversation-a", 2000), Some(true));
    assert_eq!(server.shown("conversation-a", 3000), Some(false));
    assert_eq!(server.shown("conversation-b", 0), Some(false));
    // An older listing never takes back a newer one.
    app.call("report_shown", report(1000)).unwrap();
    assert_eq!(server.shown("conversation-a", 2000), Some(true));
    for bad in [
        json!({"conversation_key": "", "updated_ms": 1}),
        json!({"conversation_key": "conversation-a"}),
        json!({"conversation_key": "conversation-a", "updated_ms": 1, "other": 1}),
    ] {
        assert!(app.call("report_shown", bad).is_err());
    }
    // The hold ends with the plugin's connection.
    drop(app);
    let deadline = Instant::now() + Duration::from_secs(5);
    while server.shown("conversation-a", 3000).is_some() {
        assert!(
            Instant::now() < deadline,
            "the hold outlived its connection"
        );
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_supervised_plugin_reports_the_dictation_any_display_reads() {
    vendetta_layers_testing::serve();
    let directory = vendetta_layers_testing::tempdir().unwrap();
    let supervision = Supervision::default();
    let server = Server::bind(
        directory.path().join("control/test.sock"),
        directory.path().join("no-tmux"),
        supervision.clone(),
    )
    .unwrap();
    let connect = |name| Client::connect(server.path(), name).unwrap();
    let listening = json!({"state": {"phase": "listening", "recording_ms": 900, "input_level": 400, "message": null}});
    assert!(
        connect("dictation")
            .call("report_dictation", listening.clone())
            .is_err()
    );
    let display = connect("hud");
    display.subscribe(&[Topic::Dictation]).unwrap();
    assert_eq!(
        display.call("dictation_state", json!({})).unwrap(),
        json!({"state": null, "age_ms": 0})
    );
    let pid = std::process::id();
    supervision.trust(
        "dictation",
        vendetta_plugins::Manifest::default(),
        pid,
        vendetta_agents::agents::discovery::process_start(pid),
    );
    let plugin = connect("dictation");
    plugin.call("report_dictation", listening.clone()).unwrap();
    assert_eq!(
        display.next_event(Duration::from_secs(5)).unwrap(),
        Some(Event::Dictation)
    );
    let read = display.call("dictation_state", json!({})).unwrap();
    assert_eq!(read["state"], listening["state"]);
    assert!(read["age_ms"].as_u64().unwrap() < 5_000);
    for bad in [
        json!({"state": {"phase": "listening", "recording_ms": 1, "input_level": 1001, "message": null}}),
        json!({"state": {"phase": "error", "message": "x".repeat(2000)}}),
        json!({"state": {"phase": "unknown"}}),
        json!({"state": null, "other": 1}),
    ] {
        assert!(plugin.call("report_dictation", bad).is_err());
    }
    // The dictation ends with the plugin that reported it.
    drop(plugin);
    assert_eq!(
        display.next_event(Duration::from_secs(5)).unwrap(),
        Some(Event::Dictation)
    );
    assert_eq!(
        display.call("dictation_state", json!({})).unwrap(),
        json!({"state": null, "age_ms": 0})
    );
}

#[test]
fn alerts_are_listed_as_they_are_set_fire_and_are_cancelled() {
    vendetta_layers_testing::serve();
    let (_directory, server) = server();
    let display = Client::connect(server.path(), "messaging").unwrap();
    display.subscribe(&[Topic::Alerts]).unwrap();
    assert_eq!(
        display.call("alerts", json!({})).unwrap(),
        json!({"alerts": []})
    );
    let agent = Client::connect(server.path(), "alert").unwrap();
    let now = chrono::Utc::now().timestamp_millis();
    for bad in [
        json!({"text": ""}),
        json!({"text": "two\nlines"}),
        json!({"text": "x".repeat(301)}),
        json!({"text": "x", "sound": "siren"}),
        json!({"text": "x", "at_ms": now + 2 * 24 * 3600 * 1000}),
        json!({"text": "x", "at_ms": now - 3600 * 1000}),
        json!({"text": "x", "in": "5m"}),
    ] {
        let error = agent.call("alert", bad.clone()).unwrap_err();
        assert!(!vendetta_protocol_rt::uncertain(&error), "{bad}");
    }
    let event = || display.next_event(Duration::from_secs(5)).unwrap();
    let listed = || -> Vec<(String, String)> {
        display.call("alerts", json!({})).unwrap()["alerts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|alert| {
                (
                    alert["text"].as_str().unwrap().to_owned(),
                    alert["state"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    };
    let later = agent
        .call(
            "alert",
            json!({"text": "Back to work", "sound": "bell", "at_ms": now + 3000}),
        )
        .unwrap();
    assert_eq!(later["at_ms"], now + 3000);
    assert_eq!(event(), Some(Event::Alerts));
    assert_eq!(listed(), [("Back to work".into(), "pending".into())]);
    let timer = agent
        .call("alert", json!({"text": "Rest over", "at_ms": now + 60_000}))
        .unwrap();
    assert_eq!(event(), Some(Event::Alerts));
    // One due now fires at once.
    let set = agent.call("alert", json!({"text": "Next set"})).unwrap();
    assert!(set["id"].as_u64() > timer["id"].as_u64());
    assert_eq!(event(), Some(Event::Alerts));
    let read = display.call("alerts", json!({})).unwrap();
    // By its id: on a slow machine "Back to work" has fired since, and is first.
    let next_set = read["alerts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|alert| alert["id"] == set["id"])
        .unwrap();
    assert_eq!(
        (
            &next_set["id"],
            &next_set["text"],
            &next_set["sound"],
            &next_set["state"]
        ),
        (
            &set["id"],
            &json!("Next set"),
            &json!("ping"),
            &json!("fired")
        )
    );
    assert!(next_set["set_ms"].as_i64() <= next_set["ended_ms"].as_i64());
    // No agent runs this test: the alert is its process's, in the root chat.
    assert_eq!(next_set["conversation_key"], json!(null));
    assert_eq!(next_set["origin"]["kind"], "process");
    assert!(
        next_set["origin"]["name"]
            .as_str()
            .is_some_and(|name| !name.is_empty())
    );
    assert_eq!(set["origin"], next_set["origin"]);
    // An agent no one knows is ignored, never refused.
    let stray = agent
        .call(
            "alert",
            json!({"text": "Watcher", "at_ms": now + 60_000, "agent": "gone"}),
        )
        .unwrap();
    assert_eq!(
        (&stray["conversation_key"], &stray["origin"]["kind"]),
        (&json!(null), &json!("process"))
    );
    assert_eq!(event(), Some(Event::Alerts));
    agent
        .call("cancel_alert", json!({"id": stray["id"]}))
        .unwrap();
    assert_eq!(event(), Some(Event::Alerts));
    let outside = agent.call("agent_key", json!({})).unwrap_err();
    assert!(
        outside.to_string().contains("only inside an agent"),
        "{outside}"
    );
    // The later one fires when its time comes; a cancelled one never does.
    assert_eq!(event(), Some(Event::Alerts));
    assert_eq!(
        agent
            .call("cancel_alert", json!({"id": timer["id"]}))
            .unwrap(),
        json!({"id": timer["id"]})
    );
    assert_eq!(event(), Some(Event::Alerts));
    // The most recently changed first. "Back to work" fires 3 s after it
    // was set, which on a slow machine is before or after "Watcher" ends.
    let mut ended = listed();
    assert_eq!(ended.remove(0), ("Rest over".into(), "cancelled".into()));
    ended.sort();
    assert_eq!(
        ended,
        [
            ("Back to work".into(), "fired".into()),
            ("Next set".into(), "fired".into()),
            ("Watcher".into(), "cancelled".into()),
        ]
    );
    for (id, refusal) in [
        (&timer["id"], "already cancelled"),
        (&set["id"], "already sounded"),
        (&json!(7), "No alert 7"),
    ] {
        let error = agent.call("cancel_alert", json!({"id": id})).unwrap_err();
        assert!(error.to_string().contains(refusal), "{error}");
    }
}

#[test]
fn live_activities_belong_to_their_caller_and_publish_live() {
    vendetta_layers_testing::serve();
    let (_directory, server) = server();
    let display = Client::connect(server.path(), "messaging").unwrap();
    display.subscribe(&[Topic::Live]).unwrap();
    let agent = Client::connect(server.path(), "live").unwrap();
    let event = || display.next_event(Duration::from_secs(5)).unwrap();
    for bad in [
        json!({}),
        json!({"content": {"title": ""}}),
        json!({"update": {"subtitle": "x"}}),
        json!({"content": {"title": "x"}, "update": {"subtitle": "x"}}),
        json!({"content": {"title": "x", "html": "<b>"}}),
    ] {
        let error = agent.call("live_set", bad.clone()).unwrap_err();
        assert!(!vendetta_protocol_rt::uncertain(&error), "{bad}");
    }
    let shown = agent
        .call(
            "live_set",
            json!({"content": {"title": "Squats", "progress": {"value": 3, "total": 5}}}),
        )
        .unwrap();
    assert_eq!(
        (&shown["id"], &shown["state"], &shown["origin"]["kind"]),
        (&json!("root"), &json!("active"), &json!("process"))
    );
    assert_eq!(event(), Some(Event::Live));
    let updated = agent
        .call(
            "live_set",
            json!({"update": {"subtitle": "Set 4 of 5", "clear": ["progress"]}, "agent": "gone"}),
        )
        .unwrap();
    assert_eq!(
        updated["content"],
        json!({"title": "Squats", "subtitle": "Set 4 of 5"})
    );
    assert_eq!(event(), Some(Event::Live));
    agent
        .call("live_end", json!({"dismiss_after_ms": 60_000}))
        .unwrap();
    assert_eq!(event(), Some(Event::Live));
    let listed = display.call("live", json!({})).unwrap();
    assert_eq!(listed["activities"][0]["state"], "ended");
    assert!(listed["activities"][0]["dismiss_ms"].is_i64());
    assert!(agent.call("live_end", json!({})).is_err());
}

#[test]
fn what_is_told_of_a_group_is_listed_to_plugins_that_deliver_or_relay_alone() {
    vendetta_layers_testing::serve();
    let directory = vendetta_layers_testing::tempdir().unwrap();
    let supervision = Supervision::default();
    let server = Server::bind(
        directory.path().join("control/test.sock"),
        directory.path().join("no-tmux"),
        supervision.clone(),
    )
    .unwrap();
    let client = Client::connect(server.path(), "some").unwrap();
    client.subscribe(&[Topic::Notifications]).unwrap();
    server.owner_group_alert()(vendetta_group_host::Alert {
        group: "0123".into(),
        title: "Trip".into(),
        text: "Api replied to you.".into(),
    });
    server.owner_alert()("Vendetta", "Something else.");
    let pid = std::process::id();
    let start = vendetta_agents::agents::discovery::process_start(pid);
    let listed = |manifest: Manifest| {
        supervision.trust("some", manifest, pid, start.clone());
        ["alerts", "notifications"].map(|method| {
            let listed = client.call(method, json!({})).unwrap();
            let texts = listed[method].as_array().unwrap().iter();
            let mut texts: Vec<_> =
                (texts.map(|one| one["text"].as_str().unwrap().to_owned())).collect();
            texts.sort();
            texts
        })
    };
    let other = vec!["Something else.".to_owned()];
    let all = vec![
        "Something else.".to_owned(),
        "Trip: Api replied to you.".into(),
    ];
    assert_eq!(listed(Manifest::default()), [other.clone(), other]);
    let delivers = Manifest {
        delivers_alerts: true,
        ..Manifest::default()
    };
    assert_eq!(listed(delivers), [all.clone(), all.clone()]);
    let relays = Manifest {
        approves_secrets: true,
        ..Manifest::default()
    };
    assert_eq!(listed(relays), [all.clone(), all]);
}

#[test]
fn notifications_reach_the_hud_newest_first_and_bounded() {
    vendetta_layers_testing::serve();
    let directory = vendetta_layers_testing::tempdir().unwrap();
    let supervision = Supervision::default();
    let server = Server::bind(
        directory.path().join("control/test.sock"),
        directory.path().join("no-tmux"),
        supervision.clone(),
    )
    .unwrap();
    // Nothing is kept while nobody reads them.
    assert_eq!(server.notify(notice("Unread", "x")), None);
    assert!(!server.notifications_wanted());
    let display = Client::connect(server.path(), "hud").unwrap();
    display.subscribe(&[Topic::Notifications]).unwrap();
    assert_eq!(
        display.call("notifications", json!({})).unwrap(),
        json!({"notifications": []})
    );
    server.notify(notice("Fix the build", "Done."));
    assert_eq!(
        display.next_event(Duration::from_secs(5)).unwrap(),
        Some(Event::Notifications)
    );
    for index in 0..NOTIFICATIONS {
        server.notify(notice(&format!("Agent {index}"), "needs input"));
    }
    let read = display.call("notifications", json!({})).unwrap();
    let list = read["notifications"].as_array().unwrap();
    assert_eq!(list.len(), NOTIFICATIONS);
    assert_eq!(list[0]["agent"], format!("Agent {}", NOTIFICATIONS - 1));
    assert!(list[0]["id"].as_u64() > list[1]["id"].as_u64());
    assert!(list[0]["at_ms"].as_i64().unwrap() > 0);
    assert!(list.iter().all(|notice| notice["agent"] != "Fix the build"));
    // A due alert gains what plugins push.
    let id = list[0]["id"].as_u64().unwrap();
    display.drain_events().unwrap();
    server.push(
        id,
        vendetta_protocol::rpc::plugins::Push {
            title: "t".into(),
            body: "b".into(),
            chat: None,
            expires_ms: 1,
            test: false,
        },
    );
    assert_eq!(
        display.next_event(Duration::from_secs(5)).unwrap(),
        Some(Event::Notifications)
    );
    let read = display.call("notifications", json!({})).unwrap();
    assert_eq!(read["notifications"][0]["push"]["title"], "t");
    // Only supervised plugins deliver alerts and report them.
    assert!(display.call("deliver_notifications", json!({})).is_err());
    assert!(
        display
            .call(
                "notification_delivered",
                json!({"id": id, "delivered": true})
            )
            .is_err()
    );
    // `vendetta notify test` shows one in the HUD, with nobody to push it.
    let tester = Client::connect(server.path(), "notify-test").unwrap();
    assert_eq!(
        tester.call("test_notification", json!({})).unwrap(),
        json!({"deliveries": []})
    );
    let read = display.call("notifications", json!({})).unwrap();
    let test = &read["notifications"][0];
    assert_eq!(
        (test["agent"].as_str(), test["event"].as_str()),
        (Some("Vendetta"), Some("test"))
    );
    assert_eq!(test["push"]["test"], true);
    let first_test = test["id"].as_u64().unwrap();
    // A plugin that delivers alerts answers each test; its failure is the test's.
    let pid = std::process::id();
    supervision.trust(
        "ntfy",
        vendetta_plugins::Manifest::default(),
        pid,
        vendetta_agents::agents::discovery::process_start(pid),
    );
    let ntfy = Client::connect(server.path(), "ntfy").unwrap();
    ntfy.subscribe(&[Topic::Notifications]).unwrap();
    ntfy.call("deliver_notifications", json!({})).unwrap();
    let answering = vendetta_instance::spawn(move || {
        loop {
            let read = ntfy.call("notifications", json!({})).unwrap();
            let newest = &read["notifications"][0];
            if newest["event"] == "test" && newest["id"].as_u64() != Some(first_test) {
                ntfy.call(
                    "notification_delivered",
                    json!({"id": newest["id"], "delivered": false}),
                )
                .unwrap();
                return;
            }
            ntfy.next_event(Duration::from_secs(5)).unwrap();
        }
    });
    assert_eq!(
        tester.call("test_notification", json!({})).unwrap(),
        json!({"deliveries": [{"plugin": "ntfy", "delivered": false}]})
    );
    answering.join().unwrap();
}

#[test]
fn an_oversized_reply_becomes_an_error_instead_of_closing_the_connection() {
    let (left, right) = UnixStream::pair().unwrap();
    let writer: Writer = Conduit::new(&left, &Arc::new(Outgoing::default())).unwrap();
    let huge = json!({"data": "a".repeat(vendetta_protocol::MAX_FRAME)});
    let mut buf = Reply::default();
    respond(&writer, &mut buf, 7, Ok(huge)).unwrap();
    respond(&writer, &mut buf, 8, Ok(json!({"small": true}))).unwrap();
    drop(writer);
    let mut reader = BufReader::new(right);
    assert_eq!(
        vendetta_protocol::read_frame(&mut reader).unwrap(),
        Some(Frame::Response {
            id: 7,
            result: None,
            error: Some("Control response exceeds the frame limit".into()),
        })
    );
    assert_eq!(
        vendetta_protocol::read_frame(&mut reader).unwrap(),
        Some(Frame::Response {
            id: 8,
            result: Some(json!({"small": true})),
            error: None,
        })
    );
}

#[test]
fn image_batches_are_validated_before_dispatch() {
    vendetta_layers_testing::serve();
    let (_directory, server) = server();
    let client = Client::connect(server.path(), "test").unwrap();
    for images in [
        json!([]),
        json!([{"mime_type":"image/png","data":"not base64!"}]),
        json!([{"mime_type":"image/png","data":STANDARD.encode(b"not an image")}]),
    ] {
        let error = client
            .call(
                "send_image",
                json!({"id":"missing","text":"","images":images}),
            )
            .unwrap_err();
        assert!(!vendetta_protocol_rt::uncertain(&error));
    }
}

#[test]
fn roles_are_granted_by_a_plugins_manifest_not_its_name() {
    vendetta_layers_testing::serve();
    let directory = vendetta_layers_testing::tempdir().unwrap();
    let supervision = Supervision::default();
    let server = Server::bind(
        directory.path().join("control/test.sock"),
        directory.path().join("no-tmux"),
        supervision.clone(),
    )
    .unwrap();
    let pid = std::process::id();
    let start = vendetta_agents::agents::discovery::process_start(pid);
    // A malformed report passes the role check and fails on its own terms.
    let report = |method: &str| {
        let client = Client::connect(server.path(), "tunnel").unwrap();
        format!("{:#}", client.call(method, json!({})).unwrap_err())
    };
    let refused = |error: String| error.contains("only available to the supervised plugin");
    let first = report("expose_report");
    assert!(refused(first.clone()), "{first}");
    // The shipped names alone grant nothing.
    supervision.trust("tailscale", Manifest::default(), pid, start.clone());
    assert!(refused(report("expose_report")));
    assert!(refused(report("proxy_report")));
    let exposes = Manifest {
        exposes: true,
        ..Manifest::default()
    };
    supervision.trust("tunnel", exposes, pid, start.clone());
    assert!(report("expose_report").contains("expose_report takes"));
    assert!(refused(report("proxy_report")));
    assert!(refused(report("share_items_report")));
    let proxies = Manifest {
        proxies: true,
        ..Manifest::default()
    };
    supervision.trust("relay", proxies, pid, start.clone());
    assert!(report("proxy_report").contains("proxy_report takes"));
    // Tools are their own plugin's, never the Claude proxy's.
    assert!(refused(report("share_items_report")));
    assert!(refused(report("expose_report")));
    let tools = Manifest {
        shares_tools: true,
        ..Manifest::default()
    };
    supervision.trust("kit", tools, pid, start);
    assert!(report("share_items_report").contains("share_items_report takes"));
    assert!(report("tools_report").contains("tools_report takes"));
}

/// The plugins that relay the owner answer a permission dialog, as each one's
/// table makes it; no other plugin, whatever its table says.
#[test]
fn a_permission_dialog_is_answered_by_the_owners_own_apps() {
    vendetta_layers_testing::serve();
    let directory = vendetta_layers_testing::tempdir().unwrap();
    let supervision = Supervision::default();
    let server = Server::bind(
        directory.path().join("control/test.sock"),
        directory.path().join("no-tmux"),
        supervision.clone(),
    )
    .unwrap();
    let pid = std::process::id();
    let start = vendetta_agents::agents::discovery::process_start(pid);
    let calls = [
        (
            "answer_agent_approval",
            json!({"id": "none", "approval_id": "a".repeat(32), "allow": true}),
        ),
        (
            "answer_agent_dialog",
            json!({"id": "none", "dialog_id": "d".repeat(32), "option": 0}),
        ),
    ];
    for (name, table, answers) in [
        ("app", "", true),
        ("telegram", "", true),
        ("discord", "", true),
        ("telegram", "command = ['/bin/true']", false),
        ("tailscale", "", false),
        ("mine", "command = ['/bin/true']", false),
        (
            "mine",
            "command = ['/bin/true']\napproves_secrets = true",
            false,
        ),
    ] {
        let plugin: vendetta_plugins::Plugin = toml::from_str(table).unwrap();
        supervision.trust(name, plugin.manifest(name), pid, start.clone());
        let client = Client::connect(server.path(), name).unwrap();
        for (method, params) in &calls {
            match client.call(method, params.clone()) {
                // Past the check: that agent is not there.
                Ok(answer) => assert!(answers && answer["rejected"] == true, "{name}: {answer}"),
                Err(error) => {
                    let error = format!("{error:#}");
                    assert!(!answers && error.contains("owner_only:"), "{name}: {error}");
                }
            }
        }
        supervision.revoke(pid, &start);
    }
}

/// Set in the copy of this test binary the test below runs as the caller.
const SECRETS_CLIENT: &str = "VENDETTA_TEST_SECRETS_CLIENT";
/// The code that copy is refused with.
const SECRETS_REFUSED: &str = "VENDETTA_TEST_SECRETS_REFUSED";

#[test]
fn a_refused_secret_audit_is_answered_and_the_connection_serves_on() {
    vendetta_layers_testing::serve();
    if let Some(path) = vendetta_instance::var_os(SECRETS_CLIENT) {
        let client = Client::connect(Path::new(&path), "test").unwrap().at_once();
        let code = vendetta_instance::var(SECRETS_REFUSED).unwrap();
        // Every method that asks who the owner is, a secret's or not.
        for (method, params) in [
            ("secret_audit", json!({})),
            ("set_managers", json!({"agent": "a", "managers": []})),
            (
                "schedule_sync",
                json!({"method": "schedules_commit", "params": {}}),
            ),
        ] {
            let error = client.call(method, params).unwrap_err();
            assert!(
                !vendetta_protocol_rt::uncertain(&error),
                "answered, not dropped: {error:#}"
            );
            let starts = format!("{error:#}").starts_with(&code);
            assert!(starts || method == "schedule_sync", "{code}: {error:#}");
        }
        // The same connection keeps serving.
        client.call("ui_contributions", json!({})).unwrap();
        return;
    }
    let (_directory, server) = server();
    // Until a worker just started knows its agents, whoever it does not know may be one.
    begin_listing();
    refused(server.path(), "worker_starting");
    listed(start_now());
    vendetta_agents::agents::harness_plugins::await_declared(Instant::now());
    refused(server.path(), "owner_only");
}

/// Runs the test above as a caller of `socket` that is refused with `code`.
fn refused(socket: &Path, code: &str) {
    // The caller is this test again, in a session of its own with no terminal: one at a
    // terminal outside any pane is the owner, as `cargo test` in a terminal of the owner's
    // (or a CI runner's) would be; this server has no host, so none is shown there either.
    // Run by an agent, it runs under that agent. Never whom `secret_audit` serves.
    let mut command = vendetta_instance::command(std::env::current_exe().unwrap());
    command
        .args([
            "--exact",
            "control::server::tests::a_refused_secret_audit_is_answered_and_the_connection_serves_on",
            "--test-threads=1",
        ])
        .env(SECRETS_CLIENT, socket)
        .env(SECRETS_REFUSED, code)
        .stdin(std::process::Stdio::null());
    // SAFETY: setsid only leaves the terminal's session; nothing else runs before exec.
    unsafe {
        use std::os::unix::process::CommandExt;
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "the caller ran: {}",
        String::from_utf8_lossy(&output.stdout)
    );
}

#[test]
fn a_service_whose_enabled_plugin_has_not_served_it_yet_is_starting() {
    let plugins = |toml: &str| -> vendetta_plugins::Plugins { toml::from_str(toml).unwrap() };
    let unknown = || anyhow::anyhow!("service_unknown: no service speech");
    let said = |plugins: Option<&vendetta_plugins::Plugins>| {
        starting_where("speech", unknown(), plugins, |_| true).to_string()
    };
    let enabled = plugins("[speech.transcription]\nprovider = \"x\"\n");
    assert!(said(Some(&enabled)).starts_with("service_starting"));
    // Turned on but not installed: it never starts, so it is unknown.
    assert!(
        starting_where("speech", unknown(), Some(&enabled), |_| false)
            .to_string()
            .starts_with("service_unknown")
    );
    // No speech plugin, or one turned off: it is not set up, and says so at once.
    assert!(said(Some(&plugins(""))).starts_with("service_unknown"));
    assert!(said(Some(&plugins("[speech]\nenabled = false\n"))).starts_with("service_unknown"));
    assert!(said(None).starts_with("service_unknown"));
    // A method its plugin does not serve is no plugin starting.
    let method = starting_where(
        "speech",
        anyhow::anyhow!("service_unknown: speech has no method x"),
        Some(&enabled),
        |_| true,
    );
    assert!(method.to_string().starts_with("service_unknown"));
}

/// A notification about `agent`, as the worker adds one.
fn notice(agent: &str, text: &str) -> vendetta_protocol::rpc::plugins::Notification {
    vendetta_protocol::rpc::plugins::Notification {
        agent: agent.into(),
        text: text.into(),
        ..Default::default()
    }
}

#[test]
fn a_launchd_jobs_pid_is_its_own_never_a_nested_sections() {
    let print = "gui/501/dev.example.brave-mcp = {\n\
        \tactive count = 1\n\
        \tpath = /Users/a/Library/LaunchAgents/dev.example.brave-mcp.plist\n\
        \tstate = running\n\
        \tendpoints = {\n\
        \t\tpid = 77\n\
        \t}\n\
        \tpid = 4321\n\
        \timmediate reason = speculative\n\
        }\n";
    assert_eq!(launchd_pid(print), Some(4321));
    // A job that is loaded but not running has no pid.
    let stopped = "gui/501/dev.example.brave-mcp = {\n\tstate = not running\n\tendpoints = {\n\t\tpid = 77\n\t}\n}\n";
    assert_eq!(launchd_pid(stopped), None);
    assert_eq!(launchd_pid("\tpid = 1\n"), None);
}

#[test]
fn a_harness_answer_is_taken_and_watched_between_agent_scans() {
    let key = "vendetta:process:v1/test-resolve-pending";
    let path = PathBuf::from("/tmp/vt-resolve-pending/sessions/a.jsonl");
    LOCATING
        .lock()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .insert(
            key.into(),
            Asked {
                session: "s".into(),
                answer: Some(Some(path.clone())),
                again: false,
            },
        );
    let mut observed = Observed::default();
    observed.transcripts.insert(
        key.into(),
        Transcript {
            session_id: "s".into(),
            provider: "omp".into(),
            path: None,
            // Just looked up: only the answer, no new lookup.
            resolved: Instant::now(),
            state: "running".into(),
            stamp: None,
            looked: None,
        },
    );
    resolve_pending(&mut observed);
    assert_eq!(
        observed.transcripts[key].path.as_deref(),
        Some(path.as_path())
    );
    assert!(observed.watched().contains(path.parent().unwrap()));
    // Taken once: the answer is gone from the harness's queue.
    assert!(
        !LOCATING
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|locating| locating.contains_key(key))
    );
}

#[test]
fn a_held_reply_is_reported_once_when_a_read_gives_it_or_with_a_write_before() {
    let key = "vendetta:process:v1/test-held";
    let changed = [Event::Transcript {
        process_key: key.into(),
    }];
    held_until(key, 1_000);
    assert_eq!(held_events(999), []);
    assert_eq!(held_events(1_000), changed);
    assert_eq!(held_events(2_000), []);

    // The write is reported, and reading it again says what is still held.
    let directory = vendetta_layers_testing::tempdir().unwrap();
    let path = directory.path().join("t.jsonl");
    fs::write(&path, "{}\n").unwrap();
    let mut observed = Observed::default();
    observed.transcripts.insert(
        key.into(),
        Transcript {
            session_id: "s".into(),
            provider: "omp".into(),
            path: Some(path),
            resolved: Instant::now(),
            state: "idle".into(),
            stamp: None,
            looked: None,
        },
    );
    held_until(key, 1_000);
    assert_eq!(transcript_events(&mut observed), changed);
    assert_eq!(held_events(2_000), []);
    // Nothing written: it stays due.
    held_until(key, 1_000);
    assert_eq!(transcript_events(&mut observed), []);
    assert_eq!(held_events(2_000), changed);
}

#[test]
fn a_transcript_is_looked_at_only_once_its_folder_was_written_in() {
    let key = "vendetta:process:v1/test-quiet";
    let directory = vendetta_layers_testing::tempdir().unwrap();
    let path = directory.path().join("t.jsonl");
    fs::write(&path, "{}\n").unwrap();
    let mut observed = Observed::default();
    observed.transcripts.insert(
        key.into(),
        Transcript {
            session_id: "s".into(),
            provider: "omp".into(),
            path: Some(path.clone()),
            resolved: Instant::now(),
            state: "idle".into(),
            stamp: None,
            looked: None,
        },
    );
    let quiet = std::collections::HashSet::from([directory.path().to_path_buf()]);
    observed.quiet = quiet.clone();
    // Never looked at: the folder's quiet says nothing of it.
    assert_eq!(transcript_events(&mut observed).len(), 1);
    fs::write(&path, "{}\n{}\n").unwrap();
    assert_eq!(transcript_events(&mut observed), []);
    observed.quiet.clear();
    assert_eq!(transcript_events(&mut observed).len(), 1);
    // Another conversation's file in the same folder.
    observed.quiet = quiet.clone();
    let next = directory.path().join("next.jsonl");
    fs::write(&next, "{}\n{}\n{}\n").unwrap();
    observed.transcripts.get_mut(key).unwrap().path = Some(next.clone());
    assert_eq!(transcript_events(&mut observed).len(), 1);
    // A link's file is written in a folder nobody watches.
    fs::remove_file(&next).unwrap();
    std::os::unix::fs::symlink(&path, &next).unwrap();
    observed.quiet.clear();
    assert_eq!(transcript_events(&mut observed).len(), 1);
    observed.quiet = quiet.clone();
    fs::write(&path, "{}\n{}\n{}\n{}\n").unwrap();
    observed.moved.clear();
    assert_eq!(transcript_events(&mut observed).len(), 1);
    assert!(observed.moved.is_empty());
    // Written in a folder that tells nothing: the late look has it watched anew.
    let transcript = observed.transcripts.get_mut(key).unwrap();
    transcript.path = Some(path.clone());
    assert_eq!(transcript_events(&mut observed).len(), 0);
    fs::write(&path, "{}\n{}\n{}\n{}\n{}\n").unwrap();
    observed.transcripts.get_mut(key).unwrap().looked = None;
    assert_eq!(transcript_events(&mut observed).len(), 1);
    assert_eq!(observed.moved, quiet);
}

#[test]
fn a_lookup_asked_while_its_harness_looks_looks_again_after_a_miss() {
    use std::sync::atomic::AtomicUsize;
    let key = "vendetta:process:v1/test-locate-again";
    let path = PathBuf::from("/tmp/vt-locate-again/sessions/a.jsonl");
    let looks = Arc::new(AtomicUsize::new(0));
    let (release, held) = std::sync::mpsc::channel::<()>();
    let held = Mutex::new(held);
    let finder = {
        let (looks, path) = (looks.clone(), path.clone());
        move || {
            // The first look began before the file was written.
            if looks.fetch_add(1, Ordering::SeqCst) == 0 {
                held.lock().unwrap().recv().unwrap();
                None
            } else {
                Some(path.clone())
            }
        }
    };
    locate_with(key, "s", finder);
    // The turn starts while the harness still looks: asked again.
    locate_with(key, "s", || panic!("a second look while one runs"));
    release.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut found = None;
    while found.is_none() && Instant::now() < deadline {
        found = located(key, "s");
        thread::yield_now();
    }
    assert_eq!(found, Some(path));
    assert_eq!(looks.load(Ordering::SeqCst), 2);
    // An unread miss is replaced by a new look.
    LOCATING.lock().unwrap().as_mut().unwrap().insert(
        key.into(),
        Asked {
            session: "s".into(),
            answer: Some(None),
            again: false,
        },
    );
    let (done, finished) = std::sync::mpsc::channel();
    locate_with(key, "s", move || {
        done.send(()).unwrap();
        None
    });
    finished.recv_timeout(Duration::from_secs(10)).unwrap();
}

#[test]
fn a_missing_transcript_is_looked_up_again_when_its_turn_starts() {
    let looked = |state: &str, ago: Duration| Transcript {
        session_id: "s".into(),
        provider: "omp".into(),
        path: None,
        resolved: Instant::now() - ago,
        state: state.into(),
        stamp: None,
        looked: None,
    };
    // Idle and just looked up: not again until the slow retry.
    assert!(!resolve_again(&looked("idle", Duration::ZERO), "idle"));
    assert!(resolve_again(&looked("idle", RESOLVE_RETRY), "idle"));
    // The turn that writes it starts: at once, and each second while it runs.
    assert!(resolve_again(&looked("idle", Duration::ZERO), "running"));
    assert!(!resolve_again(
        &looked("running", Duration::ZERO),
        "running"
    ));
    assert!(resolve_again(
        &looked("running", RESOLVE_RUNNING),
        "running"
    ));
}

#[test]
fn the_list_order_event_is_written_before_the_answer_waits_and_only_on_change() {
    let mut hub = Hub::default();
    let outgoing = Arc::new(Outgoing::default());
    let thread = outgoing.start("control-subscriber").unwrap();
    let (left, right) = UnixStream::pair().unwrap();
    let conduit = Conduit::new(&left, &outgoing).unwrap();
    let written = &conduit.written;
    hub.subscribers.insert(
        1,
        Subscriber {
            pid: None,
            topics: [Topic::ListOrder].into(),
            sink: Sink::Conduit(conduit.clone()),
        },
    );
    let list = |key: &str| vendetta_protocol::rpc::teams::ListOrder {
        master: Some(key.to_owned()),
        sections: Vec::new(),
    };
    hub.list_order(list("a"));
    // The same list again tells nobody.
    hub.list_order(list("a"));
    hub.list_order(list("b"));
    written.wait(Duration::from_secs(5));
    assert_eq!(*written.done.lock().unwrap(), 2);
    drop(hub);
    conduit.close();
    outgoing.stop();
    thread.join().unwrap();
    drop((conduit, left));
    let mut reader = BufReader::new(right);
    let mut frames = Vec::new();
    while let Some(frame) = vendetta_protocol::read_frame(&mut reader).unwrap() {
        frames.push(frame);
    }
    assert_eq!(
        frames,
        [1, 2].map(|seq| Frame::Event {
            seq,
            event: Event::ListOrder
        })
    );
}

#[test]
fn list_order_answers_any_client() {
    vendetta_layers_testing::serve();
    let (_directory, server) = server();
    let client = Client::connect(server.path(), "messaging").unwrap();
    client.subscribe(&[Topic::ListOrder]).unwrap();
    assert_eq!(
        client.call("list_order", json!({})).unwrap(),
        json!({"sections": []})
    );
}

#[test]
fn a_call_under_way_is_named_until_it_is_answered() {
    let pid = std::process::id();
    {
        let _call = UnderWay::begin(u64::MAX, "slow_method", pid);
        let named = under_way();
        assert!(
            named
                .iter()
                .any(|call| call.starts_with(&format!("slow_method from pid {pid} ("))),
            "{named:?}"
        );
        // The calls it makes in turn are named under it, innermost last, while they run;
        // the call itself, entered on its way in, is not one of them.
        {
            let _itself = super::Within::enter("slow_method");
            let _outer = super::Within::enter("list_sandboxes");
            let _inner = super::Within::enter("list_agents");
            let named = under_way();
            assert!(
                named.iter().any(|call| call.starts_with("slow_method")
                    && call.ends_with(", in list_sandboxes > list_agents")),
                "{named:?}"
            );
        }
        let named = under_way();
        assert!(
            named
                .iter()
                .any(|call| call.starts_with("slow_method") && !call.contains(", in ")),
            "{named:?}"
        );
    }
    assert!(
        !under_way()
            .iter()
            .any(|call| call.starts_with("slow_method"))
    );
}

#[test]
fn a_stop_waits_on_a_change_under_way_but_not_on_a_read() {
    let pid = std::process::id();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let released = Arc::new(Mutex::new(released));
    // Each call on a connection thread of its own pool, as a stop ends one.
    let call = |connection: u64, method: &'static str| {
        let released = released.clone();
        let pool = park::Pool::new(
            "test-connection",
            Duration::from_secs(10),
            0,
            1,
            Duration::from_millis(20),
            usize::MAX,
            true,
        );
        pool.run(Box::new(move || {
            let _call = UnderWay::begin(connection, method, pid);
            let _ = released.lock().unwrap().recv();
        }));
        pool
    };
    let wait_until = |named: &str| {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !under_way().iter().any(|call| call.starts_with(named)) {
            assert!(std::time::Instant::now() < deadline, "{named} never began");
            thread::yield_now();
        }
    };
    let read = call(u64::MAX - 1, "people_overview");
    wait_until("people_overview");
    // A read alone: the stop does not wait for it.
    end_connections(&read);
    assert!(
        under_way()
            .iter()
            .any(|call| call.starts_with("people_overview"))
    );
    // A change: the stop waits until it is answered.
    let change = call(u64::MAX - 2, "send_message");
    wait_until("send_message");
    let ended = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stopper = {
        let ended = ended.clone();
        thread::spawn(move || {
            end_connections(&change);
            ended.store(true, Ordering::Release);
        })
    };
    assert!(!stopper.is_finished() && !ended.load(Ordering::Acquire));
    release.send(()).unwrap();
    release.send(()).unwrap();
    stopper.join().unwrap();
    assert!(ended.load(Ordering::Acquire));
}

#[test]
fn an_agents_subscriber_lets_that_processs_unsubscribed_connections_share_recent_scans() {
    vendetta_layers_testing::serve();
    let (_directory, server) = server();
    let subscriber = Client::connect(server.path(), "bench-listener").unwrap();
    let lister = Client::connect(server.path(), "bench-lister").unwrap();
    // Without an Agents subscription, neither connection shares yet; subscribing
    // once in this process enables recent-scan reuse on the second connection.
    subscriber.subscribe(&[Topic::Agents]).unwrap();
    assert!(
        server
            .hub
            .lock()
            .unwrap()
            .subscribed_agents(std::process::id())
    );
    lister.call("list_agents", json!({})).unwrap();
    let before = vendetta_protocol_rt::process::opens();
    let agents = lister.call("list_agents", json!({})).unwrap();
    assert!(agents["agents"].is_array());
    assert_eq!(vendetta_protocol_rt::process::opens(), before);
}

/// What a worker answers `method` over its coordinator's link, for one of the
/// owner's own workers or another's.
fn over_the_coordinators_link(
    linked_owner: bool,
    method: &str,
    params: Value,
) -> Result<Value, String> {
    vendetta_layers_testing::serve();
    let directory = vendetta_layers_testing::tempdir().unwrap();
    let no_tmux = directory.path().join("no-tmux");
    let (server_stream, mut client) = UnixStream::pair().unwrap();
    let mut reader = BufReader::new(client.try_clone().unwrap());
    let serving = thread::spawn(move || {
        let _ = serve_as(
            server_stream,
            &no_tmux,
            &Arc::new(Mutex::new(Hub::default())),
            std::process::id(),
            &Supervision::default(),
            &Arc::new(AtomicBool::new(false)),
            true,
        );
    });
    let hello = json!({
        "protocol": vendetta_protocol::PROTOCOL,
        "plugin": "coordinator",
        "owner_caller": linked_owner,
    });
    let mut answered = Err(String::new());
    for (id, method, params) in [(1, "hello", hello), (2, method, params)] {
        let method = method.into();
        vendetta_protocol::write_frame(&mut client, &Frame::Request { id, method, params })
            .unwrap();
        answered = match vendetta_protocol::read_frame(&mut reader).unwrap().unwrap() {
            Frame::Response {
                result: Some(result),
                ..
            } => Ok(result),
            Frame::Response {
                error: Some(error), ..
            } => Err(error),
            other => panic!("unexpected reply: {other:?}"),
        };
        assert!(id == 2 || answered.is_ok(), "{answered:?}");
    }
    drop((client, reader));
    serving.join().unwrap();
    answered
}

#[test]
fn service_call_over_coordinator_link_requires_linked_owner() {
    let call = |linked_owner| {
        let params = json!({"service": "telegram-group", "method": "post", "args": {}});
        over_the_coordinators_link(linked_owner, "service_call", params).unwrap_err()
    };
    let refused = call(false);
    assert!(refused.starts_with("owner_only:"), "{refused}");
    let passed = call(true);
    assert!(
        !passed.starts_with("owner_only:"),
        "linked owner should pass coordinator owner_only check: {passed}"
    );
}

/// Another of the owner's workers shows this one's cards and passes on what
/// the owner decides: nothing else of its secrets crosses, and nothing for a
/// worker that is not the owner's.
#[test]
fn over_the_coordinators_link_secrets_are_only_the_cards_and_their_decisions() {
    let decide = json!({"request": "none", "allow": false, "passed": {}});
    let cards = [
        ("secret_requests", json!({"passed": {}})),
        ("secret_decide", decide),
    ];
    for (method, params) in cards.clone() {
        let refused = over_the_coordinators_link(false, method, params).unwrap_err();
        assert!(refused.starts_with("owner_only:"), "{method}: {refused}");
        // Whoever asks there is said, never taken for the owner.
        let unsaid = json!({"request": "none", "allow": false});
        let refused = over_the_coordinators_link(true, method, unsaid).unwrap_err();
        assert!(refused.contains("says who asks"), "{method}: {refused}");
    }
    let [(requests, none), (decide, gone)] = cards;
    let listed = over_the_coordinators_link(true, requests, none).unwrap();
    assert_eq!(listed, json!({"requests": []}));
    let plain = json!({"request": "none", "allow": true, "value": "typed", "passed": {}});
    let refused = over_the_coordinators_link(true, decide, plain).unwrap_err();
    assert!(refused.contains("crosses sealed"), "{refused}");
    let gone = over_the_coordinators_link(true, decide, gone).unwrap_err();
    assert!(gone.starts_with("secrets_expired"), "{gone}");
    for (method, params) in [
        ("secret_reveal", json!({"references": ["local://a/b"]})),
        ("secret_search", json!({"query": ""})),
        ("secret_status", json!({})),
        ("secret_grants", json!({})),
        ("secret_policy", json!({})),
        ("secret_policy_set", json!({"policy": {}})),
        ("secret_run", json!({"method": "workflows"})),
        ("plugin_secret_read", json!({"reference": "local://a/b"})),
    ] {
        let refused = over_the_coordinators_link(true, method, params).unwrap_err();
        assert!(refused.starts_with("owner_only:"), "{method}: {refused}");
    }
}

#[test]
fn a_client_stopped_or_trickling_inside_a_frame_loses_its_connection_and_thread() {
    use std::io::{Read, Write};
    vendetta_layers_testing::serve();
    let instance = vendetta_instance::Instance::new("stalled frames");
    instance.set_var("VENDETTA_TEST_CONTROL_STALLED_MS", "300");
    let _entered = instance.enter();
    let (_directory, server) = server();
    // Half a frame, then nothing.
    let mut half = UnixStream::connect(server.path()).unwrap();
    half.write_all(br#"{"type":"request","id":1,"#).unwrap();
    // A frame a byte at a time, each well inside a socket timeout's reach,
    // never finished.
    let trickle = UnixStream::connect(server.path()).unwrap();
    let trickling = {
        let mut trickle = trickle.try_clone().unwrap();
        thread::spawn(move || {
            for byte in br#"{"type":"request","id":1,"method":"list_order","params":{}"#.repeat(20)
            {
                if trickle.write_all(&[byte]).is_err() {
                    return;
                }
                // sleep-ok: the trickle is the client under test.
                thread::sleep(Duration::from_millis(50));
            }
        })
    };
    let started = std::time::Instant::now();
    // Both before either is read: macOS refuses it once the other end closed.
    for stream in [&half, &trickle] {
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
    }
    for mut stream in [&half, &trickle] {
        assert_eq!(stream.read(&mut [0; 64]).unwrap_or(0), 0);
    }
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    trickling.join().unwrap();
    // Another client is answered meanwhile and after.
    let client = Client::connect(server.path(), "test").unwrap();
    assert!(client.call("list_order", json!({})).is_ok());
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while server.park.len() > 1 {
        assert!(
            std::time::Instant::now() < deadline,
            "a stalled connection stayed"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

/// This test binary running test `name` alone, its output not captured.
fn this_test(name: &str) -> std::process::Command {
    let mut command = std::process::Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", name, "--test-threads=1", "--nocapture"]);
    command
}

/// Runs test `name` again in a process of its own, with `marker` set, and
/// asserts it passed: there no other test serves the harnesses in process,
/// so the worker discovers terminals as it does running.
fn alone(name: &str, marker: &str) {
    let output = finished_within(
        this_test(name)
            .env(marker, "1")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap(),
        std::time::Duration::from_secs(90),
    );
    let (stdout, stderr) = (
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{stdout}{stderr}"
    );
}

/// What `child` printed once it ended, killed and failing the test if it
/// has not ended within `limit`.
fn finished_within(child: std::process::Child, limit: std::time::Duration) -> std::process::Output {
    let pid = child.id();
    let (done, output) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = done.send(child.wait_with_output());
    });
    match output.recv_timeout(limit) {
        Ok(output) => output.unwrap(),
        Err(_) => {
            // SAFETY: kill only signals the child this test started, still unreaped.
            unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
            panic!("process {pid} did not end within {limit:?}");
        }
    }
}

/// A worker's instance with its folders in `directory`, whose terminal
/// discovery finds only terminals started there.
fn discovering_instance(directory: &Path, name: &str) -> Arc<vendetta_instance::Instance> {
    use std::os::unix::fs::DirBuilderExt;
    assert!(!vendetta_base::harnesses::in_process());
    let instance = vendetta_instance::Instance::new(name);
    for (variable, folder) in [
        ("XDG_STATE_HOME", "state"),
        ("XDG_CONFIG_HOME", "config"),
        ("XDG_RUNTIME_DIR", "run"),
    ] {
        let folder = directory.join(folder);
        fs::DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(&folder)
            .unwrap();
        instance.set_var(variable, folder);
    }
    instance
}

/// What a [`fake_terminal`] lists: one pane, whose process is the first,
/// in a window a client shows when the second is true; none while `None`.
type Listed = Arc<Mutex<Option<(u32, bool)>>>;

/// A terminal plugin of `kind`, in the calling thread's instance, naming
/// `server_key` as its server's and listing what `listed` holds as it is asked.
fn fake_terminal(kind: &str, server_key: String, listed: Listed) {
    use std::io::{BufRead, Write};
    use std::os::unix::fs::DirBuilderExt;
    let socket = vendetta_terminal::rpc::shared_socket(kind).unwrap();
    fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(socket.parent().unwrap())
        .unwrap();
    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    let kind = kind.to_owned();
    // A client whose process is this test's, which runs under no agent of this worker's.
    let viewer = std::process::id();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (kind, server_key, listed) = (kind.clone(), server_key.clone(), listed.clone());
            std::thread::spawn(move || {
                let mut writer = stream.try_clone().unwrap();
                for line in std::io::BufReader::new(stream).lines() {
                    let Ok(line) = line else { return };
                    let request: Value = serde_json::from_str(&line).unwrap();
                    let now = *listed.lock().unwrap();
                    let pane = |pid: u32, shown: bool| {
                        json!({
                            "server": server_key, "session": "$1", "session_name": "late",
                            "managed_project": null, "attached": shown, "activity": 0,
                            "window": "@2", "window_index": 2, "window_name": "late",
                            "window_active": shown, "id": "%3", "index": 0, "active": true,
                            "pid": pid, "command": "caller", "title": "", "cwd": "/",
                            "dead": false,
                        })
                    };
                    let answer = match request["method"].as_str() {
                        Some("hello") => json!({"ok": {"kind": kind, "persistent": false}}),
                        Some("server_key") => json!({"ok": server_key}),
                        Some("panes") => {
                            json!({"ok": now.map(|(pid, shown)| vec![pane(pid, shown)]).unwrap_or_default()})
                        }
                        Some("viewports") => match now {
                            Some((_, true)) => json!({"ok": [{
                                "id": "/dev/pts/fake", "pid": viewer, "pane": "%3",
                                "session": "$1", "session_name": "late", "window": "@2",
                                "activity": 0, "width": 80, "height": 24, "terminal": kind,
                                "pane_tty": "",
                            }]}),
                            _ => json!({"ok": []}),
                        },
                        _ => json!({"error": "not in this terminal"}),
                    };
                    let mut text = serde_json::to_vec(&answer).unwrap();
                    text.push(b'\n');
                    if writer.write_all(&text).is_err() {
                        return;
                    }
                }
            });
        }
    });
}

/// Set in the process [`an_owner_call_from_a_pane_no_one_shows_is_refused_once_its_terminal_starts`]
/// runs again as the worker, discovering terminals as a worker does.
const LATE_TERMINAL_WORKER: &str = "VENDETTA_TEST_LATE_TERMINAL_WORKER";
/// Set in its caller: the control socket to call.
const LATE_TERMINAL_CALLER: &str = "VENDETTA_TEST_LATE_TERMINAL_CALLER";

#[test]
fn an_owner_call_from_a_pane_no_one_shows_is_refused_once_its_terminal_starts() {
    use std::io::Write;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    const NAME: &str = "control::server::tests::an_owner_call_from_a_pane_no_one_shows_is_refused_once_its_terminal_starts";
    if let Some(path) = std::env::var_os(LATE_TERMINAL_CALLER) {
        // The caller: in a pane of the late terminal, it calls once told to.
        let mut go = String::new();
        std::io::stdin().read_line(&mut go).unwrap();
        let client = Client::connect(Path::new(&path), "late-terminal-caller").unwrap();
        let answer = client.call(
            "trust_project",
            json!({"project_id": "local:host:0000000000000000", "trusted": false}),
        );
        println!(
            "ANSWER {}",
            match answer {
                Ok(value) => format!("granted {value}"),
                Err(error) => format!("{error:#}"),
            }
        );
        return;
    }
    if std::env::var_os(LATE_TERMINAL_WORKER).is_none() {
        alone(NAME, LATE_TERMINAL_WORKER);
        return;
    }
    let directory = vendetta_layers_testing::tempdir().unwrap();
    let instance = discovering_instance(directory.path(), "late terminal");
    // The discovery that finds no terminal stands for the whole test, however
    // slowly the caller reaches its call.
    instance.set_var("VENDETTA_TEST_TERMINAL_DISCOVERY_MS", "600000");
    let _entered = instance.enter();
    let (server_directory, server) = server();

    // The caller, in a terminal of its own, waits to be told to call.
    let (mut main, mut side) = (-1, -1);
    // SAFETY: openpty writes the two descriptors it opens, which are owned here at once.
    let opened = unsafe {
        libc::openpty(
            &mut main,
            &mut side,
            // Mutable pointers: Linux takes const ones for the terminal's
            // settings and size, macOS mutable ones.
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    assert_eq!(opened, 0, "{}", std::io::Error::last_os_error());
    // SAFETY: both were just opened, and nothing else owns them.
    let (_main, side) = unsafe { (OwnedFd::from_raw_fd(main), OwnedFd::from_raw_fd(side)) };
    let side_fd = side.as_raw_fd();
    let mut command = this_test(NAME);
    command.env(LATE_TERMINAL_CALLER, server.path());
    command
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    // SAFETY: setsid and the ioctl only make the pty this session's terminal;
    // nothing else runs before exec.
    unsafe {
        use std::os::unix::process::CommandExt;
        command.pre_exec(move || {
            if libc::setsid() < 0 || libc::ioctl(side_fd, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut caller = command.spawn().unwrap();
    drop(side);

    // The worker's connections share one terminal inventory, which finds no
    // terminal yet.
    let early =
        vendetta_agents::terminals::terminal::open(Some(server_directory.path().join("no-tmux")))
            .unwrap();
    assert!(early.panes().unwrap().is_empty());

    // Now a terminal starts with the caller's pane in a window no client shows.
    fake_terminal(
        "fake",
        "fake:1".to_owned(),
        Arc::new(Mutex::new(Some((caller.id(), false)))),
    );

    caller.stdin.take().unwrap().write_all(b"go\n").unwrap();
    let output = finished_within(caller, std::time::Duration::from_secs(60));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let answer = stdout
        .lines()
        .find_map(|line| line.split_once("ANSWER ").map(|(_, answer)| answer))
        .unwrap_or_else(|| panic!("{stdout}{}", String::from_utf8_lossy(&output.stderr)));
    assert!(
        answer.contains("owner_only") && answer.contains("a pane no client of yours shows"),
        "{answer}"
    );
    drop(early);
}

/// A test's own tmux server, at its socket as given, from the folder
/// relative paths start in; killed when dropped.
struct TmuxServer(PathBuf, PathBuf);

impl TmuxServer {
    fn run(&self, args: &[&str]) {
        let status = std::process::Command::new("tmux")
            .current_dir(&self.1)
            .arg("-S")
            .arg(&self.0)
            .args(args)
            .env_remove("TMUX")
            .status()
            .unwrap();
        assert!(status.success(), "tmux {args:?}");
    }
}

impl Drop for TmuxServer {
    fn drop(&mut self) {
        let _ = std::process::Command::new("tmux")
            .current_dir(&self.1)
            .arg("-S")
            .arg(&self.0)
            .arg("kill-server")
            .status();
    }
}

/// Set in the process [`an_owner_call_from_a_tmux_pane_is_judged_by_its_configured_plugin`]
/// runs again as the worker.
const TMUX_PANE_WORKER: &str = "VENDETTA_TEST_TMUX_PANE_WORKER";
/// Set in its caller: the control socket to call.
const TMUX_PANE_CALLER: &str = "VENDETTA_TEST_TMUX_PANE_CALLER";
/// Set in its caller: where it is told which connection calls next, and
/// reports each answer, one a line.
const TMUX_PANE_REPORT: &str = "VENDETTA_TEST_TMUX_PANE_REPORT";

#[test]
fn an_owner_call_from_a_tmux_pane_is_judged_by_its_configured_plugin() {
    use std::io::{BufRead, Write};
    use std::os::unix::net::UnixListener;
    use std::sync::mpsc;
    const NAME: &str =
        "control::server::tests::an_owner_call_from_a_tmux_pane_is_judged_by_its_configured_plugin";
    const WAIT: std::time::Duration = std::time::Duration::from_secs(30);
    if let Some(path) = std::env::var_os(TMUX_PANE_CALLER) {
        // The caller, in a detached tmux window: told a connection's name, it
        // calls on that connection and reports the answer.
        let report = UnixStream::connect(std::env::var_os(TMUX_PANE_REPORT).unwrap()).unwrap();
        let mut connections = HashMap::new();
        for name in BufReader::new(report.try_clone().unwrap())
            .lines()
            .map_while(Result::ok)
        {
            let client = connections
                .entry(name)
                .or_insert_with(|| Client::connect(Path::new(&path), "tmux-pane-caller").unwrap());
            let answer = match client.call(
                "trust_project",
                json!({"project_id": "local:host:0000000000000000", "trusted": false}),
            ) {
                Ok(value) => format!("granted {value}"),
                Err(error) => format!("{error:#}").replace('\n', " "),
            };
            writeln!(&report, "{} {answer}", std::process::id()).unwrap();
        }
        return;
    }
    if std::env::var_os(TMUX_PANE_WORKER).is_none() {
        alone(NAME, TMUX_PANE_WORKER);
        return;
    }
    let directory = vendetta_layers_testing::tempdir().unwrap();
    let instance = discovering_instance(directory.path(), "tmux pane");
    let _entered = instance.enter();
    // The configured tmux server runs; no terminal plugin serves it yet.
    let tmux_socket = directory.path().join("tmux.sock");
    let server = Server::bind(
        directory.path().join("control/test.sock"),
        tmux_socket.clone(),
        Supervision::default(),
    )
    .unwrap();
    // Started with a relative socket path, as the kernel then records it.
    let tmux = TmuxServer("tmux.sock".into(), directory.path().to_owned());
    tmux.run(&[
        "-f",
        "/dev/null",
        "new-session",
        "-d",
        "-s",
        "home",
        "-x",
        "80",
        "-y",
        "24",
    ]);

    // A caller in a detached window of `tmux`, reporting on `report`: asked
    // with a connection's name, its pid and the answer to one call on it.
    let caller = |tmux: &TmuxServer, report: &str| {
        let report_path = directory.path().join(report);
        let report = UnixListener::bind(&report_path).unwrap();
        let (streams, stream) = mpsc::channel();
        let (lines, line) = mpsc::channel();
        std::thread::spawn(move || {
            let Ok((connection, _)) = report.accept() else {
                return;
            };
            let _ = streams.send(connection.try_clone().unwrap());
            for answer in BufReader::new(connection).lines().map_while(Result::ok) {
                let _ = lines.send(answer);
            }
        });
        let command = format!(
            "env {TMUX_PANE_CALLER}={} {TMUX_PANE_REPORT}={} {} --exact {NAME} --test-threads=1 --nocapture",
            server.path().display(),
            report_path.display(),
            std::env::current_exe().unwrap().display(),
        );
        tmux.run(&["new-window", "-d", "-t", "home:", &command]);
        let told: UnixStream = stream.recv_timeout(WAIT).expect("the caller connected");
        move |connection: &str| -> (u32, String) {
            writeln!(&told, "{connection}").unwrap();
            let answer: String = line.recv_timeout(WAIT).expect("the caller answered");
            let (caller, answer) = answer.split_once(' ').unwrap();
            (caller.parse().unwrap(), answer.to_owned())
        }
    };
    let ask = caller(&tmux, "report.sock");

    // With no terminal-tmux configured, the pane is judged by its holder, the
    // tmux server, which no agent runs.
    let (pid, answer) = ask("unconfigured");
    assert!(answer.starts_with("granted "), "{answer}");

    // Configured, its plugin not running: refused until it answers.
    vendetta_agents::agents::terminal::configure_plugins(&vendetta_plugins::Plugins::from([(
        "terminal-tmux".to_owned(),
        serde_json::from_value(json!({})).unwrap(),
    )]));
    let (_, answer) = ask("configured");
    assert!(
        answer.contains("owner_only") && answer.contains("tmux plugin is not answering"),
        "{answer}"
    );

    // Its plugin answers, listing no pane the caller's terminal matches.
    let listed: Listed = Arc::default();
    fake_terminal(
        vendetta_terminal::TMUX,
        format!("{},1,1", tmux_socket.display()),
        listed.clone(),
    );
    let (_, answer) = ask("configured");
    assert!(
        answer.contains("owner_only")
            && answer.contains("matches none of the panes Vendetta's tmux plugin lists"),
        "{answer}"
    );

    // It lists the caller's pane in a window a client shows: the same
    // connection's next call is the owner's.
    *listed.lock().unwrap() = Some((pid, true));
    let (_, answer) = ask("configured");
    assert!(answer.starts_with("granted "), "{answer}");

    // The configured socket's file removed while its server runs on: its
    // plugin lists nothing, and a new connection's caller is refused.
    *listed.lock().unwrap() = None;
    let moved = directory.path().join("tmux.sock.moved");
    fs::rename(&tmux_socket, &moved).unwrap();
    let (_, answer) = ask("socketless");
    // A tmux server on another socket meanwhile is not the configured one:
    // its pane is judged by its holder, as before. A Mac does not say which
    // path a server listens on, so there any may be the configured one.
    let other = TmuxServer("other.sock".into(), directory.path().to_owned());
    other.run(&[
        "-f",
        "/dev/null",
        "new-session",
        "-d",
        "-s",
        "home",
        "-x",
        "80",
        "-y",
        "24",
    ]);
    let (_, elsewhere) = caller(&other, "other-report.sock")("elsewhere");
    // Back, so the test's own server is killed at its end.
    fs::rename(&moved, &tmux_socket).unwrap();
    let refused = |answer: &str| {
        answer.contains("owner_only")
            && answer.contains("no tmux server listens on the socket Vendetta is configured for")
    };
    assert!(refused(&answer), "{answer}");
    match cfg!(target_os = "macos") {
        true => assert!(refused(&elsewhere), "{elsewhere}"),
        false => assert!(elsewhere.starts_with("granted "), "{elsewhere}"),
    }
}

/// The coordinator's plugin that reads a `local://` reference on the
/// coordinator asks this worker whether the owner confirmed it, on a channel
/// that names it `relay:NAME` with `secrets` as the coordinator's `worker_call`
/// does: `tools`, and `ntfy`, a relayed plugin whose live connection that
/// channel leaves alone.
#[test]
fn a_coordinator_plugin_asks_whether_its_reference_is_confirmed() {
    vendetta_layers_testing::serve();
    let directory = vendetta_layers_testing::tempdir().unwrap();
    let no_tmux = directory.path().join("no-tmux");
    let supervision = Supervision::default();
    let hub = Arc::new(Mutex::new(Hub::default()));
    let stop = Arc::new(AtomicBool::new(false));
    let reference = "local://Agents/brave key";
    let ask = |plugin: &str| -> Value {
        let (server_stream, mut client_stream) = UnixStream::pair().unwrap();
        let mut reader = BufReader::new(client_stream.try_clone().unwrap());
        let (no_tmux, hub, supervision, stop) = (
            no_tmux.clone(),
            hub.clone(),
            supervision.clone(),
            stop.clone(),
        );
        let handle = thread::spawn(move || {
            let _ = serve_as(
                server_stream,
                &no_tmux,
                &hub,
                std::process::id(),
                &supervision,
                &stop,
                true,
            );
        });
        let mut call = |id: u64, method: &str, params: Value| {
            vendetta_protocol::write_frame(
                &mut client_stream,
                &Frame::Request {
                    id,
                    method: method.into(),
                    params,
                },
            )
            .unwrap();
            match vendetta_protocol::read_frame(&mut reader).unwrap().unwrap() {
                Frame::Response {
                    error: None,
                    result,
                    ..
                } => result.unwrap_or_default(),
                other => panic!("{method}: {other:?}"),
            }
        };
        call(
            0,
            "hello",
            json!({
                "plugin": format!("relay:{plugin}"),
                "protocol": vendetta_protocol::PROTOCOL,
                "secrets": true,
                "references": [{"plugin": "coordinator-tools", "path": ["references", "mcp:brave"],
                    "reference": reference, "command": [], "new": false},
                    {"plugin": "coordinator-ntfy", "path": ["token"],
                    "reference": reference, "command": [], "new": false}],
            }),
        );
        let answer = call(
            1,
            vendetta_protocol::secrets::SECRET_CONFIRMED,
            json!({"reference": reference}),
        );
        client_stream.shutdown(std::net::Shutdown::Both).unwrap();
        handle.join().unwrap();
        answer
    };
    assert_eq!(ask("tools")["confirmed"], false);
    assert_eq!(ask("ntfy")["confirmed"], false);
    let owner = |method: &str, params: Value| {
        vendetta_secrets::methods::serve(
            vendetta_people::secrets::worker(),
            method,
            params,
            Ok(vendetta_secrets::Who::Owner),
            &AtomicBool::new(false),
        )
        .unwrap()
    };
    let pending = owner("secret_policy", json!({}))["config_pending"].clone();
    assert!(pending["hash"].is_string(), "{pending}");
    owner("secret_policy_confirm", json!({"hash": pending["hash"]}));
    assert_eq!(ask("tools")["confirmed"], true);
    assert_eq!(ask("ntfy")["confirmed"], true);
}

/// What the coordinator passes on runs as the owner's here, so this worker
/// asks who is behind it: no secret is any other worker's to ask for, and
/// its cards and what names it by `at` are the owner's workers' alone.
#[test]
fn over_the_coordinators_link_no_secret_is_served_and_hosts_only_to_the_owners_workers() {
    use crate::control::methods::Control;
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let host =
        vendetta_agents::terminals::terminal::open(Some(dir.path().join("no-tmux"))).unwrap();
    let link = |linked_owner: bool| {
        Control::new(host.clone())
            .owner(vendetta_agents::agents::owner::Owner::Always)
            .coordinator_link(true)
            .linked_owner(linked_owner)
    };
    let refused = |control: &Control, method: &str| {
        super::auth::refuse_linked(control, method)
            .is_err_and(|error| format!("{error:#}").starts_with("owner_only: "))
    };
    for method in ["secret_reveal", "secret_policy", "secret_search"] {
        assert!(refused(&link(false), method), "{method}");
        assert!(refused(&link(true), method), "{method}");
    }
    let at_a_worker = vendetta_protocol::reach::at_a_worker();
    for method in at_a_worker.chain(["secret_decide", "secret_requests"]) {
        assert!(refused(&link(false), method), "{method}");
        assert!(!refused(&link(true), method), "{method}");
    }
    // Any other call, and one of this worker's own, is decided where it is served.
    assert!(!refused(&link(false), "list_agents"));
    let own = Control::new(host.clone());
    assert!(!refused(&own, "secret_reveal") && !refused(&own, "host_list"));
}

/// The log of a full disk is closed, and may hold a message sent before: neither a later try of it
/// nor the question how it stands is told that there is none.
#[test]
fn a_message_that_a_full_disk_hides_is_neither_refused_nor_unknown() {
    use vendetta_agents::agents::message_log::inbox;
    vendetta_layers_testing::serve();
    inbox::closed(&inbox::Error::DiskFull);
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let host =
        vendetta_agents::terminals::terminal::open(Some(dir.path().join("no-tmux"))).unwrap();
    let mut owner = crate::control::methods::Control::new(host)
        .owner(vendetta_agents::agents::owner::Owner::Always);
    let again = json!({"id": "gone", "text": "words", "request": "device-1"});
    let error = owner.call("send_message", again).unwrap_err();
    assert_eq!(error.to_string(), "the disk is full");
    let args = serde_json::from_value(json!({"prompts": ["device-1"]})).unwrap();
    let stands = hub::prompts(&Mutex::new(Hub::default()), &args);
    assert_eq!(stands.unanswered, ["device-1"]);
    assert!(stands.disk_full);
    let args = serde_json::from_value(json!({"conversation_key": "c1"})).unwrap();
    let all = hub::prompts(&Mutex::new(Hub::default()), &args);
    assert_eq!(all.unanswered, ["c1"]);
    // Nor in the moment before a worker just started opens its log.
    vendetta_agents::agents::message_log::begin();
    let all = hub::prompts(&Mutex::new(Hub::default()), &args);
    assert_eq!(all.unanswered, ["c1"]);
}

/// Cancelled too late, a message that may have arrived is not told as one that never came: that one
/// is not taken any more, though its send is still on its way. By its request it is found whatever its conversation is named by now.
#[test]
fn a_message_that_may_have_arrived_is_not_unknown_when_it_is_cancelled() {
    use vendetta_agents::agents::message_log::{self, inbox};
    vendetta_layers_testing::serve();
    let dir = vendetta_layers_testing::tempdir().unwrap();
    let instance = vendetta_instance::Instance::new("cancel-uncertain");
    instance.set_var("XDG_STATE_HOME", dir.path().join("state"));
    instance.set_var("VENDETTA_TEST_LOG_ROOM", "none");
    let _entered = instance.enter();
    let limit = "VENDETTA_TEST_MESSAGE_LOG_GIVEN_UP_MS";
    let stands = || {
        let args = json!({"prompts": ["waits", "sent"], "conversation_key": "another"});
        let args = serde_json::from_value(args).unwrap();
        hub::prompts(&Mutex::new(Hub::default()), &args)
    };
    // Its log may open in a moment; one that never does is not asked for ever.
    message_log::begin();
    assert_eq!(stands().unanswered, ["waits", "sent"]);
    assert!(!stands().disk_full);
    instance.set_var(limit, "0");
    assert!(stands().unanswered.is_empty());
    instance.remove_var(limit);
    message_log::start().unwrap();
    let pid = std::process::id();
    let start = vendetta_agents::agents::discovery::process_start(pid);
    let agent = vendetta_agents::agents::prompts::session_agent("claude", pid, "session").unwrap();
    vendetta_agents::agents::prompts::install(Default::default());
    let kept = inbox::Kept {
        origin: vendetta_agents::agents::prompts::Origin::owner(),
        owners: true,
        command: false,
        naming: Default::default(),
        schedule: Default::default(),
        to: None,
        given_ms: None,
        about: Vec::new(),
        starts_by: None,
        starts: None,
        cancelled: false,
        files: Vec::new(),
        recordings: Vec::new(),
        after_turn: None,
        group: None,
    };
    let chat = (agent.provider.to_string(), agent.session_id.clone());
    let sent = inbox::accept(&chat, "sent", "words", &kept).unwrap();
    inbox::accept(&chat, "waits", "words", &kept).unwrap();
    let key = sent.conversation_key();
    let mut send = message_log::Sending::kept(sent, false);
    send.give(&agent, &start, "").unwrap();
    drop(send);
    let sent = inbox::find("sent").unwrap().unwrap();
    assert!(sent.settle(inbox::State::MayHaveArrived, None).unwrap());
    let host =
        vendetta_agents::terminals::terminal::open(Some(dir.path().join("no-tmux"))).unwrap();
    let mut owner = crate::control::methods::Control::new(host)
        .owner(vendetta_agents::agents::owner::Owner::Always);
    let stands = stands();
    assert_eq!(stands.prompts.len(), 1);
    assert_eq!(stands.prompts[0].conversation_key, key);
    for (prompt, reason) in [
        ("sent", json!("uncertain")),
        ("late", json!("never")),
        ("waits", Value::Null),
    ] {
        let told = owner
            .call("cancel_prompt", json!({"prompt": prompt}))
            .unwrap();
        assert_eq!(told["reason"], reason, "{prompt}");
        assert_eq!(told["cancelled"], reason.is_null(), "{prompt}");
    }
    // One send of it was past the first look already, and another comes after.
    let late = inbox::accept(&chat, "late", "words", &kept);
    let refused = inbox::Error::Settled(inbox::State::Cancelled).to_string();
    assert_eq!(late.err().map(|error| error.to_string()), Some(refused));
    let late = json!({"id": "gone", "text": "words", "request": "late"});
    assert_eq!(
        owner.call("send_message", late).unwrap()["delivery"],
        "cancelled"
    );
    assert!(inbox::find("late").unwrap().is_none());
    inbox::accept(&chat, "another", "words", &kept).unwrap();
}
