//! A new agent's chat: opened at once on Create, its start's phases, its
//! first message, Retry, deleting it while it starts, and refusals that open
//! no chat (docs/app-protocol.md, A new agent's start).
use super::*;
use std::sync::Condvar;
use std::sync::atomic::AtomicUsize;

/// A launch the fake worker holds until the test opens it, so what the test
/// checks while it launches never races the clock.
#[derive(Clone, Default)]
struct Gate(Arc<(Mutex<bool>, Condvar)>);

impl Gate {
    fn open(&self) {
        *self.0.0.lock().unwrap() = true;
        self.0.1.notify_all();
    }

    /// Until opened, or [`PATIENCE`] has passed.
    fn pass(&self) {
        let deadline = Instant::now() + PATIENCE;
        let mut open = self.0.0.lock().unwrap();
        while !*open && Instant::now() < deadline {
            open = self.0.1.wait_timeout(open, PATIENCE).unwrap().0;
        }
    }
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(20));
    }
}

fn start(fixture: &Fixture, topic: &str) -> Option<Value> {
    let state = fixture.hub.lock();
    state.start_of(topic).map(|start| json!(start.wire()))
}

fn first(fixture: &Fixture, topic: &str) -> wire::Message {
    let state = fixture.hub.lock();
    state.messages[&Some(topic.to_owned())]
        .iter()
        .find(|message| message.from == wire::Sender::Owner)
        .cloned()
        .unwrap()
}

/// The router's report of `topic` bound to `conversation`.
fn bound(topic: &str, conversation: &str) -> crate::app::BoundChat {
    crate::app::BoundChat {
        topic: topic.into(),
        conversation_key: conversation.into(),
        ..Default::default()
    }
}

fn methods(calls: &Arc<Mutex<Vec<(String, Value)>>>) -> Vec<String> {
    calls
        .lock()
        .unwrap()
        .iter()
        .map(|(m, _)| m.clone())
        .collect()
}

/// An agent as listed, carrying the id of `chat`.
fn agent(process: &str, conversation: &str, chat: Option<&str>) -> crate::router::Agent {
    serde_json::from_value(
        json!({"id":"live","provider":"omp","conversation_key":conversation,
        "process_key":process,"session_id":"s","project":"p","title":"New","state":"idle",
        "server_key":"server","tmux_session_id":"$1","window":"@1","pane":"%9","chat":chat}),
    )
    .unwrap()
}

/// A chat whose launch's receipt names `process`, in `pane`.
fn open_started(fixture: &Fixture, process: &str, pane: &str) -> String {
    fixture
        .hub
        .lock()
        .open_chat(
            "p",
            None,
            "Claude",
            crate::app::StartRecord {
                phase: crate::app_wire::StartPhase::Waiting,
                reason: None,
                since_ms: 0,
                retry: false,
                manager: false,
                step: None,
                steps: Vec::new(),
                place: None,
                run: None,
                choices: json!({}),
            },
            crate::app::LaunchRecord {
                provider: "omp".into(),
                process_key: Some(process.into()),
                conversation_key: Some("conv".into()),
                pane: Some(pane.into()),
                server_key: Some("server".into()),
                ..Default::default()
            },
            "c-1".into(),
        )
        .unwrap()
}

/// The id the agent of `topic` carries.
fn carried(fixture: &Fixture, topic: &str) -> String {
    fixture.hub.lock().agent_chat(topic).unwrap()
}

#[test]
fn create_opens_the_chat_at_once_and_the_start_ends_with_the_message_taken() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let delivers = Arc::new(AtomicUsize::new(0));
    let counted = delivers.clone();
    let launch = Gate::default();
    let launching = launch.clone();
    let calls = fake_control(socket_path.clone(), move |method, params| match method {
        "create_agent" if params["check_only"] == true => Some(Ok(json!({"checked":true}))),
        "create_agent" => {
            // A launch that takes a while: Create has answered long before.
            launching.pass();
            Some(Ok(json!({"process_key":"proc-1","provider":"omp",
                "server_key":"server","pane":"%9","target":"p:@1.%9"})))
        }
        "deliver_first" => Some(Ok(match counted.fetch_add(1, Ordering::SeqCst) {
            0 => json!({"outcome":"waiting","reason":"starting"}),
            1 => json!({"outcome":"needs_you","reason":"A dialog in its terminal waits for you."}),
            _ => json!({"outcome":"sent","conversation_key":"conv-1","row":{
                "source":vendetta_protocol::given_source(params["request"].as_str().unwrap()),
                "ts_ms":42}}),
        })),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    seed_harnesses(&fixture);
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"c","action":"create","args":{"cwd":"/tmp",
            "project":"p","provider":"omp","prompt":"Fix the test"}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(reply["ok"], true, "{reply}");
    let created: wire::CreatedAgent = serde_json::from_value(reply["value"].clone()).unwrap();
    let topic = created.topic;
    // The chat is there at once, launching, while the launch still runs.
    let meta = fixture.hub.lock().topic(&topic).cloned().unwrap();
    let opened = fixture.hub.lock().wire_topic(&meta);
    assert_eq!(opened.title, "OMP");
    assert_eq!(opened.state, wire::TopicState::Starting);
    assert_eq!(
        opened.start.as_ref().map(|start| start.phase),
        Some(crate::app_wire::StartPhase::Launching)
    );
    // Listed before the launch answered: its id alone says whose it is.
    let chat = carried(&fixture, &topic);
    let opened = |agent: &crate::router::Agent| fixture.hub.lock().opened_for(agent);
    assert_eq!(
        opened(&agent("proc-1", "proc-1", Some(&chat))),
        crate::Opened::Bind(crate::Destination {
            channel: crate::app::CHANNEL.into(),
            thread: Some(topic.clone()),
            group: meta.group.clone(),
        })
    );
    // Another, in the same project and pane, waits for nothing.
    assert_eq!(opened(&agent("other", "other", None)), crate::Opened::None);
    launch.open();
    wait_until("the receipt", || {
        let state = fixture.hub.lock();
        state
            .launch_of(&topic)
            .is_some_and(|it| it.process_key.is_some())
    });
    // One that can't say the chat's id is known by the process of the receipt; what it
    // started carries the id, and is not it.
    let place = crate::Destination {
        channel: crate::app::CHANNEL.into(),
        thread: Some(topic.clone()),
        group: meta.group.clone(),
    };
    assert_eq!(
        opened(&agent("proc-1", "conv-1", None)),
        crate::Opened::Bind(place.clone())
    );
    let mut child = agent("child", "child", Some(&chat));
    child.pane = "%10".into();
    assert_eq!(
        opened(&child),
        crate::Opened::BindAfter {
            destination: place.clone(),
            started: "proc-1".into()
        }
    );
    // Where a script runs the harness, the receipt names the script: the agent
    // is its child, in the pane the launch made.
    child.pane = "%9".into();
    assert_eq!(opened(&child), crate::Opened::Bind(place));
    wait_until("the first message", || {
        fixture
            .hub
            .lock()
            .messages
            .get(&Some(topic.clone()))
            .is_some_and(|list| list.iter().any(|m| m.from == wire::Sender::Owner))
    });
    wait_until("the start's end", || start(&fixture, &topic).is_none());
    let message = first(&fixture, &topic);
    assert_eq!(message.text, "Fix the test");
    assert_eq!(message.outcome, Some(wire::Outcome::Accepted));
    assert_eq!(message.receipt, Some(wire::Receipt::Read));
    let calls = calls.lock().unwrap().clone();
    let launched = calls
        .iter()
        .find(|(m, p)| m == "create_agent" && p["defer_prompt"] == true)
        .unwrap();
    assert_eq!(launched.1["prompt"], "Fix the test");
    assert_eq!(launched.1["chat"], chat.as_str());
    let delivered: Vec<&Value> = calls
        .iter()
        .filter(|(m, _)| m == "deliver_first")
        .map(|(_, p)| p)
        .collect();
    assert_eq!(delivered.len(), 3);
    assert_eq!(delivered[0]["agent"], "proc-1");
    assert_eq!(delivered[0]["pane"], "%9");
    assert_eq!(delivered[2]["prompt"], "Fix the test");
    // However often it is tried, it is one message of the log.
    assert_eq!(delivered[0]["request"], delivered[2]["request"]);
    let request = delivered[2]["request"].as_str().unwrap();
    assert_eq!(message.sources, [vendetta_protocol::given_source(request)]);
    assert_eq!(message.said, [42]);
    // Bound by the router: the launch has done its work.
    fixture
        .hub
        .lock()
        .launches_bound(&[bound(&topic, "conv-1")]);
    assert!(fixture.hub.lock().launch_of(&topic).is_none());
}

#[test]
fn a_failed_start_shows_why_and_retry_starts_it_again_in_the_same_chat() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let launches = Arc::new(AtomicUsize::new(0));
    let counted = launches.clone();
    let calls = fake_control(socket_path.clone(), move |method, params| match method {
        "create_agent" if params["check_only"] == true => Some(Ok(json!({"checked":true}))),
        "create_agent" => Some(match counted.fetch_add(1, Ordering::SeqCst) {
            0 => Err("The pane could not be made".into()),
            _ => Ok(
                json!({"process_key":"proc-2","provider":"claude","server_key":"server","pane":"%3"}),
            ),
        }),
        "deliver_first" => Some(Ok(json!({"outcome":"sent","conversation_key":"conv-2"}))),
        "list_agents" => Some(Ok(json!({"agents":[]}))),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"c","action":"create","args":{"cwd":"/tmp",
            "project":"p","provider":"claude","prompt":"Go"}}),
    );
    let topic = next_of(&mut socket, "agents_result")["value"]["topic"]
        .as_str()
        .unwrap()
        .to_owned();
    wait_until("the failure", || {
        start(&fixture, &topic).is_some_and(|start| start["phase"] == "failed")
    });
    let failed = start(&fixture, &topic).unwrap();
    assert_eq!(failed["reason"], "The pane could not be made");
    assert_eq!(failed["retry"], true);
    let meta = fixture.hub.lock().topic(&topic).cloned().unwrap();
    assert_eq!(
        fixture.hub.lock().wire_topic(&meta).state,
        wire::TopicState::Exited
    );
    // The message waits for the retry; a send to the chat is refused meanwhile.
    assert_eq!(
        first(&fixture, &topic).receipt,
        Some(wire::Receipt::Waiting)
    );
    write(
        &mut socket,
        json!({"type":"send","client_id":"x1","topic":topic,"text":"more"}),
    );
    let refused = next_of(&mut socket, "send_failed");
    assert_eq!(refused["reason"], "starting", "{refused}");
    write(
        &mut socket,
        json!({"type":"agents","request":"r","action":"retry","args":{"topic":topic}}),
    );
    let retried = next_of(&mut socket, "agents_result");
    assert_eq!(retried["value"], json!({"topic": topic}), "{retried}");
    wait_until("the retried start's end", || {
        start(&fixture, &topic).is_none()
    });
    assert_eq!(
        first(&fixture, &topic).outcome,
        Some(wire::Outcome::Accepted)
    );
    // A retry is only for a failed start.
    write(
        &mut socket,
        json!({"type":"agents","request":"r2","action":"retry","args":{"topic":topic}}),
    );
    assert_eq!(next_of(&mut socket, "error")["id"], "r2");
    let launched = methods(&calls)
        .iter()
        .filter(|m| *m == "create_agent")
        .count();
    assert_eq!(launched, 3, "one check, two launches");
    let calls = calls.lock().unwrap();
    let ids: HashSet<&str> = calls
        .iter()
        .filter_map(|(_, p)| p["chat"].as_str())
        .collect();
    assert_eq!(ids.len(), 1, "the chat keeps its id");
}

#[test]
fn a_script_on_another_computer_gives_its_agent_the_chat() {
    const WORKER: &str = "00112233aabbccdd";
    let fixture = fixture_with(None);
    let key = |worker: &str, pid| {
        let process = vendetta_protocol::process_key("boot", "omp", pid, "9");
        vendetta_protocol::worker_key(worker, &process).unwrap()
    };
    let topic = open_started(&fixture, &key(WORKER, 7), "%9");
    let chat = carried(&fixture, &topic);
    let there = |worker: &str, pane: &str| {
        let mut agent = agent(&key(worker, 8), "conv", Some(&chat));
        (agent.pane, agent.server_key) = (String::new(), None);
        agent.worker = Some(
            serde_json::from_value(json!({"id": worker, "name": "lab", "pane": pane})).unwrap(),
        );
        fixture.hub.lock().opened_for(&agent)
    };
    assert!(matches!(there(WORKER, "%9"), crate::Opened::Bind(_)));
    let after = |opened| matches!(opened, crate::Opened::BindAfter { .. });
    assert!(after(there(WORKER, "%10")));
    // The agents of the computer the app is relayed through come without its label.
    let relayed = |worker: &str| {
        let agent = agent(&key(worker, 8), "conv", Some(&chat));
        fixture.hub.lock().opened_for(&agent)
    };
    assert!(matches!(relayed(WORKER), crate::Opened::Bind(_)));
    // A pane of that name on this or a third computer is another's.
    assert!(after(relayed("ffeeddccbbaa9988")));
    assert!(after(there("ffeeddccbbaa9988", "%9")));
    assert!(after(fixture.hub.lock().opened_for(&agent(
        "here",
        "here",
        Some(&chat)
    ))));
}

