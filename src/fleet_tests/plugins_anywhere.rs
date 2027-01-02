//! Fleet-wide plugin routing (issue #1620): services, split services, stateful
//! sessions across disconnects, plugin pages and actions from any computer,
//! away-computer messages, `Runs::Local` isolation, `diff` per-agent routing,
//! and contained-host refusals.

use super::app_delete::BRIDGE;
use super::contained::made;
use super::*;
use std::os::unix::net::UnixStream;
use vendetta_protocol::{CallerKind, Event, MethodDeclaration, ServiceDeclaration, Topic};
use vendetta_protocol_rt::Client;

/// Returns `(toml_section, socket_path)` for a bridged supervised plugin `plugin`
/// inside `dir` (unique filenames so several plugins can share one worker).
fn plugin_bridge(dir: &std::path::Path, plugin: &str) -> (String, PathBuf) {
    let bridge = dir.join(format!("bridge-{plugin}.py"));
    let socket = dir.join(format!("{plugin}.sock"));
    // A plugin that runs once starts again once granted, over the socket its first run left.
    let again = "import os, sys\nif os.path.exists(sys.argv[1]): os.unlink(sys.argv[1])";
    std::fs::write(&bridge, format!("{again}{BRIDGE}")).unwrap();
    let toml = format!(
        "[plugins.{plugin}]\ncommand = [\"python3\", {:?}, {:?}]\n",
        bridge.to_str().unwrap(),
        socket.to_str().unwrap()
    );
    (toml, socket)
}

/// Starts a coordinator with a bridged `app` plugin and returns `(coordinator, app_socket)`.
fn coordinator_with_app(scratch: &std::path::Path, extra: &str) -> (Coordinator, PathBuf) {
    let (app_toml, socket) = plugin_bridge(scratch, "app");
    // The coordinator's app is `[app]`.
    let app_toml = app_toml.replace("[plugins.app]", "[app]");
    let coordinator = Coordinator::start(&format!("{extra}\n{app_toml}"));
    (coordinator, socket)
}

/// Long enough for a test to cut a link and restore it before a grant runs out. A
/// coordinator just started grants nothing for one.
const LEASE_TTL_MS: &str = "6000";

fn fleet_timers() {
    timers(&[
        ("COORDINATOR_POLL", "150"),
        ("ADOPT_DEVICES", "0"),
        ("LEASE_TTL", LEASE_TTL_MS),
    ]);
}

/// Waits until the joined `worker` is granted `plugin`, which it stopped as it joined.
fn granted(worker: &Worker, plugin: &str) {
    wait(
        || format!("no grant of {plugin}: {}", worker.status()),
        || {
            worker.status()["leases"]
                .as_array()?
                .iter()
                .any(|lease| lease["job"] == plugin)
                .then_some(())
        },
    );
}

/// Connects to a bridged plugin socket once it is ready.
fn connect_plugin(socket: &std::path::Path, plugin: &str) -> Client {
    wait(
        || format!("bridged plugin {plugin}"),
        || {
            UnixStream::connect(socket).ok()?;
            Client::connect(socket, plugin).ok()
        },
    )
}

/// Connects to a bridged worker plugin, registers `decl` via `set_services`, and
/// spawns a thread answering `service_call` events with `handler`.
fn serve_service(
    socket: &std::path::Path,
    plugin: &str,
    decl: ServiceDeclaration,
    handler: impl Fn(&str, Value) -> Result<Value, String> + Send + 'static,
) -> Arc<std::sync::atomic::AtomicBool> {
    let client = connect_plugin(socket, plugin);
    client.subscribe(&[Topic::ServiceCalls]).unwrap();
    let service_name = decl.name.clone();
    client
        .call("set_services", json!({"services": [decl]}))
        .unwrap();
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let done = stop.clone();
    std::thread::spawn(move || {
        while !done.load(std::sync::atomic::Ordering::Acquire) {
            let Ok(Some(Event::ServiceCall { call, service })) =
                client.next_event(Duration::from_millis(50))
            else {
                continue;
            };
            if service != service_name {
                continue;
            }
            let Ok(taken) = client.call("service_take", json!({"call": call})) else {
                continue;
            };
            let method = taken["method"].as_str().unwrap_or_default();
            let args = taken["args"].clone();
            let reply = match handler(method, args) {
                Ok(result) => json!({"call": call, "result": result}),
                Err(error) => json!({"call": call, "error": error}),
            };
            let _ = client.call("service_reply", reply);
        }
    });
    stop
}

fn speech_method(
    name: &str,
    fill: bool,
    session_key: Option<&str>,
    session_end: bool,
) -> MethodDeclaration {
    MethodDeclaration {
        name: name.into(),
        callers: vec![CallerKind::Plugin, CallerKind::Owner, CallerKind::Any],
        deadline_ms: Some(5_000),
        max_args: None,
        max_result: None,
        max_calls: Some(8),
        people: None,
        limits: Default::default(),
        remote: Vec::new(),
        fill,
        session_key: session_key.map(str::to_owned),
        session_end,
    }
}

