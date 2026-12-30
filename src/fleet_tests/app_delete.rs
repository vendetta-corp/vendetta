//! The coordinator's own app and Delete: its relayed connection declares
//! which of its chats are bound (`coordinator-app`'s `bound_topics`), so a
//! Delete through the worker it is relayed to deletes its chat too, another
//! worker's agent as well as that worker's own. A stand-in app, supervised by
//! the coordinator as its `app` plugin, answers for a chat of each. Deleted while
//! that app is away, their chats go once it is back, through the worker it is on,
//! but those of a conversation that runs again by then.

use super::*;
use std::os::unix::net::UnixStream;

/// The stand-in plugin the coordinator supervises: each connection to
/// `argv[1]` becomes one of the plugin's own to the coordinator, so the test
/// speaks as the coordinator's app. Ends when its stdin closes.
pub(super) const BRIDGE: &str = r#"
import os, socket, sys, threading
target = os.environ["VENDETTA_CONTROL_SOCKET"]
server = socket.socket(socket.AF_UNIX)
server.bind(sys.argv[1])
server.listen()
def pump(a, b):
    try:
        while True:
            data = a.recv(65536)
            if not data:
                break
            b.sendall(data)
    except OSError:
        pass
    for s in (a, b):
        try:
            s.shutdown(socket.SHUT_RDWR)
        except OSError:
            pass
def accept():
    while True:
        client, _ = server.accept()
        upstream = socket.socket(socket.AF_UNIX)
        upstream.connect(target)
        threading.Thread(target=pump, args=(client, upstream), daemon=True).start()
        threading.Thread(target=pump, args=(upstream, client), daemon=True).start()
threading.Thread(target=accept, daemon=True).start()
sys.stdin.read()
os._exit(0)
"#;

/// The coordinator's app's chats: `(conversation_key, process_key, thread)`.
pub(super) type Chats = Arc<Mutex<Vec<(String, String, String)>>>;

/// What the coordinator's app's chats are bound through.
const APP: &str = "coordinator-app";

/// A connection of the coordinator's app, through the coordinator to the
/// worker it is relayed to.
pub(super) fn connect(socket: &std::path::Path) -> vendetta_protocol_rt::Client {
    wait(
        || "the coordinator relays its app".into(),
        || {
            UnixStream::connect(socket).ok()?;
            vendetta_protocol_rt::Client::connect(socket, "app").ok()
        },
    )
}

/// A connection declaring `service`'s `bound_topics`, as a router service does.
fn serve_bound_topics(socket: &std::path::Path, service: &str) -> vendetta_protocol_rt::Client {
    let client = connect(socket);
    client
        .subscribe(&[vendetta_protocol::Topic::ServiceCalls])
        .unwrap();
    client
        .call(
            "set_services",
            json!({"services": [{"name": service, "methods": [
                {"name": "bound_topics", "callers": ["owner"], "deadline_ms": 5000, "max_calls": 4}
            ]}]}),
        )
        .unwrap();
    client
}

/// The next question which chats are bound, unless none comes `within` this.
pub(super) fn asked(
    client: &vendetta_protocol_rt::Client,
    name: &str,
    within: Duration,
) -> Option<(u64, Value)> {
    let Ok(Some(vendetta_protocol::Event::ServiceCall { call, service })) =
        client.next_event(within)
    else {
        return None;
    };
    assert_eq!(service, name);
    let taken = client.call("service_take", json!({"call": call})).unwrap();
    Some((call, taken["args"].clone()))
}

pub(super) fn answer(
    client: &vendetta_protocol_rt::Client,
    (call, args): (u64, Value),
    chats: &Chats,
) {
    let topics: Vec<Value> = chats
        .lock()
        .unwrap()
        .iter()
        .filter(|(conversation, process, _)| {
            args["conversation_key"] == conversation.as_str()
                && args["process_key"]
                    .as_str()
                    .is_none_or(|asked| asked == process)
        })
        .map(|(_, process, thread)| {
            json!({"account": "native", "owner": "owner",
                "destination": {"channel": "owner", "thread": thread},
                "platform": "app", "name": "Chat", "process_key": process})
        })
        .collect();
    client
        .call(
            "service_reply",
            json!({"call": call, "result": {"topics": topics}}),
        )
        .unwrap();
}

pub(super) fn answer_calls(client: &vendetta_protocol_rt::Client, name: &str, chats: &Chats) {
    if let Some(question) = asked(client, name, Duration::from_millis(100)) {
        answer(client, question, chats);
    }
}

