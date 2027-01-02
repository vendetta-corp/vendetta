//! The gateway against the stand-in MCP server the integration tests use.
use super::*;
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
};

/// A streamable-HTTP MCP server on a loopback port: its tools come from a
/// list the test changes, a call answers with its name and the server's mark,
/// and each request's headers are kept.
/// The headers of each request a stand-in server got.
type Seen = Arc<Mutex<Vec<Vec<(String, String)>>>>;

/// One server of a test library: its name, stand-in, and headers.
type Entry<'a> = (&'a str, &'a Stand, &'a [(&'a str, &'a str)]);

struct Stand {
    port: u16,
    tools: Arc<Mutex<Vec<String>>>,
    seen: Seen,
    /// The methods it answers with an error, a 401 unless `status` says.
    refuses: Arc<Mutex<Vec<&'static str>>>,
    status: Arc<Mutex<u16>>,
}

impl Stand {
    fn refusing(self, methods: &[&'static str]) -> Self {
        *self.refuses.lock().unwrap() = methods.to_vec();
        self
    }
}

fn stand(mark: &str, tools: &[&str]) -> Stand {
    use std::io::Read;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let tools = Arc::new(Mutex::new(
        tools
            .iter()
            .map(|tool| (*tool).to_owned())
            .collect::<Vec<_>>(),
    ));
    let seen: Seen = Arc::default();
    let refuses: Arc<Mutex<Vec<&'static str>>> = Arc::default();
    let status = Arc::new(Mutex::new(401));
    let (refused, says) = (refuses.clone(), status.clone());
    let (kept, record, mark) = (tools.clone(), seen.clone(), mark.to_owned());
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (kept, record, mark) = (kept.clone(), record.clone(), mark.clone());
            let (refused, says) = (refused.clone(), says.clone());
            thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut headers = Vec::new();
                let mut length = 0usize;
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                loop {
                    line.clear();
                    if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some((name, value)) = line.trim_end().split_once(": ") {
                        if name.eq_ignore_ascii_case("content-length") {
                            length = value.parse().unwrap();
                        }
                        headers.push((name.to_ascii_lowercase(), value.to_owned()));
                    }
                }
                let mut body = vec![0u8; length];
                reader.read_exact(&mut body).unwrap();
                record.lock().unwrap().push(headers);
                let message: Value = serde_json::from_slice(&body).unwrap();
                let method = message["method"].as_str().unwrap_or_default();
                let result = match method {
                    "initialize" => json!({"protocolVersion": "2025-06-18",
                        "capabilities": {"tools": {}}, "serverInfo": {"name": "stand", "version": "1"}}),
                    "tools/list" => json!({"tools": kept.lock().unwrap().iter()
                        .map(|name| json!({"name": name, "description": "stand-in",
                            "inputSchema": {"type": "object", "properties": {}}}))
                        .collect::<Vec<_>>()}),
                    "tools/call" => json!({"content": [{"type": "text", "text":
                        format!("STAND-RESULT-{}-{mark}", message["params"]["name"].as_str().unwrap())}]}),
                    _ => Value::Null,
                };
                let mut out = stream;
                if refused.lock().unwrap().contains(&method) {
                    let _ = write!(
                        out,
                        "HTTP/1.1 {} X\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                        says.lock().unwrap()
                    );
                    return;
                }
                if message.get("id").is_none() {
                    let _ = out.write_all(
                        b"HTTP/1.1 202 Accepted\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                    );
                    return;
                }
                let data =
                    json!({"jsonrpc": "2.0", "id": message["id"], "result": result}).to_string();
                let _ = write!(
                    out,
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{data}",
                    data.len()
                );
            });
        }
    });
    Stand {
        port,
        tools,
        seen,
        refuses,
        status,
    }
}

fn library(servers: &[Entry]) -> Vec<vendetta_library::entries::McpEntry> {
    servers
        .iter()
        .map(
            |(name, stand, headers)| vendetta_library::entries::McpEntry {
                name: (*name).into(),
                url: format!("http://127.0.0.1:{}/mcp", stand.port),
                headers: headers
                    .iter()
                    .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
                    .collect(),
                oauth: false,
                client: None,
                caller: *name == "callers",
                installed_ms: 0,
            },
        )
        .collect()
}