/// Service only on the second worker, split speech across two workers, and
/// three-worker priority (caller > Master > join order).
#[test]
fn services_route_to_the_worker_that_runs_them_and_merge_split_offers() {
    fleet_timers();
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (coordinator, app_socket) = coordinator_with_app(scratch.path(), "master_worker = \"a\"");
    let (b_toml, b_speech) = {
        let dir = scratch.path().join("b");
        std::fs::create_dir_all(&dir).unwrap();
        plugin_bridge(&dir, "narrator")
    };
    let (c_toml, c_speech) = {
        let dir = scratch.path().join("c");
        std::fs::create_dir_all(&dir).unwrap();
        plugin_bridge(&dir, "transcriber")
    };
    let b_toml = format!("{b_toml}runs = \"once\"\n");
    let c_toml = format!("{c_toml}runs = \"once\"\n");
    let (a, b, c) = std::thread::scope(|scope| {
        let b = scope.spawn(|| Worker::start("b", &b_toml));
        let c = scope.spawn(|| Worker::start("c", &c_toml));
        (Worker::start("a", ""), b.join().unwrap(), c.join().unwrap())
    });
    a.join(&coordinator, "a");
    b.0.enroll(
        &coordinator.direct,
        &coordinator.invite("b"),
        Some("b"),
        &[],
    )
    .unwrap();
    c.0.enroll(
        &coordinator.direct,
        &coordinator.invite("c"),
        Some("c"),
        &[],
    )
    .unwrap();
    b.0.linked_to(&coordinator.world, "b");
    c.0.linked_to(&coordinator.world, "c");
    granted(&b, "narrator");
    granted(&c, "transcriber");

    // Only B serves `speech` narration; only C serves `speech` transcription; both serve `offer` (fill=true).
    let _stop_b = serve_service(
        &b_speech,
        "narrator",
        ServiceDeclaration {
            name: "speech".into(),
            events: vec![],
            methods: vec![
                speech_method("offer", true, None, false),
                speech_method("narrate_start", false, Some("reading"), false),
                speech_method("narrate_piece", false, Some("reading"), false),
                speech_method("narrate_end", false, Some("reading"), true),
            ],
        },
        |method, args| match method {
            "offer" => Ok(
                json!({"narration": true, "transcription": null, "piece_chars": 400, "from": "b"}),
            ),
            "narrate_start" => Ok(json!({"reading": "r-b-1", "from": "b"})),
            "narrate_piece" => Ok(json!({"ok": true, "reading": args["reading"], "from": "b"})),
            "narrate_end" => Ok(json!({"ended": true, "from": "b"})),
            other => Err(format!("unknown {other}")),
        },
    );
    let _stop_c = serve_service(
        &c_speech,
        "transcriber",
        ServiceDeclaration {
            name: "speech".into(),
            events: vec![],
            methods: vec![
                speech_method("offer", true, None, false),
                speech_method("transcribe", false, None, false),
            ],
        },
        |method, _args| match method {
            "offer" => Ok(
                json!({"narration": false, "transcription": "whisper", "max_seconds": 900, "from": "c"}),
            ),
            "transcribe" => Ok(json!({"text": "hello from c", "from": "c"})),
            other => Err(format!("unknown {other}")),
        },
    );

    let app = connect_plugin(&app_socket, "app");
    wait(
        || {
            format!(
                "merged speech service: {:?}",
                app.call("services", json!({}))
            )
        },
        || {
            let list = app.call("services", json!({})).ok()?;
            let speech = list["services"]
                .as_array()?
                .iter()
                .find(|s| s["name"] == "speech")?;
            let methods: Vec<&str> = speech["methods"]
                .as_array()?
                .iter()
                .filter_map(|m| m["name"].as_str())
                .collect();
            (methods.contains(&"narrate_start") && methods.contains(&"transcribe")).then_some(())
        },
    );

    // Split `offer` fills in from both B and C, with B winning ties (joined before C).
    let offer = app
        .call(
            "service_call",
            json!({"service": "speech", "method": "offer"}),
        )
        .unwrap();
    assert_eq!(offer["narration"], true);
    assert_eq!(offer["transcription"], "whisper");
    assert_eq!(offer["piece_chars"], 400);
    assert_eq!(offer["max_seconds"], 900);
    assert_eq!(offer["from"], "b");

    // `transcribe` goes to C; `narrate_start` goes to B (even though Master is A!).
    let transcribed = app
        .call(
            "service_call",
            json!({"service": "speech", "method": "transcribe", "args": {}}),
        )
        .unwrap();
    assert_eq!(transcribed["from"], "c");

    let started = app
        .call(
            "service_call",
            json!({"service": "speech", "method": "narrate_start", "args": {}}),
        )
        .unwrap();
    assert_eq!(started["from"], "b");
    assert_eq!(started["reading"], "r-b-1");

    // Worker A (Master) also routes `transcribe` to C.
    let from_a = a.call(
        "service_call",
        json!({"service": "speech", "method": "transcribe", "args": {}}),
    );
    assert_eq!(from_a["from"], "c");

    // Worker C calling `offer` puts C (caller's own) first, filled in by B.
    let from_c = c.call(
        "service_call",
        json!({"service": "speech", "method": "offer", "args": {}}),
    );
    assert_eq!(from_c["from"], "c");
    assert_eq!(from_c["narration"], true);
    assert_eq!(from_c["transcription"], "whisper");
}