#[test]
fn the_coordinators_app_chat_of_a_deleted_agent_is_deleted_on_its_worker() {
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (bridge, socket) = (
        scratch.path().join("bridge.py"),
        scratch.path().join("app.sock"),
    );
    std::fs::write(&bridge, BRIDGE).unwrap();
    let coordinator = Coordinator::start(&format!(
        "[plugins.app]\ncommand = [\"python3\", {:?}, {:?}]\n",
        bridge.to_str().unwrap(),
        socket.to_str().unwrap()
    ));
    let (a, b) = (Worker::start("a", ""), Worker::start("b", ""));
    // A, enrolled first, is the Master's worker: the app is relayed to it.
    let a_id = a.join(&coordinator, "a");
    let b_id = b.join(&coordinator, "b");

    let chats: Chats = Arc::default();
    let app = connect(&socket);
    let stop = Arc::new(AtomicBool::new(false));
    // A chat bound once the plan of its deletion was read twice, before it is carried out.
    let late: Chats = Arc::default();
    // The process whose chat goes to another, `(from, to)`, once a plan read it.
    let moving: Arc<Mutex<Option<(String, String)>>> = Arc::default();
    let answering = {
        let (chats, late, stop) = (chats.clone(), late.clone(), stop.clone());
        let moving = moving.clone();
        let socket = socket.clone();
        // Its own connection, as the router's service is apart from the router.
        let service = serve_bound_topics(&socket, APP);
        thread::spawn(move || {
            let mut asked_of_late = 0;
            while !stop.load(Ordering::Acquire) {
                let Some(question) = asked(&service, APP, Duration::from_millis(100)) else {
                    continue;
                };
                let mut late = late.lock().unwrap();
                let process = question.1["process_key"].clone();
                answer(&service, question, &chats);
                if late.iter().any(|(_, its, _)| process == its.as_str()) {
                    asked_of_late += 1;
                    if asked_of_late == 2 {
                        chats.lock().unwrap().append(&mut late);
                    }
                }
                let mut moving = moving.lock().unwrap();
                if let Some((_, to)) = moving.take_if(|(from, _)| process == from.as_str()) {
                    for (_, its, _) in chats.lock().unwrap().iter_mut() {
                        if process == its.as_str() {
                            its.clone_from(&to);
                        }
                    }
                }
            }
        })
    };
    // The worker lists it as a service it asks.
    wait(
        || "A lists the coordinator's app's service".into(),
        || {
            a.call("services", json!({}))["services"]
                .as_array()?
                .iter()
                .any(|service| service["name"] == "coordinator-app")
                .then_some(())
        },
    );

    // An agent on B and one on A, each with a chat in the coordinator's app.
    let project = b.0.dir.join("b-project");
    std::fs::create_dir_all(project.join(".git")).unwrap();
    let theirs = b.0.start_agent(&project, "app-delete-b");
    let ours = a.0.start_agent(&a.0.dir, "app-delete-a");
    let listed = |worker: Option<&str>, pid: u32| {
        let found = a.call("list_agents", json!({}))["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|listed| match worker {
                Some(id) => listed["worker"]["id"] == id && listed["worker"]["pid"] == pid,
                None => listed["worker"].is_null() && listed["pid"] == pid,
            })
            .cloned()?;
        (found["state"] == "idle").then_some(found)
    };
    let on_b = wait(
        || "A lists B's agent idle".into(),
        || listed(Some(&b_id), theirs.pid),
    );
    let mut on_a = wait(
        || "A lists its agent idle".into(),
        || listed(None, ours.pid),
    );
    // As the app has it.
    vendetta_protocol::computers::name(&a_id, &mut on_a);
    for (agent, thread, bound) in [(&on_b, "t1", &chats), (&on_a, "t2", &late)] {
        bound.lock().unwrap().push((
            agent["conversation_key"].as_str().unwrap().to_owned(),
            agent["process_key"].as_str().unwrap().to_owned(),
            thread.to_owned(),
        ));
    }

    // Deleted from the coordinator's app, as its Delete asks A.
    for (agent, thread) in [(&on_b, "t1"), (&on_a, "t2")] {
        let conversation = agent["conversation_key"].as_str().unwrap();
        let deleted = app
            .call("delete_agent", json!({"agent": conversation}))
            .unwrap_or_else(|error| panic!("deleting {thread}: {error:#}"));
        assert_eq!(deleted["deleted"], true, "{deleted}");
        assert_eq!(deleted["topics"], 1, "{deleted}");
        // A's journal holds its chat's deletion, for its router alone.
        let requests = app.call("deletions_list", json!({})).unwrap();
        // One alone, though the coordinator asks A for the same meanwhile.
        let mut of_it = requests["requests"].as_array().unwrap().clone();
        of_it.retain(|request| request["conversation_key"] == conversation);
        let [request] = &of_it[..] else {
            panic!("{requests}")
        };
        assert_eq!(request["topics"].as_array().unwrap().len(), 1, "{request}");
        let topic = &request["topics"][0];
        assert_eq!(topic["service"], "coordinator-app", "{request}");
        assert_eq!(topic["destination"]["thread"], thread, "{request}");
        assert_eq!(request["process_exited"], true, "{request}");
        assert_eq!(request["state"], "ready", "{request}");
    }
    assert!(!theirs.alive() && !ours.alive());

    // Its chat goes to a process the conversation runs in again before the plan is carried out:
    // nothing of it is deleted.
    let again = a.0.start_agent(&a.0.dir, "app-delete-again");
    let mut on_a = wait(
        || "A lists its second agent idle".into(),
        || listed(None, again.pid),
    );
    vendetta_protocol::computers::name(&a_id, &mut on_a);
    let key = |name: &str| on_a[name].as_str().unwrap().to_owned();
    let (conversation, from) = (key("conversation_key"), key("process_key"));
    let to = on_b["process_key"].as_str().unwrap().to_owned();
    (chats.lock().unwrap()).push((conversation.clone(), from.clone(), "t4".into()));
    *moving.lock().unwrap() = Some((from, to));
    let refused = app
        .call("delete_agent", json!({"agent": conversation}))
        .unwrap();
    assert_ne!(refused["deleted"], true, "{refused}");
    let told = vendetta_protocol::rpc::deletions::STOPPED_NOT_DELETED;
    assert!(refused.to_string().contains(told), "{refused}");
    assert!(moving.lock().unwrap().is_none());
    let requests = app.call("deletions_list", json!({})).unwrap();
    assert!(!requests.to_string().contains(&conversation), "{requests}");

    // Deleted on B itself, as its chooser or auto-delete does: B tells the
    // coordinator, and A deletes the app's chat as well.
    let other = b.0.start_agent(&project, "app-delete-b2");
    let on_b = wait(
        || "A lists B's second agent idle".into(),
        || listed(Some(&b_id), other.pid),
    );
    let conversation = on_b["conversation_key"].as_str().unwrap().to_owned();
    chats.lock().unwrap().push((
        conversation.clone(),
        on_b["process_key"].as_str().unwrap().to_owned(),
        "t3".into(),
    ));
    let own = vendetta_protocol::worker_identity(&conversation)
        .unwrap()
        .1
        .to_owned();
    let deleted = b.owner("delete_agent", json!({"agent": own}));
    assert_eq!(deleted["deleted"], true, "{deleted}");
    let request = wait(
        || "A's journal holds the app's chat of B's deletion".into(),
        || {
            app.call("deletions_list", json!({})).unwrap()["requests"]
                .as_array()?
                .iter()
                .find(|request| request["conversation_key"] == conversation.as_str())
                .cloned()
        },
    );
    assert_eq!(
        request["topics"][0]["service"], "coordinator-app",
        "{request}"
    );
    assert_eq!(
        request["topics"][0]["destination"]["thread"], "t3",
        "{request}"
    );
    stop.store(true, Ordering::Release);
    answering.join().unwrap();
}

