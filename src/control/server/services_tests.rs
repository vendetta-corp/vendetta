//! Services plugins serve, through the worker's socket: listing, callers,
//! bounds, deadlines, cancellation, raised events, plugin schedules, and a
//! plugin's end. The registry's own rules are `vendetta_plugins::services`'
//! tests; these are what the worker adds around it.

use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    io::{BufRead, BufReader, Write},
    sync::mpsc,
};
use vendetta_protocol_rt::Client;

const AUDIO: usize = 16 * 1024 * 1024;
const PATIENCE: Duration = Duration::from_secs(30);

fn schedule(id: &str) -> Value {
    json!({"id": id, "at": "2033-05-18T05:00:00Z", "enabled": true, "provider": "fixture",
           "session_id": null, "session_file": null, "cwd": "/tmp", "tmux_session": "p",
           "prompt": "Fixture, never run"})
}

/// The `echo` plugin, run as a child process of the test (its own pid, so
/// the worker tells it from the test's callers): serves its methods until
/// the worker or its stdin goes, printing what it took and heard.
#[test]
#[ignore = "a child process of a_plugins_services_are_listed_called_bounded_cancelled_and_end_with_it"]
fn echo_plugin() {
    let Some(socket) = std::env::var_os(ECHO_SOCKET) else {
        return;
    };
    let mut go = String::new();
    std::io::stdin().read_line(&mut go).unwrap();
    thread::spawn(|| {
        let _ = std::io::stdin().read_line(&mut String::new());
        std::process::exit(0);
    });
    let plugin = Arc::new(Client::connect(Path::new(&socket), "echo").unwrap());
    let bad = plugin
        .call(
            "set_services",
            json!({"services": [{"name": "Bad", "methods": [{"name": "x"}]}]}),
        )
        .unwrap_err();
    println!("HEARD bad {bad}");
    plugin
        .call(
            "set_services",
            json!({"services": [
                {"name": "echo", "methods": [
                    {"name": "echo", "callers": ["plugin", "any"]},
                    {"name": "plugins_only", "callers": ["plugin"]},
                    {"name": "worker_only"},
                    {"name": "audio", "callers": ["any"], "max_args": 23 * 1024 * 1024, "deadline_ms": 60000},
                    {"name": "silent", "callers": ["any"], "deadline_ms": 2000},
                    {"name": "raise", "callers": ["any"]},
                    {"name": "schedules", "callers": ["any"]},
                ]},
                {"name": "tasks", "events": ["tasks"], "methods": [{"name": "projection"}]},
            ]}),
        )
        .unwrap();
    plugin.subscribe(&[Topic::ServiceCalls]).unwrap();
    println!("HEARD ready");
    let (said, heard) = mpsc::channel::<String>();
    thread::spawn(move || {
        for line in heard {
            println!("HEARD {line}");
        }
    });
    serve_echo(plugin, said);
}

const ECHO_SOCKET: &str = "VENDETTA_TEST_ECHO_SOCKET";

fn serve_echo(plugin: Arc<Client>, heard: mpsc::Sender<String>) {
    while let Ok(Some(event)) = plugin.next_event(PATIENCE) {
        match event {
            Event::ServiceCall { call, .. } => {
                let plugin = plugin.clone();
                let heard = heard.clone();
                thread::spawn(move || {
                    let Ok(taken) = plugin.call("service_take", json!({"call": call})) else {
                        return;
                    };
                    let method = taken["method"].as_str().unwrap_or_default().to_owned();
                    let args = taken["args"].clone();
                    let result = match method.as_str() {
                        "silent" => {
                            let _ = heard.send(format!("silent taken {call}"));
                            return;
                        }
                        "audio" => {
                            let data = STANDARD.decode(args["audio"].as_str().unwrap()).unwrap();
                            json!({"bytes": data.len(), "sum": checksum(&data)})
                        }
                        "raise" => plugin
                            .call("raise_event", json!({"kind": "tasks"}))
                            .unwrap(),
                        "schedules" => {
                            let upsert = |id: &str| match plugin
                                .call("schedule_upsert", json!({"schedule": schedule(id)}))
                            {
                                Ok(result) => json!({"result": result}),
                                Err(error) => json!({"error": error.to_string()}),
                            };
                            if args["remove"] == true {
                                plugin
                                    .call("schedule_remove", json!({"id": "echo-reminder"}))
                                    .unwrap()
                            } else {
                                json!({"ours": upsert("echo-reminder"),
                                       "theirs": upsert("other-reminder"),
                                       "bare": upsert("echo-")})
                            }
                        }
                        _ => json!({"args": args, "caller": taken["caller"]}),
                    };
                    plugin
                        .call("service_reply", json!({"call": call, "result": result}))
                        .unwrap();
                });
            }
            Event::ServiceCancelled { call } => {
                let late = plugin.call("service_reply", json!({"call": call, "result": {}}));
                let _ = heard.send(format!(
                    "cancelled {call} {}",
                    late.err()
                        .map(|error| error.to_string())
                        .unwrap_or_default()
                ));
            }
            _ => {}
        }
    }
}