/// Computer running a reading goes away mid-reading (must fail with away words,
/// never silently fail over to another worker), and works again when back.
#[test]
fn mid_reading_away_fails_with_computer_name_and_recovers_when_back() {
    fleet_timers();
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (coordinator, app_socket) = coordinator_with_app(scratch.path(), "master_worker = \"a\"");
    let (a_toml, a_speech) = {
        let dir = scratch.path().join("a");
        std::fs::create_dir_all(&dir).unwrap();
        plugin_bridge(&dir, "speech")
    };
    let (b_toml, b_speech) = {
        let dir = scratch.path().join("b");
        std::fs::create_dir_all(&dir).unwrap();
        plugin_bridge(&dir, "standby")
    };
    let a_toml = format!("{a_toml}label = \"Voice\"\n");
    let b_toml = format!("{b_toml}runs = \"once\"\n");
    // A dials through the cuttable relay; B dials directly.
    let a = Worker::start("a", &a_toml);
    let b = Worker::start("b", &b_toml);
    a.join(&coordinator, "a");
    b.0.enroll(
        &coordinator.direct,
        &coordinator.invite("b"),
        Some("b"),
        &[],
    )
    .unwrap();
    b.0.linked_to(&coordinator.world, "b");
    granted(&a, "speech");
    granted(&b, "standby");

    let speech_decl = || ServiceDeclaration {
        name: "speech".into(),
        events: vec![],
        methods: vec![
            speech_method("offer", true, None, false),
            speech_method("narrate_start", false, Some("reading"), false),
            speech_method("narrate_piece", false, Some("reading"), false),
            speech_method("narrate_end", false, Some("reading"), true),
        ],
    };
    let _stop_a = serve_service(
        &a_speech,
        "speech",
        speech_decl(),
        |method, args| match method {
            "offer" => Ok(json!({"narration": true, "from": "a"})),
            "narrate_start" => Ok(json!({"reading": "r-a-1", "from": "a"})),
            "narrate_piece" => Ok(json!({"ok": true, "reading": args["reading"], "from": "a"})),
            "narrate_end" => Ok(json!({"ended": true, "from": "a"})),
            other => Err(format!("unknown {other}")),
        },
    );
    let _stop_b = serve_service(
        &b_speech,
        "standby",
        speech_decl(),
        |method, args| match method {
            "offer" => Ok(json!({"narration": true, "from": "b"})),
            "narrate_start" => Ok(json!({"reading": "r-b-1", "from": "b"})),
            "narrate_piece" => Ok(json!({"ok": true, "reading": args["reading"], "from": "b"})),
            "narrate_end" => Ok(json!({"ended": true, "from": "b"})),
            other => Err(format!("unknown {other}")),
        },
    );

    let app = connect_plugin(&app_socket, "app");
    wait(
        || "speech offer from Master A".into(),
        || {
            let answer = app
                .call(
                    "service_call",
                    json!({"service": "speech", "method": "offer"}),
                )
                .ok()?;
            (answer["from"] == "a").then_some(())
        },
    );

    let started = app
        .call(
            "service_call",
            json!({"service": "speech", "method": "narrate_start", "args": {}}),
        )
        .unwrap();
    assert_eq!(started["from"], "a");
    let reading = started["reading"].as_str().unwrap().to_owned();

    // Cut A mid-reading while B is still linked: `narrate_piece` MUST NOT fail over to B!
    coordinator.cut();
    wait(
        || "coordinator sees A offline".into(),
        || {
            let list = app.call("list_workers", json!({})).ok()?;
            let a_row = list["workers"]
                .as_array()?
                .iter()
                .find(|w| w["name"] == "a")?;
            (a_row["state"] != "linked").then_some(())
        },
    );

    let err = app
        .call(
            "service_call",
            json!({"service": "speech", "method": "narrate_piece", "args": {"reading": reading}}),
        )
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("Voice runs on a, which is off"),
        "expected away message for A, got: {err}"
    );

    // Bring A back: the pinned reading resumes on A.
    coordinator.restore();
    a.0.linked_to(&coordinator.world, "a");
    wait(
        || "A linked again and serving".into(),
        || {
            let res = app
                .call(
                    "service_call",
                    json!({"service": "speech", "method": "narrate_piece", "args": {"reading": reading}}),
                )
                .ok()?;
            (res["from"] == "a").then_some(())
        },
    );
}