#[test]
fn chats_of_agents_deleted_while_the_coordinators_app_is_away_go_once_it_is_back() {
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (bridge, socket) = (
        scratch.path().join("bridge.py"),
        scratch.path().join("app.sock"),
    );
    std::fs::write(&bridge, BRIDGE).unwrap();
    let coordinator = Coordinator::start(&format!(
        "[plugins.app]\ncommand = [\"python3\", {:?}, {:?}]\n",
        bridge.to_str().unwrap(),
        socket.to_str().unwrap()
    ));
    let (a, b) = (Worker::start("a", ""), Worker::start("b", ""));
    // The app is relayed to A, once it connects.
    let a_id = a.join(&coordinator, "a");
    let b_id = b.join(&coordinator, "b");
    let project = b.0.dir.join("b-project");
    std::fs::create_dir_all(project.join(".git")).unwrap();

    // One deleted on B and one on A, the worker the app is relayed to.
    let chats: Chats = Arc::default();
    let mut gone = Vec::new();
    for (worker, id, folder, thread) in [
        (&b, &b_id, project.as_path(), "t1"),
        (&a, &a_id, a.0.dir.as_path(), "t2"),
    ] {
        let agent = worker.0.start_agent(folder, &format!("app-away-{thread}"));
        let listed = wait(
            || format!("the agent of {thread} listed idle"),
            || {
                worker.call("list_agents", json!({}))["agents"]
                    .as_array()?
                    .iter()
                    .find(|listed| listed["worker"].is_null() && listed["pid"] == agent.pid)
                    .filter(|listed| listed["state"] == "idle")
                    .cloned()
            },
        );
        let own = listed["conversation_key"].as_str().unwrap();
        // As the app bound them: each with its worker's id.
        let seen = |key: &Value| vendetta_protocol::worker_key(id, key.as_str().unwrap()).unwrap();
        let conversation = seen(&listed["conversation_key"]);
        chats.lock().unwrap().push((
            conversation.clone(),
            seen(&listed["process_key"]),
            thread.to_owned(),
        ));
        let deleted = worker.owner("delete_agent", json!({"agent": own}));
        assert_eq!(deleted["deleted"], true, "{deleted}");
        gone.push((conversation, thread));
    }

    // The app comes back, its chats of both with it.
    let app = connect(&socket);
    let service = serve_bound_topics(&socket, APP);
    let requests = wait(
        || {
            format!(
                "A's journal holds the app's chats of both deletions, ready: {}",
                app.call("deletions_list", json!({})).unwrap()
            )
        },
        || {
            answer_calls(&service, APP, &chats);
            let listed = app.call("deletions_list", json!({})).unwrap();
            gone.iter()
                .map(|(conversation, _)| {
                    // A's own delete made one of no chat, as the app was away.
                    listed["requests"]
                        .as_array()?
                        .iter()
                        .find(|request| {
                            request["conversation_key"] == conversation.as_str()
                                && request["topics"][0].is_object()
                                && request["state"] == "ready"
                        })
                        .cloned()
                })
                .collect::<Option<Vec<_>>>()
        },
    );
    for (request, (_, thread)) in requests.iter().zip(&gone) {
        assert_eq!(
            request["topics"][0]["service"], "coordinator-app",
            "{request}"
        );
        assert_eq!(
            request["topics"][0]["destination"]["thread"], *thread,
            "{request}"
        );
    }
}