#[test]
fn a_retry_waits_on_the_process_that_began_first() {
    let fixture_agents = |chat: &Value| {
        let entry = |pid: u32, start: &str, created: i64| {
            json!({"chat": chat, "created_ms": created, "conversation_key": "",
                "process_key": vendetta_protocol::process_key("boot", "claude", pid, start)})
        };
        // The child took up a conversation older than its parent's.
        json!({"agents": [entry(70, "1000", 5), entry(60, "999", 50)]})
    };
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let given = Arc::new(Mutex::new(Value::Null));
    let calls = fake_control(socket_path.clone(), move |method, params| match method {
        "create_agent" if params["check_only"] == true => Some(Ok(json!({"checked":true}))),
        "create_agent" => {
            *given.lock().unwrap() = params["chat"].clone();
            Some(Ok(
                json!({"provider":"claude","server_key":"server","pane":"%3"}),
            ))
        }
        "list_agents" => Some(Ok(fixture_agents(&given.lock().unwrap()))),
        "prompts" => Some(Ok(json!({"prompts":[]}))),
        "deliver_first" => Some(Ok(json!({"outcome":"sent","conversation_key":"conv"}))),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"c","action":"create","args":{"cwd":"/tmp",
            "project":"p","provider":"claude","prompt":"Go"}}),
    );
    let topic = next_of(&mut socket, "agents_result")["value"]["topic"]
        .as_str()
        .unwrap()
        .to_owned();
    wait_until("the failure", || {
        start(&fixture, &topic).is_some_and(|start| start["phase"] == "failed")
    });
    write(
        &mut socket,
        json!({"type":"agents","request":"r","action":"retry","args":{"topic":topic}}),
    );
    wait_until("the start's end", || start(&fixture, &topic).is_none());
    let calls = calls.lock().unwrap().clone();
    let (_, delivered) = calls.iter().find(|(m, _)| m == "deliver_first").unwrap();
    assert_eq!(
        delivered["agent"],
        vendetta_protocol::process_key("boot", "claude", 60, "999")
    );
}

#[test]
fn a_start_whose_process_was_never_read_retries_without_a_second_agent() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let listings = Arc::new(AtomicUsize::new(0));
    let counted = listings.clone();
    let given = Arc::new(Mutex::new(Value::Null));
    let calls = fake_control(socket_path.clone(), move |method, params| match method {
        "create_agent" if params["check_only"] == true => Some(Ok(json!({"checked":true}))),
        "create_agent" => {
            *given.lock().unwrap() = params["chat"].clone();
            Some(Ok(json!({"provider":"claude","server_key":"server",
                "pane":"%3","process_error":"The pane was not found."})))
        }
        "list_agents" => Some(match counted.fetch_add(1, Ordering::SeqCst) {
            // Unanswered, then only others, one in its pane, then its agent.
            0 => Err("The worker is busy".into()),
            1 => Ok(json!({"agents":[
                {"server_key":"server","pane":"%4","provider":"claude"},
                {"server_key":"server","pane":"%3","provider":"claude","process_key":"other"}]})),
            _ => Ok(
                json!({"agents":[{"server_key":"server","pane":"%7","provider":"claude",
                "chat":*given.lock().unwrap(),"process_key":"proc-9","conversation_key":""}]}),
            ),
        }),
        "prompts" => Some(Ok(json!({"prompts":[]}))),
        "deliver_first" => Some(Ok(json!({"outcome":"sent","conversation_key":"conv-9"}))),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"c","action":"create","args":{"cwd":"/tmp",
            "project":"p","provider":"claude","prompt":"Go"}}),
    );
    let topic = next_of(&mut socket, "agents_result")["value"]["topic"]
        .as_str()
        .unwrap()
        .to_owned();
    let failure = |what: &str| {
        wait_until(what, || {
            start(&fixture, &topic).is_some_and(|start| start["phase"] == "failed")
        });
        start(&fixture, &topic).unwrap()["reason"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let launches = || {
        calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, p)| m == "create_agent" && p["check_only"] != true)
            .count()
    };
    let mut retry = |request: &str| {
        write(
            &mut socket,
            json!({"type":"agents","request":request,"action":"retry","args":{"topic":topic}}),
        );
        next_of(&mut socket, "agents_result");
    };
    let unknown = "The agent's process is unknown: The pane was not found. \
        Check its terminal before you retry.";
    assert_eq!(failure("the failure"), unknown);
    // The router binds the agent it finds: the failed start keeps its launch.
    fixture
        .hub
        .lock()
        .launches_bound(&[bound(&topic, "conv-9")]);
    assert!(fixture.hub.lock().launch_of(&topic).is_some());

    retry("r1");
    wait_until("the unanswered check", || {
        failure("the check").contains("could not check")
    });
    assert_eq!(launches(), 1, "nothing started beside one that may run");

    retry("r2");
    wait_until("the unlisted agent", || {
        failure("the listing").contains("cannot see this chat's agent")
    });
    assert_eq!(launches(), 1, "not listed is not gone");

    retry("r3");
    wait_until("the start's end", || start(&fixture, &topic).is_none());
    assert_eq!(launches(), 1, "the agent with its id is the one waited on");
    assert_eq!(
        first(&fixture, &topic).outcome,
        Some(wire::Outcome::Accepted)
    );
    let calls = calls.lock().unwrap().clone();
    let delivered = calls.iter().find(|(m, _)| m == "deliver_first").unwrap();
    assert_eq!(delivered.1["agent"], "proc-9");
}

#[test]
fn a_chat_bound_while_starting_keeps_its_launch_until_ready() {
    let fixture = fixture_with(None);
    let topic = open_started(&fixture, "proc", "%9");
    let chat = carried(&fixture, &topic);
    let mut state = fixture.hub.lock();
    let report = |state: &mut crate::app::State, conversation: &str| {
        let chats = vec![bound(&topic, conversation)];
        state.launches_bound(&chats);
        state.set_chats(chats);
    };
    report(&mut state, "conv");
    assert!(state.launch_of(&topic).is_some());
    // Another process in its pane is not this chat's.
    assert_eq!(
        state.opened_for(&agent("child", "child", None)),
        crate::Opened::None
    );
    // A Retry after that agent exited starts another, which takes over from
    // it: the old conversation, still reported, ends nothing of this launch.
    let mut launch = state.launch_of(&topic).cloned().unwrap();
    launch.process_key = Some("proc-2".into());
    launch.conversation_key = None;
    launch.replaces = Some("conv".into());
    state.set_launch(&topic, Some(launch)).unwrap();
    assert!(matches!(
        state.opened_for(&agent("proc-2", "conv-2", Some(&chat))),
        crate::Opened::Bind(_)
    ));
    state.end_start(&topic).unwrap();
    report(&mut state, "conv");
    assert!(state.launch_of(&topic).is_some());
    // Bound to the new agent: the launch has done its work.
    report(&mut state, "conv-2");
    assert!(state.launch_of(&topic).is_none());
    // Its process under a new conversation gets a chat of its own.
    assert_eq!(
        state.opened_for(&agent("proc-2", "conv-3", Some(&chat))),
        crate::Opened::None
    );
}

#[test]
fn deleting_a_starting_chat_stops_its_start_and_deletes_what_it_began() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    // The first message's delivery runs until the chat is deleted.
    let delivery = Gate::default();
    let delivering = delivery.clone();
    let calls = fake_control(socket_path.clone(), move |method, params| match method {
        "create_agent" if params["check_only"] == true => Some(Ok(json!({"checked":true}))),
        "create_agent" => Some(Ok(json!({"process_key":"proc-3","provider":"omp"}))),
        "deliver_first" => {
            delivering.pass();
            Some(Ok(json!({"outcome":"waiting"})))
        }
        "delete_agent" => Some(Ok(json!({"deleted":true,"agent":params["agent"]}))),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"c","action":"create","args":{"cwd":"/tmp",
            "project":"p","provider":"omp","prompt":"Go"}}),
    );
    let topic = next_of(&mut socket, "agents_result")["value"]["topic"]
        .as_str()
        .unwrap()
        .to_owned();
    wait_until("the wait", || {
        methods(&calls).iter().any(|m| m == "deliver_first")
    });
    write(
        &mut socket,
        json!({"type":"agents","request":"d","action":"delete","args":{"topic":topic}}),
    );
    assert_eq!(
        next_of(&mut socket, "agents_result")["value"],
        json!({"topic": topic})
    );
    assert_eq!(
        next_of(&mut socket, "topic_deleted")["topic"],
        topic.as_str()
    );
    delivery.open();
    wait_until("the agent's deletion", || {
        methods(&calls).iter().any(|m| m == "delete_agent")
    });
    let calls = calls.lock().unwrap().clone();
    let (_, deleted) = calls.iter().find(|(m, _)| m == "delete_agent").unwrap();
    assert_eq!(deleted["agent"], "proc-3");
    assert!(
        calls
            .iter()
            .all(|(m, p)| m != "deliver_first" || p["prompt"] == "Go"),
        "only the first message ever went"
    );
}

#[test]
fn a_refused_create_opens_no_chat_and_a_restart_fails_a_running_start() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), move |method, params| match method {
        "create_agent" if params["project"] == "sandbox" => Some(Err(
            "Documents cannot reach an agent in a project sandbox yet. Nothing was started.".into(),
        )),
        "create_agent" if params["check_only"] == true => Some(Ok(json!({"checked":true}))),
        // The launch never answers: the start stays launching.
        "create_agent" => {
            Gate::default().pass();
            None
        }
        "prompts" => Some(Ok(json!({"prompts":[]}))),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let (mut socket, _, _) = pair(&fixture);
    let notes = json!({"kind":"document","mime":"text/plain","file_name":"notes.txt",
        "data":STANDARD.encode(b"file body")});
    write(
        &mut socket,
        json!({"type":"agents","request":"m","action":"create","args":{"cwd":"/tmp",
            "project":"sandbox","attachments":[notes]}}),
    );
    let refused = next_of(&mut socket, "agents_result");
    assert_eq!(refused["ok"], false, "{refused}");
    assert!(
        refused["message"]
            .as_str()
            .is_some_and(|text| text.starts_with("Documents cannot reach")),
        "{refused}"
    );
    let cache = fixture.directory.join("messaging-app-native-owner.media");
    assert_eq!(
        std::fs::read_dir(&cache).map_or(0, |files| files.count()),
        0,
        "its files went"
    );
    assert!(fixture.hub.lock().group_of("sandbox").is_none(), "no chat");
    write(
        &mut socket,
        json!({"type":"agents","request":"c","action":"create","args":{"cwd":"/tmp",
            "project":"p","provider":"omp"}}),
    );
    let topic = next_of(&mut socket, "agents_result")["value"]["topic"]
        .as_str()
        .unwrap()
        .to_owned();
    wait_until("the launch", || {
        methods(&calls)
            .iter()
            .filter(|m| *m == "create_agent")
            .count()
            == 3
    });
    assert_eq!(start(&fixture, &topic).unwrap()["phase"], "launching");
    // A new agent of that provider in that project waits for nothing.
    assert_eq!(
        fixture
            .hub
            .lock()
            .opened_for(&agent("proc-x", "proc-x", None)),
        crate::Opened::None
    );
    let chat = carried(&fixture, &topic);
    // The plugin restarts: the start is failed with Retry, and
    // an agent the launch did start still joins its chat.
    let fixture = restarted(fixture, Some(socket_path.to_str().unwrap()));
    wait_until("the failed start", || {
        start(&fixture, &topic).unwrap()["phase"] == "failed"
    });
    let state = fixture.hub.lock();
    let start = state.start_of(&topic).unwrap();
    assert!(start.retry);
    assert!(start.reason.as_deref().unwrap().contains("restarted"));
    assert!(matches!(
        state.opened_for(&agent("proc-x", "proc-x", Some(&chat))),
        crate::Opened::Bind(_)
    ));
}