/// Plugin page and action on the second worker alone: opened, called, updated,
/// marked away when its computer goes off, and removed when stopped online.
/// Also verifies `Runs::Local` plugins offer nothing and contained hosts are refused.
#[test]
fn plugin_page_on_second_worker_opens_calls_updates_and_shows_away() {
    fleet_timers();
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (coordinator, app_socket) = coordinator_with_app(scratch.path(), "master_worker = \"a\"");
    let b_dir = scratch.path().join("b");
    std::fs::create_dir_all(&b_dir).unwrap();
    let (board_toml, board_sock) = plugin_bridge(&b_dir, "board");
    let board_toml = format!("{board_toml}runs = \"once\"\n");
    let (hud_toml, hud_sock) = plugin_bridge(&b_dir, "hud");
    // B dials through the cuttable relay; A (Master) dials directly.
    let a = Worker::start("a", "");
    let b = Worker::start("b", &format!("{board_toml}\n{hud_toml}"));
    a.0.enroll(
        &coordinator.direct,
        &coordinator.invite("a"),
        Some("a"),
        &[],
    )
    .unwrap();
    a.0.linked_to(&coordinator.world, "a");
    b.join(&coordinator, "b");
    granted(&b, "board");

    // Publish custom `board` (`runs = "once"`) and shipped `hud` (`Runs::Local`) on B.
    let board_client = connect_plugin(&board_sock, "board");
    let hud_client = connect_plugin(&hud_sock, "hud");
    let set_board = |client: &Client, title: &str| {
        client
            .call(
                "ui_set_contributions",
                json!({"contributions": [{
                    "id": "board",
                    "slot": "nav",
                    "label": "Issues",
                    "on": {"page": "board"}
                }]}),
            )
            .unwrap();
        client
            .call(
                "ui_set_page",
                json!({
                    "page": "board",
                    "title": title,
                    "root": "top",
                    "nodes": {
                        "top": {
                            "kind": "button",
                            "label": "Ping",
                            "on": {"action": "ping", "args": {"v": 1}}
                        }
                    }
                }),
            )
            .unwrap();
    };
    set_board(&board_client, "Issues v1");
    hud_client
        .call(
            "ui_set_contributions",
            json!({"contributions": [{
                "id": "hud",
                "slot": "nav",
                "label": "HUD",
                "on": {"page": "hud"}
            }]}),
        )
        .unwrap();

    board_client.subscribe(&[Topic::UiCalls]).unwrap();

    let app = connect_plugin(&app_socket, "app");
    app.subscribe(&[Topic::Ui]).unwrap();

    // Coordinator's app sees `board` from B, and NEVER `hud` (`Runs::Local`).
    wait(
        || {
            format!(
                "board contribution: {:?}",
                app.call("ui_contributions", json!({}))
            )
        },
        || {
            let list = app.call("ui_contributions", json!({})).ok()?;
            let items = list["contributions"].as_array()?;
            assert!(
                !items.iter().any(|c| c["plugin"] == "hud"),
                "Runs::Local plugin leaked: {list}"
            );
            items
                .iter()
                .find(|c| c["plugin"] == "board" && c["away"].is_null())
                .map(|_| ())
        },
    );

    // Open `board` page from the coordinator's app.
    let page = app
        .call("ui_page", json!({"plugin": "board", "page": "board"}))
        .unwrap();
    assert_eq!(page["title"], "Issues v1");

    // Call `board` action from the coordinator's app while `board_client` answers it on B.
    let caller = std::thread::spawn({
        let app_socket = app_socket.clone();
        move || {
            let c = Client::connect(&app_socket, "app").unwrap();
            c.call(
                "ui_call",
                json!({"plugin": "board", "page": "board", "node": "top"}),
            )
            .unwrap()
        }
    });
    let call_id = wait(
        || "UiCall event on B's board plugin".into(),
        || match board_client
            .next_event(Duration::from_millis(50))
            .ok()
            .flatten()
        {
            Some(Event::UiCall { call, plugin }) if plugin == "board" => Some(call),
            _ => None,
        },
    );
    let taken = board_client
        .call("ui_take", json!({"call": call_id}))
        .unwrap();
    board_client
        .call(
            "ui_reply",
            json!({"call": call_id, "result": {"notice": format!("pong from b: {}", taken["action"].as_str().unwrap_or_default())}}),
        )
        .unwrap();
    let called = caller.join().unwrap();
    assert_eq!(called["notice"], "pong from b: ping");

    // Page update on B reaches the coordinator's app via `Event::Ui`.
    let _ = app.drain_events();
    set_board(&board_client, "Issues v2");
    wait(
        || "Event::Ui for board".into(),
        || {
            matches!(
                app.next_event(Duration::from_millis(50)).ok().flatten(),
                Some(Event::Ui { ref plugin }) if plugin == "board"
            )
            .then_some(())
        },
    );
    let updated = app
        .call("ui_page", json!({"plugin": "board", "page": "board"}))
        .unwrap();
    assert_eq!(updated["title"], "Issues v2");

    // Cut B: `board` stays in `ui_contributions` with `away`, and `ui_page` fails with those words!
    coordinator.cut();
    wait(
        || format!("board away: {:?}", app.call("ui_contributions", json!({}))),
        || {
            let list = app.call("ui_contributions", json!({})).ok()?;
            let item = list["contributions"]
                .as_array()?
                .iter()
                .find(|c| c["plugin"] == "board")?;
            (item["away"] == "Issues runs on b, which is off").then_some(())
        },
    );
    let page_err = app
        .call("ui_page", json!({"plugin": "board", "page": "board"}))
        .unwrap_err()
        .to_string();
    assert!(
        page_err.contains("Issues runs on b, which is off"),
        "expected away error, got: {page_err}"
    );

    // Restore B, then close `board_client` while B is linked: it leaves the list (away is NOT off).
    coordinator.restore();
    b.0.linked_to(&coordinator.world, "b");
    wait(
        || "board online again".into(),
        || {
            let list = app.call("ui_contributions", json!({})).ok()?;
            let item = list["contributions"]
                .as_array()?
                .iter()
                .find(|c| c["plugin"] == "board")?;
            item["away"].is_null().then_some(())
        },
    );
    drop(board_client);
    wait(
        || "board removed from list when stopped online".into(),
        || {
            let list = app.call("ui_contributions", json!({})).ok()?;
            (!list["contributions"]
                .as_array()?
                .iter()
                .any(|c| c["plugin"] == "board"))
            .then_some(())
        },
    );

    // Contained host gets no plugin_offers and cannot call remote services/UI.
    let beside = StandIn::join(&coordinator, "beside");
    let beside_link = beside.link(&coordinator, refuse_all());
    let lab = made(&coordinator, &beside, &beside_link, "lab");
    let lab_link = lab.link(&coordinator, refuse_all());
    assert_eq!(
        lab_link
            .call(
                "fleet_list",
                json!({"method": "plugin_offers", "params": {}})
            )
            .unwrap(),
        json!({"workers": []})
    );
    assert!(
        lab_link
            .call(
                "fleet_call",
                json!({"method": "ui_page", "worker": "b", "params": {"plugin": "board", "page": "board"}})
            )
            .is_err()
    );
    drop(hud_client);
}