#[test]
fn chats_go_through_the_worker_the_app_is_on_though_the_masters_links_later() {
    // The app starts without the Master's worker's devices: it links later, and takes the
    // app back no sooner than this test ends.
    timers(&[("ADOPT_DEVICES", "0"), ("RELAY_BACK", "600000")]);
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (bridge, socket) = (
        scratch.path().join("bridge.py"),
        scratch.path().join("app.sock"),
    );
    std::fs::write(&bridge, BRIDGE).unwrap();
    let coordinator = Coordinator::start(&format!(
        "master_worker = \"a\"\n[plugins.app]\ncommand = [\"python3\", {:?}, {:?}]\n",
        bridge.to_str().unwrap(),
        socket.to_str().unwrap()
    ));
    let (a, b) = (Worker::start("a", ""), Worker::start("b", ""));
    // B links first, so the app is relayed to it, and is there still when the
    // Master's worker, which it would go to if it started now, links.
    b.join(&coordinator, "b");
    let app = connect(&socket);
    let service = serve_bound_topics(&socket, APP);
    let a_id = a.join(&coordinator, "a");
    // The app's voice connection, opened now, goes to B too.
    let voice = connect(&socket);
    voice
        .call(
            "set_services",
            json!({"services": [{"name": "voice", "methods": [{"name": "start"}]}]}),
        )
        .unwrap();

    let agent = a.0.start_agent(&a.0.dir, "app-delete-late");
    let listed = wait(
        || "A lists its agent idle".into(),
        || {
            a.call("list_agents", json!({}))["agents"]
                .as_array()?
                .iter()
                .find(|listed| listed["worker"].is_null() && listed["pid"] == agent.pid)
                .filter(|listed| listed["state"] == "idle")
                .cloned()
        },
    );
    let seen =
        |name: &str| vendetta_protocol::worker_key(&a_id, listed[name].as_str().unwrap()).unwrap();
    let conversation = seen("conversation_key");
    let chats: Chats = Arc::default();
    chats
        .lock()
        .unwrap()
        .push((conversation.clone(), seen("process_key"), "t1".into()));
    let deleted = a.owner("delete_agent", json!({"agent": listed["conversation_key"]}));
    assert_eq!(deleted["deleted"], true, "{deleted}");
    let request = wait(
        || "B's journal holds the app's chat of A's deletion".into(),
        || {
            answer_calls(&service, APP, &chats);
            app.call("deletions_list", json!({})).unwrap()["requests"]
                .as_array()?
                .iter()
                .find(|request| request["conversation_key"] == conversation.as_str())
                .cloned()
        },
    );
    assert_eq!(
        request["topics"][0]["service"], "coordinator-app",
        "{request}"
    );
}