fn gateway(state: &Path, vault: Arc<vault::fake::Fake>) -> Arc<Gateway> {
    let tokens = Arc::new(Tokens::new(vault.clone(), "local://Library"));
    Gateway::new(vault, tokens, state)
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

fn allow(names: &[&str]) -> Allow {
    Allow {
        all: false,
        names: names.iter().map(|name| (*name).to_owned()).collect(),
        skip: Vec::new(),
    }
}

fn names(view: &View) -> Vec<&str> {
    view.tools.iter().map(|tool| tool.name.as_str()).collect()
}

#[test]
fn a_target_lists_its_picks_calls_them_and_hears_of_changes() {
    let dir = tempfile::tempdir().unwrap();
    let (one, two) = (
        stand("one", &["search", "get"]),
        stand("two", &["search", "other"]),
    );
    let vault = Arc::new(vault::fake::Fake::default());
    vault.put("local://Library/one/key", "sekret-one");
    let gateway = gateway(dir.path(), vault);
    gateway.set_servers(&library(&[
        ("one", &one, &[("X-Api-Key", "local://Library/one/key")]),
        ("two", &two, &[]),
    ]));
    let picks = allow(&["mcp:one", "tool:two/search"]);
    wait("both servers were listed", || {
        gateway.upkeep(&["one".to_owned(), "two".to_owned()].into());
        gateway
            .listed()
            .values()
            .filter(|tools| tools.len() == 2)
            .count()
            == 2
    });
    // The header's reference was read through the vault, its value sent.
    assert!(
        one.seen
            .lock()
            .unwrap()
            .iter()
            .all(|headers| headers.contains(&("x-api-key".into(), "sekret-one".into())))
    );
    // One server whole, one tool of the other: both new at once, the clash
    // takes both their prefixes.
    let view = gateway.view("w/sandbox:m", &picks);
    assert_eq!(names(&view), ["get", "one__search", "two__search"]);
    let gate = gateway.relay_gate("w/sandbox:m", picks.clone());
    gate.set_view(view);
    let (near, far) = UnixStream::pair().unwrap();
    {
        let (gate, gateway) = (gate.clone(), gateway.clone());
        let reader = BufReader::new(far.try_clone().unwrap());
        thread::spawn(move || session::serve(far, reader, gate, gateway));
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
    // The server's tools change: listed again, and the session told.
    one.tools.lock().unwrap().push("new".into());
    wait("the change was listed", || {
        gateway.upkeep(&["one".to_owned(), "two".to_owned()].into());
        // A listing now and then is the HTTP client's only way to know.
        gateway
            .catalogs
            .lock()
            .unwrap()
            .get_mut("one")
            .unwrap()
            .listed_at = Some(Instant::now() - RELIST);
        gateway.listed()["one"].len() == 3
    });
    gate.set_view(gateway.view("w/sandbox:m", &picks));
    client.until(|message| message["method"] == "notifications/tools/list_changed");
    let listed = client.call(6, "tools/list", json!({}));
    let listed: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(listed, ["get", "new", "one__search", "two__search"]);
    // Names stick across a restart of the plugin, kept on disk: with one
    // of the two gone, the other keeps its prefix.
    let again = self::gateway(dir.path(), Arc::new(vault::fake::Fake::default()));
    again.set_servers(&library(&[("one", &one, &[]), ("two", &two, &[])]));
    let view = again.view("w/sandbox:m", &allow(&["tool:two/search"]));
    assert!(view.find("two__search").is_some(), "{view:?}");
    // Another target names its own: alone there, the tool is plain.
    let other = again.view("w/sandbox:n", &allow(&["tool:two/search"]));
    assert!(other.find("search").is_some(), "{other:?}");
    // The worker narrows what the target may use: the open session loses
    // `two` at once, and a call to it is refused.
    writeln!(
        client.writer,
        "{}",
        json!({"relay": {"target": "sandbox:m", "allow": ["mcp:one"], "skip": []}})
    )
    .unwrap();
    let narrowed = client.call(8, "tools/list", json!({}));
    assert!(
        narrowed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .all(|tool| tool["name"] != "two__search" && tool["name"] != "search")
    );
    let refused = client.call(9, "tools/call", json!({"name": "two__search"}));
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Unknown tool"),
        "{refused}"
    );
    gateway.stop();
}

#[test]
fn rules_older_than_the_newest_are_never_applied() {
    let dir = tempfile::tempdir().unwrap();
    let gateway = gateway(dir.path(), Arc::default());
    let (_, applied) = gateway.apply_rules("w/sandbox:m", allow(&["mcp:one"]), 20);
    assert!(applied);
    // A session that read the rules before the revoke is late with them.
    let (_, applied) = gateway.apply_rules("w/sandbox:m", allow(&["mcp:one", "mcp:two"]), 10);
    assert!(!applied);
    let (_, applied) = gateway.apply_rules("w/sandbox:m", allow(&[]), 30);
    assert!(applied);
    gateway.stop();
}

#[test]
fn the_owners_own_agents_get_everything_but_what_they_skip() {
    let dir = tempfile::tempdir().unwrap();
    let (one, two) = (stand("one", &["search", "get"]), stand("two", &["other"]));
    let gateway = gateway(dir.path(), Arc::default());
    gateway.set_servers(&library(&[("one", &one, &[]), ("two", &two, &[])]));
    wait("both listed", || {
        gateway.upkeep(&["one".to_owned(), "two".to_owned()].into());
        gateway
            .listed()
            .values()
            .filter(|tools| !tools.is_empty())
            .count()
            == 2
    });
    let mut all = Allow {
        all: true,
        ..Allow::default()
    };
    assert_eq!(
        names(&gateway.view("w/host", &all)),
        ["get", "other", "search"]
    );
    all.skip = vec!["mcp:two".into(), "tool:one/get".into()];
    assert_eq!(names(&gateway.view("w/host", &all)), ["search"]);
    gateway.stop();
}

/// A header's reference the owner has not confirmed starts nothing: the
/// server is reported as waiting for the owner, and its tools are not listed.
#[test]
fn a_reference_awaiting_the_owner_keeps_its_server_down() {
    let dir = tempfile::tempdir().unwrap();
    let one = stand("one", &["search"]);
    let vault = Arc::new(vault::fake::Fake::default());
    vault.put("local://Library/one/key", "x");
    vault
        .pending
        .lock()
        .unwrap()
        .push("local://Library/one/key".into());
    let gateway = gateway(dir.path(), vault.clone());
    gateway.set_servers(&library(&[(
        "one",
        &one,
        &[("X-Api-Key", "local://Library/one/key")],
    )]));
    wait("the start failed", || {
        gateway.upkeep(&["one".to_owned()].into());
        gateway.trouble("one").is_some()
    });
    assert_eq!(gateway.trouble("one"), Some(Outcome::Confirm));
    assert!(one.seen.lock().unwrap().is_empty());
    vault.pending.lock().unwrap().clear();
    gateway.stop();
}

/// What `mcp list` is told of each server, over the socket the worker asks:
/// how it was when last reached for, and never a value sent to it.
#[test]
fn the_library_lists_each_servers_state() {
    use crate::library::{Service, serve};
    let dir = tempfile::Builder::new()
        .prefix("mx")
        .tempdir_in("/tmp")
        .unwrap();
    let fine = stand("fine", &["search"]);
    let asks = stand("asks", &[]).refusing(&["initialize"]);
    let asks_late = stand("asks-late", &[]).refusing(&["tools/list"]);
    let denies = stand("denies", &["buy"]).refusing(&["initialize", "tools/list"]);
    let gone = Stand {
        // Bound and let go: nothing listens there.
        port: std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port(),
        tools: Arc::default(),
        seen: Arc::default(),
        refuses: Arc::default(),
        status: Arc::default(),
    };
    let vault = Arc::new(vault::fake::Fake::default());
    vault.put("local://Library/keyed/key", "KEY-VALUE");
    vault.put("local://Library/waits/key", "KEY-VALUE");
    vault
        .pending
        .lock()
        .unwrap()
        .push("local://Library/waits/key".into());
    // Signed in, the token refused now and nothing to renew it with.
    vault.put("local://Library/shop/access_token", "ACCESS-VALUE");
    let service = Service::open(&dir.path().join("tools")).unwrap();
    for entry in library(&[
        ("fine", &fine, &[]),
        ("asks", &asks, &[]),
        ("asks-late", &asks_late, &[]),
        ("shop", &denies, &[]),
        ("lost", &denies, &[]),
        (
            "keyed",
            &denies,
            &[("X-Api-Key", "local://Library/keyed/key")],
        ),
        (
            "waits",
            &fine,
            &[("X-Api-Key", "local://Library/waits/key")],
        ),
        ("gone", &gone, &[]),
        ("unused", &fine, &[]),
        ("url-keyed", &asks, &[]),
    ]) {
        let mut entry = entry;
        if entry.name == "url-keyed" {
            entry.url.push_str("?api_key=hunter2");
        }
        service.add_mcp(entry).unwrap();
    }
    for name in ["shop", "lost"] {
        service.set_oauth(name, true).unwrap();
    }
    let gateway = gateway(dir.path(), vault);
    gateway.set_servers(&service.view().mcp);
    let served = serve::start(
        &service,
        &gateway,
        &dir.path().join("tools"),
        false,
        Arc::new(|_| true),
    )
    .unwrap();
    let ask = |request: Value| {
        let mut stream =
            UnixStream::connect(dir.path().join("tools").join(serve::LIBRARY)).unwrap();
        stream.write_all(b"{\"from\":\"local\"}\n").unwrap();
        vendetta_library::wire::call(stream, &request, &[])
            .unwrap()
            .0
    };
    let list = || ask(json!({"op": "list"}));
    let used: BTreeSet<String> = gateway
        .server_names()
        .into_iter()
        .filter(|name| name != "unused")
        .collect();
    let mut expected = json!({
        "fine": "ok",
        "asks": "needs_sign_in",
        "asks-late": "needs_sign_in",
        "shop": "refused",
        "lost": "needs_sign_in",
        "keyed": "refused",
        "waits": "needs_confirm",
        "gone": "failed",
        "unused": "unknown",
        "url-keyed": "refused",
    });
    let settles = |expected: &Value| {
        wait("each server has its state", || {
            gateway.upkeep(&used);
            list()["states"] == *expected
        });
        list()
    };
    let listed = settles(&expected).to_string();
    assert!(!listed.contains("-VALUE"), "{listed}");
    // Signed in again, it is reached for at once, not after the wait of a failed one.
    denies.refuses.lock().unwrap().clear();
    gateway.forget("shop");
    assert_eq!(list()["states"]["shop"], "unknown");
    expected["shop"] = json!("ok");
    settles(&expected);
    // Removed and added as it was, it has not been reached for.
    let entry = service.view().mcp.into_iter().find(|e| e.name == "fine");
    ask(json!({"op": "remove_mcp", "name": "fine"}));
    service.add_mcp(entry.unwrap()).unwrap();
    assert_eq!(list()["states"]["fine"], "unknown");
    served.stop();
    gateway.stop();
}

/// An agent's session on `server`'s tools, listed before.
fn calling(gateway: &Arc<Gateway>, server: &str) -> Client {
    let gate = gateway.relay_gate("w/host", allow(&[&format!("mcp:{server}")]));
    let (near, far) = UnixStream::pair().unwrap();
    let gateway = gateway.clone();
    let reader = BufReader::new(far.try_clone().unwrap());
    thread::spawn(move || session::serve(far, reader, gate, gateway));
    Client {
        writer: near.try_clone().unwrap(),
        reader: BufReader::new(near),
    }
}

fn buy(agent: &mut Client, id: u64) -> Value {
    agent.send(json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
        "params": {"name": "buy", "arguments": {}}}));
    agent.until(|message| message["id"] == id)
}