/// An agent's `diff` / folder page (`page_state`, `read_page`) still routes to
/// that agent's computer (`Reach::At`) rather than another worker.
#[test]
fn agent_diff_and_folder_pages_stay_on_their_agents_computer() {
    fleet_timers();
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (coordinator, app_socket) = coordinator_with_app(scratch.path(), "master_worker = \"a\"");
    let a = Worker::start("a", "");
    a.join(&coordinator, "a");
    let b = StandIn::join(&coordinator, "b");
    let asked = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
    let asked_b = asked.clone();
    let _link_b = b.link(
        &coordinator,
        Arc::new(move |method, params| {
            asked_b.lock().unwrap().push((method.to_owned(), params));
            Ok(json!({"state": "from-b"}))
        }),
    );

    let app = connect_plugin(&app_socket, "app");
    let state = app
        .call("page_state", json!({"at": "b", "name": "diff-change"}))
        .unwrap();
    assert_eq!(state["state"], "from-b");
    assert!(
        asked
            .lock()
            .unwrap()
            .iter()
            .any(|(m, p)| m == "page_state" && p["name"] == "diff-change")
    );
    assert_eq!(
        vendetta_plugins::shipped_manifest("diff").unwrap().runs,
        vendetta_plugins::Runs::Every
    );
}

/// A plugin on another computer hears who asks: plugin, agent, and person
/// (`on_behalf`) callers cross the link unchanged, method `callers` are
/// enforced on the answering side, and a local client cannot supply `caller`.
#[test]
fn a_plugin_on_another_computer_hears_who_asks() {
    fleet_timers();
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (coordinator, _app_socket) = coordinator_with_app(scratch.path(), "master_worker = \"a\"");
    let (caller_toml, caller_sock) = plugin_bridge(scratch.path(), "caller-plugin");
    let (echo_toml, echo_sock) = plugin_bridge(scratch.path(), "echo");
    let a = Worker::start("a", &format!("{caller_toml}runs = \"once\"\n"));
    let b = Worker::start("b", &format!("{echo_toml}runs = \"once\"\n"));
    a.join(&coordinator, "a");
    b.join(&coordinator, "b");
    granted(&a, "caller-plugin");
    granted(&b, "echo");

    // Plugin `echo` on worker `b` echoes back the caller it receives.
    let echo = connect_plugin(&echo_sock, "echo");
    echo.subscribe(&[Topic::ServiceCalls, Topic::UiCalls])
        .unwrap();
    echo.call(
        "set_services",
        json!({"services": [{
            "name": "echo",
            "methods": [
                {"name": "who", "callers": ["owner", "plugin", "any"]},
                {"name": "plugin_only", "callers": ["plugin"]},
            ],
        }]}),
    )
    .unwrap();
    echo.call(
        "ui_set_contributions",
        json!({"contributions": [{
            "id": "ping", "slot": "nav", "label": "Ping", "icon": {"symbol": "grid"},
            "on": {"action": "ping"},
        }]}),
    )
    .unwrap();

    let seen_ui_caller = Arc::new(Mutex::new(Value::Null));
    let seen_ui_caller_srv = seen_ui_caller.clone();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = stop.clone();
    let srv_handle = std::thread::spawn(move || {
        while !stop_srv.load(Ordering::Acquire) {
            match echo.next_event(Duration::from_millis(40)) {
                Ok(Some(Event::ServiceCall { call, .. })) => {
                    if let Ok(taken) = echo.call("service_take", json!({"call": call})) {
                        let _ = echo.call(
                            "service_reply",
                            json!({"call": call, "result": {"caller": taken["caller"]}}),
                        );
                    }
                }
                Ok(Some(Event::UiCall { call, .. })) => {
                    if let Ok(taken) = echo.call("ui_take", json!({"call": call})) {
                        *seen_ui_caller_srv.lock().unwrap() = taken["caller"].clone();
                        let _ =
                            echo.call("ui_reply", json!({"call": call, "result": {"ok": true}}));
                    }
                }
                _ => {}
            }
        }
    });

    // Wait for `a` to see `echo` via fleet offers.
    wait(
        || "a sees echo service from b".into(),
        || {
            let list = a.try_call("services", json!({})).ok()?;
            list["services"]
                .as_array()?
                .iter()
                .any(|s| s["name"] == "echo")
                .then_some(())
        },
    );

    // 1. A supervised plugin on `a` is seen as that plugin on `b`.
    let caller_plugin = connect_plugin(&caller_sock, "caller-plugin");
    let seen = caller_plugin
        .call(
            "service_call",
            json!({"service": "echo", "method": "who", "args": {}}),
        )
        .unwrap();
    assert_eq!(seen["caller"]["kind"], "plugin");
    assert_eq!(seen["caller"]["plugin"], "caller-plugin");
    assert!(seen["caller"]["on_behalf"].is_null());

    // 2. Over the owner link, agent and person (`on_behalf`) callers are preserved
    //    and `callers` is checked on `b`.
    let peer = StandIn::join(&coordinator, "peer");
    let peer_link = peer.link(&coordinator, refuse_all());

    let agent_seen = peer_link
        .call(
            "fleet_call",
            json!({
                "method": "service_call",
                "worker": "b",
                "caller": {"kind": "any"},
                "params": {"service": "echo", "method": "who", "args": {}},
            }),
        )
        .unwrap();
    assert_eq!(agent_seen["caller"]["kind"], "any");

    let refused = peer_link
        .call(
            "fleet_call",
            json!({
                "method": "service_call",
                "worker": "b",
                "caller": {"kind": "any"},
                "params": {"service": "echo", "method": "plugin_only", "args": {}},
            }),
        )
        .unwrap_err();
    assert!(
        format!("{refused:#}").contains("service_refused"),
        "expected service_refused, got {refused:#}"
    );

    let person_seen = peer_link
        .call(
            "fleet_call",
            json!({
                "method": "service_call",
                "worker": "b",
                "caller": {"kind": "worker", "on_behalf": "alice"},
                "params": {"service": "echo", "method": "who", "args": {}},
            }),
        )
        .unwrap();
    assert_eq!(person_seen["caller"]["kind"], "worker");
    assert_eq!(person_seen["caller"]["on_behalf"], "alice");

    peer_link
        .call(
            "fleet_call",
            json!({
                "method": "ui_call",
                "worker": "b",
                "caller": {"owner": false, "conversation_key": "k1", "cwd": "/tmp"},
                "params": {"plugin": "echo", "node": "ping"},
            }),
        )
        .unwrap();
    let ui_caller = seen_ui_caller.lock().unwrap().clone();
    assert_eq!(ui_caller["owner"], false);
    assert_eq!(ui_caller["conversation_key"], "k1");
    assert_eq!(ui_caller["cwd"], "/tmp");

    // 3. A local client cannot supply `caller` on `service_call`, `ui_call`, or `fleet_call`.
    assert!(
        a.try_call(
            "service_call",
            json!({"service": "echo", "method": "who", "args": {}, "caller": {"kind": "worker"}}),
        )
        .is_err()
    );
    assert!(
        a.try_call(
            "ui_call",
            json!({"plugin": "echo", "node": "ping", "caller": {"owner": true}}),
        )
        .is_err()
    );
    assert!(
        a.try_call(
            "fleet_call",
            json!({"method": "service_call", "caller": {"kind": "worker"}, "params": {}}),
        )
        .is_err()
    );

    stop.store(true, Ordering::Release);
    let _ = srv_handle.join();
}

