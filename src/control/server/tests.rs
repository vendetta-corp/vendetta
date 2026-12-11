use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use vendetta_plugins::Manifest;
use vendetta_protocol::Client;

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
    write("idle", 10);
    let idle = status_stamp(directory.path());
    write("idle", 20);
    assert_eq!(status_stamp(directory.path()), idle);
    write("running", 30);
    assert_ne!(status_stamp(directory.path()), idle);
}

#[test]
fn a_status_stamp_from_the_records_written_matches_a_full_read() {
    let directory = vendetta_layers_testing::tempdir().unwrap();
    let write = |name: &str, state: &str, heartbeat: i64| {
        fs::write(
            directory.path().join(name),
            json!({"provider":"omp","pid":1,"process_start":"1","session_id":"s",
                       "state":state,"detail":"d","updated_ms":5,"heartbeat_ms":heartbeat})
            .to_string(),
        )
        .unwrap();
    };
    let names = |list: &[&str]| list.iter().map(std::ffi::OsString::from).collect();
    write("1.json", "idle", 1);
    write("2.json", "idle", 1);
    fs::write(directory.path().join("projects.json"), "[]").unwrap();
    let idle = status_stamp(directory.path());
    // A heartbeat alone: the same stamp.
    write("1.json", "idle", 2);
    assert_eq!(status_stamp_of(directory.path(), &names(&["1.json"])), idle);
    // A turn starts: what a full read finds.
    write("1.json", "running", 3);
    let running = status_stamp_of(directory.path(), &names(&["1.json"]));
    assert_ne!(running, idle);
    assert_eq!(status_stamp(directory.path()), running);
    // A record removed, and one added.
    fs::remove_file(directory.path().join("2.json")).unwrap();
    write("3.json", "idle", 1);
    let after = status_stamp_of(directory.path(), &names(&["2.json", "3.json"]));
    assert_ne!(after, running);
    assert_eq!(status_stamp(directory.path()), after);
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
    assert!(!vendetta_protocol::uncertain(&error));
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
    let (queue, events) = mpsc::sync_channel(2);
    let overflowed = Arc::new(AtomicBool::new(false));
    hub.subscribers.insert(
        1,
        Subscriber {
            topics: [Topic::History, Topic::Resync].into(),
            queue,
            overflowed: overflowed.clone(),
        },
    );
    hub.publish(&Event::Agents);
    hub.publish(&Event::History);
    hub.publish(&Event::History);
    assert!(!overflowed.load(Ordering::Acquire));
    hub.publish(&Event::History);
    assert!(overflowed.load(Ordering::Acquire));
    let (left, right) = UnixStream::pair().unwrap();
    let writer = Arc::new(Mutex::new(left));
    drop(hub);
    write_events(&events, &writer, &overflowed);
    drop(writer);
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
fn lifecycle_events_tell_of_this_sandboxes_agents_starting_and_exiting() {
    let mut hub = Hub::default();
    let (queue, events) = mpsc::sync_channel(16);
    hub.subscribers.insert(
        1,
        Subscriber {
            topics: [Topic::AgentLifecycle].into(),
            queue,
            overflowed: Arc::new(AtomicBool::new(false)),
        },
    );
    let boot = vendetta_protocol::process::boot_id();
    let entry = |pid: u32, start: &str, pane: &str| {
        json!({"process_key": vendetta_protocol::process_key(boot, "codex", pid, start),
            "conversation_key": format!("c{pid}"), "cwd": "/work", "project": "work",
            "pane": pane, "server_key": "tmux-1"})
    };
    let own = std::process::id();
    let start = vendetta_protocol::process::process_start(own);
    let mut child = vendetta_instance::command("sleep")
        .arg("30")
        .spawn()
        .unwrap();
    let child_start = vendetta_protocol::process::process_start(child.id());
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
        assert!(!vendetta_protocol::uncertain(&error), "{bad}");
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
        assert!(!vendetta_protocol::uncertain(&error), "{bad}");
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
    let writer: Writer = Arc::new(Mutex::new(left));
    let huge = json!({"data": "a".repeat(vendetta_protocol::MAX_FRAME)});
    respond(&writer, 7, Ok(huge)).unwrap();
    respond(&writer, 8, Ok(json!({"small": true}))).unwrap();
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
        assert!(!vendetta_protocol::uncertain(&error));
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

/// Set in the copy of this test binary the test below runs as the caller.
const SECRETS_CLIENT: &str = "VENDETTA_TEST_SECRETS_CLIENT";

#[test]
fn a_refused_read_of_the_secrets_page_is_answered_and_the_connection_serves_on() {
    vendetta_layers_testing::serve();
    if let Some(path) = vendetta_instance::var_os(SECRETS_CLIENT) {
        let client = Client::connect(Path::new(&path), "test").unwrap();
        let error = client
            .call("ui_page", json!({"plugin": "vendetta", "page": "secrets"}))
            .unwrap_err();
        assert!(
            !vendetta_protocol::uncertain(&error),
            "answered, not dropped: {error:#}"
        );
        assert!(format!("{error:#}").contains("owner_only"), "{error:#}");
        // The same connection keeps serving.
        client.call("ui_contributions", json!({})).unwrap();
        return;
    }
    let (_directory, server) = server();
    // The caller is this test again, in a session of its own with no terminal: one at a
    // terminal outside any pane is the owner, as `cargo test` in a terminal of the owner's
    // (or a CI runner's) would be; this server has no host, so none is shown there either.
    // Run by an agent, it runs under that agent. Never whom `secret_audit` serves.
    let mut command = vendetta_instance::command(std::env::current_exe().unwrap());
    command
        .args([
            "--exact",
            "control::server::tests::a_refused_read_of_the_secrets_page_is_answered_and_the_connection_serves_on",
            "--test-threads=1",
        ])
        .env(SECRETS_CLIENT, server.path())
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