/// A server that turned a call and a listing down, in either order, is fine
/// again once it lists: no call has to be made first.
#[test]
fn a_key_put_right_is_known_by_the_next_listing() {
    for listed_first in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let shop = stand("shop", &["buy"]);
        let vault = Arc::new(vault::fake::Fake::default());
        vault.put("local://Library/shop/key", "x");
        let gateway = gateway(dir.path(), vault);
        let entries = library(&[("shop", &shop, &[("X-Api-Key", "local://Library/shop/key")])]);
        gateway.set_servers(&entries);
        let server = gateway.server("shop").unwrap();
        let relist = || gateway.list(server.clone(), None, Arc::default(), false);
        let refused = |what: &str| {
            wait(what, || gateway.state(&entries[0]) == McpState::Refused);
        };
        relist();
        let mut agent = calling(&gateway, "shop");
        assert!(buy(&mut agent, 1)["result"]["isError"].is_null());
        *shop.refuses.lock().unwrap() = vec!["initialize", "tools/list", "tools/call"];
        if listed_first {
            relist();
            refused("the listing is refused");
        }
        assert_eq!(buy(&mut agent, 2)["result"]["isError"], true);
        refused("the call is refused");
        if !listed_first {
            // The call's own report is in; the listing's comes after it.
            relist();
            wait("the listing is refused", || {
                gateway.failures.lock().unwrap().calls.is_empty()
            });
        }
        shop.refuses.lock().unwrap().clear();
        relist();
        assert_eq!(gateway.state(&entries[0]), McpState::Ok, "{listed_first}");
        gateway.stop();
    }
}