/// End-to-end app flow for a `runs = "every"` plugin (`diff`):
/// - Chat on B: `chat_changes` routes to B with unwrapped `conversation_key`,
///   answers a marked page `w-<B>-agent-b`, reading it via `ui_page` hits B
///   and marks inner links `w-<B>-change-b`, a live page update on B delivers
///   `Event::Ui { plugin: "diff" }` to the coordinator's app, opening the inner
///   link and calling an action on it both hit B, and disconnecting B answers
///   `"Changes runs on b, which is off"`.
/// - Chat on Master (`a`): `chat_changes` returns unmarked `agent-a`, reading
///   it and its inner link `change-a` stay on Master, and updates deliver
///   `Event::Ui { plugin: "diff" }`.
#[test]
fn chat_context_ui_call_routes_to_chats_computer_unwrapped() {
    fleet_timers();
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (coordinator, app_socket) = coordinator_with_app(scratch.path(), "master_worker = \"a\"");
    let (diff_a_toml, diff_a_sock) = plugin_bridge(scratch.path(), "diff");
    let b_dir = scratch.path().join("b-dir");
    std::fs::create_dir_all(&b_dir).unwrap();
    let (diff_b_toml, diff_b_sock) = plugin_bridge(&b_dir, "diff");
    let a = Worker::start("a", &diff_a_toml);
    let b = Worker::start("b", &diff_b_toml);
    a.join(&coordinator, "a");
    b.join(&coordinator, "b");

    let serve_diff = |sock: PathBuf,
                      tag: &'static str,
                      agent_page: &'static str,
                      change_page: &'static str| {
        let client = connect_plugin(&sock, "diff");
        client.subscribe(&[Topic::UiCalls]).unwrap();
        client
            .call(
                "ui_set_contributions",
                json!({"contributions": [{
                    "id": "chat_changes", "slot": "chat_menu", "label": "Changes",
                    "icon": {"symbol": "git"}, "on": {"action": "chat_changes"},
                }]}),
            )
            .unwrap();
        client
            .call(
                "ui_set_page",
                json!({
                    "page": agent_page,
                    "title": format!("Changes on {tag}"),
                    "root": "top",
                    "nodes": {
                        "top": {
                            "kind": "row",
                            "title": format!("v1-{tag}"),
                            "on": {"page": change_page},
                        }
                    }
                }),
            )
            .unwrap();
        client
            .call(
                "ui_set_page",
                json!({
                    "page": change_page,
                    "title": format!("Detail on {tag}"),
                    "root": "detail",
                    "nodes": {
                        "detail": {
                            "kind": "button",
                            "label": format!("Approve on {tag}"),
                            "on": {"action": "approve"},
                        }
                    }
                }),
            )
            .unwrap();
        let seen = Arc::new(Mutex::new(Vec::<Value>::new()));
        let seen_srv = seen.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = stop.clone();
        let (tx, rx) = std::sync::mpsc::channel::<Value>();
        let handle = std::thread::spawn(move || {
            while !stop_srv.load(Ordering::Acquire) {
                while let Ok(page_update) = rx.try_recv() {
                    let _ = client.call("ui_set_page", page_update);
                }
                if let Ok(Some(Event::UiCall { call, .. })) =
                    client.next_event(Duration::from_millis(40))
                    && let Ok(taken) = client.call("ui_take", json!({"call": call}))
                {
                    seen_srv.lock().unwrap().push(taken.clone());
                    let reply = if taken["page"].is_null() {
                        json!({"on": {"page": agent_page}})
                    } else {
                        json!({"notice": format!("approved-{tag}-{}", taken["page"].as_str().unwrap_or(""))})
                    };
                    let _ = client.call("ui_reply", json!({"call": call, "result": reply}));
                }
            }
        });
        (tx, seen, stop, handle)
    };

    let (diff_a_update, seen_a, stop_a, handle_a) =
        serve_diff(diff_a_sock, "master", "agent-h1", "change-c1");
    let (diff_b_update, seen_b, stop_b, handle_b) =
        serve_diff(diff_b_sock, "b", "agent-h2", "change-c2");

    let app = connect_plugin(&app_socket, "app");
    let a_id = a.call("coordinator_status", json!({}))["worker_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let b_id = b.call("coordinator_status", json!({}))["worker_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let inner_a = vendetta_protocol::conversation_key("boot", "codex", 1, "1", "s1");
    let inner_b = vendetta_protocol::conversation_key("boot", "codex", 2, "2", "s2");
    let key_a = vendetta_protocol::worker_key(&a_id, &inner_a).unwrap();
    let key_b = vendetta_protocol::worker_key(&b_id, &inner_b).unwrap();

    // Wait for both `a` and `b` to publish `diff` offers.
    let expected_b_agent = format!("w-{b_id}-agent-h2");
    wait(
        || "both a and b diff offers ready".into(),
        || {
            let r = app
                .call(
                    "ui_call",
                    json!({
                        "plugin": "diff",
                        "node": "chat_changes",
                        "context": {"conversation_key": key_b},
                    }),
                )
                .ok()?;
            (r["on"]["page"] == expected_b_agent).then_some(())
        },
    );

    // 1. Chat on B: `chat_changes` arrives unwrapped on B and returns marked page.
    let ans_b = app
        .call(
            "ui_call",
            json!({
                "plugin": "diff",
                "node": "chat_changes",
                "context": {"conversation_key": key_b},
            }),
        )
        .unwrap();
    assert_eq!(ans_b["on"]["page"], expected_b_agent);
    assert_eq!(
        seen_b.lock().unwrap().last().unwrap()["context"]["conversation_key"],
        inner_b
    );

    // Read B's page via `ui_page` using the marked page name: gets B's content + marked inner link.
    let page_b = app
        .call(
            "ui_page",
            json!({"plugin": "diff", "page": expected_b_agent}),
        )
        .unwrap();
    assert_eq!(page_b["nodes"]["top"]["title"], "v1-b");
    let expected_b_change = format!("w-{b_id}-change-c2");
    assert_eq!(page_b["nodes"]["top"]["on"]["page"], expected_b_change);

    // Live update on B: `Event::Ui { plugin: "diff" }` reaches the coordinator's app.
    app.subscribe(&[Topic::Ui]).unwrap();
    while app
        .next_event(Duration::from_millis(60))
        .ok()
        .flatten()
        .is_some()
    {}
    diff_b_update
        .send(json!({
            "page": "agent-h2",
            "title": "Changes on b",
            "root": "top",
            "nodes": {
                "top": {
                    "kind": "row",
                    "title": "v2-b",
                    "on": {"page": "change-c2"},
                }
            }
        }))
        .unwrap();
    wait(
        || "Event::Ui for diff from b".into(),
        || match app.next_event(Duration::from_millis(100)).ok().flatten() {
            Some(Event::Ui { plugin }) if plugin == "diff" => Some(()),
            _ => None,
        },
    );
    let page_b_v2 = app
        .call(
            "ui_page",
            json!({"plugin": "diff", "page": expected_b_agent}),
        )
        .unwrap();
    assert_eq!(page_b_v2["nodes"]["top"]["title"], "v2-b");

    // Open the marked inner link on B and invoke an action on it.
    let detail_b = app
        .call(
            "ui_page",
            json!({"plugin": "diff", "page": expected_b_change}),
        )
        .unwrap();
    assert_eq!(detail_b["nodes"]["detail"]["label"], "Approve on b");
    let act_b = app
        .call(
            "ui_call",
            json!({"plugin": "diff", "page": expected_b_change, "node": "detail"}),
        )
        .unwrap();
    assert_eq!(act_b["notice"], "approved-b-change-c2");

    // 2. Chat on Master (`a`): unmarked page names, reads & updates from Master.
    let ans_a = app
        .call(
            "ui_call",
            json!({
                "plugin": "diff",
                "node": "chat_changes",
                "context": {"conversation_key": key_a},
            }),
        )
        .unwrap();
    assert_eq!(ans_a["on"]["page"], "agent-h1");
    assert_eq!(
        seen_a.lock().unwrap().last().unwrap()["context"]["conversation_key"],
        inner_a
    );
    let page_a = app
        .call("ui_page", json!({"plugin": "diff", "page": "agent-h1"}))
        .unwrap();
    assert_eq!(page_a["nodes"]["top"]["title"], "v1-master");
    assert_eq!(page_a["nodes"]["top"]["on"]["page"], "change-c1");
    let detail_a = app
        .call("ui_page", json!({"plugin": "diff", "page": "change-c1"}))
        .unwrap();
    assert_eq!(detail_a["nodes"]["detail"]["label"], "Approve on master");

    // 3. Disconnect B while `diff` is still running on it: reading its marked
    //    page answers `"Changes runs on b, which is off"`.
    coordinator.cut();
    wait(
        || {
            format!(
                "marked page on offline b reports away: {:?}",
                app.call(
                    "ui_page",
                    json!({"plugin": "diff", "page": expected_b_agent})
                )
            )
        },
        || {
            let err = app
                .call(
                    "ui_page",
                    json!({"plugin": "diff", "page": expected_b_agent}),
                )
                .err()?;
            let msg = format!("{err:#}");
            msg.contains("Changes runs on b, which is off")
                .then_some(())
        },
    );

    stop_b.store(true, Ordering::Release);
    let _ = handle_b.join();
    drop(diff_b_update);
    stop_a.store(true, Ordering::Release);
    let _ = handle_a.join();
    drop(diff_a_update);
}