#[test]
fn a_starting_chat_reads_its_terminal_and_refuses_input() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let launch = Gate::default();
    let launching = launch.clone();
    let calls = fake_control(socket_path.clone(), move |method, params| match method {
        "create_agent" if params["check_only"] == true => Some(Ok(json!({"checked":true}))),
        "create_agent" => {
            // Launching a while: a read meanwhile finds no terminal.
            launching.pass();
            Some(Ok(json!({"process_key":"proc-r","provider":"claude",
                "server_key":"server","pane":"%4"})))
        }
        "deliver_first" => Some(Ok(
            json!({"outcome":"needs_you","reason":"A dialog in its terminal waits for you."}),
        )),
        "list_agents" => Some(Ok(json!({"agents":[{"id":"live-r","process_key":"proc-r",
            "conversation_key":"proc-r","server_key":"server","pane":"%4"}]}))),
        "read_agent" => Some(Ok(json!({"id":params["id"],"untrusted":true,
            "text":"Do you trust the files in this folder?\n> Yes, proceed"}))),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"c","action":"create","args":{"cwd":"/tmp",
            "project":"p","provider":"claude","prompt":"Go"}}),
    );
    let topic = next_of(&mut socket, "agents_result")["value"]["topic"]
        .as_str()
        .unwrap()
        .to_owned();
    let read = |socket: &mut Client, client_id: &str| {
        write(
            socket,
            json!({"type":"send","client_id":client_id,"topic":topic,"text":"/read"}),
        );
        let sent = next_of(socket, "sent");
        assert_eq!(sent["client_id"], client_id, "{sent}");
        let command: u64 = sent["id"].as_str().unwrap().parse().unwrap();
        loop {
            let message = next_of(socket, "message")["message"].clone();
            if message["from"] == "agent"
                && message["id"].as_str().unwrap().parse::<u64>().unwrap() > command
            {
                return message["text"].as_str().unwrap().to_owned();
            }
        }
    };
    // Launching: no process yet.
    assert_eq!(
        read(&mut socket, "r1"),
        "The agent has no terminal yet: it is still starting."
    );
    launch.open();
    wait_until("needs you", || {
        start(&fixture, &topic).is_some_and(|start| start["phase"] == "needs_you")
    });
    // Needing the owner: its terminal, read-only.
    let screen = read(&mut socket, "r2");
    assert!(
        screen.starts_with("Terminal snapshot (untrusted; read-only"),
        "{screen}"
    );
    assert!(screen.contains("Do you trust the files"), "{screen}");
    // Anything else is refused; nothing reached the agent's input.
    write(
        &mut socket,
        json!({"type":"send","client_id":"x","topic":topic,"text":"yes"}),
    );
    assert_eq!(next_of(&mut socket, "send_failed")["reason"], "starting");
    let calls = calls.lock().unwrap().clone();
    assert!(
        calls
            .iter()
            .all(|(m, _)| !matches!(m.as_str(), "send_message" | "send_image")),
        "{calls:?}"
    );
    assert!(
        calls
            .iter()
            .any(|(m, p)| m == "read_agent" && p["id"] == "live-r")
    );
    // Delete it so its start's thread stops.
    write(
        &mut socket,
        json!({"type":"agents","request":"d","action":"delete","args":{"topic":topic}}),
    );
    next_of(&mut socket, "agents_result");
}

#[test]
fn auto_delete_never_counts_down_or_deletes_a_chat_with_a_start() {
    let fixture = fixture_with(None);
    let record = crate::app::StartRecord {
        phase: crate::app_wire::StartPhase::Failed,
        reason: Some("The agent exited before it took input".into()),
        since_ms: 1,
        retry: true,
        manager: false,
        step: None,
        steps: Vec::new(),
        place: None,
        run: None,
        choices: json!({"provider": "claude", "project": "p", "cwd": "/tmp"}),
    };
    let topic = fixture
        .hub
        .lock()
        .open_chat(
            "p",
            None,
            "Claude",
            record,
            crate::app::LaunchRecord::default(),
            "c-1".into(),
        )
        .unwrap();
    // The router bound it, and auto-delete would remove its stopped conversation.
    fixture.hub.lock().set_chats(vec![crate::app::BoundChat {
        topic: topic.clone(),
        conversation_key: "conv-failed".into(),
        deletes_ms: Some(5_000),
        ..Default::default()
    }]);
    let meta = fixture.hub.lock().topic(&topic).cloned().unwrap();
    let shown = fixture.hub.lock().wire_topic(&meta);
    assert_eq!(shown.deletes_ms, None, "no countdown on a start");
    assert!(shown.start.is_some());
    // Its conversation's deletion leaves the chat for Retry.
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let destination = crate::Destination {
        channel: crate::app::CHANNEL.into(),
        thread: Some(topic.clone()),
        group: meta.group.clone(),
    };
    crate::Transport::delete_topic(&mut app, &destination).unwrap();
    let state = fixture.hub.lock();
    let kept = state.topic(&topic).unwrap();
    assert!(!kept.deleted);
    assert!(state.start_of(&topic).is_some_and(|start| start.retry));
    // Once ready, a chat counts down as any other.
    drop(state);
    fixture.hub.lock().end_start(&topic).unwrap();
    let meta = fixture.hub.lock().topic(&topic).cloned().unwrap();
    assert_eq!(fixture.hub.lock().wire_topic(&meta).deletes_ms, Some(5_000));
}

#[test]
fn an_exited_chat_that_cannot_continue_says_why() {
    let fixture = fixture_with(None);
    let record = crate::app::StartRecord {
        phase: crate::app_wire::StartPhase::Failed,
        reason: Some("The agent exited before it took input".into()),
        since_ms: 1,
        retry: false,
        manager: false,
        step: None,
        steps: Vec::new(),
        place: None,
        run: None,
        choices: json!({"provider": "claude", "project": "p", "cwd": "/tmp"}),
    };
    let topic = fixture
        .hub
        .lock()
        .open_chat(
            "p",
            None,
            "Claude",
            record,
            crate::app::LaunchRecord::default(),
            "c-1".into(),
        )
        .unwrap();
    let why = "This conversation can't continue: its saved conversation is gone. Delete it or start a new chat";
    fixture.hub.lock().set_chats(vec![crate::app::BoundChat {
        topic: topic.clone(),
        conversation_key: "conv-gone".into(),
        ended: Some(why.into()),
        ..Default::default()
    }]);
    let meta = fixture.hub.lock().topic(&topic).cloned().unwrap();
    assert_eq!(
        fixture.hub.lock().wire_topic(&meta).ended.as_deref(),
        Some(why)
    );
    fixture.hub.lock().set_chats(vec![crate::app::BoundChat {
        topic: topic.clone(),
        conversation_key: "conv-gone".into(),
        ..Default::default()
    }]);
    assert_eq!(fixture.hub.lock().wire_topic(&meta).ended, None);
}

#[test]
fn a_managers_voice_note_is_transcribed_into_its_brief_and_read_once_briefed() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("speech.sock");
    let calls = fake_control(socket_path.clone(), move |method, params| match method {
        "service_call" if params["method"] == "transcribe" => Some(Ok(
            json!({"text":"Ship the release","seconds":1,"cut":false}),
        )),
        "create_agent" if params["check_only"] == true => Some(Ok(json!({"checked":true}))),
        "create_agent" => Some(Ok(json!({"process_key":"proc-m","provider":"omp"}))),
        "deliver_first" => Some(Ok(json!({"outcome":"sent","conversation_key":"conv-m"}))),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    seed_harnesses(&fixture);
    let (mut socket, _, _) = pair(&fixture);
    // One second of 8 kHz WAV.
    let samples = 8_000u32;
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + samples * 2).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    wav.extend_from_slice(&8_000u32.to_le_bytes());
    wav.extend_from_slice(&16_000u32.to_le_bytes());
    wav.extend_from_slice(b"\x02\0\x10\0data");
    wav.extend_from_slice(&(samples * 2).to_le_bytes());
    wav.resize(wav.len() + samples as usize * 2, 0);
    let create = |socket: &mut Client, request: &str, extra: Value| {
        let mut args = json!({"cwd":"/tmp","project":"p","provider":"omp","manager":true});
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        write(
            socket,
            json!({"type":"agents","request":request,"action":"create","args":args}),
        );
        let reply = next_of(socket, "agents_result");
        assert_eq!(reply["ok"], true, "{reply}");
        reply["value"]["topic"].as_str().unwrap().to_owned()
    };
    let topic = create(
        &mut socket,
        "v",
        json!({"attachments":[{"kind":"voice","mime":"audio/wav","data":STANDARD.encode(&wav)}]}),
    );
    wait_until("the manager's start", || {
        start(&fixture, &topic).is_none_or(|start| start["phase"] == "failed")
    });
    assert_eq!(start(&fixture, &topic), None);
    let message = first(&fixture, &topic);
    assert_eq!(message.transcript.as_deref(), Some("Ship the release"));
    assert_eq!(message.receipt, Some(wire::Receipt::Read));
    let delivered = calls
        .lock()
        .unwrap()
        .iter()
        .find(|(m, _)| m == "deliver_first")
        .cloned()
        .unwrap();
    assert_eq!(delivered.1["brief"], true);
    assert_eq!(delivered.1["prompt"], "Ship the release");
    // Typed, a manager's request shows no first message to mark.
    let typed = create(&mut socket, "t", json!({"task":"Tidy up"}));
    wait_until("the typed manager's start", || {
        start(&fixture, &typed).is_none()
    });
    assert!(
        fixture
            .hub
            .lock()
            .messages
            .get(&Some(typed.clone()))
            .is_none_or(|list| list.iter().all(|m| m.from != wire::Sender::Owner))
    );
}