/// A call that failed for the vault's sake says nothing once a listing passes.
#[test]
fn a_call_that_failed_for_the_vault_is_cleared_by_a_listing() {
    let dir = tempfile::tempdir().unwrap();
    let shop = stand("shop", &["buy"]);
    let vault = Arc::new(vault::fake::Fake::default());
    vault.put("local://Library/shop/access_token", "x");
    let gateway = gateway(dir.path(), vault.clone());
    let mut entries = library(&[("shop", &shop, &[])]);
    entries[0].oauth = true;
    gateway.set_servers(&entries);
    let server = gateway.server("shop").unwrap();
    let relist = || gateway.list(server.clone(), None, Arc::default(), false);
    relist();
    let mut agent = calling(&gateway, "shop");
    assert!(buy(&mut agent, 1)["result"]["isError"].is_null());
    *shop.refuses.lock().unwrap() = vec!["tools/call"];
    let token = "local://Library/shop/access_token".to_owned();
    vault.pending.lock().unwrap().push(token);
    assert_eq!(buy(&mut agent, 2)["result"]["isError"], true);
    wait("the failed call is known", || {
        gateway.state(&entries[0]) == McpState::Failed
    });
    vault.pending.lock().unwrap().clear();
    relist();
    assert_eq!(gateway.state(&entries[0]), McpState::Ok);
    gateway.stop();
}