/// Each byte weighed by its place, so a reordered or shifted copy differs.
fn checksum(bytes: &[u8]) -> u64 {
    bytes.iter().enumerate().fold(0u64, |sum, (index, byte)| {
        sum.wrapping_add((index as u64 + 1).wrapping_mul(u64::from(*byte)))
    })
}

fn heard_until(heard: &mpsc::Receiver<String>, wanted: &str) -> String {
    loop {
        let line = heard
            .recv_timeout(PATIENCE)
            .unwrap_or_else(|_| panic!("the plugin never said {wanted}"));
        if line.starts_with(wanted) {
            return line;
        }
    }
}

#[test]
fn a_plugins_services_are_listed_called_bounded_cancelled_and_end_with_it() {
    vendetta_layers_testing::serve();
    let directory = vendetta_layers_testing::tempdir().unwrap();
    let supervision = Supervision::default();
    let server = Server::bind(
        directory.path().join("control/test.sock"),
        directory.path().join("no-tmux"),
        supervision.clone(),
    )
    .unwrap();
    let connect = |name: &str| Client::connect(server.path(), name).unwrap();
    let pid = std::process::id();
    let start = vendetta_agents::agents::discovery::process_start(pid);

    // The echo plugin, its own process, trusted before it says hello.
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "control::server::services_tests::echo_plugin",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(ECHO_SOCKET, server.path())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let echo_pid = child.id();
    supervision.trust(
        "echo",
        vendetta_plugins::Manifest::default(),
        echo_pid,
        vendetta_agents::agents::discovery::process_start(echo_pid),
    );
    let mut stdin = child.stdin.take().unwrap();
    writeln!(stdin, "go").unwrap();
    let (said, heard) = mpsc::channel();
    let stdout = child.stdout.take().unwrap();
    thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            // libtest's own line may precede the first.
            if let Some((_, line)) = line.split_once("HEARD ") {
                let _ = said.send(line.to_owned());
            }
        }
    });
    let bad = heard_until(&heard, "bad");
    assert!(bad.contains("service"), "{bad}");
    heard_until(&heard, "ready");
    let own = |client: &Client| -> Vec<Value> {
        client.call("services", json!({})).unwrap()["services"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|service| service["plugin"] == "echo")
            .cloned()
            .collect()
    };
    // The owner's side: no supervised plugin, an `any` caller.
    let owner = connect("services-test");
    let listed = own(&owner);
    let names: Vec<_> = listed.iter().map(|service| &service["name"]).collect();
    assert_eq!(names, ["echo", "tasks"], "{listed:?}");
    assert_eq!(listed[0]["events"], json!([]));
    assert_eq!(listed[1]["events"], json!(["tasks"]));
    let methods: HashMap<_, _> = listed[0]["methods"]
        .as_array()
        .unwrap()
        .iter()
        .map(|method| (method["name"].as_str().unwrap().to_owned(), method.clone()))
        .collect();
    assert_eq!(methods["worker_only"]["callers"], json!([]));
    assert_eq!(methods["echo"]["callers"], json!(["plugin", "any"]));
    assert_eq!(methods["silent"]["deadline_ms"], 2000);

    let call = |client: &Client, method: &str, args: Value| {
        client.call_timeout(
            "service_call",
            json!({"service": "echo", "method": method, "args": args}),
            PATIENCE,
        )
    };
    // Who called comes with the call; methods refuse callers they do not name.
    assert_eq!(
        call(&owner, "echo", json!({"n": 1})).unwrap(),
        json!({"args": {"n": 1}, "caller": {"kind": "any"}})
    );
    for method in ["plugins_only", "worker_only"] {
        let refused = call(&owner, method, json!({})).unwrap_err();
        assert!(refused.to_string().contains("service_refused"), "{refused}");
    }
    let unknown = owner
        .call(
            "service_call",
            json!({"service": "nobody", "method": "x", "args": {}}),
        )
        .unwrap_err();
    assert!(unknown.to_string().contains("service_unknown"), "{unknown}");
    supervision.trust(
        "caller",
        vendetta_plugins::Manifest::default(),
        pid,
        start.clone(),
    );
    let as_plugin = connect("caller");
    let answered = call(&as_plugin, "plugins_only", json!({"from": "caller"})).unwrap();
    assert_eq!(
        answered["caller"],
        json!({"kind": "plugin", "plugin": "caller"})
    );
    let refused = call(&as_plugin, "worker_only", json!({})).unwrap_err();
    assert!(refused.to_string().contains("service_refused"), "{refused}");
    supervision.revoke(pid, &start);

    // 16 MiB of audio goes through as base64; args over a method's bound do not.
    let audio: Vec<u8> = (0..AUDIO).map(|index| (index * 31 % 251) as u8).collect();
    assert_eq!(
        call(&owner, "audio", json!({"audio": STANDARD.encode(&audio)})).unwrap(),
        json!({"bytes": AUDIO, "sum": checksum(&audio)})
    );
    let large = call(&owner, "echo", json!({"x": "y".repeat(70 * 1024)})).unwrap_err();
    assert!(large.to_string().contains("service_too_large"), "{large}");

    // Unanswered: a timeout within the shorter deadline, cancelled, never resent,
    // and the late answer refused.
    let started = Instant::now();
    let late = call(&owner, "silent", json!({})).unwrap_err();
    assert!(late.to_string().contains("service_timeout"), "{late}");
    assert!(started.elapsed() >= Duration::from_millis(1990), "{late}");
    heard_until(&heard, "silent taken");
    let cancelled = heard_until(&heard, "cancelled");
    assert!(cancelled.contains("service_call_unknown"), "{cancelled}");
    let started = Instant::now();
    let shorter = owner
        .call_timeout(
            "service_call",
            json!({"service": "echo", "method": "silent", "args": {}, "deadline_ms": 100}),
            PATIENCE,
        )
        .unwrap_err();
    assert!(shorter.to_string().contains("service_timeout"), "{shorter}");
    assert!(started.elapsed() < Duration::from_millis(1990));
    heard_until(&heard, "cancelled");

    // A caller that goes cancels its call.
    let leaving = Arc::new(connect("services-leaving"));
    let pending = {
        let leaving = leaving.clone();
        thread::spawn(move || {
            leaving.call(
                "service_call",
                json!({"service": "echo", "method": "silent", "args": {}, "deadline_ms": 60000}),
            )
        })
    };
    heard_until(&heard, "silent taken");
    leaving.close();
    let closed = Instant::now();
    heard_until(&heard, "cancelled");
    // Well before the method's own deadline, which would cancel it too.
    assert!(closed.elapsed() < Duration::from_secs(1));
    assert!(pending.join().unwrap().is_err());

    // raise_event reaches subscribers, only from the plugin that declared it.
    let subscriber = connect("events");
    subscriber.subscribe(&[Topic::Tasks]).unwrap();
    call(&owner, "raise", json!({})).unwrap();
    let raised = loop {
        match subscriber.next_event(PATIENCE).unwrap() {
            Some(Event::Tasks) => break true,
            Some(_) => {}
            None => break false,
        }
    };
    assert!(raised, "subscribers heard no tasks event");
    let undeclared = owner
        .call("raise_event", json!({"kind": "tasks"}))
        .unwrap_err();
    assert!(
        undeclared
            .to_string()
            .contains("only available to supervised plugins"),
        "{undeclared}"
    );
    supervision.trust(
        "caller",
        vendetta_plugins::Manifest::default(),
        pid,
        start.clone(),
    );
    let elsewhere = as_plugin
        .call("raise_event", json!({"kind": "tasks"}))
        .unwrap_err();
    assert!(elsewhere.to_string().contains("raises"), "{elsewhere}");
    supervision.revoke(pid, &start);

    // A plugin's schedules: its prefix alone, listed, read-only to others, removed.
    let made = call(&owner, "schedules", json!({})).unwrap();
    assert_eq!(
        made["ours"]["result"]["schedule"]["plugin"], "echo",
        "{made}"
    );
    assert!(
        made["theirs"]["error"]
            .as_str()
            .unwrap()
            .contains("begins with echo-"),
        "{made}"
    );
    assert!(made["bare"]["error"].is_string(), "{made}");
    let ours = |owner: &Client| {
        owner.call("list_schedules", json!({})).unwrap()["schedules"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|record| record["schedule"]["id"] == "echo-reminder")
            .cloned()
            .collect::<Vec<_>>()
    };
    let listed = ours(&owner);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["schedule"]["plugin"], "echo");
    let changed = owner
        .call(
            "update_schedule",
            json!({"id": "echo-reminder", "at": "2034-01-01T00:00:00Z", "provider": "fixture",
                   "new": true, "cwd": "/tmp", "tmux_session": "p", "prompt": "Changed"}),
        )
        .unwrap_err();
    assert!(changed.to_string().contains("read_only"), "{changed}");
    let outside = owner
        .call("schedule_upsert", json!({"schedule": {"id": "echo-x"}}))
        .unwrap_err();
    assert!(
        outside
            .to_string()
            .contains("only available to supervised plugins"),
        "{outside}"
    );
    let removed = call(&owner, "schedules", json!({"remove": true})).unwrap();
    assert_eq!(removed, json!({"removed": true}));
    assert!(ours(&owner).is_empty());

    // Its end fails its calls in flight and takes its services.
    let waiting = Arc::new(connect("services-waiting"));
    let pending = {
        let waiting = waiting.clone();
        thread::spawn(move || {
            waiting.call(
                "service_call",
                json!({"service": "echo", "method": "silent", "args": {}, "deadline_ms": 60000}),
            )
        })
    };
    heard_until(&heard, "silent taken");
    child.kill().unwrap();
    child.wait().unwrap();
    let gone = pending.join().unwrap().unwrap_err();
    assert!(gone.to_string().contains("service_gone"), "{gone}");
    let deadline = Instant::now() + PATIENCE;
    while !own(&owner).is_empty() {
        assert!(Instant::now() < deadline, "services outlived their plugin");
        thread::sleep(Duration::from_millis(20));
    }
}