/// A typed request shows no message to mark, so the chat says its brief was not taken.
#[test]
fn a_manager_that_refused_its_brief_says_so_in_its_chat() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let _calls = fake_control(socket_path.clone(), move |method, params| match method {
        "create_agent" if params["check_only"] == true => Some(Ok(json!({"checked":true}))),
        "create_agent" => Some(Ok(json!({"process_key":"proc-m","provider":"omp"}))),
        "deliver_first" => Some(Ok(
            json!({"outcome":"refused","reason":"A dialog is open."}),
        )),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    seed_harnesses(&fixture);
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"m","action":"create","args":{"cwd":"/tmp",
            "project":"p","provider":"omp","manager":true,"task":"Tidy up"}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    let topic = reply["value"]["topic"].as_str().unwrap().to_owned();
    wait_until("the start's end", || start(&fixture, &topic).is_none());
    let state = fixture.hub.lock();
    let said = &state.messages[&Some(topic)];
    assert!(
        said.iter().any(|message| message
            .text
            .contains("was not briefed: A dialog is open. Tell it")),
        "{said:?}"
    );
}

/// An agent on another worker reads its files there: sent once it is up, and
/// named by their paths there.
#[test]
fn files_for_an_agent_on_another_worker_are_written_there_first() {
    let key = vendetta_protocol::worker_key(
        "0123456789abcdef",
        &vendetta_protocol::process_key("boot", "omp", 170, "9"),
    )
    .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let named = key.clone();
    // The harness there is a script, which runs the program itself as its child.
    let script = key.replace("170", "169");
    assert_ne!(script, key);
    let calls = fake_control(socket_path.clone(), move |method, params| match method {
        "create_agent" if params["check_only"] == true => Some(Ok(json!({"checked":true}))),
        "create_agent" => Some(Ok(json!({"process_key":script,"provider":"omp"}))),
        "deliver_first" if params["prompt"].is_null() => {
            Some(Ok(json!({"outcome":"ready","conversation_key":named})))
        }
        "deliver_first" => Some(Ok(json!({"outcome":"sent"}))),
        "list_agents" => Some(Ok(
            json!({"agents":[{"id":"there","process_key":named,"conversation_key":named}]}),
        )),
        "stage_agent_file" => Some(Ok(
            json!({"id":"there","upload":"u","path":"/remote/document-1.txt"}),
        )),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    seed_harnesses(&fixture);
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"far","action":"create","args":{"cwd":"/tmp",
            "project":"p","provider":"omp","prompt":"Read it","attachments":[
            {"kind":"document","mime":"text/plain","file_name":"notes.txt","data":STANDARD.encode(b"file body")}]}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(reply["ok"], true, "{reply}");
    let topic = reply["value"]["topic"].as_str().unwrap().to_owned();
    wait_until("the start's end", || start(&fixture, &topic).is_none());
    let calls = calls.lock().unwrap();
    let staged = calls.iter().find(|(m, _)| m == "stage_agent_file").unwrap();
    assert_eq!(staged.1["id"], "there");
    assert_eq!(staged.1["data"], STANDARD.encode(b"file body"));
    assert_eq!(staged.1["extension"], "txt");
    let sent: Vec<&str> = calls
        .iter()
        .filter(|(m, _)| m == "deliver_first")
        .filter_map(|(_, params)| params["prompt"].as_str())
        .collect();
    assert_eq!(sent.len(), 1);
    assert!(
        sent[0].contains("Private local path (quoted): \"/remote/document-1.txt\""),
        "{}",
        sent[0]
    );
}

/// A manager's request goes in its brief with its photos, naming its
/// documents, each saved as a private file, and goes again whole with Retry.
#[test]
fn a_managers_request_carries_its_files_and_goes_again_on_retry() {
    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let launches = Arc::new(AtomicUsize::new(0));
    let counted = launches.clone();
    let calls = fake_control(socket_path.clone(), move |method, params| match method {
        "create_agent" if params["check_only"] == true => Some(Ok(json!({"checked":true}))),
        "create_agent" if counted.fetch_add(1, Ordering::SeqCst).is_multiple_of(2) => {
            Some(Err("Its tmux server is gone".into()))
        }
        "create_agent" => Some(Ok(json!({"process_key":"proc-m","provider":"omp"}))),
        "deliver_first" => Some(Ok(json!({"outcome":"sent","conversation_key":"conv-m"}))),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    seed_harnesses(&fixture);
    let (mut socket, _, _) = pair(&fixture);
    let files = json!([
        {"kind":"photo","mime":"image/png","data":PNG},
        {"kind":"document","mime":"text/plain","file_name":"notes.txt","data":STANDARD.encode(b"file body")},
    ]);
    for attachments in [files, json!([])] {
        let with_files = attachments != json!([]);
        calls.lock().unwrap().clear();
        write(
            &mut socket,
            json!({"type":"agents","request":format!("m{with_files}"),"action":"create","args":{"cwd":"/tmp",
                "project":"p","provider":"omp","manager":true,"task":"Tidy up",
                "attachments":attachments}}),
        );
        let reply = next_of(&mut socket, "agents_result");
        assert_eq!(reply["ok"], true, "{reply}");
        let topic = reply["value"]["topic"].as_str().unwrap().to_owned();
        wait_until("the start's failure", || {
            start(&fixture, &topic).is_some_and(|start| start["phase"] == "failed")
                && !fixture
                    .hub
                    .lock()
                    .run(&topic)
                    .is_some_and(|run| run.running)
        });
        write(
            &mut socket,
            json!({"type":"agents","request":format!("r{with_files}"),"action":"retry","args":{"topic":topic}}),
        );
        assert_eq!(next_of(&mut socket, "agents_result")["ok"], true);
        wait_until("the start's end", || start(&fixture, &topic).is_none());
        let calls = calls.lock().unwrap();
        let creates: Vec<&Value> = calls
            .iter()
            .filter(|(method, _)| method == "create_agent")
            .map(|(_, params)| params)
            .collect();
        assert_eq!(creates.len(), 3, "a check and two launches: {creates:?}");
        for params in &creates {
            assert_eq!(params["files"] == true, with_files, "{params}");
            assert_eq!(params["images"].is_array(), with_files, "{params}");
            assert_eq!(params["defer_prompt"], true);
            assert_eq!(params["task"], creates[0]["task"]);
        }
        let delivered: Vec<&Value> = calls
            .iter()
            .filter(|(method, _)| method == "deliver_first")
            .map(|(_, params)| params)
            .collect();
        assert_eq!(delivered.len(), 1);
        assert_eq!(delivered[0]["brief"], true);
        assert_eq!(delivered[0]["prompt"], creates[0]["task"]);
        let task = creates[0]["task"].as_str().unwrap();
        if !with_files {
            assert_eq!(task, "Tidy up");
            continue;
        }
        assert_eq!(delivered[0]["images"][0]["data"], PNG);
        assert!(task.ends_with("Current message:\nTidy up"), "{task}");
        assert!(task.contains("Original filename (quoted): \"notes.txt\""));
        let saved: Vec<Vec<u8>> = task
            .lines()
            .filter_map(|line| line.strip_prefix("Private local path (quoted): "))
            .map(|path| std::fs::read(serde_json::from_str::<String>(path).unwrap()).unwrap())
            .collect();
        assert_eq!(saved, [b"file body".to_vec()]);
        drop(calls);
        let shown = first(&fixture, &topic);
        assert_eq!(shown.text, "Tidy up");
        assert_eq!(shown.receipt, Some(wire::Receipt::Read));
    }
}

/// Neither project nor folder: a new chat, opened in Chats; the worker gets
/// neither and makes its folder. A folder without its project is refused.
#[test]
fn a_create_with_no_project_starts_a_chat_in_chats() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), move |method, params| match method {
        "create_agent" if params["check_only"] == true => Some(Ok(json!({"checked":true}))),
        "create_agent" => Some(Ok(json!({"process_key":"proc-1","provider":"omp",
                "server_key":"server","pane":"%9","target":"Chats:@1.%9"}))),
        "deliver_first" => Some(Ok(json!({"outcome":"sent","conversation_key":"conv-1"}))),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    seed_harnesses(&fixture);
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"f","action":"create","args":{"cwd":"/tmp",
            "provider":"omp"}}),
    );
    let refused = next_of(&mut socket, "agents_result");
    assert_eq!(refused["ok"], false, "{refused}");
    write(
        &mut socket,
        json!({"type":"agents","request":"c","action":"create","args":{"project":"","cwd":"",
            "provider":"omp","prompt":"Plan the trip"}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(reply["ok"], true, "{reply}");
    let created: wire::CreatedAgent = serde_json::from_value(reply["value"].clone()).unwrap();
    let meta = fixture.hub.lock().topic(&created.topic).cloned().unwrap();
    let group = meta.group.clone().unwrap();
    assert_eq!(
        fixture.hub.lock().group(&group),
        Some(vendetta_protocol::CHATS)
    );
    wait_until("the start's end", || {
        start(&fixture, &created.topic).is_none()
    });
    let calls = calls.lock().unwrap().clone();
    let creates: Vec<&Value> = calls
        .iter()
        .filter(|(method, _)| method == "create_agent")
        .map(|(_, params)| params)
        .collect();
    assert_eq!(creates.len(), 2, "{calls:?}");
    for params in creates {
        assert!(params.get("project").is_none(), "{params}");
        assert!(params.get("cwd").is_none(), "{params}");
    }
}

/// A create by a project's record opens its chat in the record's group, named
/// as `projects` listed it, and starts it on the place chosen; a place
/// without a record is refused.
/// A start in a project shared with this person opens in that project's
/// group, where its agents list, never in a new unshared one of its name.
#[test]
fn a_create_in_a_shared_project_opens_in_its_shared_group() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let gate = Gate::default();
    let launching = gate.clone();
    let calls = fake_control(socket_path.clone(), move |method, params| match method {
        "create_agent" if params["check_only"] == true => Some(Ok(json!({"checked":true}))),
        "create_agent" => {
            launching.pass();
            Some(Ok(json!({"process_key":"proc-1","provider":"claude",
                "server_key":"server","pane":"%9","target":"qa:@1.%9"})))
        }
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    seed_harnesses(&fixture);
    let shared = crate::shared_project("test", "qa-hello");
    let group = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone())
        .create_group(&shared, "qa-hello")
        .unwrap();
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"c","action":"create","args":{"project":"qa-hello",
            "cwd":"","group":group,"provider":"claude"}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(reply["ok"], true, "{reply}");
    let created: wire::CreatedAgent = serde_json::from_value(reply["value"].clone()).unwrap();
    let opened = fixture
        .hub
        .lock()
        .topic(&created.topic)
        .cloned()
        .unwrap()
        .group;
    assert_eq!(opened.as_deref(), Some(group.as_str()));
    // The worker starts it at the sharer's.
    let launched = || {
        calls
            .lock()
            .unwrap()
            .iter()
            .find(|(method, params)| method == "create_agent" && params["check_only"] != true)
            .map(|(_, params)| params.clone())
    };
    wait_until("the launch", || launched().is_some());
    let create = launched().unwrap();
    assert_eq!(
        (create["person"].as_str(), create["project"].as_str()),
        (Some("test"), Some("qa-hello")),
        "{create}"
    );
    // Listed before the launch answered, it carries no id of its chat: it waits, and nothing of
    // another project does.
    let mut listed = agent("proc-1", "conv-1", None);
    let opened = |agent: &crate::router::Agent| fixture.hub.lock().opened_for(agent);
    assert_eq!(opened(&listed), crate::Opened::None);
    listed.project = shared;
    assert_eq!(opened(&listed), crate::Opened::Unsure);
    gate.open();
    wait_until("the receipt", || opened(&listed) != crate::Opened::Unsure);
    assert!(matches!(opened(&listed), crate::Opened::Bind(place)
        if place.thread.as_deref() == Some(created.topic.as_str())));
    // The sharer's own, begun meanwhile, gets a chat of its own.
    let mut theirs = agent("proc-2", "conv-2", None);
    theirs.project = listed.project.clone();
    assert_eq!(opened(&theirs), crate::Opened::None);
}

#[test]
fn a_create_by_project_id_opens_in_its_records_group() {
    const ID: &str = "git:https://git.example.dev/o/api";
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), move |method, params| match method {
        "list_projects" => Some(Ok(json!({"projects": [{"id": ID, "name": "api",
            "places": [{"place": "lab", "os": "linux", "clonable": true}]}]}))),
        "create_agent" if params["check_only"] == true => Some(Ok(json!({"checked":true}))),
        "create_agent" => Some(Ok(json!({"process_key":"proc-1","provider":"omp",
                "server_key":"server","pane":"%9","target":"api:@1.%9"}))),
        "deliver_first" => Some(Ok(json!({"outcome":"sent","conversation_key":"conv-1"}))),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    seed_harnesses(&fixture);
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"p","action":"projects"}),
    );
    assert_eq!(next_of(&mut socket, "agents_result")["ok"], true);
    write(
        &mut socket,
        json!({"type":"agents","request":"f","action":"create","args":{"project":"api",
            "place":"lab","provider":"omp"}}),
    );
    assert_eq!(next_of(&mut socket, "agents_result")["ok"], false);
    write(
        &mut socket,
        json!({"type":"agents","request":"c","action":"create","args":{"project_id":ID,
            "place":"lab","subdir":"web","provider":"omp","prompt":"Fix the build"}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(reply["ok"], true, "{reply}");
    let created: wire::CreatedAgent = serde_json::from_value(reply["value"].clone()).unwrap();
    let group = fixture
        .hub
        .lock()
        .topic(&created.topic)
        .cloned()
        .unwrap()
        .group
        .unwrap();
    assert_eq!(fixture.hub.lock().group(&group), Some(ID));
    let shown = fixture.hub.lock().wire_group(&group, ID);
    assert_eq!(
        (shown.name.as_str(), shown.project_id.as_deref()),
        ("api", Some(ID))
    );
    wait_until("the start's end", || {
        start(&fixture, &created.topic).is_none()
    });
    let calls = calls.lock().unwrap().clone();
    let creates: Vec<&Value> = calls
        .iter()
        .filter(|(method, _)| method == "create_agent")
        .map(|(_, params)| params)
        .collect();
    assert_eq!(creates.len(), 2, "{calls:?}");
    for params in creates {
        assert_eq!(
            (params["project_id"].as_str(), params["place"].as_str()),
            (Some(ID), Some("lab"))
        );
        assert_eq!(params["subdir"], "web");
        assert!(
            params.get("project").is_none() && params.get("cwd").is_none(),
            "{params}"
        );
    }
}

/// Chats on another worker's place starts there: `project_id` and `place`
/// go to the worker, and the chat opens in Chats.
#[test]
fn a_chat_on_another_place_keeps_its_place() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), move |method, params| match method {
        "create_agent" if params["check_only"] == true => Some(Ok(json!({"checked":true}))),
        "create_agent" => Some(Ok(json!({"process_key":"proc-1","provider":"omp",
                "server_key":"server","pane":"%9","target":"Chats:@1.%9"}))),
        "deliver_first" => Some(Ok(json!({"outcome":"sent","conversation_key":"conv-1"}))),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    seed_harnesses(&fixture);
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"x","action":"create","args":{"project_id":"chats",
            "place":"vm","subdir":"web","provider":"omp"}}),
    );
    assert_eq!(next_of(&mut socket, "agents_result")["ok"], false);
    write(
        &mut socket,
        json!({"type":"agents","request":"c","action":"create","args":{"project_id":"chats",
            "place":"vm","provider":"omp","prompt":"Hello"}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(reply["ok"], true, "{reply}");
    let created: wire::CreatedAgent = serde_json::from_value(reply["value"].clone()).unwrap();
    wait_until("the start's end", || {
        start(&fixture, &created.topic).is_none()
    });
    let calls = calls.lock().unwrap().clone();
    let creates: Vec<&Value> = calls
        .iter()
        .filter(|(method, _)| method == "create_agent")
        .map(|(_, params)| params)
        .collect();
    assert_eq!(creates.len(), 2, "{calls:?}");
    for params in creates {
        assert_eq!(
            (params["project_id"].as_str(), params["place"].as_str()),
            (Some("chats"), Some("vm"))
        );
    }
}

/// Each `create_agent` of a start, its check left out.
fn creates(calls: &Mutex<Vec<(String, Value)>>) -> Vec<Value> {
    let calls = calls.lock().unwrap();
    calls
        .iter()
        .filter(|(method, params)| method == "create_agent" && params["check_only"] != true)
        .map(|(_, params)| params.clone())
        .collect()
}

#[test]
fn a_start_follows_the_clone_of_its_place_and_shows_its_steps() {
    // SAFETY: first in this test's own process, before it starts a thread.
    unsafe { std::env::set_var("VENDETTA_TEST_PLACE_POLL_MS", "5") };
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let done = Arc::new(AtomicBool::new(false));
    let cloned = done.clone();
    let calls = fake_control(socket_path.clone(), move |method, params| {
        let done = cloned.load(Ordering::SeqCst);
        match method {
            "create_agent" if params["check_only"] == true => Some(Ok(json!({"checked":true}))),
            "create_agent" if !done => Some(Ok(json!({"place":"host","clone":{"url":"u"},
                "job":{"id":"j-1","state":"running"}}))),
            "create_agent" => Some(Ok(json!({"process_key":"proc-1","provider":"omp"}))),
            "jobs" => Some(Ok(
                json!({"jobs":[{"id":"j-1","steps":["clone"],"step":"clone",
                "state": if done { "done" } else { "running" }}]}),
            )),
            "deliver_first" => Some(Ok(json!({"outcome":"sent","conversation_key":"conv-1"}))),
            _ => None,
        }
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    seed_harnesses(&fixture);
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"c","action":"create","args":{"project_id":"git:x",
            "place":"host","provider":"omp","prompt":"Hello"}}),
    );
    let topic = next_of(&mut socket, "agents_result")["value"]["topic"].take();
    let topic = topic.as_str().unwrap();
    wait_until("the clone's step", || {
        start(&fixture, topic).is_some_and(|start| {
            (&start["step"], &start["steps"]) == (&json!("clone"), &json!(["clone"]))
        })
    });
    done.store(true, Ordering::SeqCst);
    wait_until("the start's end", || start(&fixture, topic).is_none());
    let places: Vec<Value> = creates(&calls).iter().map(|c| c["place"].clone()).collect();
    assert_eq!(places, ["host", "host"]);
}

#[test]
fn a_place_the_check_refuses_opens_no_chat() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), move |method, _| match method {
        "create_agent" => Some(Ok(json!({"checked":true,"place":"svc",
            "refused":"No workflow on main"}))),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    seed_harnesses(&fixture);
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"c","action":"create","args":{"project_id":"git:x",
            "place":"svc","provider":"omp","prompt":"Hello"}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(reply.to_string().contains("No workflow on main"), "{reply}");
    // The check alone was asked.
    let asked = calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(m, _)| m == "create_agent")
        .count();
    assert_eq!(asked, 1);
}