/// The conversations the coordinator keeps until its app's chats of them are
/// deleted.
fn waiting(coordinator: &Coordinator) -> Vec<String> {
    let path = coordinator
        .world
        .run(vendetta_coordinator::coordinator::state_directory)
        .join("deleted-chats.json");
    let kept: Vec<Value> = std::fs::read(path)
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or_default();
    kept.iter()
        .map(|one| one["conversation"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn a_conversation_resumed_on_its_worker_before_the_app_is_back_keeps_its_chat() {
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (bridge, socket) = (
        scratch.path().join("bridge.py"),
        scratch.path().join("app.sock"),
    );
    std::fs::write(&bridge, BRIDGE).unwrap();
    let coordinator = Coordinator::start(&format!(
        "[plugins.app]\ncommand = [\"python3\", {:?}, {:?}]\n",
        bridge.to_str().unwrap(),
        socket.to_str().unwrap()
    ));
    let (a, b) = (Worker::start("a", ""), Worker::start("b", ""));
    a.join(&coordinator, "a");
    let b_id = b.join(&coordinator, "b");
    let project = b.0.dir.join("b-project");
    std::fs::create_dir_all(project.join(".git")).unwrap();
    // As A lists B's agent, once idle.
    let listed = |pid: u32| {
        wait(
            || "A lists B's agent idle".into(),
            || {
                a.call("list_agents", json!({}))["agents"]
                    .as_array()?
                    .iter()
                    .find(|listed| {
                        listed["worker"]["id"] == b_id.as_str() && listed["worker"]["pid"] == pid
                    })
                    .filter(|listed| listed["state"] == "idle")
                    .cloned()
            },
        )
    };

    let first = b.0.start_agent(&project, "app-delete-resumed");
    let conversation = listed(first.pid)["conversation_key"]
        .as_str()
        .unwrap()
        .to_owned();
    let own = vendetta_protocol::worker_identity(&conversation).unwrap().1;
    let deleted = b.owner("delete_agent", json!({"agent": own}));
    assert_eq!(deleted["deleted"], true, "{deleted}");
    wait(
        || "the coordinator keeps the deletion".into(),
        || (waiting(&coordinator) == [conversation.clone()]).then_some(()),
    );
    // Resumed on B while the app is still away, with a chat of its own.
    let again = b.0.start_agent(&project, "app-delete-resumed");
    let resumed = listed(again.pid);
    assert_eq!(resumed["conversation_key"], conversation.as_str());
    let chats: Chats = Arc::new(Mutex::new(vec![(
        conversation.clone(),
        resumed["process_key"].as_str().unwrap().to_owned(),
        "t1".into(),
    )]));

    let app = connect(&socket);
    let service = serve_bound_topics(&socket, APP);
    wait(
        || "the coordinator settles the deletion".into(),
        || {
            answer_calls(&service, APP, &chats);
            waiting(&coordinator).is_empty().then_some(())
        },
    );
    let requests = app.call("deletions_list", json!({})).unwrap();
    assert!(
        !requests["requests"]
            .as_array()
            .unwrap()
            .iter()
            .any(|request| request["conversation_key"] == conversation.as_str()),
        "{requests}"
    );
}

/// B is asked to delete it over the coordinator's link, and tells of it all the
/// same: the coordinator only passed on another worker's Delete.
#[test]
fn a_delete_from_another_worker_of_a_conversation_with_chats_alone_reaches_the_app() {
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let path = |name: &str| scratch.path().join(name);
    let (bridge, socket, theirs) = (path("bridge.py"), path("app.sock"), path("chats.sock"));
    std::fs::write(&bridge, BRIDGE).unwrap();
    let plugin = |name: &str, socket: &std::path::Path| {
        format!(
            "[plugins.{name}]\ncommand = [\"python3\", {:?}, {:?}]\n",
            bridge.to_str().unwrap(),
            socket.to_str().unwrap()
        )
    };
    let coordinator = Coordinator::start(&plugin("app", &socket));
    let (a, b) = (
        Worker::start("a", ""),
        Worker::start("b", &plugin("chats", &theirs)),
    );
    a.join(&coordinator, "a");
    let b_id = b.join(&coordinator, "b");

    // Its agent and history entry are gone; B's own plugin holds a chat of it,
    // and so does the coordinator's app, which is away.
    let own = vendetta_protocol::conversation_key("boot", "fixture", 7, "11", "aged-out");
    let process = vendetta_protocol::process_key("boot", "fixture", 7, "11");
    let wrapped = |key: &str| vendetta_protocol::worker_key(&b_id, key).unwrap();
    let on_b: Chats = Arc::new(Mutex::new(vec![(
        own.clone(),
        process.clone(),
        "t1".into(),
    )]));
    let stop = Arc::new(AtomicBool::new(false));
    let answering = {
        let (stop, service) = (stop.clone(), serve_bound_topics(&theirs, "chats"));
        thread::spawn(move || {
            while !stop.load(Ordering::Acquire) {
                answer_calls(&service, "chats", &on_b);
            }
        })
    };
    let deleted = a.owner("delete_agent", json!({"agent": wrapped(&own)}));
    assert_eq!(deleted["deleted"], true, "{deleted}");
    assert_eq!(deleted["topics"], 1, "{deleted}");
    stop.store(true, Ordering::Release);
    answering.join().unwrap();

    let chats: Chats = Arc::new(Mutex::new(vec![(
        wrapped(&own),
        wrapped(&process),
        "t2".into(),
    )]));
    let app = connect(&socket);
    let service = serve_bound_topics(&socket, APP);
    let request = wait(
        || "A's journal holds the app's chat of it".into(),
        || {
            answer_calls(&service, APP, &chats);
            app.call("deletions_list", json!({})).unwrap()["requests"]
                .as_array()?
                .iter()
                .find(|request| request["conversation_key"] == wrapped(&own).as_str())
                .cloned()
        },
    );
    assert_eq!(request["topics"][0]["service"], APP, "{request}");
    assert_eq!(
        request["topics"][0]["destination"]["thread"], "t2",
        "{request}"
    );
}

/// A worker with a plugin that has chats, for a test to answer as.
pub(super) fn with_chats() -> (Worker, vendetta_protocol_rt::Client, tempfile::TempDir) {
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let path = |name: &str| scratch.path().join(name);
    let (bridge, socket) = (path("bridge.py"), path("chats.sock"));
    std::fs::write(&bridge, BRIDGE).unwrap();
    let worker = Worker::start(
        "a",
        &format!(
            "[plugins.chats]\ncommand = [\"python3\", {:?}, {:?}]\n",
            bridge.to_str().unwrap(),
            socket.to_str().unwrap()
        ),
    );
    let service = serve_bound_topics(&socket, "chats");
    (worker, service, scratch)
}

/// The conversation of a process that neither runs nor is in the history, with
/// a chat: that alone is left of it.
fn only_a_chat(chats: &Chats, name: &str) -> String {
    let process = vendetta_protocol::process_key("boot", "fixture", 7, "11");
    let key = vendetta_protocol::conversation_key("boot", "fixture", 7, "11", name);
    let chat = (key.clone(), process, format!("chat-{name}"));
    chats.lock().unwrap().push(chat);
    key
}

/// An idle agent, with a chat.
fn idle_with_a_chat(worker: &Worker, chats: &Chats, name: &str) -> (crate::world::Agent, String) {
    let agent = worker.0.start_agent(&worker.0.dir, name);
    let listed = wait(
        || format!("{name} listed idle"),
        || {
            worker.call("list_agents", json!({}))["agents"]
                .as_array()?
                .iter()
                .find(|listed| listed["pid"] == agent.pid && listed["state"] == "idle")
                .cloned()
        },
    );
    let text = |field: &str| listed[field].as_str().unwrap().to_owned();
    let key = text("conversation_key");
    let chat = (key.clone(), text("process_key"), format!("chat-{name}"));
    chats.lock().unwrap().push(chat);
    (agent, key)
}

/// An exited conversation of the history, with a chat.
pub(super) fn exited_with_a_chat(worker: &Worker, chats: &Chats, name: &str) -> String {
    let (agent, key) = idle_with_a_chat(worker, chats, name);
    agent.kill();
    wait(
        || format!("{name} in the history as exited"),
        || {
            worker.call("list_history", json!({"conversation_key": key}))["entries"]
                .as_array()?
                .iter()
                .any(|entry| entry["conversation_key"] == key.as_str() && entry["exited"] == true)
                .then_some(())
        },
    );
    key
}

/// Deletes `key` as the owner at `terminal`, one of each for two at once.
fn delete(worker: &Worker, terminal: &crate::world::Agent, key: &str) {
    let deleted = worker
        .0
        .as_agent(terminal, "delete_agent", json!({"agent": key}))
        .unwrap();
    assert_eq!(deleted["deleted"], true, "{deleted}");
}

/// The deletions of `key`'s chats, as their plugin's router reads them.
pub(super) fn deletions_of(service: &vendetta_protocol_rt::Client, key: &str) -> Vec<Value> {
    let listed = service.call("deletions_list", json!({})).unwrap();
    let mut requests = listed["requests"].as_array().unwrap().clone();
    requests.retain(|request| request["conversation_key"] == key);
    requests
}

/// The same chats are deleted by two at once, as by a Delete and by the
/// coordinator that hears of it: the second waits for the first, then sees
/// that they go.
#[test]
fn two_deletions_of_the_same_chats_at_once_are_one() {
    let chats: Chats = Arc::default();
    let (worker, service, _scratch) = with_chats();
    at_once(
        &worker,
        &service,
        &chats,
        ["alone", "twice"].map(|name| only_a_chat(&chats, name)),
    );
    at_once(
        &worker,
        &service,
        &chats,
        ["ended-alone", "ended-twice"].map(|name| exited_with_a_chat(&worker, &chats, name)),
    );
}

/// A `/clear` left a chat, and its process ended in the next conversation: deleting that
/// chat leaves the next one in the history, and what is marked by the process.
#[test]
fn deleting_a_chat_left_by_a_clear_keeps_the_conversation_after_it() {
    let chats: Chats = Arc::default();
    let (worker, service, _scratch) = with_chats();
    let (agent, left) = idle_with_a_chat(&worker, &chats, "left");
    let process = chats.lock().unwrap()[0].1.clone();
    worker.0.status(&agent, json!({"session_id": "next"}));
    let next = wait(
        || "its next conversation listed".into(),
        || {
            let listed = worker.call("list_agents", json!({}));
            let mut agents = listed["agents"].as_array()?.iter();
            let next = agents.find(|agent| agent["session_id"] == "next")?;
            next["conversation_key"].as_str().map(str::to_owned)
        },
    );
    agent.kill();
    let entry = || {
        let listed = worker.call("list_history", json!({"conversation_key": next}));
        let entry = listed["entries"].as_array()?.first()?.clone();
        (entry["exited"] == true).then_some(entry)
    };
    wait(|| "the next one in the history as exited".into(), entry);
    let kept = |change: &dyn Fn(&mut std::collections::BTreeSet<String>)| {
        worker.0.run(|| {
            vendetta_agents::agents::kept::update(|kept| {
                change(kept);
                Ok(kept.clone())
            })
            .unwrap()
        })
    };
    kept(&|kept| {
        kept.insert(process.clone());
    });

    thread::scope(|scope| {
        let asked = json!({"agent": left, "exited": true});
        let deleting = scope.spawn(|| worker.try_owner("delete_agent", asked));
        while !deleting.is_finished() {
            answer_calls(&service, "chats", &chats);
        }
        let deleted = deleting.join().unwrap().unwrap();
        assert_eq!(deleted["deleted"], true, "{deleted}");
        assert_eq!(deleted["topics"], 1, "{deleted}");
    });
    assert_eq!(deletions_of(&service, &left).len(), 1);
    let listed = worker.call("list_history", json!({"conversation_key": left}));
    assert_eq!(listed["entries"], json!([]), "{listed}");
    assert!(entry().is_some(), "the next conversation went too");
    assert!(kept(&|_| {}).contains(&process));
}

/// Deletes `alone`, then `twice` two times at once: the second waits for the
/// first, finds nothing left, and says it is gone.
fn at_once(
    worker: &Worker,
    service: &vendetta_protocol_rt::Client,
    chats: &Chats,
    [alone, twice]: [String; 2],
) {
    let terminals = [worker.0.owner(), worker.0.owner()];
    thread::scope(|scope| {
        // One deletion's last question comes once it saw that no other deletes
        // these chats, right before it starts.
        let first = scope.spawn(|| delete(worker, &terminals[0], &alone));
        let mut questions = 0;
        while !first.is_finished() {
            if let Some(question) = asked(service, "chats", Duration::from_millis(100)) {
                questions += 1;
                answer(service, question, chats);
            }
        }
        assert!(questions > 0);

        // The second is asked for while the first waits right there.
        let first = scope.spawn(|| delete(worker, &terminals[0], &twice));
        let mut last = None;
        for _ in 0..questions {
            if let Some(question) = last.take() {
                answer(service, question, chats);
            }
            last = asked(service, "chats", WAIT);
            assert!(last.is_some(), "it asks less than the one before");
        }
        let second = scope.spawn(|| delete(worker, &terminals[1], &twice));
        while !second.is_finished()
            && let Some(question) = asked(service, "chats", Duration::from_secs(1))
        {
            answer(service, question, chats);
        }
        let waits = !second.is_finished();
        answer(service, last.unwrap(), chats);
        while !(first.is_finished() && second.is_finished()) {
            answer_calls(service, "chats", chats);
        }
        assert!(waits, "both deleted the same chats at once");
    });
    let requests = deletions_of(service, &twice);
    let [request] = &requests[..] else {
        panic!("{requests:?}")
    };
    assert_eq!(request["state"], "ready", "{request}");
}

#[test]
fn a_second_deletion_finds_nothing_left_whenever_the_first_ones_chats_go() {
    let chats: Chats = Arc::default();
    let (worker, service, _scratch) = with_chats();
    let owner = worker.0.owner();
    // The chat goes right after the second Delete's first question was answered,
    // then in another conversation after its second, and so on.
    for nth in 1.. {
        let key = only_a_chat(&chats, &format!("gone-{nth}"));
        let mut questions = 0;
        thread::scope(|scope| {
            let first = scope.spawn(|| delete(&worker, &owner, &key));
            while !first.is_finished() {
                answer_calls(&service, "chats", &chats);
            }
            let requests = deletions_of(&service, &key);
            let [request] = &requests[..] else {
                panic!("{requests:?}")
            };
            let second = scope.spawn(|| delete(&worker, &owner, &key));
            while !second.is_finished() {
                let Some(question) = asked(&service, "chats", Duration::from_millis(100)) else {
                    continue;
                };
                questions += 1;
                if questions != nth {
                    answer(&service, question, &chats);
                    continue;
                }
                let bound = Arc::new(Mutex::new(chats.lock().unwrap().clone()));
                for (expected, next) in [("ready", "uncertain"), ("uncertain", "deleted")] {
                    let step = json!({"id": request["id"], "expected": expected, "next": next});
                    service.call("deletions_transition", step).unwrap();
                }
                chats.lock().unwrap().retain(|(chat, ..)| *chat != key);
                answer(&service, question, &bound);
            }
        });
        if questions < nth {
            assert!(nth > 1, "the second Delete asked nothing");
            break;
        }
    }
}

#[test]
fn two_deletions_of_a_running_agent_at_once_both_say_it_is_gone() {
    let chats: Chats = Arc::default();
    let (worker, service, _scratch) = with_chats();
    let terminals = [worker.0.owner(), worker.0.owner()];
    // Each time they meet elsewhere: both listed it as running, mostly.
    for time in 0..4 {
        let (agent, key) = idle_with_a_chat(&worker, &chats, &format!("running-{time}"));
        thread::scope(|scope| {
            let both = terminals
                .each_ref()
                .map(|terminal| scope.spawn(|| delete(&worker, terminal, &key)));
            while !both.iter().all(|one| one.is_finished()) {
                answer_calls(&service, "chats", &chats);
            }
        });
        assert!(!agent.alive());
        let requests = deletions_of(&service, &key);
        assert_eq!(requests.len(), 1, "{requests:?}");
    }
}

/// Its Delete has its turn as it comes to the chats, and never waits for itself.
#[test]
fn a_conversation_with_only_its_chats_left_goes_unless_kept() {
    let chats: Chats = Arc::default();
    let (worker, service, _scratch) = with_chats();
    let owner = worker.0.owner();
    let key = only_a_chat(&chats, "left");
    thread::scope(|scope| {
        let asked = json!({"agent": key, "unless_kept": true});
        let deleting = scope.spawn(|| worker.0.as_agent(&owner, "delete_agent", asked));
        while !deleting.is_finished() {
            answer_calls(&service, "chats", &chats);
        }
        let deleted = deleting.join().unwrap().unwrap();
        assert_eq!(deleted["deleted"], true, "{deleted}");
        assert_eq!(deleted["topics"], 1, "{deleted}");
    });
    assert_eq!(deletions_of(&service, &key).len(), 1);
}

/// A chat bound during the first try goes, before the next plan, with the process the
/// conversation runs in again.
#[test]
fn a_chat_that_came_and_went_with_a_resumed_agent_stops_its_deletion() {
    resumed_while_deleted(true);
}

/// The conversation runs again by the next plan, its new chat still with the process that ended.
#[test]
fn a_conversation_resumed_between_two_tries_is_not_deleted() {
    resumed_while_deleted(false);
}

fn resumed_while_deleted(chat_moves: bool) {
    const SESSION: &str = "app-delete-resumed";
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (bridge, socket) = (
        scratch.path().join("bridge.py"),
        scratch.path().join("app.sock"),
    );
    std::fs::write(&bridge, BRIDGE).unwrap();
    let coordinator = Coordinator::start(&format!(
        "[plugins.app]\ncommand = [\"python3\", {:?}, {:?}]\n",
        bridge.to_str().unwrap(),
        socket.to_str().unwrap()
    ));
    let a = Worker::start("a", "");
    let a_id = a.join(&coordinator, "a");
    let app = connect(&socket);
    let service = serve_bound_topics(&socket, APP);
    wait(
        || "A lists the coordinator's app's service".into(),
        || {
            a.call("services", json!({}))["services"]
                .as_array()?
                .iter()
                .any(|service| service["name"] == APP)
                .then_some(())
        },
    );
    let listed = |pid: u32| {
        a.call("list_agents", json!({}))["agents"]
            .as_array()?
            .iter()
            .find(|listed| listed["pid"] == pid && listed["state"] == "idle")
            .cloned()
    };
    let first = a.0.start_agent(&a.0.dir, SESSION);
    let own = wait(|| "A lists its agent idle".into(), || listed(first.pid));
    a.owner(
        "mute_agents",
        json!({"agents": [own["conversation_key"]], "muted": true}),
    );
    // As the app has it.
    let mut on_a = own.clone();
    vendetta_protocol::computers::name(&a_id, &mut on_a);
    let key = |name: &str| on_a[name].as_str().unwrap().to_owned();
    let (conversation, from) = (key("conversation_key"), key("process_key"));

    let chats: Chats = Arc::default();
    let (answered, second) = thread::scope(|scope| {
        let deleting = scope.spawn(|| app.call("delete_agent", json!({"agent": conversation})));
        let (mut asks, mut second) = (0, None);
        while !deleting.is_finished() {
            let Some(question) = asked(&service, APP, Duration::from_millis(50)) else {
                continue;
            };
            if question.1["process_key"] != from.as_str() {
                answer(&service, question, &chats);
                continue;
            }
            asks += 1;
            if asks == 3 {
                // Asked last as the first try is carried out, with the chat there by now.
                assert!(!first.alive());
                chats
                    .lock()
                    .unwrap()
                    .push((conversation.clone(), from.clone(), "t5".into()));
                if !chat_moves {
                    second = Some(a.0.start_agent(&a.0.dir, SESSION));
                }
            }
            answer(&service, question, &chats);
            if asks == 3 && chat_moves {
                // The next try looked for a running agent before this one is up, and asks after.
                let again = a.0.start_agent(&a.0.dir, SESSION);
                let to = from
                    .replace(&first.pid.to_string(), &again.pid.to_string())
                    .replace(&first.start, &again.start);
                chats.lock().unwrap()[0].1 = to;
                second = Some(again);
            }
        }
        (deleting.join().unwrap(), second.expect("asked thrice"))
    });
    if let Ok(answered) = answered {
        assert_ne!(answered["deleted"], true, "{answered}");
    }
    assert!(second.alive());
    let now = wait(
        || "A lists the resumed agent idle".into(),
        || listed(second.pid),
    );
    assert_eq!(now["conversation_key"], own["conversation_key"], "{now}");
    assert_eq!(now["muted"], true, "{now}");
    let requests = app.call("deletions_list", json!({})).unwrap();
    assert!(!requests.to_string().contains(SESSION), "{requests}");
}