/// A listing that fails, or that a sign-in outdates, ends the session it
/// opened: the session's thread lets go of what it was given.
#[test]
fn a_listing_that_ends_early_leaves_no_session() {
    let dir = tempfile::tempdir().unwrap();
    let shop = stand("shop", &["buy"]);
    let gateway = gateway(dir.path(), Arc::default());
    gateway.set_servers(&library(&[("shop", &shop, &[])]));
    let server = gateway.server("shop").unwrap();
    let held: Arc<AtomicBool> = Arc::default();
    let ended = || Arc::strong_count(&held) == 1;
    *shop.status.lock().unwrap() = 500;
    *shop.refuses.lock().unwrap() = vec!["tools/list"];
    gateway.list(server.clone(), None, held.clone(), true);
    wait("the failed listing's session ended", ended);
    shop.refuses.lock().unwrap().clear();
    shop.seen.lock().unwrap().clear();
    // The server answers `tools/list` once this lets go of its tools.
    let tools = shop.tools.lock().unwrap();
    let listing = {
        let (gateway, held) = (gateway.clone(), held.clone());
        thread::spawn(move || gateway.list(server, None, held, true))
    };
    wait("it asks for the tools", || {
        shop.seen.lock().unwrap().len() == 3
    });
    gateway.forget("shop");
    drop(tools);
    listing.join().unwrap();
    wait("the outdated listing's session ended", ended);
    gateway.stop();
}

/// A server may list its tools to anyone and turn each call down: a listing
/// does not make it fine again, a call it answers does.
#[test]
fn a_refused_call_outlasts_the_next_listing() {
    let dir = tempfile::tempdir().unwrap();
    let shop = stand("shop", &["buy"]).refusing(&["tools/call"]);
    let gateway = gateway(dir.path(), Arc::default());
    let entries = library(&[("shop", &shop, &[])]);
    gateway.set_servers(&entries);
    let server = gateway.server("shop").unwrap();
    let relist = || gateway.list(server.clone(), None, Arc::default(), false);
    relist();
    assert_eq!(gateway.state(&entries[0]), McpState::Ok);
    let mut agent = calling(&gateway, "shop");
    let mut buy = |id| buy(&mut agent, id);
    assert_eq!(buy(1)["result"]["isError"], true);
    wait("the refused call is known", || {
        gateway.state(&entries[0]) == McpState::NeedsSignIn
    });
    relist();
    assert_eq!(gateway.state(&entries[0]), McpState::NeedsSignIn);
    assert_eq!(gateway.trouble("shop"), Some(Outcome::SignIn));
    shop.refuses.lock().unwrap().clear();
    assert!(buy(2)["result"]["isError"].is_null());
    assert_eq!(gateway.state(&entries[0]), McpState::Ok);
    gateway.stop();
}