#[test]
fn a_refused_run_or_clone_says_why_without_its_code() {
    for (place, why) in [
        ("svc", "No workflow on main"),
        ("shop", "git.example.dev did not answer"),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let socket_path = directory.path().join("control.sock");
        fake_control(socket_path.clone(), move |method, params| match method {
            "create_agent" if params["check_only"] == true => Some(Ok(json!({"checked":true}))),
            "create_agent" => Some(Err(format!("project_unreachable: {why}"))),
            "ui_call" => Some(Err(format!("worker_uncertain: worker_unreachable: {why}"))),
            _ => None,
        });
        let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
        seed_harnesses(&fixture);
        let (mut socket, _, _) = pair(&fixture);
        write(
            &mut socket,
            json!({"type":"agents","request":"c","action":"create","args":{"project_id":"git:x",
                "place":place,"provider":"omp","prompt":"Hello"}}),
        );
        let topic = next_of(&mut socket, "agents_result")["value"]["topic"].take();
        let topic = topic.as_str().unwrap();
        wait_until("the failed start", || {
            start(&fixture, topic).is_some_and(|start| start["retry"] == true)
        });
        assert_eq!(start(&fixture, topic).unwrap()["reason"], why);
        // Nor does a plugin's button show a cut link's.
        write(
            &mut socket,
            json!({"type":"ui_action","request":"u","plugin":"p","node":"n","context":{}}),
        );
        assert_eq!(next_of(&mut socket, "ui_action_result")["message"], why);
    }
}

#[test]
fn a_retry_starts_its_agent_on_the_run_already_made() {
    // SAFETY: first in this test's own process, before it starts a thread.
    unsafe { std::env::set_var("VENDETTA_TEST_PLACE_POLL_MS", "5") };
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let refused = Arc::new(AtomicBool::new(false));
    let kind = json!({"kind":"svc","name":"Service run","glyph":"S","svg":"<svg/>","png":""});
    let run = kind.clone();
    let asked = Gate::default();
    let made = asked.clone();
    let calls = fake_control(socket_path.clone(), move |method, params| match method {
        "create_agent" if params["check_only"] == true => {
            Some(Ok(json!({"checked":true,"place":"svc","run":run})))
        }
        "create_agent" if params["place"] == "svc" => {
            made.pass();
            Some(Ok(json!({"place":"svc-hello","run":run,
                "job":{"id":"j-1","state":"running"}})))
        }
        // The run is up; its first agent does not start.
        "create_agent" if !refused.swap(true, Ordering::SeqCst) => {
            Some(Err("The harness is not logged in".into()))
        }
        "create_agent" => Some(Ok(json!({"process_key":"proc-1","provider":"omp"}))),
        "jobs" => Some(Ok(json!({"jobs":[{"id":"j-1","steps":["create","linked"],
            "step":"linked","state":"done"}]}))),
        "deliver_first" => Some(Ok(json!({"outcome":"sent","conversation_key":"conv-1"}))),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    seed_harnesses(&fixture);
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"c","action":"create","args":{"project_id":"git:x",
            "place":"svc","provider":"omp","prompt":"Hello"}}),
    );
    let topic = next_of(&mut socket, "agents_result")["value"]["topic"].take();
    let topic = topic.as_str().unwrap();
    // Its kind is known at once, its name once its job has one.
    let shown = start(&fixture, topic).unwrap();
    assert_eq!((&shown["place"], &shown["run"]), (&Value::Null, &kind));
    asked.open();
    wait_until("the failed start", || {
        start(&fixture, topic).is_some_and(|start| start["retry"] == true)
    });
    let on_run = |start: &Value| (&start["place"], &start["run"]) == (&json!("svc-hello"), &kind);
    let shown = start(&fixture, topic).unwrap();
    assert!(on_run(&shown), "{shown}");
    let hub = crate::app::Hub::open(fixture.directory.clone()).unwrap();
    let kept = json!(hub.lock().start_of(topic).unwrap().wire());
    assert!(on_run(&kept), "after a restart: {kept}");
    write(
        &mut socket,
        json!({"type":"agents","request":"r","action":"retry","args":{"topic":topic}}),
    );
    assert_eq!(next_of(&mut socket, "agents_result")["ok"], true);
    wait_until("the start's end", || start(&fixture, topic).is_none());
    let places: Vec<Value> = creates(&calls).iter().map(|c| c["place"].clone()).collect();
    assert_eq!(places, ["svc", "svc-hello", "svc-hello"]);
}

/// A chat whose run is still being made: a launch at `place` answers its job,
/// `jobs` says how far it is, and one by the run's name starts the agent.
fn while_its_run_is_made(
    place: &'static str,
    jobs: impl Fn() -> Result<Value, String> + Send + Sync + 'static,
    then: impl FnOnce(Fixture, &mut Client, &str, &dyn Fn() -> Vec<Value>),
) {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), move |method, params| match method {
        "create_agent" if params["place"] == place => Some(Ok(json!({"place":"svc-hello",
            "run":{"kind":"svc","name":"Service run","glyph":"S","svg":"<svg/>","png":""},
            "job":{"id":"j-1","state":"running"}}))),
        "create_agent" => Some(Ok(json!({"process_key":"proc-1","provider":"omp"}))),
        "jobs" => Some(jobs()),
        "deliver_first" => Some(Ok(json!({"outcome":"sent","conversation_key":"conv-1"}))),
        "prompts" => Some(Ok(json!({"prompts":[]}))),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    seed_harnesses(&fixture);
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"c","action":"create","args":{"project_id":"git:x",
            "place":place,"provider":"omp","prompt":"Hello"}}),
    );
    let topic = next_of(&mut socket, "agents_result")["value"]["topic"].take();
    let places = || creates(&calls).iter().map(|c| c["place"].clone()).collect();
    then(fixture, &mut socket, topic.as_str().unwrap(), &places);
}

#[test]
fn a_retry_asks_for_the_run_whose_making_could_not_be_followed() {
    for (place, named) in [("svc", "svc-hello"), ("mac/svc", "mac/svc-hello")] {
        let lost = || Err("The worker is restarting".to_owned());
        while_its_run_is_made(place, lost, |fixture, socket, topic, places| {
            wait_until("the failed start", || {
                start(&fixture, topic).is_some_and(|start| start["retry"] == true)
            });
            write(
                socket,
                json!({"type":"agents","request":"r","action":"retry","args":{"topic":topic}}),
            );
            assert_eq!(next_of(socket, "agents_result")["ok"], true);
            wait_until("the second launch", || places().len() == 2);
            assert_eq!(places(), [place, named]);
        });
    }
}

#[test]
fn a_restart_while_a_run_is_made_keeps_its_name_for_retry() {
    // SAFETY: nextest runs each test in a process of its own, and nothing else runs yet.
    unsafe {
        std::env::set_var("VENDETTA_TEST_AGENT_WAITS_MS", "300");
        std::env::set_var("VENDETTA_TEST_START_LOOK_MS", "20");
    }
    for (place, named) in [("svc", "svc-hello"), ("mac/svc", "mac/svc-hello")] {
        let making = || {
            Ok(
                json!({"jobs":[{"id":"j-1","steps":["create"],"step":"create",
            "state":"running"}]}),
            )
        };
        while_its_run_is_made(place, making, |fixture, _, topic, _| {
            wait_until("its job's step", || {
                start(&fixture, topic).is_some_and(|start| start["step"] == "create")
            });
            let control = fixture.directory.join("no-control.sock");
            let fixture = restarted(fixture, control.to_str());
            wait_until("the failed start", || {
                start(&fixture, topic).is_some_and(|start| start["retry"] == true)
            });
            let state = fixture.hub.lock();
            let kept = state.start_of(topic).unwrap();
            assert_eq!(kept.choices["place"], named);
        });
    }
}

/// What a start says of its place for each answer of the worker's, as the
/// chats there name it: nothing for this computer's own.
#[test]
fn a_start_names_every_place_but_this_computers_own() {
    let fixture = fixture_with(None);
    let mut state = fixture.hub.lock();
    let run = json!({"kind":"svc","name":"Service run","glyph":"S","svg":"","png":""});
    let named = |state: &crate::app::State, answer: Value| state.start_place(&answer).0;
    assert_eq!(named(&state, json!({"place":"host"})), None);
    assert_eq!(named(&state, json!({"checked":true})), None);
    assert_eq!(named(&state, json!({"place":"shop"})).unwrap(), "shop");
    // A launch by a sandbox's project alone is answered no place.
    assert_eq!(named(&state, json!({"sandbox":"shop"})).unwrap(), "shop");

    let worker = |name: &str| wire::TopicWorker {
        id: name.into(),
        name: name.into(),
    };
    state.set_worker_names(
        vec!["a".into(), "b".into()],
        vec!["desk".into(), "vm".into()],
    );
    state.set_self_worker(Some(worker("desk")));
    for (place, shown) in [("vm", "vm"), ("vm/shop", "vm/shop"), ("shop", "desk/shop")] {
        assert_eq!(named(&state, json!({"place":place})).unwrap(), shown);
    }
    assert_eq!(named(&state, json!({"place":"host"})), None);
    // A run goes by its own name, whichever worker makes it.
    for (place, shown) in [
        ("svc", None),
        ("vm/svc", None),
        ("svc-fix", Some("svc-fix")),
        ("vm/svc-fix", Some("svc-fix")),
    ] {
        let (name, kind) = state.start_place(&json!({"place":place,"run":run}));
        assert_eq!(name.as_deref(), shown, "{place}");
        assert_eq!(json!(kind), run);
    }
}