/// 20 page content updates on a plugin write `plugin-offers.json` zero times
/// and publish no `Event::Services`.
#[test]
fn twenty_page_updates_write_no_offers_file_and_publish_no_services() {
    use std::os::unix::fs::MetadataExt;
    fleet_timers();
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (coordinator, app_socket) = coordinator_with_app(scratch.path(), "master_worker = \"a\"");
    let (board_toml, board_sock) = plugin_bridge(scratch.path(), "board");
    let a = Worker::start("a", &format!("{board_toml}runs = \"once\"\n"));
    a.join(&coordinator, "a");
    granted(&a, "board");

    let board = connect_plugin(&board_sock, "board");
    board
        .call(
            "ui_set_contributions",
            json!({"contributions": [{
                "id": "board", "slot": "nav", "label": "Board", "icon": {"symbol": "grid"},
                "on": {"page": "board"},
            }]}),
        )
        .unwrap();
    board
        .call(
            "ui_set_page",
            json!({
                "page": "board", "title": "Board", "root": "top",
                "nodes": {"top": {"kind": "text", "text": "initial"}},
            }),
        )
        .unwrap();

    let app = connect_plugin(&app_socket, "app");
    let offers_file = coordinator
        .world
        .instance
        .run(vendetta_coordinator::coordinator::state_directory)
        .join("plugin-offers.json");
    wait(
        || "plugin-offers.json written and board offered".into(),
        || {
            if !offers_file.exists() {
                return None;
            }
            let list = app.call("ui_contributions", json!({})).ok()?;
            list["contributions"]
                .as_array()?
                .iter()
                .any(|c| c["plugin"] == "board")
                .then_some(())
        },
    );
    // Let any initial events settle, then subscribe to Services.
    app.subscribe(&[Topic::Services, Topic::Ui]).unwrap();
    while app
        .next_event(Duration::from_millis(80))
        .ok()
        .flatten()
        .is_some()
    {}

    let before_meta = std::fs::metadata(&offers_file).unwrap();
    let before_ino = before_meta.ino();

    for i in 1..=20 {
        board
            .call(
                "ui_set_page",
                json!({
                    "page": "board", "title": "Board", "root": "top",
                    "nodes": {"top": {"kind": "text", "text": format!("tick {i}")}},
                }),
            )
            .unwrap();
    }

    // Confirm the 20th page update is readable through the coordinator's app.
    let page = app
        .call("ui_page", json!({"plugin": "board", "page": "board"}))
        .unwrap();
    assert_eq!(page["nodes"]["top"]["text"], "tick 20");

    // Drain events over a brief window and assert zero `Event::Services`.
    let mut services_events = 0usize;
    let deadline = std::time::Instant::now() + Duration::from_millis(400);
    while std::time::Instant::now() < deadline {
        if let Ok(Some(Event::Services)) = app.next_event(Duration::from_millis(50)) {
            services_events += 1;
        }
    }
    assert_eq!(
        services_events, 0,
        "page content updates must not publish Event::Services"
    );

    let after_meta = std::fs::metadata(&offers_file).unwrap();
    assert_eq!(
        after_meta.ino(),
        before_ino,
        "page content updates must not rewrite plugin-offers.json"
    );
}