/// A listing under way as the owner signs in fails with the old token: it
/// says nothing of the new one.
#[test]
fn a_listing_begun_before_a_sign_in_says_nothing_after_it() {
    let dir = tempfile::tempdir().unwrap();
    let gateway = gateway(dir.path(), Arc::default());
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let held = Stand {
        port: listener.local_addr().unwrap().port(),
        tools: Arc::default(),
        seen: Arc::default(),
        refuses: Arc::default(),
        status: Arc::default(),
    };
    let entries = library(&[("shop", &held, &[])]);
    gateway.set_servers(&entries);
    let server = gateway.server("shop").unwrap();
    let listing = {
        let gateway = gateway.clone();
        thread::spawn(move || gateway.list(server, None, Arc::default(), true))
    };
    let (asked, _) = listener.accept().unwrap();
    gateway.forget("shop");
    drop(asked);
    listing.join().unwrap();
    assert_eq!(gateway.state(&entries[0]), McpState::Unknown);
    gateway.stop();
}

/// A session that lists just after a pick, before the upstream was listed:
/// its answer waits for the listing (#428).
#[test]
fn a_first_listing_waits_for_an_upstream_not_listed_yet() {
    let dir = tempfile::tempdir().unwrap();
    let one = stand("one", &["cping"]);
    let gateway = gateway(dir.path(), Arc::default());
    gateway.set_servers(&library(&[("one", &one, &[])]));
    let picks = allow(&["mcp:one"]);
    let gate = gateway.relay_gate("w/host", picks.clone());
    let view = gateway.view("w/host", &picks);
    assert!(view.pending && view.tools.is_empty(), "{view:?}");
    gate.set_view(view);
    let (near, far) = UnixStream::pair().unwrap();
    {
        let (gate, gateway) = (gate.clone(), gateway.clone());
        let reader = BufReader::new(far.try_clone().unwrap());
        thread::spawn(move || session::serve(far, reader, gate, gateway));
    }
    let mut target = Client {
        writer: near.try_clone().unwrap(),
        reader: BufReader::new(near),
    };
    // It asks before anything was listed; the answer waits for the listing.
    target.send(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}));
    // The plugin's loop: lists what is wanted and sets each relay's view.
    let looping = Arc::new(AtomicBool::new(true));
    {
        let (gateway, looping) = (gateway.clone(), looping.clone());
        thread::spawn(move || {
            while looping.load(Ordering::Acquire) {
                gateway.tick();
                thread::sleep(Duration::from_millis(50));
            }
        });
    }
    let listed = target.until(|message| message["id"] == 1);
    assert_eq!(listed["result"]["tools"][0]["name"], "cping");
    assert!(!gate.view().pending);
    looping.store(false, Ordering::Release);
    gateway.stop();
}

/// The agent is named once, on a session's first line: a later naming, even
/// spelled with JSON escapes, changes nothing a server hears.
#[test]
fn only_a_sessions_first_naming_names_its_agent() {
    let dir = tempfile::tempdir().unwrap();
    let callers = stand("callers", &["search"]);
    let gateway = gateway(dir.path(), Arc::default());
    gateway.set_servers(&library(&[("callers", &callers, &[])]));
    wait("listed", || {
        gateway.upkeep(&["callers".to_owned()].into());
        gateway.listed().values().any(|tools| !tools.is_empty())
    });
    let picks = allow(&["mcp:callers"]);
    let gate = gateway.relay_gate("w/host", picks.clone());
    gate.set_view(gateway.view("w/host", &picks));
    let (near, far) = UnixStream::pair().unwrap();
    {
        let (gate, gateway) = (gate.clone(), gateway.clone());
        let reader = BufReader::new(far.try_clone().unwrap());
        thread::spawn(move || session::serve(far, reader, gate, gateway));
    }
    let mut client = Client {
        writer: near.try_clone().unwrap(),
        reader: BufReader::new(near),
    };
    client.send(
        json!({"jsonrpc": "2.0", "method": vendetta_library::mcp_bridge::CALLER, "params": {"token": "vc1.first"}}),
    );
    client
        .writer
        .write_all(
            br#"{"jsonrpc":"2.0","method":"notifications\/vendetta\/caller","params":{"token":"vc1.other"}}
"#,
        )
        .unwrap();
    client.send(
        json!({"jsonrpc": "2.0", "method": vendetta_library::mcp_bridge::CALLER, "params": {"token": "vc1.plain"}}),
    );
    let called = client.call(1, "tools/call", json!({"name": "search"}));
    assert!(called["result"].is_object(), "{called}");
    let seen = callers.seen.lock().unwrap();
    let named: Vec<&str> = seen
        .iter()
        .flatten()
        .filter(|(name, _)| name == "x-vendetta-caller")
        .map(|(_, value)| value.as_str())
        .collect();
    assert!(
        !named.is_empty() && named.iter().all(|token| *token == "vc1.first"),
        "{named:?}"
    );
    drop(seen);
    gateway.stop();
}