/// `in_team` names a manager's chat: the worker gets its conversation as
/// `managed_by`, and the new chat shows under that manager, muted, from its
/// first `topic` event, then as the router's listing has it once bound.
#[test]
fn a_new_agent_in_a_team_shows_under_its_manager_from_its_first_frame() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let launch = Gate::default();
    let launching = launch.clone();
    let calls = fake_control(socket_path.clone(), move |method, params| match method {
        "create_agent" if params["check_only"] == true => Some(Ok(json!({"checked":true}))),
        "create_agent" => {
            launching.pass();
            Some(Ok(json!({"process_key":"proc-1","provider":"omp"})))
        }
        "deliver_first" => Some(Ok(json!({"outcome":"ready"}))),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    seed_harnesses(&fixture);
    let mut app = crate::app::App::with_hub(fixture.hub.clone(), fixture.stop.clone());
    let lead = app.create("✓ p / Lead", None).unwrap().thread.unwrap();
    std::fs::write(
        fixture.directory.join("messaging-app-native-owner.json"),
        json!({"topics":[{"conversation_key":"conv-lead","destination":{"channel":"app","thread":lead}}]})
            .to_string(),
    )
    .unwrap();
    let lead_chat = || crate::app::BoundChat {
        topic: lead.clone(),
        conversation_key: "conv-lead".into(),
        ..Default::default()
    };
    fixture.hub.lock().set_chats(vec![lead_chat()]);
    let (mut socket, _, _) = pair(&fixture);
    // A chat with no agent behind it is no manager: refused before the worker.
    write(
        &mut socket,
        json!({"type":"agents","request":"x","action":"create","args":{"cwd":"/tmp",
            "project":"p","provider":"omp","in_team":"t999"}}),
    );
    let refused = next_of(&mut socket, "agents_result");
    assert_eq!(refused["ok"], false, "{refused}");
    assert!(calls.lock().unwrap().is_empty());
    let (epoch, seq) = {
        let state = fixture.hub.lock();
        (state.epoch.clone(), state.seq)
    };
    write(
        &mut socket,
        json!({"type":"agents","request":"c","action":"create","args":{"cwd":"/tmp",
            "project":"p","provider":"omp","prompt":"Help","in_team":lead,
            "model":"anthropic/opus"}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(reply["ok"], true, "{reply}");
    let topic = reply["value"]["topic"].as_str().unwrap().to_owned();
    let checked = calls.lock().unwrap()[0].clone();
    assert_eq!(checked.1["managed_by"], "conv-lead");
    assert!(checked.1.get("in_team").is_none());
    // A form's model, left out where it does not start.
    assert_eq!(checked.1["fit"], true);
    // Its first frame already sits under the manager, muted.
    let first_frame = fixture
        .hub
        .lock()
        .events_after(&epoch, seq)
        .unwrap()
        .iter()
        .map(|event| serde_json::from_str::<Value>(event).unwrap())
        .find(|event| event["type"] == "topic" && event["topic"]["id"] == topic.as_str())
        .unwrap();
    assert_eq!(first_frame["topic"]["managers"], json!([lead]));
    assert_eq!(first_frame["topic"]["muted"], true);
    launch.open();
    wait_until("the receipt", || {
        fixture
            .hub
            .lock()
            .launch_of(&topic)
            .is_some_and(|launch| launch.process_key.is_some())
    });
    let launched = calls
        .lock()
        .unwrap()
        .iter()
        .find(|(m, p)| m == "create_agent" && p["defer_prompt"] == true)
        .cloned()
        .unwrap();
    assert_eq!(launched.1["managed_by"], "conv-lead");
    assert_eq!(
        fixture
            .hub
            .lock()
            .launch_of(&topic)
            .unwrap()
            .managed_by
            .as_deref(),
        Some("conv-lead")
    );
    // Bound, before the teams watcher places it: the listing's managers.
    let seq = fixture.hub.lock().seq;
    {
        let mut state = fixture.hub.lock();
        let chats = vec![
            lead_chat(),
            crate::app::BoundChat {
                topic: topic.clone(),
                conversation_key: "conv-new".into(),
                muted: true,
                managers: vec!["conv-lead".into()],
                ..Default::default()
            },
        ];
        state.launches_bound(&chats);
        state.set_chats(chats);
    }
    let state = fixture.hub.lock();
    let shown = state.wire_topic(state.topic(&topic).unwrap());
    assert_eq!(shown.managers, vec![lead.clone()]);
    assert!(shown.muted);
    // Nothing about its place changed, so devices hear of no move.
    assert!(
        state
            .events_after(&epoch, seq)
            .unwrap()
            .iter()
            .map(|event| serde_json::from_str::<Value>(event).unwrap())
            .filter(|event| event["type"] == "topic" && event["topic"]["id"] == topic.as_str())
            .all(|event| event["topic"]["managers"] == json!([lead]))
    );
}

#[test]
fn a_create_with_a_photo_and_a_document_launches_with_both_and_its_chat_shows_them() {
    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), move |method, params| match method {
        "create_agent" if params["check_only"] == true => Some(Ok(json!({"checked":true}))),
        "create_agent" => Some(Ok(json!({"process_key":"proc-1","provider":"codex",
            "server_key":"server","pane":"%9","target":"p:@1.%9"}))),
        "deliver_first" => Some(Ok(json!({"outcome":"sent","conversation_key":"conv-1"}))),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    seed_harnesses(&fixture);
    let (mut socket, _, _) = pair(&fixture);
    let photo = json!({"kind":"photo","mime":"image/png","data":PNG});
    let notes = json!({"kind":"document","mime":"text/plain","file_name":"notes.txt",
        "data":STANDARD.encode(b"file body")});
    let voice = json!({"kind":"voice","mime":"audio/wav","data":STANDARD.encode(b"RIFF")});
    let base = json!({"cwd":"/tmp","project":"p","provider":"codex"});
    let create = |socket: &mut _, request: &str, extra: Value| {
        let mut args = base.clone();
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        write(
            socket,
            json!({"type":"agents","request":request,"action":"create","args":args}),
        );
        next_of(socket, "agents_result")
    };
    for (request, extra) in [
        (
            "bad",
            json!({"attachments":[{"kind":"photo","mime":"image/png","data":"bm90"}]}),
        ),
        ("voice", json!({"prompt":"and words","attachments":[voice]})),
        ("eleven", json!({"attachments":vec![photo.clone(); 11]})),
    ] {
        let refused = create(&mut socket, request, extra);
        assert_eq!(refused["ok"], false, "{request}: {refused}");
    }
    assert!(
        !methods(&calls).iter().any(|m| m == "create_agent"),
        "a refused create reached the worker"
    );
    assert!(fixture.hub.lock().group_of("p").is_none(), "no chat");

    let created = create(
        &mut socket,
        "c",
        json!({"prompt":"What is in this picture?","ephemeral":true,
            "attachments":[photo, notes]}),
    );
    assert_eq!(created["ok"], true, "{created}");
    let topic = created["value"]["topic"].as_str().unwrap().to_owned();
    wait_until("the start's end", || start(&fixture, &topic).is_none());
    let calls = calls.lock().unwrap().clone();
    let launched = calls
        .iter()
        .find(|(m, p)| m == "create_agent" && p["check_only"] != true)
        .unwrap();
    assert_eq!(launched.1["ephemeral"], true, "{launched:?}");
    let delivered: Vec<&Value> = calls
        .iter()
        .filter(|(m, _)| m == "deliver_first")
        .map(|(_, p)| p)
        .collect();
    assert_eq!(delivered.len(), 1, "{delivered:?}");
    // The photo as one, the document as the private file messaging uses.
    assert_eq!(
        delivered[0]["images"],
        json!([{"mime_type":"image/png","data":PNG}])
    );
    let prompt = delivered[0]["prompt"].as_str().unwrap();
    assert_eq!(
        prompt.matches("What is in this picture?").count(),
        1,
        "{prompt}"
    );
    assert!(prompt.contains("\"notes.txt\""), "{prompt}");
    let (_, after) = prompt
        .split_once("Private local path (quoted): ")
        .unwrap_or_else(|| panic!("{prompt}"));
    let path: String = serde_json::Deserializer::from_str(after)
        .into_iter()
        .next()
        .unwrap()
        .unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"file body");
    // Its chat shows the owner's message with both, taken, fetched back whole.
    let message = first(&fixture, &topic);
    assert_eq!(message.text, "What is in this picture?");
    assert_eq!(json!(message.kind), "album");
    assert!(!message.history);
    assert_eq!(message.outcome, Some(wire::Outcome::Accepted));
    assert_eq!(message.blobs[0].mime, "image/png");
    assert_eq!(message.blobs[1].file_name.as_deref(), Some("notes.txt"));
    write(
        &mut socket,
        json!({"type":"fetch","blob":message.blobs[1].id,"request":"notes"}),
    );
    let fetched = next_of(&mut socket, "blob");
    assert_eq!(
        STANDARD.decode(fetched["data"].as_str().unwrap()).unwrap(),
        b"file body"
    );
}

/// A computer too old to take a chat's id refuses the check, in words, and no chat opens.
#[test]
fn a_create_on_an_older_vendetta_says_so_and_opens_no_chat() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), move |method, params| match method {
        "create_agent" if params["chat"].is_string() => Some(Err(
            "unknown field `chat`, expected one of `provider`, `cwd`, `project`".into(),
        )),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    fixture.hub.lock().set_own_worker(Some(wire::TopicWorker {
        id: "1".repeat(16),
        name: "alpha".into(),
    }));
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"c","action":"create","args":{"cwd":"/tmp",
            "project":"p","provider":"claude","prompt":"Go"}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(reply["ok"], false, "{reply}");
    let said = "The computer alpha runs an older Vendetta. Update it, then try again.";
    assert!(reply.to_string().contains(said), "{reply}");
    assert!(!reply.to_string().contains("unknown field"), "{reply}");
    assert!(fixture.hub.lock().starts().is_empty());
    let created = calls.lock().unwrap().clone();
    let created = created
        .iter()
        .filter(|(method, _)| method == "create_agent");
    assert_eq!(created.count(), 1, "only the check");
}

#[test]
fn launch_options_names_relayed_workers_host_in_headless() {
    let dir = tempfile::tempdir().unwrap();
    let socket_path = dir.path().join("control.sock");
    let _calls = fake_control(socket_path.clone(), move |method, _| match method {
        "launch_options" => Some(Ok(json!({
            "default_provider": "claude",
            "ephemeral_after_ms": 1_800_000,
            "providers": [],
            "headless": {"host": {"claude": true}, "mac": {"claude": false}}
        }))),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    fixture.hub.lock().set_own_worker(Some(wire::TopicWorker {
        id: "1".repeat(16),
        name: "alpha".into(),
    }));
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"o","action":"options","args":{}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(reply["value"]["headless"]["alpha"]["claude"], true);
    assert_eq!(reply["value"]["headless"]["mac"]["claude"], false);
    assert!(reply["value"]["headless"].get("host").is_none());
}

/// The conversation of a Claude started for `chat`.
fn begun_for(chat: &Value) -> String {
    vendetta_protocol::conversation_key("", "claude", 0, "", chat.as_str().unwrap())
}

/// A worker that saves first messages: `listed` are its agents, `went` what `deliver_first` says.
fn saving(
    path: PathBuf,
    launch: impl Fn(&Value) -> Option<Result<Value, String>> + Send + Sync + 'static,
    listed: impl Fn(&str) -> Value + Send + Sync + 'static,
    went: impl Fn() -> Value + Send + Sync + 'static,
) -> Arc<Mutex<Vec<(String, Value)>>> {
    let saved = Mutex::new(String::new());
    fake_control(path, move |method, params| {
        let mut saved = saved.lock().unwrap();
        match method {
            "create_agent" if params["check_only"] == true => {
                assert_eq!(params["save_first"], json!({"files":[]}));
                *saved = params["chat"].as_str().unwrap().to_owned();
                Some(Ok(
                    json!({"checked":true,"conversation_key":begun_for(&params["chat"])}),
                ))
            }
            "create_agent" => {
                drop(saved);
                launch(params)
            }
            "list_agents" => Some(Ok(json!({"agents":listed(&saved)}))),
            "prompts" => {
                let asked = params["prompts"][0].as_str().unwrap();
                assert_eq!(asked, *saved);
                Some(Ok(
                    json!({"prompts":[{"prompt":asked,"conversation_key":"c",
                    "delivery":"waiting","changed_ms":1,"origin":{"kind":"owner"},
                    "text_hash":""}]}),
                ))
            }
            "cancel_prompt" => Some(Ok(json!({"prompt":params["prompt"],"cancelled":true}))),
            "delete_agent" => Some(Ok(json!({}))),
            "process_gone" => Some(Ok(json!({"gone":false}))),
            "deliver_first" => Some(Ok(went())),
            _ => None,
        }
    })
}

fn create_saved(socket: &mut Client) -> String {
    create_saved_as(socket, json!({"prompt":"Fix the test"}))
}

/// `words` are a message, or make a manager with its task.
fn create_saved_as(socket: &mut Client, words: Value) -> String {
    let mut args = json!({"cwd":"/tmp","project":"p","provider":"claude"});
    let words = words.as_object().unwrap().clone();
    args.as_object_mut().unwrap().extend(words);
    write(
        socket,
        json!({"type":"agents","request":"c","action":"create","args":args}),
    );
    let reply = next_of(socket, "agents_result");
    reply["value"]["topic"]
        .as_str()
        .expect("created")
        .to_owned()
}

fn started(_: &Value) -> Option<Result<Value, String>> {
    Some(Ok(json!({"process_key":"proc-1","provider":"claude"})))
}

fn of<'a>(calls: &'a [(String, Value)], method: &str) -> Vec<&'a Value> {
    let calls = calls.iter().filter(|(name, _)| name == method);
    calls.map(|(_, params)| params).collect()
}

#[test]
fn a_saved_first_message_goes_from_its_computer_and_outlasts_a_long_start() {
    // SAFETY: nextest runs each test in a process of its own, and nothing else runs yet.
    unsafe { std::env::set_var("VENDETTA_TEST_AGENT_WAITS_MS", "300") };
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let taken = Arc::new(AtomicBool::new(false));
    let takes = taken.clone();
    let calls = saving(
        socket_path.clone(),
        started,
        |_| json!([]),
        move || match takes.load(Ordering::SeqCst) {
            true => json!({"outcome":"sent","row":{"source":"r","ts_ms":42}}),
            false => {
                // sleep-ok: the stand-in worker's call waits a while for the agent, as a real one does
                thread::sleep(Duration::from_millis(100));
                json!({"outcome":"waiting","reason":"starting"})
            }
        },
    );
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let (mut socket, _, _) = pair(&fixture);
    let topic = create_saved(&mut socket);
    // Its agent runs: the start is over, and its message still waits there.
    wait_until("the start's end", || start(&fixture, &topic).is_none());
    let waits = first(&fixture, &topic);
    assert_eq!(waits.receipt, Some(wire::Receipt::Waiting));
    // Named as the log names a row of the inbox, so that the chat shows it once.
    assert_eq!(waits.sources, [carried(&fixture, &topic)]);
    taken.store(true, Ordering::SeqCst);
    wait_until("the message taken", || {
        first(&fixture, &topic).receipt == Some(wire::Receipt::Read)
    });
    let chat = carried(&fixture, &topic);
    let calls = calls.lock().unwrap().clone();
    let creates = of(&calls, "create_agent");
    assert_eq!(creates.len(), 2);
    assert_eq!(creates[0]["prompt"], "Fix the test");
    assert!(creates[1]["prompt"].is_null() && creates[1]["save_first"].is_null());
    assert_eq!(creates[1]["chat"], chat.as_str());
    for given in of(&calls, "deliver_first") {
        assert!(given["prompt"].is_null());
        assert_eq!(given["request"], chat.as_str());
    }
}

/// A manager's request is saved in its brief before the chat is there, and goes from its computer.
#[test]
fn a_managers_brief_is_saved_before_its_chat_and_goes_from_its_computer() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let went = || json!({"outcome":"sent","row":{"source":"r","ts_ms":42}});
    let calls = saving(socket_path.clone(), started, |_| json!([]), went);
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"m","action":"create","args":{"cwd":"/tmp",
            "project":"p","provider":"claude","manager":true,"task":"Tidy up"}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    let topic = reply["value"]["topic"].as_str().unwrap().to_owned();
    wait_until("the start's end", || start(&fixture, &topic).is_none());
    let chat = carried(&fixture, &topic);
    let calls = calls.lock().unwrap().clone();
    let creates = of(&calls, "create_agent");
    assert_eq!(creates.len(), 2);
    assert_eq!(creates[0]["task"], "Tidy up");
    assert!(creates[1]["task"].is_null() && creates[1]["save_first"].is_null());
    let given = of(&calls, "deliver_first");
    assert!(!given.is_empty());
    for given in given {
        assert!(given["prompt"].is_null());
        assert_eq!(given["request"], chat.as_str());
    }
}

/// The app's process ends while the launch it asked for runs: the next one waits on the agent that
/// began, or starts it where none did, and never says that the message is lost.
#[test]
fn a_restart_goes_on_with_a_start_whose_first_message_is_saved() {
    let message = json!({"prompt":"Fix the test"});
    let brief = json!({"manager":true,"task":"Tidy up"});
    for (began, words) in [
        (true, &message),
        (false, &message),
        (true, &brief),
        (false, &brief),
    ] {
        let directory = tempfile::tempdir().unwrap();
        let socket_path = directory.path().join("control.sock");
        let launches = AtomicUsize::new(0);
        let calls = saving(
            socket_path.clone(),
            move |params| match launches.fetch_add(1, Ordering::SeqCst) {
                0 => {
                    // sleep-ok: the launch outlasts the app's process, which ends while it runs
                    thread::sleep(Duration::from_secs(1));
                    None
                }
                _ => started(params),
            },
            move |chat| match began {
                true => json!([{"id":"a","chat":chat,"process_key":"proc-1",
                    "conversation_key":begun_for(&json!(chat))}]),
                false => json!([]),
            },
            || json!({"outcome":"sent"}),
        );
        let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
        let (mut socket, _, _) = pair(&fixture);
        let topic = create_saved_as(&mut socket, words.clone());
        wait_until("the launch", || {
            of(&calls.lock().unwrap(), "create_agent").len() == 2
        });
        let fixture = restarted(fixture, Some(socket_path.to_str().unwrap()));
        wait_until("the start's end", || start(&fixture, &topic).is_none());
        let calls = calls.lock().unwrap().clone();
        let creates = of(&calls, "create_agent");
        assert_eq!(creates.len(), if began { 2 } else { 3 });
        assert!(creates.last().unwrap()["prompt"].is_null());
        assert!(creates.last().unwrap()["task"].is_null());
        let chat = carried(&fixture, &topic);
        assert_eq!(of(&calls, "deliver_first")[0]["request"], chat.as_str());
    }
}

/// The app's process ends again while it asks for the first message, its worker gone: that is no
/// failure of the start, which the next one goes on with, saying so where the message is lost.
#[test]
fn a_second_restart_while_the_message_is_asked_for_fails_no_start() {
    // SAFETY: nextest runs each test in a process of its own, and nothing else runs yet.
    unsafe {
        std::env::set_var("VENDETTA_TEST_START_LOOK_MS", "20");
        std::env::set_var("VENDETTA_TEST_AGENT_WAITS_MS", "60000");
    }
    for saved in [true, false] {
        let directory = tempfile::tempdir().unwrap();
        let socket_path = directory.path().join("control.sock");
        let answers = Arc::new(AtomicBool::new(false));
        let there = answers.clone();
        let chat = Mutex::new(String::new());
        let calls = fake_control(socket_path.clone(), move |method, params| match method {
            "create_agent" if params["check_only"] == true => {
                *chat.lock().unwrap() = params["chat"].as_str().unwrap().to_owned();
                Some(Ok(
                    json!({"checked":true,"conversation_key":begun_for(&params["chat"])}),
                ))
            }
            // The launch never answers.
            "create_agent" => {
                Gate::default().pass();
                None
            }
            "prompts" if !there.load(Ordering::SeqCst) => None,
            "prompts" if saved => Some(Ok(json!({"prompts":[{"prompt":params["prompts"][0],
                "conversation_key":"c","delivery":"waiting","changed_ms":1,
                "origin":{"kind":"owner"},"text_hash":""}]}))),
            "prompts" => Some(Ok(json!({"prompts":[]}))),
            "list_agents" => {
                let chat = chat.lock().unwrap().clone();
                Some(Ok(
                    json!({"agents":[{"id":"a","chat":chat,"process_key":"proc-1",
                    "conversation_key":begun_for(&json!(chat))}]}),
                ))
            }
            "process_gone" => Some(Ok(json!({"gone":false}))),
            "deliver_first" => Some(Ok(json!({"outcome":"sent"}))),
            _ => None,
        });
        let control = socket_path.to_str().unwrap();
        let fixture = fixture_with(Some(control));
        let (mut socket, _, _) = pair(&fixture);
        let topic = create_saved(&mut socket);
        wait_until("the launch", || {
            of(&calls.lock().unwrap(), "create_agent").len() == 2
        });
        let fixture = restarted(fixture, Some(control));
        wait_until("the question", || {
            !of(&calls.lock().unwrap(), "prompts").is_empty()
        });
        fixture.stop.store(true, Ordering::Release);
        wait_until("the start's thread to stop", || {
            !fixture.hub.lock().run(&topic).unwrap().running
        });
        assert_eq!(start(&fixture, &topic).unwrap()["phase"], "launching");
        answers.store(true, Ordering::SeqCst);
        let fixture = restarted(fixture, Some(control));
        if saved {
            wait_until("the start's end", || start(&fixture, &topic).is_none());
        } else {
            wait_until("the failure", || {
                start(&fixture, &topic).unwrap()["phase"] == "failed"
            });
        }
        let calls = calls.lock().unwrap();
        assert_eq!(of(&calls, "create_agent").len(), 2, "no second agent");
        assert_eq!(of(&calls, "deliver_first").len(), usize::from(saved));
    }
}

#[test]
fn deleting_a_starting_chat_takes_its_saved_message_back() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = saving(
        socket_path.clone(),
        started,
        |_| json!([]),
        || {
            // sleep-ok: the stand-in worker's call waits a while for the agent, as a real one does
            thread::sleep(Duration::from_millis(100));
            json!({"outcome":"waiting"})
        },
    );
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let (mut socket, _, _) = pair(&fixture);
    let topic = create_saved(&mut socket);
    let chat = carried(&fixture, &topic);
    write(
        &mut socket,
        json!({"type":"agents","request":"d","action":"delete","args":{"topic":topic}}),
    );
    wait_until("the cancel", || {
        let calls = calls.lock().unwrap();
        of(&calls, "cancel_prompt")
            .iter()
            .any(|cancel| cancel["prompt"] == chat.as_str())
    });
}