/// When a worker begins to stop, its plugins end before its coordinator link does: it must not
/// overwrite the coordinator's last known `plugin_offers` with an empty list, so the coordinator
/// still names the worker as away once it disconnects.
#[test]
fn stopping_worker_keeps_last_plugin_offers_as_away() {
    fleet_timers();
    let scratch = vendetta_layers_testing::tempdir().unwrap();
    let (coordinator, app_socket) = coordinator_with_app(scratch.path(), "");
    let (b_toml, b_speech) = {
        let dir = scratch.path().join("b");
        std::fs::create_dir_all(&dir).unwrap();
        plugin_bridge(&dir, "speech")
    };
    let b = Worker::start("b", &b_toml);
    b.join(&coordinator, "b");
    granted(&b, "speech");
    let app = connect_plugin(&app_socket, "app");

    let stop_b = serve_service(
        &b_speech,
        "speech",
        ServiceDeclaration {
            name: "speech".into(),
            methods: vec![speech_method("narrate_piece", false, None, false)],
            events: Vec::new(),
        },
        |_method, _args| Ok(json!({"from": "b"})),
    );

    wait(
        || "speech routes to b".into(),
        || {
            let res = app
                .call(
                    "service_call",
                    json!({"service": "speech", "method": "narrate_piece", "args": {}}),
                )
                .ok()?;
            (res["from"] == "b").then_some(())
        },
    );

    // Worker begins stopping, then its plugin withdraws its service while the link is still up.
    b.0.run(crate::control::server::begin_stop);
    let speech_ctl = connect_plugin(&b_speech, "speech");
    speech_ctl
        .call("set_services", json!({"services": []}))
        .unwrap();
    stop_b.store(true, std::sync::atomic::Ordering::Release);
    wait(
        || "b's local plugin_offers is now empty".into(),
        || {
            let offers = b.call("plugin_offers", json!({}));
            offers
                .get("services")
                .and_then(Value::as_array)
                .is_none_or(Vec::is_empty)
                .then_some(())
        },
    );
    // Give `tell_lists` a chance to react to the `Event::Services` change while still linked,
    // then disconnect `b` as on shutdown.
    let _ = app.next_event(Duration::from_millis(300));
    coordinator.cut();
    wait(
        || "coordinator sees b offline".into(),
        || {
            let list = app.call("list_workers", json!({})).ok()?;
            let row = list["workers"]
                .as_array()?
                .iter()
                .find(|w| w["name"] == "b")?;
            (row["state"] != "linked").then_some(())
        },
    );

    let err = app
        .call(
            "service_call",
            json!({"service": "speech", "method": "narrate_piece", "args": {}}),
        )
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("Voice runs on b, which is off"),
        "expected away message for b, got: {err}"
    );
}