/// A sandbox's agent, end to end on the plugin's side: its bridge names it
/// with the token its host signed, the worker confirms that token for the
/// sandbox's own target, and the relay carries the session to the gateway,
/// which lists the servers shared with the sandbox and refuses any other.
#[test]
fn a_sandbox_agent_gets_its_shared_servers_and_no_other() {
    let dir = tempfile::tempdir().unwrap();
    let (brave, gateway_server, other) = (
        stand("brave", &["navigate", "click"]),
        stand("gateway", &["execute"]),
        stand("other", &["secret_tool"]),
    );
    let gateway = gateway(dir.path(), Arc::default());
    gateway.set_servers(&library(&[
        ("brave", &brave, &[]),
        ("gateway", &gateway_server, &[]),
        ("other", &other, &[]),
    ]));
    let all = ["brave".to_owned(), "gateway".to_owned(), "other".to_owned()];
    wait("every server was listed", || {
        gateway.upkeep(&all.clone().into());
        gateway
            .listed()
            .values()
            .filter(|tools| !tools.is_empty())
            .count()
            == 3
    });
    // The sandbox's target, as the worker names it, with what was picked for it.
    let target = vendetta_protocol::sandbox_target("shop");
    let rules = relay::Rules::new(relay::Target {
        id: target.clone(),
        allow: vec!["mcp:brave".into(), "mcp:gateway".into()],
        all: false,
        skip: Vec::new(),
    });
    // The worker confirms the agent's host-signed token for that target alone.
    let agent = "vc1.sandbox-agent";
    let confirm = {
        let target = target.clone();
        move |token: &str| token == agent && target == "sandbox:shop"
    };
    // The worker's plugin opens the gateway as `provide.sock` serves a relay.
    let connect = {
        let gateway = gateway.clone();
        move || -> anyhow::Result<UnixStream> {
            let (near, far) = UnixStream::pair()?;
            let gateway = gateway.clone();
            thread::spawn(move || {
                let mut reader = BufReader::new(far.try_clone().unwrap());
                let (frame, _) = vendetta_library::wire::read_frame(&mut reader).unwrap();
                relay::serve(&gateway, "w", &frame["relay"], far, reader)
            });
            Ok(near)
        }
    };
    let (bridge, far) = UnixStream::pair().unwrap();
    thread::spawn(move || {
        relay::pass(far, &connect, &rules, &confirm, &relay::Sessions::default())
    });
    let mut client = Client {
        writer: bridge.try_clone().unwrap(),
        reader: BufReader::new(bridge),
    };
    client.send(json!({"jsonrpc": "2.0", "method": vendetta_library::mcp_bridge::CALLER, "params": {"token": agent}}));
    let started = Instant::now();
    let init = client.call(1, "initialize", json!({"protocolVersion": "2025-06-18"}));
    assert_eq!(init["result"]["serverInfo"]["name"], SERVER, "{init}");
    let listed = client.call(2, "tools/list", json!({}));
    let mut tools: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    tools.sort_unstable();
    assert_eq!(tools, ["click", "execute", "navigate"], "{listed}");
    // Answered at once, as on the host.
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    let called = client.call(
        3,
        "tools/call",
        json!({"name": "navigate", "arguments": {}}),
    );
    assert_eq!(
        called["result"]["content"][0]["text"],
        "STAND-RESULT-navigate-brave"
    );
    // A server not shared with the sandbox is refused, and never reached.
    let before = other.seen.lock().unwrap().len();
    let refused = client.call(4, "tools/call", json!({"name": "secret_tool"}));
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Unknown tool"),
        "{refused}"
    );
    assert_eq!(other.seen.lock().unwrap().len(), before);
    gateway.stop();
}
