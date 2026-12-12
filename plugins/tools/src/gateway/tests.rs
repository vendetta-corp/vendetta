//! The gateway against the stand-in MCP server the integration tests use.
use super::*;
use crate::share::inventory::{Server, State, Transport};
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
};

fn stand_in() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/stand_in_mcp.py")
}

fn server(name: &str, tools_file: &Path) -> Server {
    let definition = json!({"command": "python3",
        "args": [stand_in(), "stdio", tools_file], "env": {"STAND_MARK": name}});
    Server {
        name: name.into(),
        transport: Transport::Stdio,
        source: "user".into(),
        state: State::Ok,
        reason: None,
        hash: hex(&Sha256::digest(definition.to_string().as_bytes()))[..16].to_owned(),
        definition,
        root: None,
    }
}

fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < deadline, "{what}");
        thread::sleep(Duration::from_millis(50));
    }
}

struct Client {
    writer: UnixStream,
    reader: BufReader<UnixStream>,
}

impl Client {
    fn send(&mut self, message: Value) {
        let mut line = message.to_string();
        line.push('\n');
        self.writer.write_all(line.as_bytes()).unwrap();
    }

    /// The next message `keep` takes, skipping the rest.
    fn until(&mut self, keep: impl Fn(&Value) -> bool) -> Value {
        loop {
            let mut line = String::new();
            assert!(
                self.reader.read_line(&mut line).unwrap() > 0,
                "the gateway ended"
            );
            let message: Value = serde_json::from_str(&line).unwrap();
            if keep(&message) {
                return message;
            }
        }
    }

    fn call(&mut self, id: u64, method: &str, params: Value) -> Value {
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        self.until(|message| message["id"] == id)
    }
}