/// Every method a chat plugin serves for the owner alone: another plugin is refused it, one that
/// speaks for the owner is taken for them.
#[test]
fn a_services_owner_methods_take_only_a_plugin_that_speaks_for_the_owner() {
    use vendetta_protocol::services::OF_THE_OWNER;
    let directory = tempfile::tempdir().unwrap();
    let supervision = vendetta_plugins::Supervision::default();
    let server = Server::bind(
        directory.path().join("control/test.sock"),
        directory.path().join("no-tmux"),
        supervision.clone(),
    )
    .unwrap();
    let pid = std::process::id();
    let start = vendetta_agents::agents::discovery::process_start(pid);
    let caller = |approves_secrets| {
        let manifest = vendetta_plugins::Manifest {
            approves_secrets,
            ..Default::default()
        };
        supervision.trust("caller", manifest, pid, start.clone());
        Client::connect(server.path(), "caller").unwrap()
    };
    let service = caller(false);
    let methods: Vec<_> = OF_THE_OWNER
        .iter()
        .map(|name| json!({"name": name, "callers": ["owner"], "deadline_ms": 50}))
        .collect();
    let declared = json!({"services": [{"name": "app", "methods": methods}]});
    service.call("set_services", declared).unwrap();
    for (speaks, said) in [(false, "owner_only"), (true, "service_timeout")] {
        let plugin = caller(speaks);
        for method in OF_THE_OWNER {
            let call = json!({"service": "app", "method": method, "args": {}});
            let refused = plugin.call("service_call", call).unwrap_err().to_string();
            assert!(refused.contains(said), "{method}: {refused}");
        }
    }
}