/// The other computer is off for a moment as the chat is deleted.
#[test]
fn a_deleted_starts_message_is_cancelled_once_its_computer_answers() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let off = AtomicUsize::new(0);
    let calls = fake_control(socket_path.clone(), move |method, params| match method {
        "create_agent" if params["check_only"] == true => Some(Ok(
            json!({"checked":true,"conversation_key":begun_for(&params["chat"])}),
        )),
        "create_agent" => Some(Err("No room for another agent".into())),
        "cancel_prompt" if off.fetch_add(1, Ordering::SeqCst) == 0 => None,
        "cancel_prompt" => Some(Ok(json!({"prompt":params["prompt"],"cancelled":true}))),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let (mut socket, _, _) = pair(&fixture);
    let topic = create_saved(&mut socket);
    wait_until("the failed start", || {
        start(&fixture, &topic).is_some_and(|start| start["phase"] == "failed")
    });
    write(
        &mut socket,
        json!({"type":"agents","request":"d","action":"delete","args":{"topic":topic}}),
    );
    wait_until("the second cancel", || {
        of(&calls.lock().unwrap(), "cancel_prompt").len() == 2
    });
}

/// A voice note's launch whose answer is lost: its computer saved the words, and the agent runs.
/// `prompts` answers with `delivery` of it. The agent is listed at once, or after the start failed.
fn lost_launch(
    delivery: Option<&'static str>,
    at_once: bool,
    manager: bool,
    then: impl FnOnce(&Fixture, &mut Client, &str, &Mutex<Vec<(String, Value)>>),
) {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("speech.sock");
    let chat = Mutex::new(String::new());
    let stopped = AtomicBool::new(false);
    let listed = Arc::new(AtomicBool::new(at_once));
    let up = listed.clone();
    let calls = fake_control(socket_path.clone(), move |method, params| match method {
        "service_call" if params["method"] == "transcribe" => Some(Ok(
            json!({"text":"Ship the release","seconds":1,"cut":false}),
        )),
        "create_agent" if params["check_only"] == true => Some(Ok(json!({"checked":true}))),
        "create_agent" => {
            *chat.lock().unwrap() = params["chat"].as_str().unwrap().to_owned();
            None
        }
        "list_agents" if !up.load(Ordering::SeqCst) => Some(Ok(json!({"agents":[]}))),
        "list_agents" => {
            let chat = chat.lock().unwrap().clone();
            Some(Ok(
                json!({"agents":[{"id":"a","chat":chat,"process_key":"proc-1",
                "conversation_key":begun_for(&json!(chat))}]}),
            ))
        }
        "process_gone" => Some(Ok(json!({"gone":false}))),
        "prompts" => Some(Ok(match delivery {
            Some(delivery) => json!({"prompts":[{"prompt":params["prompts"][0],
                "conversation_key":"c","delivery":delivery,"changed_ms":1,
                "origin":{"kind":"owner"},"text_hash":""}]}),
            None => json!({"prompts":[]}),
        })),
        "cancel_prompt" => Some(Ok(json!({"prompt":params["prompt"],"cancelled":true}))),
        "deliver_first" => Some(Ok(json!({"outcome":"sent"}))),
        "list_history" => Some(Ok(json!({"agents":[]}))),
        "close_agent" => {
            stopped.store(true, Ordering::SeqCst);
            Some(Ok(json!({"id":params["id"],"terminated":true})))
        }
        // It works on the words already.
        "delete_agent" => Some(Ok(match stopped.load(Ordering::SeqCst) {
            true => json!({"agent":params["agent"],"deleted":true}),
            false => json!({"agent":params["agent"],"deleted":false,"rejected":true,
                "reason":"It is working"}),
        })),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let (mut socket, _, _) = pair(&fixture);
    let samples = 8_000u32;
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + samples * 2).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    wav.extend_from_slice(&8_000u32.to_le_bytes());
    wav.extend_from_slice(&16_000u32.to_le_bytes());
    wav.extend_from_slice(b"\x02\0\x10\0data");
    wav.extend_from_slice(&(samples * 2).to_le_bytes());
    wav.resize(wav.len() + samples as usize * 2, 0);
    write(
        &mut socket,
        json!({"type":"agents","request":"v","action":"create","args":{"cwd":"/tmp","project":"p",
            "provider":"claude","manager":manager,"attachments":[{"kind":"voice","mime":"audio/wav","data":STANDARD.encode(&wav)}]}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    let topic = reply["value"]["topic"].as_str().unwrap().to_owned();
    wait_until("the start's end", || {
        start(&fixture, &topic).is_none_or(|start| start["phase"] == "failed")
    });
    assert_eq!(start(&fixture, &topic).is_none(), at_once);
    listed.store(true, Ordering::SeqCst);
    then(&fixture, &mut socket, &topic, &calls);
}

#[test]
fn a_voice_note_sent_again_after_a_lost_launch_keeps_its_name() {
    lost_launch(None, false, false, |fixture, socket, topic, calls| {
        write(
            socket,
            json!({"type":"agents","request":"r","action":"retry","args":{"topic":topic}}),
        );
        wait_until("the start's end", || start(fixture, topic).is_none());
        let chat = carried(fixture, topic);
        let calls = calls.lock().unwrap().clone();
        assert_eq!(of(&calls, "deliver_first")[0]["request"], chat.as_str());
    });
}

/// The worker died after it began the agent: nothing fails, and no second one starts.
#[test]
fn a_launch_nobody_answered_goes_on_with_the_agent_it_began() {
    lost_launch(Some("waiting"), true, false, |fixture, _, topic, calls| {
        let read = Some(wire::Receipt::Read);
        assert_eq!(first(fixture, topic).receipt, read);
        let calls = calls.lock().unwrap().clone();
        let created = of(&calls, "create_agent").into_iter();
        let launches = created.filter(|call| call["check_only"] != true);
        assert_eq!(launches.count(), 1);
        assert!(of(&calls, "deliver_first")[0]["prompt"].is_null());
    });
}

/// Sent once more, a lost answer would offer Resend for a message that is saved.
#[test]
fn a_voice_note_a_lost_launch_saved_goes_from_there() {
    saved_goes_from_there(false);
}

#[test]
fn a_managers_voice_note_a_lost_launch_saved_goes_from_there() {
    saved_goes_from_there(true);
}

fn saved_goes_from_there(manager: bool) {
    // SAFETY: called first in a test, before it starts a thread; nextest gives each its own process.
    unsafe { std::env::set_var("VENDETTA_TEST_START_LOOK_MS", "20") };
    for (delivery, asked) in [("waiting", 1), ("read", 0)] {
        lost_launch(
            Some(delivery),
            false,
            manager,
            |fixture, socket, topic, calls| {
                write(
                    socket,
                    json!({"type":"agents","request":"r","action":"retry","args":{"topic":topic}}),
                );
                wait_until("the start's end", || start(fixture, topic).is_none());
                let read = Some(wire::Receipt::Read);
                assert_eq!(first(fixture, topic).receipt, read, "{delivery}");
                let calls = calls.lock().unwrap().clone();
                let delivered = of(&calls, "deliver_first");
                assert_eq!(delivered.len(), asked, "{delivery}");
                assert!(
                    delivered
                        .iter()
                        .all(|call| call["prompt"].is_null() && call["task"].is_null())
                );
            },
        );
    }
}

#[test]
fn deleting_a_chat_whose_launch_was_lost_ends_its_agent_and_message() {
    lost_launch(None, false, false, |fixture, socket, topic, calls| {
        let chat = carried(fixture, topic);
        write(
            socket,
            json!({"type":"agents","request":"d","action":"delete","args":{"topic":topic}}),
        );
        next_of(socket, "agents_result");
        wait_until("the agent's end", || {
            of(&calls.lock().unwrap(), "delete_agent").len() == 2
        });
        let calls = calls.lock().unwrap().clone();
        // At work already, it is stopped first.
        assert_eq!(of(&calls, "close_agent").len(), 1);
        let cancelled = of(&calls, "cancel_prompt");
        assert!(
            cancelled
                .iter()
                .all(|cancel| cancel["prompt"] == chat.as_str())
        );
        assert!(!cancelled.is_empty());
        assert_eq!(
            of(&calls, "delete_agent")[0]["agent"],
            begun_for(&json!(chat))
        );
    });
}

/// Claude stops at a dialog, and its owner quits it there. Only of a process does the worker say
/// that it is gone.
#[test]
fn an_agent_that_quits_at_its_first_dialog_fails_its_start() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let asked = AtomicUsize::new(0);
    let saved = Mutex::new(String::new());
    let calls = fake_control(socket_path.clone(), move |method, params| match method {
        "create_agent" if params["check_only"] == true => {
            *saved.lock().unwrap() = params["chat"].as_str().unwrap().to_owned();
            Some(Ok(
                json!({"checked":true,"conversation_key":begun_for(&params["chat"])}),
            ))
        }
        "create_agent" => started(params),
        "deliver_first" => {
            let chat = json!(saved.lock().unwrap().clone());
            Some(Ok(match asked.fetch_add(1, Ordering::SeqCst) {
                0 => {
                    json!({"outcome":"needs_you","reason":"A dialog in its terminal waits for you.",
                    "conversation_key":begun_for(&chat)})
                }
                _ if params["agent"] == "proc-1" => json!({"outcome":"gone",
                    "reason":"The agent exited before it took input"}),
                _ => {
                    // sleep-ok: the stand-in worker's call waits a while for the agent
                    thread::sleep(Duration::from_millis(100));
                    json!({"outcome":"waiting","reason":"The agent has not started yet"})
                }
            }))
        }
        "process_gone" => Some(Ok(json!({"gone":true}))),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let (mut socket, _, _) = pair(&fixture);
    let topic = create_saved(&mut socket);
    wait_until("the start's end", || {
        start(&fixture, &topic).is_none_or(|start| start["phase"] == "failed")
    });
    assert_eq!(
        start(&fixture, &topic).expect("a failed start")["retry"],
        true
    );
    let calls = calls.lock().unwrap().clone();
    let mut asked = of(&calls, "deliver_first").into_iter();
    assert!(asked.all(|call| call["agent"] == "proc-1"));
}

/// A create whose check nobody answered makes no chat, and leaves no message behind for one.
#[test]
fn a_check_without_an_answer_takes_its_message_back() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let tries = AtomicUsize::new(0);
    let calls = fake_control(socket_path.clone(), move |method, params| match method {
        "create_agent" => None,
        // The computer is back at the second try.
        "cancel_prompt" if tries.fetch_add(1, Ordering::SeqCst) == 0 => None,
        "cancel_prompt" => Some(Ok(json!({"prompt":params["prompt"],"cancelled":true}))),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"c","action":"create","args":{"cwd":"/tmp","project":"p",
            "provider":"claude","prompt":"Ship the release"}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert!(reply["value"]["topic"].is_null(), "{reply}");
    wait_until("the second cancel", || {
        of(&calls.lock().unwrap(), "cancel_prompt").len() > 1
    });
    let calls = calls.lock().unwrap().clone();
    let chat = &of(&calls, "create_agent")[0]["chat"];
    let cancelled = of(&calls, "cancel_prompt");
    assert!(cancelled.iter().all(|cancel| cancel["prompt"] == *chat));
}

/// On Auto the check names the computer, which has the first message: the start and its
/// Retry go there by its name.
#[test]
fn a_start_on_auto_keeps_the_computer_its_check_got() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), move |method, params| match method {
        "create_agent" if params["check_only"] == true => {
            Some(Ok(json!({"checked":true,"place":"studio"})))
        }
        "create_agent" => Some(Err("project_unreachable: it did not answer".into())),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    seed_harnesses(&fixture);
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"c","action":"create","args":{"project_id":"chats",
            "place":"auto","provider":"omp","prompt":"Hello"}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    let created: wire::CreatedAgent = serde_json::from_value(reply["value"].clone()).unwrap();
    let failed = || start(&fixture, &created.topic).is_some_and(|start| start["phase"] == "failed");
    wait_until("the start fails", failed);
    write(
        &mut socket,
        json!({"type":"agents","request":"r","action":"retry","args":{"topic":created.topic}}),
    );
    assert_eq!(next_of(&mut socket, "agents_result")["ok"], true);
    wait_until("the second start", || creates(&calls).len() == 2);
    let places: Vec<Value> = of(&calls.lock().unwrap(), "create_agent")
        .iter()
        .map(|create| create["place"].clone())
        .collect();
    assert_eq!(places, ["auto", "studio", "studio"]);
}

/// A check on Auto whose answer was lost may have saved the message on any computer.
#[test]
fn a_check_on_auto_without_an_answer_asks_every_computer_for_its_message() {
    let directory = tempfile::tempdir().unwrap();
    let socket_path = directory.path().join("control.sock");
    let calls = fake_control(socket_path.clone(), move |method, params| match method {
        "create_agent" => None,
        "list_workers" => Some(Ok(json!({"workers":[
            {"id":"00000000000000aa","name":"a","state":"linked"},
            {"id":"00000000000000bb","name":"b","state":"linked"}]}))),
        "cancel_prompt" => Some(Ok(json!({"prompt":params["prompt"],"cancelled":false}))),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    let (mut socket, _, _) = pair(&fixture);
    write(
        &mut socket,
        json!({"type":"agents","request":"c","action":"create","args":{"project_id":"chats",
            "place":"auto","provider":"claude","prompt":"Ship the release"}}),
    );
    let reply = next_of(&mut socket, "agents_result");
    assert!(reply["value"]["topic"].is_null(), "{reply}");
    let cancelled = || {
        let calls = calls.lock().unwrap();
        let mut names: Vec<String> = of(&calls, "cancel_prompt")
            .iter()
            .map(|cancel| cancel["prompt"].as_str().unwrap().to_owned())
            .collect();
        names.sort();
        names
    };
    wait_until("both cancels", || cancelled().len() == 2);
    let chat = of(&calls.lock().unwrap(), "create_agent")[0]["chat"].clone();
    let chat = chat.as_str().unwrap();
    let names = ["00000000000000aa", "00000000000000bb"]
        .map(|id| vendetta_protocol::worker_prompt(id, chat));
    assert_eq!(cancelled(), names);
}

type Calls = Arc<Mutex<Vec<(String, Value)>>>;

/// A saved first message whose agent is asked for by `deliver`, given how often and by which key.
fn saved_start(
    directory: &tempfile::TempDir,
    deliver: impl Fn(usize, &str, &Value) -> Value + Send + Sync + 'static,
) -> (Calls, Fixture) {
    let socket_path = directory.path().join("control.sock");
    let asked = AtomicUsize::new(0);
    let saved = Mutex::new(Value::Null);
    let calls = fake_control(socket_path.clone(), move |method, params| match method {
        "create_agent" if params["check_only"] == true => {
            *saved.lock().unwrap() = params["chat"].clone();
            Some(Ok(
                json!({"checked":true,"conversation_key":begun_for(&params["chat"])}),
            ))
        }
        "create_agent" => started(params),
        "deliver_first" => {
            let key = params["agent"].as_str().unwrap();
            let times = asked.fetch_add(1, Ordering::SeqCst);
            Some(Ok(deliver(times, key, &saved.lock().unwrap())))
        }
        "list_agents" => Some(Ok(
            json!({"agents":[{"id":"b","chat":*saved.lock().unwrap(),
            "process_key":"proc-2","conversation_key":begun_for(&saved.lock().unwrap())}]}),
        )),
        "cancel_prompt" => Some(Ok(json!({"prompt":params["prompt"],"cancelled":true}))),
        _ => None,
    });
    let fixture = fixture_with(Some(socket_path.to_str().unwrap()));
    (calls, fixture)
}

#[test]
fn an_agent_restarted_before_it_took_input_gets_its_first_message() {
    let directory = tempfile::tempdir().unwrap();
    let (calls, fixture) = saved_start(&directory, |_, key, _| match key {
        "proc-1" => json!({"outcome":"gone"}),
        _ => json!({"outcome":"sent"}),
    });
    let (mut socket, _, _) = pair(&fixture);
    let topic = create_saved(&mut socket);
    wait_until("the start's end", || start(&fixture, &topic).is_none());
    assert_eq!(first(&fixture, &topic).receipt, Some(wire::Receipt::Read));
    let calls = calls.lock().unwrap().clone();
    let asked = of(&calls, "deliver_first");
    assert_eq!(asked.last().unwrap()["agent"], "proc-2");
}

/// Once the start is over there is no Retry: the message says itself that it did not go.
#[test]
fn an_agent_that_quits_after_its_start_drops_its_first_message() {
    // SAFETY: nextest runs each test in a process of its own, and nothing else runs yet.
    unsafe { std::env::set_var("VENDETTA_TEST_AGENT_WAITS_MS", "300") };
    let directory = tempfile::tempdir().unwrap();
    let over = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let quits = over.clone();
    let (calls, fixture) = saved_start(&directory, move |_, _, _| {
        // sleep-ok: the stand-in worker's call waits a while for the agent
        thread::sleep(Duration::from_millis(50));
        match quits.load(Ordering::SeqCst) {
            true => json!({"outcome":"gone","reason":"The agent exited before it took input"}),
            false => json!({"outcome":"waiting"}),
        }
    });
    let (mut socket, _, _) = pair(&fixture);
    let topic = create_saved(&mut socket);
    wait_until("the start's end", || start(&fixture, &topic).is_none());
    assert_eq!(
        first(&fixture, &topic).receipt,
        Some(wire::Receipt::Waiting)
    );
    over.store(true, Ordering::SeqCst);
    wait_until("the message's end", || {
        first(&fixture, &topic).receipt == Some(wire::Receipt::Dropped)
    });
    assert_eq!(of(&calls.lock().unwrap(), "cancel_prompt").len(), 1);
}