#[test]
fn a_target_lists_its_picks_calls_them_and_hears_of_changes() {
    if std::process::Command::new("python3")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("no python3: skipped");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let (one_tools, two_tools) = (dir.path().join("one.json"), dir.path().join("two.json"));
    std::fs::write(&one_tools, r#"["search", "get"]"#).unwrap();
    std::fs::write(&two_tools, r#"["search", "other"]"#).unwrap();
    let mut inventory = Inventory::default();
    for (name, tools) in [("one", &one_tools), ("two", &two_tools)] {
        inventory.servers.insert(name.into(), server(name, tools));
    }
    let gateway = Gateway::new(
        Arc::new(RwLock::new(inventory)),
        Arc::new(Store::new(dir.path().join("credentials.json"))),
        Failed::default(),
        dir.path(),
    );
    let wanted: BTreeSet<String> = ["one".to_owned(), "two".to_owned()].into();
    wait("both servers were listed", || {
        gateway.upkeep(&wanted, &BTreeSet::new(), None);
        gateway
            .listed()
            .values()
            .filter(|tools| tools.len() == 2)
            .count()
            == 2
    });
    // One server whole, one tool of the other: both new at once, the clash
    // takes both their prefixes.
    let picks = (vec!["one".to_owned()], vec!["two/search".to_owned()]);
    let view = gateway.view("sandbox:m", &picks.0, &picks.1);
    let names: Vec<&str> = view.tools.iter().map(|tool| tool.name.as_str()).collect();
    assert_eq!(names, ["get", "one__search", "two__search"]);
    let gate = Gate::new("sandbox:m");
    gate.set_view(view);
    let (near, far) = UnixStream::pair().unwrap();
    {
        let (gate, gateway) = (gate.clone(), gateway.clone());
        thread::spawn(move || session::serve(far, gate, gateway, None));
    }
    let mut client = Client {
        writer: near.try_clone().unwrap(),
        reader: BufReader::new(near),
    };
    let init = client.call(1, "initialize", json!({"protocolVersion": "2025-06-18"}));
    assert_eq!(init["result"]["serverInfo"]["name"], SERVER);
    assert_eq!(init["result"]["capabilities"]["tools"]["listChanged"], true);
    let listed = client.call(2, "tools/list", json!({}));
    assert_eq!(listed["result"]["tools"].as_array().unwrap().len(), 3);
    // Each call reaches its own server, under its own name there.
    let called = client.call(
        3,
        "tools/call",
        json!({"name": "two__search", "arguments": {}}),
    );
    assert_eq!(
        called["result"]["content"][0]["text"],
        "STAND-RESULT-search-two"
    );
    let called = client.call(4, "tools/call", json!({"name": "one__search"}));
    assert_eq!(
        called["result"]["content"][0]["text"],
        "STAND-RESULT-search-one"
    );
    assert_eq!(
        gate.in_use(),
        BTreeMap::from([("one".into(), 1), ("two".into(), 1)])
    );
    let unknown = client.call(5, "tools/call", json!({"name": "nope"}));
    assert!(
        unknown["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Unknown tool")
    );
    // The server says its tools changed: listed again, and the session told.
    std::fs::write(&one_tools, r#"["search", "get", "new"]"#).unwrap();
    wait("the change was listed", || {
        gateway.upkeep(&wanted, &BTreeSet::new(), None);
        gateway.listed()["one"].len() == 3
    });
    gate.set_view(gateway.view("sandbox:m", &picks.0, &picks.1));
    client.until(|message| message["method"] == "notifications/tools/list_changed");
    let listed = client.call(6, "tools/list", json!({}));
    let names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["get", "new", "one__search", "two__search"]);
    // Names stick across a restart of the plugin, kept on disk: with one
    // of the two gone, the other keeps its prefix.
    let again = Gateway::new(
        gateway.inventory.clone(),
        gateway.store.clone(),
        Failed::default(),
        dir.path(),
    );
    let view = again.view("sandbox:m", &[], &["two/search".to_owned()]);
    assert!(view.find("two__search").is_some(), "{view:?}");
    // Another target names its own: alone there, the tool is plain.
    let other = again.view("sandbox:n", &[], &["two/search".to_owned()]);
    assert!(other.find("search").is_some(), "{other:?}");
    gateway.stop();
}

/// A session that lists just after a pick, before the upstream was listed:
/// its answer waits for the listing, on a target's gateway and on a fleet
/// connection alike (#428).
#[test]
fn a_first_listing_waits_for_an_upstream_not_listed_yet() {
    if std::process::Command::new("python3")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("no python3: skipped");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let tools = dir.path().join("one.json");
    std::fs::write(&tools, r#"["cping"]"#).unwrap();
    let mut inventory = Inventory::default();
    inventory
        .servers
        .insert("one".into(), server("one", &tools));
    let gateway = Gateway::new(
        Arc::new(RwLock::new(inventory)),
        Arc::new(Store::new(dir.path().join("credentials.json"))),
        Failed::default(),
        dir.path(),
    );
    let picks = vec!["one".to_owned()];
    let view = gateway.view("host", &picks, &[]);
    assert!(view.pending && view.tools.is_empty(), "{view:?}");
    let gate = Gate::new("host");
    gate.set_view(view);
    let peer = gateway.next_peer();
    let connect = |peer: Option<u64>| {
        let (near, far) = UnixStream::pair().unwrap();
        let (gate, gateway) = (gate.clone(), gateway.clone());
        thread::spawn(move || session::serve(far, gate, gateway, peer));
        Client {
            writer: near.try_clone().unwrap(),
            reader: BufReader::new(near),
        }
    };
    let (mut target, mut fleet) = (connect(None), connect(Some(peer)));
    fleet.send(
        json!({"jsonrpc": "2.0", "method": "notifications/vendetta/wanted",
        "params": {"servers": ["one"]}}),
    );
    // Both ask before anything was listed; the answers wait for the listing.
    target.send(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}));
    fleet.send(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}));
    // The plugin's loop: lists what is wanted and sets the target's view.
    let looping = Arc::new(AtomicBool::new(true));
    {
        let (gateway, gate, looping) = (gateway.clone(), gate.clone(), looping.clone());
        thread::spawn(move || {
            while looping.load(Ordering::Acquire) {
                gateway.upkeep(&["one".to_owned()].into(), &BTreeSet::new(), None);
                gate.set_view(gateway.view("host", &["one".to_owned()], &[]));
                thread::sleep(Duration::from_millis(50));
            }
        });
    }
    let names = |listed: &Value| -> Vec<String> {
        listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_owned())
            .collect()
    };
    let listed = target.until(|message| message["id"] == 1);
    assert_eq!(names(&listed), ["cping"]);
    let listed = fleet.until(|message| message["id"] == 1);
    assert_eq!(names(&listed), ["one/cping"]);
    assert!(!gate.view().pending);
    looping.store(false, Ordering::Release);
    gateway.stop();
}
