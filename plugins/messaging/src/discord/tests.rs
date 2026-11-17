use super::channels::channel_name;
use super::payload::{has_any_controls, has_control, prepare_edit};
use super::status::{canonical_status, status_matches};
use super::*;
use base64::Engine;
use parking_lot::Mutex;
use std::{
    io::{ErrorKind, Write},
    net::{TcpListener, TcpStream},
    sync::mpsc,
    thread,
};

struct Request {
    method: String,
    path: String,
    headers: String,
    body: Vec<u8>,
}

impl Request {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
}

struct Reply {
    status: u16,
    body: Vec<u8>,
    mime: &'static str,
    extra_headers: String,
    disconnect: bool,
    delay: Duration,
}

impl Reply {
    fn json(value: Value) -> Self {
        Self {
            status: 200,
            body: serde_json::to_vec(&value).unwrap(),
            mime: "application/json",
            extra_headers: String::new(),
            disconnect: false,
            delay: Duration::ZERO,
        }
    }

    fn bytes(bytes: Vec<u8>, mime: &'static str) -> Self {
        Self {
            body: bytes,
            mime,
            ..Self::json(Value::Null)
        }
    }
}

struct Server {
    endpoint: String,
    requests: mpsc::Receiver<Request>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
    messages: Arc<Mutex<Vec<Value>>>,
}

impl Server {
    fn new(mut handler: impl FnMut(&Request) -> Reply + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let (sender, requests) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let messages = Arc::new(Mutex::new(Vec::new()));
        let stored = messages.clone();
        let worker = thread::spawn(move || {
            while !stopping.load(Ordering::Relaxed) {
                let (mut stream, _) = match listener.accept() {
                    Ok(connection) => connection,
                    Err(error) if error.kind() == ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                    Err(_) => break,
                };
                // macOS hands on the listener's nonblocking mode.
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                stream
                    .set_write_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let Some(request) = read_request(&mut stream) else {
                    continue;
                };
                let mut reply = handler(&request);
                if reply.status == 404
                    && request.method == "GET"
                    && let Some((route, query)) = request.path.split_once("/messages?")
                {
                    let channel = route.strip_prefix("/channels/").unwrap();
                    let values = query
                        .split('&')
                        .filter_map(|part| part.split_once('='))
                        .collect::<HashMap<_, _>>();
                    let limit: usize = values["limit"].parse().unwrap();
                    let after = values.get("after").map(|id| id.parse::<u64>().unwrap());
                    let mut page = stored
                        .lock()
                        .iter()
                        .filter(|message: &&Value| {
                            message["channel_id"] == channel
                                && after.is_none_or(|after| {
                                    message["id"].as_str().unwrap().parse::<u64>().unwrap() > after
                                })
                        })
                        .cloned()
                        .collect::<Vec<_>>();
                    page.sort_by_key(|message| {
                        message["id"].as_str().unwrap().parse::<u64>().unwrap()
                    });
                    if after.is_some() {
                        page.truncate(limit);
                        page.reverse();
                    } else {
                        page.reverse();
                        page.truncate(limit);
                    }
                    reply = Reply::json(json!(page));
                }
                sender.send(request).unwrap();
                if reply.disconnect {
                    continue;
                }
                let until = Instant::now() + reply.delay;
                while Instant::now() < until && !stopping.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(2));
                }
                if stopping.load(Ordering::Relaxed) {
                    break;
                }
                let _ = write!(
                    stream,
                    "HTTP/1.1 {} Test\r\nContent-Type: {}\r\nContent-Length: {}\r\n{}Connection: close\r\n\r\n",
                    reply.status,
                    reply.mime,
                    reply.body.len(),
                    reply.extra_headers
                );
                let _ = stream.write_all(&reply.body);
            }
        });
        Self {
            endpoint,
            requests,
            stop,
            worker: Some(worker),
            messages,
        }
    }

    fn connect(&self) -> Discord {
        Discord::connect_for_test(
            &settings(),
            Arc::new(AtomicBool::new(false)),
            &self.endpoint,
            "synthetic.bot.token",
        )
        .unwrap()
    }

    fn push(&self, client: &mut Discord, event: Value) {
        if event["t"] == "MESSAGE_CREATE" {
            let mut message = event["d"].clone();
            if message["guild_id"] == "100" {
                message.as_object_mut().unwrap().remove("guild_id");
            }
            self.messages.lock().push(message);
        }
        client.push_event_for_test(event);
    }

    fn requests(&self) -> Vec<Request> {
        self.requests.try_iter().collect()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.worker.take().unwrap().join().unwrap();
    }
}

fn read_request(stream: &mut TcpStream) -> Option<Request> {
    let mut bytes = Vec::new();
    while !bytes.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        stream.read_exact(&mut byte).ok()?;
        bytes.push(byte[0]);
        if bytes.len() > 16 * 1024 {
            return None;
        }
    }
    let headers = String::from_utf8(bytes).ok()?;
    let mut line = headers.lines().next()?.split_whitespace();
    let method = line.next()?.to_owned();
    let path = line.next()?.to_owned();
    let size = headers
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    if size > MAX_IMAGE_BYTES + 16 * 1024 {
        return None;
    }
    let mut body = vec![0; size];
    stream.read_exact(&mut body).ok()?;
    Some(Request {
        method,
        path,
        headers,
        body,
    })
}

fn settings() -> DiscordSettings {
    DiscordSettings {
        owner_id: "42".into(),
        guild_id: "100".into(),
        category_id: "150".into(),
        channel_id: "200".into(),
        token: vendetta_credentials::TokenSource::Env {
            env: "VENDETTA_DISCORD_TEST_TOKEN".into(),
        },
    }
}

fn overwrites() -> Value {
    json!([
        {"id": "100", "type": 0, "allow": "0", "deny": "1024"},
        {"id": "42", "type": 1, "allow": "1024", "deny": "0"},
        {"id": "123", "type": 1, "allow": "1024", "deny": "0"}
    ])
}
fn category() -> Value {
    json!({"id": "150", "guild_id": "100", "type": 4,
            "permission_overwrites": overwrites()})
}
fn project_category() -> Value {
    json!({"id": "250", "guild_id": "100", "type": 4, "name": "Project / 日本語",
            "permission_overwrites": overwrites()})
}
fn parent() -> Value {
    json!({"id": "200", "guild_id": "100", "type": 0, "parent_id": "150",
            "permission_overwrites": overwrites()})
}
fn conversation_metadata() -> Value {
    json!({"id": "300", "guild_id": "100", "parent_id": "250", "type": 0,
            "name": "topic", "topic": "vendetta:channels:123:42:100:150:200",
            "permission_overwrites": overwrites()})
}
fn destination() -> Destination {
    Destination {
        channel: "200".into(),
        thread: Some("300".into()),
        group: Some("250".into()),
    }
}
fn root() -> Destination {
    Destination {
        channel: "200".into(),
        thread: None,
        group: None,
    }
}
fn history() -> Vec<HistoryCursor> {
    vec![
        HistoryCursor {
            destination: root(),
            message_id: 200,
        },
        HistoryCursor {
            destination: destination(),
            message_id: 300,
        },
    ]
}
fn message(id: &str, channel: &str, author: &str, content: &str) -> Value {
    json!({"id": id, "channel_id": channel, "type": 0, "edited_timestamp": null,
            "author": {"id": author, "bot": author == "123"}, "content": content, "attachments": [], "components": [], "flags": 0})
}
fn dispatch(mut message: Value) -> Value {
    if message.get("guild_id").is_none() {
        message["guild_id"] = json!("100");
    }
    json!({"t": "MESSAGE_CREATE", "s": 900, "d": message})
}
fn menu() -> Value {
    let mut message = message("400", "300", "123", "");
    message["flags"] = json!(components::FLAG | 4);
    message["components"] = json!([{"type": 17, "components": [
        {"type": 10, "content": "Choose"},
        {"type": 1, "components": [
            {"type": 2, "style": 2, "custom_id": "q:nonce:0:pick-0:0", "label": "One"}
        ]},
        {"type": 1, "components": [
            {"type": 3, "custom_id": rendering::SELECT_ID, "options": [{"label": "Two", "value": "q:nonce:0:pick-0:1"}]}
        ]},
        {"type": 10, "content": components::QUESTION_MARKER}
    ]}]);
    message
}
fn interaction() -> Value {
    json!({"t": "INTERACTION_CREATE", "s": 901, "_vendetta_ack": true, "d": {
        "id": "700", "application_id": "123", "type": 3, "guild_id": "100", "channel_id": "300",
        "member": {"user": {"id": "42", "bot": false}}, "token": "private-interaction-token",
        "message": menu(), "data": {"component_type": 2, "custom_id": "q:nonce:0:pick-0:0"}
    }})
}
fn ordinary_reply(request: &Request) -> Reply {
    match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/users/@me") => Reply::json(json!({"id": "123", "bot": true})),
        ("GET", "/channels/150") => Reply::json(category()),
        ("GET", "/channels/250") => Reply::json(project_category()),
        ("GET", "/channels/200") => Reply::json(parent()),
        ("GET", "/channels/300") | ("DELETE", "/channels/300") => {
            Reply::json(conversation_metadata())
        }
        ("POST", "/guilds/100/channels") if request.json()["type"] == 4 => {
            let mut metadata = project_category();
            metadata["name"] = request.json()["name"].clone();
            metadata["permission_overwrites"] = request.json()["permission_overwrites"].clone();
            Reply::json(metadata)
        }
        ("POST", "/guilds/100/channels") | ("PATCH", "/channels/300") => {
            let mut metadata = conversation_metadata();
            if let Some(name) = request.json().get("name") {
                metadata["name"] = name.clone();
            }
            Reply::json(metadata)
        }
        ("GET", "/channels/300/messages/400") => Reply::json(menu()),
        ("POST", "/channels/300/messages") | ("PATCH", "/channels/300/messages/400") => {
            let mut result = menu();
            let payload = if request.headers.contains("multipart/form-data") {
                let body = String::from_utf8_lossy(&request.body);
                let raw = body
                    .split("\r\n\r\n")
                    .nth(1)
                    .unwrap()
                    .split("\r\n--")
                    .next()
                    .unwrap();
                serde_json::from_str::<Value>(raw).unwrap()
            } else {
                request.json()
            };
            for key in ["components", "flags"] {
                if let Some(value) = payload.get(key) {
                    result[key] = value.clone();
                }
            }
            if request.headers.contains("multipart/form-data") {
                let gallery = result["components"]
                    .as_array_mut()
                    .unwrap()
                    .iter_mut()
                    .find(|node| node["type"] == 12)
                    .unwrap();
                gallery["items"][0]["media"] =
                    gallery_message()["components"][1]["items"][0]["media"].clone();
                // Referenced files belong to the component, not the root attachment list.
                result["attachments"] = json!([]);
            }
            Reply::json(result)
        }
        ("POST", "/channels/200/messages") => Reply::json(message("400", "200", "123", "sent")),
        ("POST", "/webhooks/123/private-interaction-token") => {
            let mut result = message("800", "300", "123", "accepted");
            result["flags"] = request.json()["flags"].clone();
            result["components"] = request.json()["components"].clone();
            result["webhook_id"] = json!("123");
            Reply::json(result)
        }
        _ => Reply {
            status: 404,
            ..Reply::json(json!({"message": "not found"}))
        },
    }
}

#[test]
fn status_creation_distinguishes_preflight_deferral_and_uncertain_dispatch() {
    for case in ["rate", "disconnect", "server-error"] {
        let server = Server::new(move |request| {
            if request.method == "POST" && request.path == "/channels/300/messages" {
                return match case {
                    "rate" => Reply {
                        status: 429,
                        extra_headers: "Retry-After: 7200\r\n".into(),
                        ..Reply::json(json!({"retry_after": 3600, "global": false}))
                    },
                    "disconnect" => Reply {
                        disconnect: true,
                        ..Reply::json(Value::Null)
                    },
                    _ => Reply {
                        status: 503,
                        ..Reply::json(Value::Null)
                    },
                };
            }
            ordinary_reply(request)
        });
        let mut client = server.connect();
        match client
            .create_status(&destination(), &status_rendered())
            .unwrap()
        {
            StatusCreateOutcome::Deferred(delay) => {
                assert_eq!(case, "rate");
                assert!(delay >= Duration::from_secs(7200));
            }
            StatusCreateOutcome::Uncertain => assert_ne!(case, "rate"),
            StatusCreateOutcome::Created(_) => panic!("Rejected creation claimed a receipt"),
        }
        assert_eq!(
            server
                .requests()
                .iter()
                .filter(|r| r.method == "POST")
                .count(),
            1
        );
        // A second invocation while cooling down fails before dispatch.
        assert!(
            client
                .create_status(&destination(), &status_rendered())
                .is_err()
        );
        assert!(server.requests().is_empty());
    }
}

fn status_rendered() -> Rendered {
    let mut rendered = components::message(vec![components::container(
        vec![
            components::text("## Synthetic session\nRunning"),
            json!({"type": 1, "components": [
                {"type": 2, "style": 5, "label": "Latest", "url": "https://discord.com/channels/100/300/399"},
                {"type": 2, "style": 2, "label": "Refresh", "custom_id": "s:0123456789abcdef0123456789abcdef:refresh"}
            ]}),
            components::text(components::AGENT_MARKER),
        ],
        Some(123),
    )]);
    rendered.payload["_vendetta_status"] = json!(true);
    rendered
}

fn status_receipt(payload: &Value) -> Value {
    let mut receipt = message("400", "300", "123", "Agent status");
    for key in ["content", "embeds", "components", "flags"] {
        if let Some(value) = payload.get(key) {
            receipt[key] = value.clone();
        }
    }
    receipt["components"][0]["id"] = json!(1);
    receipt["components"][0]["spoiler"] = json!(false);
    receipt["components"][0]["components"][0]["id"] = json!(2);
    receipt["components"][0]["components"][1]["components"][1]["disabled"] = json!(false);
    receipt["pinned"] = json!(true);
    receipt
}

#[test]
fn messages_into_a_muted_agents_channel_suppress_notifications() {
    let server = Server::new(ordinary_reply);
    let mut client = server.connect();
    let text = client.render("Done.", Format::Markdown).unwrap().remove(0);
    client.send(&destination(), &text).unwrap();
    client.set_chats(&[super::super::Chat {
        destination: destination(),
        conversation_key: "conversation-a".into(),
        muted: true,
        kept: false,
        ephemeral: false,
        deletes_ms: None,
        machine: None,
        declared: None,
        shared: None,
        shared_key: None,
        shares: Vec::new(),
        reload_pending: false,
    }]);
    client.send(&destination(), &text).unwrap();
    let image = Image::from_bytes(png()).unwrap();
    client.send_image(&destination(), &image, None).unwrap();
    client.set_chats(&[]);
    client.set_quiet(true);
    client.send(&destination(), &text).unwrap();
    client.set_quiet(false);
    client.send(&destination(), &text).unwrap();
    let posts: Vec<_> = server
        .requests()
        .into_iter()
        .filter(|request| request.method == "POST" && request.path == "/channels/300/messages")
        .collect();
    assert_eq!(posts.len(), 5);
    assert_ne!(
        posts[3].json()["flags"].as_u64().unwrap() & SUPPRESS_NOTIFICATIONS,
        0
    );
    assert_eq!(
        posts[4].json()["flags"].as_u64().unwrap() & SUPPRESS_NOTIFICATIONS,
        0
    );
    assert_eq!(
        posts[0].json()["flags"].as_u64().unwrap() & SUPPRESS_NOTIFICATIONS,
        0
    );
    assert_ne!(
        posts[1].json()["flags"].as_u64().unwrap() & SUPPRESS_NOTIFICATIONS,
        0
    );
    let body = String::from_utf8_lossy(&posts[2].body);
    let payload: Value = serde_json::from_str(
        body.split("\r\n\r\n")
            .nth(1)
            .unwrap()
            .split("\r\n--")
            .next()
            .unwrap(),
    )
    .unwrap();
    assert_ne!(
        payload["flags"].as_u64().unwrap() & SUPPRESS_NOTIFICATIONS,
        0
    );
}

#[test]
fn status_create_whitelists_native_panels_and_never_pins() {
    let server = Server::new(|request| {
        if request.method == "POST" && request.path == "/channels/300/messages" {
            return Reply::json(status_receipt(&request.json()));
        }
        ordinary_reply(request)
    });
    let mut client = server.connect();
    let mut rendered = status_rendered();
    rendered.payload["attachments"] = json!([{"id": "foreign"}]);
    rendered.payload["message_reference"] = json!({"message_id": "900"});
    rendered.payload["embeds"] = json!([{"url": "https://evil.example"}]);
    assert!(
        matches!(client.create_status(&destination(), &rendered).unwrap(),
            StatusCreateOutcome::Created(id) if id == "400")
    );
    let requests = server.requests();
    let writes: Vec<_> = requests.iter().filter(|r| r.method != "GET").collect();
    assert_eq!(writes.len(), 1);
    let sent = writes[0].json();
    assert_eq!(sent["flags"], components::FLAG | 4 | 4096);
    assert_eq!(sent["allowed_mentions"], json!({"parse": []}));
    assert!(sent.get("attachments").is_none());
    assert!(sent.get("message_reference").is_none());
    assert!(sent.get("embeds").is_none());
    for (pointer, value) in [
        (
            "/components/0/components/0/content",
            json!("x".repeat(4001)),
        ),
        (
            "/components/0/components/1/components/0/label",
            json!("x".repeat(81)),
        ),
        (
            "/components/0/components/1/components/0/url",
            json!("https://discord.com/channels/999/300"),
        ),
        (
            "/components/0/components/1/components/1/custom_id",
            json!("s:bad:stop"),
        ),
    ] {
        let mut bad = status_rendered();
        *bad.payload.pointer_mut(pointer).unwrap() = value;
        assert!(client.create_status(&destination(), &bad).is_err());
    }
    assert!(server.requests().is_empty());
}

#[test]
fn dashboard_receipt_trimming_does_not_lose_creation_or_repeat_edits() {
    use super::super::presentation::{self, StatusEntry, StatusKind};
    let stored = Arc::new(Mutex::new(None::<Value>));
    let received = stored.clone();
    let server = Server::new(move |request| {
        if request.method == "POST" && request.path == "/channels/200/messages" {
            let payload = request.json();
            let mut receipt = message("400", "200", "123", "");
            receipt["components"] = payload["components"].clone();
            receipt["flags"] = payload["flags"].clone();
            receipt["components"][0]["id"] = json!(42);
            let text = receipt["components"][0]["components"][0]["content"]
                .as_str()
                .unwrap()
                .trim()
                .to_owned();
            receipt["components"][0]["components"][0]["content"] = json!(text);
            receipt["pinned"] = json!(true);
            *received.lock() = Some(receipt.clone());
            return Reply::json(receipt);
        }
        if request.method == "GET" && request.path == "/channels/200/messages/400" {
            return Reply::json(received.lock().clone().unwrap());
        }
        ordinary_reply(request)
    });
    let mut client = server.connect();
    let rendered = presentation::dashboard(
        &[StatusEntry {
            project: "project".into(),
            project_id: None,
            detail: None,
            title: "Conversation".into(),
            provider: "omp".into(),
            kind: StatusKind::Ready,
            updated_ms: 0,
            channel_url: "https://discord.com/channels/100/300".into(),
            latest_url: None,
            control_token: None,
            can_stop: false,
        }],
        &presentation::DashboardHealth {
            observed_ms: 0,
            available: true,
        },
    )
    .remove(0);
    assert_eq!(
        client.create_status(&root(), &rendered).unwrap(),
        StatusCreateOutcome::Created("400".into())
    );
    assert!(client.reconcile_status(&root(), "400", &rendered).unwrap());
    let writes: Vec<_> = server
        .requests()
        .into_iter()
        .filter(|request| request.method != "GET")
        .collect();
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].method, "POST");
}

#[test]
fn status_reconcile_updates_once_and_canonical_defaults_do_not_reedit() {
    let mut stored = status_receipt(&status_rendered().payload);
    stored["components"][0]["components"][0]["content"] = json!("Old status");
    stored["pinned"] = json!(false);
    let server =
        Server::new(
            move |request| match (request.method.as_str(), request.path.as_str()) {
                ("GET", "/channels/300/messages/400") => Reply::json(stored.clone()),
                ("PATCH", "/channels/300/messages/400") => {
                    stored = status_receipt(&request.json());
                    stored["pinned"] = json!(false);
                    Reply::json(stored.clone())
                }
                ("PUT", "/channels/300/messages/pins/400") => {
                    stored["pinned"] = json!(true);
                    Reply {
                        status: 204,
                        ..Reply::json(Value::Null)
                    }
                }
                _ => ordinary_reply(request),
            },
        );
    let mut client = server.connect();
    assert!(
        client
            .reconcile_status(&destination(), "400", &status_rendered())
            .unwrap()
    );
    let requests = server.requests();
    assert_eq!(requests.iter().filter(|r| r.method == "PATCH").count(), 1);
    assert_eq!(requests.iter().filter(|r| r.method == "PUT").count(), 1);
    assert!(
        client
            .reconcile_status(&destination(), "400", &status_rendered())
            .unwrap()
    );
    assert!(server.requests().iter().all(|r| r.method == "GET"));
}

#[test]
fn status_uncertain_edit_recovers_by_read_without_replaying_patch() {
    let mut stored = status_receipt(&status_rendered().payload);
    stored["components"][0]["components"][0]["content"] = json!("Old");
    let server =
        Server::new(
            move |request| match (request.method.as_str(), request.path.as_str()) {
                ("GET", "/channels/300/messages/400") => Reply::json(stored.clone()),
                ("PATCH", "/channels/300/messages/400") => {
                    stored = status_receipt(&request.json());
                    Reply {
                        disconnect: true,
                        ..Reply::json(Value::Null)
                    }
                }
                _ => ordinary_reply(request),
            },
        );
    let mut client = server.connect();
    assert!(
        client
            .reconcile_status(&destination(), "400", &status_rendered())
            .is_err()
    );
    assert_eq!(
        server
            .requests()
            .iter()
            .filter(|r| r.method == "PATCH")
            .count(),
        1
    );
    client.status_after.set(None);
    assert!(
        client
            .reconcile_status(&destination(), "400", &status_rendered())
            .unwrap()
    );
    assert!(server.requests().iter().all(|r| r.method == "GET"));
}

#[test]
fn status_creation_rejects_forged_or_divergent_receipts_without_pinning() {
    for case in ["author", "channel", "guild", "content", "hidden", "webhook"] {
        // A checked but divergent receipt is still an uncertain creation.
        let server = Server::new(move |request| {
            if request.method == "POST" && request.path == "/channels/300/messages" {
                let mut receipt = status_receipt(&request.json());
                match case {
                    "author" => receipt["author"]["id"] = json!("42"),
                    "channel" => receipt["channel_id"] = json!("301"),
                    "guild" => receipt["guild_id"] = json!("999"),
                    "content" => {
                        receipt["components"][0]["components"][0]["content"] =
                            json!("Other message")
                    }
                    "hidden" => receipt["flags"] = json!(4),
                    "webhook" => receipt["webhook_id"] = json!("123"),
                    _ => unreachable!(),
                }
                return Reply::json(receipt);
            }
            ordinary_reply(request)
        });
        let mut client = server.connect();
        assert!(matches!(
            client
                .create_status(&destination(), &status_rendered())
                .unwrap(),
            StatusCreateOutcome::Uncertain
        ));
        let requests = server.requests();
        assert_eq!(requests.iter().filter(|r| r.method == "POST").count(), 1);
        assert!(!requests.iter().any(|r| r.method == "PUT"));
    }
}

#[test]
fn status_aggregate_limits_and_dashboard_action_policy_are_enforced() {
    let mut rendered = status_rendered();
    rendered.payload["components"][0]["components"][0]["content"] = json!("x".repeat(3999));
    assert!(canonical_status(&rendered.payload, "100").is_err());
    let mut rendered = status_rendered();
    rendered.payload["components"][0]["components"][2]["content"] =
        json!(components::DASHBOARD_MARKER);
    assert!(canonical_status(&rendered.payload, "100").is_err());
    rendered.payload["components"][0]["components"][1]["components"][1]["custom_id"] =
        json!("d:refresh");
    assert!(canonical_status(&rendered.payload, "100").is_ok());
    rendered.payload["components"][0]["components"][0]["content"] =
        json!("[Session](https://evil.example/)");
    assert!(canonical_status(&rendered.payload, "100").is_err());
}

#[test]
fn status_missing_is_distinct_from_forbidden_and_scope_failures() {
    for code in [403, 404] {
        let server = Server::new(move |request| {
            if request.path == "/channels/300/messages/400" {
                return Reply {
                    status: code,
                    ..Reply::json(Value::Null)
                };
            }
            ordinary_reply(request)
        });
        let mut client = server.connect();
        let result = client.reconcile_status(&destination(), "400", &status_rendered());
        if code == 404 {
            assert!(!result.unwrap());
        } else {
            assert!(result.unwrap_err().is::<RejectedScope>());
        }
        assert!(server.requests().iter().all(|r| r.method == "GET"));
    }
    for (path, pointer, replacement) in [
        ("/channels/300/messages/400", "/author/id", json!("42")),
        ("/channels/300/messages/400", "/id", json!("401")),
        ("/channels/300/messages/400", "/guild_id", json!("999")),
        ("/channels/300", "/parent_id", json!("999")),
        ("/channels/300", "/permission_overwrites", json!([])),
        ("/channels/250", "/guild_id", json!("999")),
    ] {
        let server = Server::new(move |request| {
            if request.path == path {
                let mut value = if path.contains("/messages/") {
                    status_receipt(&status_rendered().payload)
                } else if path == "/channels/250" {
                    project_category()
                } else {
                    conversation_metadata()
                };
                value[pointer.trim_start_matches('/')] = replacement.clone();
                if pointer == "/author/id" {
                    value["author"]["id"] = replacement.clone();
                }
                return Reply::json(value);
            }
            ordinary_reply(request)
        });
        let mut client = server.connect();
        assert!(
            client
                .reconcile_status(&destination(), "400", &status_rendered())
                .unwrap_err()
                .is::<RejectedScope>()
        );
        assert!(server.requests().iter().all(|r| r.method == "GET"));
    }
}

#[test]
fn exhausted_read_bucket_does_not_starve_status_edits_or_repeat_unchanged_edits() {
    let mut current = message("400", "300", "123", "Historical status");
    current["embeds"] = json!([{"footer": {"text": "Vendetta agent status"}}]);
    current["flags"] = json!(4096);
    current["pinned"] = json!(true);
    let server =
        Server::new(
            move |request| match (request.method.as_str(), request.path.as_str()) {
                ("GET", "/channels/300/messages/400") => Reply {
                    extra_headers: "X-RateLimit-Remaining: 0\r\nX-RateLimit-Reset-After: 3600\r\n"
                        .into(),
                    ..Reply::json(current.clone())
                },
                ("PATCH", "/channels/300/messages/400") => {
                    current = status_receipt(&request.json());
                    Reply::json(current.clone())
                }
                _ => ordinary_reply(request),
            },
        );
    let mut client = server.connect();
    assert!(
        client
            .reconcile_status(&destination(), "400", &status_rendered())
            .unwrap()
    );
    assert_eq!(
        server
            .requests()
            .iter()
            .filter(|request| request.method == "PATCH")
            .count(),
        1
    );
    assert!(
        client
            .reconcile_status(&destination(), "400", &status_rendered())
            .unwrap()
    );
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method == "GET")
    );
}

#[test]
fn unrepresentable_status_delay_suspends_cosmetics_without_blocking_channel_access() {
    let server = Server::new(ordinary_reply);
    let mut client = server.connect();
    server.requests();
    client.defer_status(Duration::MAX);
    assert!(
        client
            .reconcile_status(&destination(), "400", &status_rendered())
            .is_err()
    );
    assert!(server.requests().is_empty());
    assert!(client.pin(&destination(), false).is_ok());
}

#[test]
fn status_long_rate_limits_defer_ticks_without_blocking_core_delivery() {
    let server = Server::new(|request| {
        if request.path == "/channels/300/messages/400" && request.method == "GET" {
            return Reply {
                status: 429,
                extra_headers: "Retry-After: 7200\r\n".into(),
                ..Reply::json(json!({"retry_after": 3600, "global": false}))
            };
        }
        ordinary_reply(request)
    });
    let mut client = server.connect();
    assert!(
        client
            .reconcile_status(&destination(), "400", &status_rendered())
            .unwrap_err()
            .is::<RateLimited>()
    );
    assert!(
        client
            .status_after
            .get()
            .unwrap()
            .saturating_duration_since(Instant::now())
            > Duration::from_secs(7100)
    );
    server.requests();
    assert!(
        client
            .reconcile_status(&destination(), "400", &status_rendered())
            .is_err()
    );
    assert!(
        client
            .create_status(&destination(), &status_rendered())
            .is_err()
    );
    assert!(server.requests().is_empty());
    assert!(client.pin(&destination(), false).is_ok());
    assert!(!server.requests().is_empty());
}

#[test]
fn status_callbacks_require_current_native_control_and_verified_owner_scope() {
    for case in ["valid", "stale", "nonowner", "spoofed", "guild", "privacy"] {
        let server = Server::new(move |request| {
            if request.path == "/channels/300/messages/400" {
                let mut current = status_receipt(&status_rendered().payload);
                if case == "stale" {
                    current["components"] = json!([]);
                }
                if case == "spoofed" {
                    current["author"]["id"] = json!("42");
                }
                return Reply::json(current);
            }
            if case == "privacy" && request.path == "/channels/300" {
                let mut metadata = conversation_metadata();
                metadata["permission_overwrites"] = json!([]);
                return Reply::json(metadata);
            }
            ordinary_reply(request)
        });
        let mut client = server.connect();
        let mut event = interaction();
        event["d"]["message"] = status_receipt(&status_rendered().payload);
        event["d"]["data"]["custom_id"] = json!("s:0123456789abcdef0123456789abcdef:refresh");
        if case == "nonowner" {
            event["d"]["member"]["user"]["id"] = json!("43");
        }
        if case == "guild" {
            event["d"]["guild_id"] = json!("999");
        }
        let incoming = client.decode(&event, &destination(), false).unwrap();
        assert_eq!(incoming.is_some(), case == "valid");
        if let Some(incoming) = incoming {
            assert!(incoming.text.is_none());
            assert_eq!(
                incoming.callback.unwrap().data,
                "s:0123456789abcdef0123456789abcdef:refresh"
            );
        }
        assert!(server.requests().iter().all(|r| r.method == "GET"));
    }
}

fn png() -> Vec<u8> {
    base64::engine::general_purpose::STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jf1sAAAAASUVORK5CYII=").unwrap()
}
fn wav() -> Vec<u8> {
    let mut bytes = vec![0; 46];
    bytes[..4].copy_from_slice(b"RIFF");
    bytes[4..8].copy_from_slice(&38_u32.to_le_bytes());
    bytes[8..16].copy_from_slice(b"WAVEfmt ");
    bytes[16..20].copy_from_slice(&16_u32.to_le_bytes());
    bytes[20..22].copy_from_slice(&1_u16.to_le_bytes());
    bytes[22..24].copy_from_slice(&1_u16.to_le_bytes());
    bytes[24..28].copy_from_slice(&24_000_u32.to_le_bytes());
    bytes[28..32].copy_from_slice(&48_000_u32.to_le_bytes());
    bytes[32..34].copy_from_slice(&2_u16.to_le_bytes());
    bytes[34..36].copy_from_slice(&16_u16.to_le_bytes());
    bytes[36..40].copy_from_slice(b"data");
    bytes[40..44].copy_from_slice(&2_u32.to_le_bytes());
    bytes
}
fn attachment(id: &str, mime: &str, size: usize) -> Value {
    json!({"id": id, "filename": "private-file", "size": size, "content_type": mime,
            "url": format!("https://cdn.discordapp.com/attachments/300/{id}/private-file?ex=abc&is=def&hm=secret")})
}

fn gallery_message() -> Value {
    let mut source = message("400", "300", "123", "");
    source["flags"] = json!(components::FLAG);
    source["components"] = json!([
        {"type": 10, "content": "Literal \\*caption\\*"},
        {"type": 12, "items": [{"media": {
            "attachment_id": "501",
            "url": "https://cdn.discordapp.com/attachments/300/501/image.png"
        }}]}
    ]);
    source
}
fn reply_to(mut current: Value, reference: Value) -> Value {
    current["type"] = json!(19);
    current["message_reference"] =
        json!({"type": 0, "message_id": reference["id"], "channel_id": "300", "guild_id": "100"});
    current["referenced_message"] = reference;
    current
}

#[test]
fn transport_routes_exact_mutations_and_never_copies_route_overrides() {
    let server = Server::new(ordinary_reply);
    let mut client = server.connect();
    assert_eq!(client.account(), "channels:123:42:100:150:200");
    let target = client.create("topic", Some("250")).unwrap();
    assert_eq!(target, destination());
    client.rename(&target, &"a".repeat(128)).unwrap();
    let mut rendered = client
        .render("**Final** @everyone", Format::Markdown)
        .unwrap()
        .remove(0);
    rendered.payload["channel_id"] = json!("999");
    rendered.payload["message_reference"] = json!({"message_id": "999"});
    rendered.payload["allowed_mentions"] = json!({"parse": ["everyone"]});
    let mut forged = Rendered {
        payload: rendered.payload.clone(),
    };
    forged.payload["components"] = json!([{"type": 2, "url": "https://evil.example"}]);
    assert!(client.send_tracked(&target, &forged).is_err());
    rendered.payload["reply_markup"] =
        json!({"inline_keyboard": [[{"text": "One", "callback_data": "q:nonce:0:pick-0:0"}]]});
    assert_eq!(client.send_tracked(&target, &rendered).unwrap(), "400");
    client
        .edit(
            &target,
            "400",
            &client.render_progress("literal *progress*").unwrap(),
        )
        .unwrap();
    client.clear_keyboard(&target, "400").unwrap();
    assert_eq!(
        client
            .request_reply(&target, "Write another answer")
            .unwrap(),
        "400"
    );
    client
        .send(
            &root(),
            &client.render("root", Format::Plain).unwrap().remove(0),
        )
        .unwrap();
    client
        .send_image(
            &target,
            &Image::from_bytes(png()).unwrap(),
            Some("literal *caption*"),
        )
        .unwrap();
    client.delete_topic(&target).unwrap();
    let requests = server.requests();
    let created = requests
        .iter()
        .find(|request| request.method == "POST" && request.path == "/guilds/100/channels")
        .unwrap()
        .json();
    assert_eq!(
        created,
        json!({
            "name": "topic", "type": 0, "parent_id": "250",
            "topic": "vendetta:channels:123:42:100:150:200",
            "permission_overwrites": overwrites()
        })
    );
    let mutation = requests
        .iter()
        .find(|request| request.method == "POST" && request.path == "/channels/300/messages")
        .unwrap()
        .json();
    assert_eq!(mutation["allowed_mentions"], json!({"parse": []}));
    assert!(mutation.get("channel_id").is_none());
    assert!(mutation.get("message_reference").is_none());
    assert!(has_control(
        &mutation,
        "q:nonce:0:pick-0:0",
        "q:nonce:0:pick-0:0"
    ));
    let renamed = requests
        .iter()
        .find(|request| request.method == "PATCH" && request.path == "/channels/300")
        .unwrap()
        .json();
    assert_eq!(renamed["name"].as_str().unwrap().chars().count(), 100);
    let multipart = requests
        .iter()
        .find(|request| request.headers.contains("multipart/form-data"))
        .unwrap();
    assert!(
        multipart
            .body
            .windows(png().len())
            .any(|part| part == png())
    );
    assert!(String::from_utf8_lossy(&multipart.body).contains("name=\"files[0]\""));
    assert_eq!(requests.last().unwrap().method, "DELETE");
    assert_eq!(requests.last().unwrap().path, "/channels/300");
}

#[test]
fn created_channel_recovers_first_owner_message_before_initial_scan() {
    let server = Server::new(ordinary_reply);
    let mut client = server.connect();
    let target = client.create("new conversation", Some("250")).unwrap();
    let saved = [client.created_cursor(&target).unwrap()];
    drop(client);
    let first = message("401", "300", "42", "first owner prompt");
    server.messages.lock().push(first.clone());
    let mut restarted = server.connect();
    restarted.push_event_for_test(dispatch(first));
    let recovered = restarted.poll(None, &[target], &saved).unwrap();
    assert_eq!(recovered[0].text.as_deref(), Some("first owner prompt"));
    assert!(recovered[0].authorized);
}

#[test]
fn history_baselines_current_head_and_waits_for_ack_before_reading_new_input() {
    let server = Server::new(ordinary_reply);
    server.messages.lock().extend([
        message("400", "200", "42", "/new old"),
        message("401", "200", "42", "old prompt"),
    ]);
    let mut client = server.connect();
    let baseline = client.poll(Some(70), &[], &[]).unwrap();
    assert_eq!(baseline.len(), 1);
    assert!(!baseline[0].authorized);
    assert_eq!(
        baseline[0].history,
        Some(HistoryCursor {
            destination: root(),
            message_id: 401
        })
    );
    server
        .messages
        .lock()
        .push(message("402", "200", "42", "/new recovered"));
    let before = server.requests();
    assert!(
        before
            .iter()
            .any(|request| request.path == "/channels/200/messages?limit=1")
    );
    assert_eq!(
        client.poll(Some(70), &[], &[]).unwrap()[0].history,
        baseline[0].history
    );
    assert!(server.requests().is_empty());
    let saved = [baseline[0].history.clone().unwrap()];
    let recovered = client.poll(Some(71), &[], &saved).unwrap();
    assert_eq!(recovered[0].text.as_deref(), Some("/new recovered"));
    assert_eq!(recovered[0].history.as_ref().unwrap().message_id, 402);
    let mut restarted = server.connect();
    let saved = [recovered[0].history.clone().unwrap()];
    assert!(restarted.poll(Some(72), &[], &saved).unwrap().is_empty());
}

#[test]
fn history_empty_root_and_existing_channel_baseline_without_replaying_old_input() {
    let server = Server::new(ordinary_reply);
    server
        .messages
        .lock()
        .push(message("401", "300", "42", "pre-enable prompt"));
    let mut client = server.connect();
    let empty = client.poll(None, &[destination()], &[]).unwrap();
    assert_eq!(empty[0].history.as_ref().unwrap().message_id, 200);
    let mut saved = vec![empty[0].history.clone().unwrap()];
    client.push_event_for_test(dispatch(message("401", "300", "42", "wakeup only")));
    let baseline = client.poll(Some(1), &[destination()], &saved).unwrap();
    assert_eq!(baseline[0].history.as_ref().unwrap().message_id, 401);
    assert!(!baseline[0].authorized);
    saved.push(baseline[0].history.clone().unwrap());
    let mut restarted = server.connect();
    restarted.push_event_for_test(dispatch(message("401", "300", "42", "never gateway input")));
    assert!(
        restarted
            .poll(None, &[destination()], &saved)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn history_pages_past_one_hundred_and_restart_resumes_at_partial_ack() {
    let server = Server::new(ordinary_reply);
    server.messages.lock().extend(
        (401..=525).map(|id| message(&id.to_string(), "200", "42", &format!("prompt {id}"))),
    );
    let mut client = server.connect();
    let saved = [HistoryCursor {
        destination: root(),
        message_id: 400,
    }];
    let first = client.poll(Some(50), &[], &saved).unwrap();
    assert_eq!(
        first
            .iter()
            .map(|item| item.history.as_ref().unwrap().message_id)
            .collect::<Vec<_>>(),
        (401..=416).collect::<Vec<_>>()
    );
    let mut saved = [first[7].history.clone().unwrap()];
    server.requests();
    let remainder = client.poll(Some(58), &[], &saved).unwrap();
    assert_eq!(remainder[0].history.as_ref().unwrap().message_id, 409);
    assert_eq!(remainder[0].sequence, 58);
    assert!(
        server.requests().is_empty(),
        "unacknowledged batch must not refetch"
    );
    drop(client);
    let mut client = server.connect();
    let mut offset = Some(90);
    let mut ids = Vec::new();
    loop {
        let batch = client.poll(offset, &[], &saved).unwrap();
        if batch.is_empty() {
            break;
        }
        for item in &batch {
            assert!(item.authorized);
            ids.push(item.history.as_ref().unwrap().message_id);
        }
        let last = batch.last().unwrap();
        saved[0] = last.history.clone().unwrap();
        offset = Some(last.sequence + 1);
        // Duplicate live deliveries only request another canonical REST scan.
        client.push_event_for_test(dispatch(message("409", "200", "42", "must not dispatch")));
    }
    assert_eq!(ids, (409..=525).collect::<Vec<_>>());
    assert_eq!(saved[0].message_id, 525);
    assert!(
        server
            .requests()
            .iter()
            .filter(|request| request.path.contains("/messages?"))
            .all(|request| request.path.contains("&after="))
    );
}

#[test]
fn history_missing_reference_is_fetched_and_edited_reference_does_not_edit_new_input() {
    let server = Server::new(|request| {
        if request.path == "/channels/300/messages/400" {
            let mut progress = message("400", "300", "123", "Vendetta question\\:\nChoose");
            progress["edited_timestamp"] = json!("2026-09-20T00:00:00Z");
            Reply::json(progress)
        } else {
            ordinary_reply(request)
        }
    });
    let mut client = server.connect();
    let mut current = reply_to(message("401", "300", "42", "new answer"), menu());
    current
        .as_object_mut()
        .unwrap()
        .remove("referenced_message");
    server.push(&mut client, dispatch(current.clone()));
    current["id"] = json!("402");
    current["edited_timestamp"] = json!("2026-09-21T00:00:00Z");
    server.push(&mut client, dispatch(current));
    let incoming = client.poll(None, &[destination()], &history()).unwrap();
    assert_eq!(incoming[0].reply_to.as_deref(), Some("400"));
    assert_eq!(incoming[0].text.as_deref(), Some("new answer"));
    assert!(
        !incoming[1].authorized,
        "edited top-level input remains rejected"
    );
    assert_eq!(incoming[1].history.as_ref().unwrap().message_id, 402);
    assert_eq!(
        server
            .requests()
            .iter()
            .filter(|request| request.path == "/channels/300/messages/400")
            .count(),
        1
    );
}

#[test]
fn history_read_outage_and_missing_reference_outage_preserve_unread_cursor() {
    for reference in [false, true] {
        let mut failed = false;
        let server = Server::new(move |request| {
            let failing = if reference {
                request.path == "/channels/300/messages/400"
            } else {
                request.path.contains("/channels/300/messages?")
            };
            if failing && !failed {
                failed = true;
                Reply {
                    status: 503,
                    ..Reply::json(Value::Null)
                }
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        let mut current = message("401", "300", "42", "retry readonly recovery");
        if reference {
            current = reply_to(current, menu());
            current
                .as_object_mut()
                .unwrap()
                .remove("referenced_message");
        }
        server.push(&mut client, dispatch(current.clone()));
        assert!(client.poll(None, &[destination()], &history()).is_err());
        assert!(client.pending.is_empty());
        assert!(client.files.is_empty());
        let mut restarted = server.connect();
        restarted.push_event_for_test(dispatch(current));
        let recovered = restarted
            .poll(Some(100), &[destination()], &history())
            .unwrap();
        assert_eq!(
            recovered[0].text.as_deref(),
            Some("retry readonly recovery")
        );
        assert_eq!(recovered[0].history.as_ref().unwrap().message_id, 401);
        assert_eq!(recovered[0].reply_to.as_deref(), reference.then_some("400"));
    }
}

#[test]
fn callback_readonly_pin_failures_retain_raw_event_without_reack_or_mutation_replay() {
    for failed_path in ["/channels/300", "/channels/300/messages/400"] {
        let mut failed = false;
        let server = Server::new(move |request| {
            if request.method == "GET" && request.path == failed_path && !failed {
                failed = true;
                Reply {
                    status: 503,
                    ..Reply::json(Value::Null)
                }
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        client.push_event_for_test(interaction());
        assert!(client.poll(None, &[destination()], &history()).is_err());
        assert_eq!(client.raw.len(), 1);
        let recovered = client.poll(None, &[destination()], &history()).unwrap();
        assert_eq!(recovered[0].callback.as_ref().unwrap().id, "700");
        assert!(recovered[0].history.is_none());
        client.answer_callback("700", "Accepted").unwrap();
        assert!(
            client
                .poll(
                    Some(recovered[0].sequence + 1),
                    &[destination()],
                    &history()
                )
                .unwrap()
                .is_empty()
        );
        let requests = server.requests();
        assert!(
            !requests
                .iter()
                .any(|request| request.path.starts_with("/interactions/"))
        );
        assert_eq!(
            requests
                .iter()
                .filter(|request| request.path.starts_with("/webhooks/"))
                .count(),
            1
        );
    }
}

#[test]
fn history_excludes_deleted_unbound_and_foreign_destinations_without_mutation() {
    let server = Server::new(|request| {
        if request.path == "/channels/301" {
            let mut foreign = conversation_metadata();
            foreign["id"] = json!("301");
            foreign["parent_id"] = json!("999");
            Reply::json(foreign)
        } else {
            ordinary_reply(request)
        }
    });
    let mut client = server.connect();
    server
        .messages
        .lock()
        .push(message("401", "300", "42", "bound input"));
    client.push_event_for_test(dispatch(message("401", "300", "42", "wake")));
    let recovered = client.poll(None, &[destination()], &history()).unwrap();
    assert_eq!(recovered[0].text.as_deref(), Some("bound input"));
    // Removing a binding discards even the not-yet-acknowledged in-memory input.
    assert!(client.poll(None, &[], &history()).unwrap().is_empty());
    let foreign = Destination {
        channel: "200".into(),
        thread: Some("301".into()),
        group: Some("250".into()),
    };
    let mut restarted = server.connect();
    restarted.push_event_for_test(dispatch(message("401", "301", "42", "foreign")));
    assert!(
        restarted
            .poll(None, &[foreign], &history())
            .unwrap()
            .is_empty()
    );
    let mut restarted = server.connect();
    restarted.push_event_for_test(dispatch(message("401", "302", "42", "deleted")));
    let missing = Destination {
        channel: "200".into(),
        thread: Some("302".into()),
        group: Some("250".into()),
    };
    assert!(
        restarted
            .poll(None, &[missing], &history())
            .unwrap()
            .is_empty()
    );
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method == "GET")
    );
}

#[test]
fn history_round_robin_and_callbacks_progress_despite_continuously_dirty_root() {
    let server = Server::new(|request| {
        if request.path == "/channels/301" {
            let mut metadata = conversation_metadata();
            metadata["id"] = json!("301");
            Reply::json(metadata)
        } else {
            ordinary_reply(request)
        }
    });
    let second = Destination {
        channel: "200".into(),
        thread: Some("301".into()),
        group: Some("250".into()),
    };
    let destinations = [destination(), second.clone()];
    let mut saved = history();
    saved.push(HistoryCursor {
        destination: second,
        message_id: 301,
    });
    server
        .messages
        .lock()
        .extend((401..=480).map(|id| message(&id.to_string(), "200", "42", "busy root")));
    server.messages.lock().extend([
        message("501", "300", "42", "quiet channel"),
        message("502", "301", "42", "another quiet channel"),
    ]);
    let mut client = server.connect();
    let mut offset = None;
    let mut seen = Vec::new();
    for iteration in 0..8 {
        client.push_event_for_test(dispatch(message("480", "200", "42", "hint")));
        if iteration == 2 {
            client.push_event_for_test(interaction());
        }
        let batch = client.poll(offset, &destinations, &saved).unwrap();
        for item in &batch {
            if let Some(cursor) = &item.history {
                saved
                    .iter_mut()
                    .find(|stored| stored.destination == cursor.destination)
                    .unwrap()
                    .message_id = cursor.message_id;
            }
            if let Some(text) = &item.text {
                seen.push(text.clone());
            }
            if item.callback.is_some() {
                seen.push("callback".into());
            }
            offset = Some(item.sequence + 1);
        }
    }
    assert!(seen.iter().any(|text| text == "quiet channel"));
    assert!(seen.iter().any(|text| text == "another quiet channel"));
    assert!(seen.iter().any(|text| text == "callback"));
}

#[test]
fn partial_history_read_failure_cannot_acknowledge_past_the_undelivered_reply() {
    let mut failed = false;
    let server = Server::new(move |request| {
        if request.path == "/channels/300/messages/400" && !failed {
            failed = true;
            Reply {
                status: 503,
                ..Reply::json(Value::Null)
            }
        } else {
            ordinary_reply(request)
        }
    });
    let mut client = server.connect();
    server.push(&mut client, dispatch(message("401", "300", "42", "first")));
    let mut reply = reply_to(message("402", "300", "42", "second"), menu());
    reply.as_object_mut().unwrap().remove("referenced_message");
    server.push(&mut client, dispatch(reply));
    assert!(client.poll(Some(20), &[destination()], &history()).is_err());
    let held = client.poll(Some(20), &[destination()], &history()).unwrap();
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].history.as_ref().unwrap().message_id, 401);
    let mut saved = history();
    saved[1] = held[0].history.clone().unwrap();
    client.push_event_for_test(dispatch(message("402", "300", "42", "hint")));
    // The round-robin turn may visit root first; the hint remains queued.
    let mut recovered = client.poll(Some(21), &[destination()], &saved).unwrap();
    if recovered.is_empty() {
        recovered = client.poll(Some(21), &[destination()], &saved).unwrap();
    }
    assert_eq!(recovered[0].text.as_deref(), Some("second"));
    assert_eq!(recovered[0].history.as_ref().unwrap().message_id, 402);
    assert_eq!(recovered[0].reply_to.as_deref(), Some("400"));
}

#[test]
fn missing_history_permission_baselines_metadata_head_and_existing_cursor_never_jumps() {
    let visible = Arc::new(AtomicBool::new(false));
    let readable = visible.clone();
    let server = Server::new(move |request| {
        if request.path == "/channels/200" {
            let mut metadata = parent();
            metadata["last_message_id"] = json!("450");
            Reply::json(metadata)
        } else if request.path.contains("/messages?") && !readable.load(Ordering::Relaxed) {
            Reply::json(json!([]))
        } else {
            ordinary_reply(request)
        }
    });
    server.messages.lock().extend([
        message("440", "200", "42", "old pre-enable prompt"),
        message("450", "200", "42", "old latest prompt"),
    ]);
    let mut client = server.connect();
    let baseline = client.poll(None, &[], &[]).unwrap();
    assert_eq!(baseline[0].history.as_ref().unwrap().message_id, 450);
    assert!(!baseline[0].authorized);
    let mut established = server.connect();
    let old_cursor = [HistoryCursor {
        destination: root(),
        message_id: 430,
    }];
    assert!(established.poll(None, &[], &old_cursor).unwrap().is_empty());
    visible.store(true, Ordering::Relaxed);
    server
        .messages
        .lock()
        .push(message("451", "200", "42", "new prompt"));
    let recovered = client
        .poll(Some(1), &[], &[baseline[0].history.clone().unwrap()])
        .unwrap();
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].text.as_deref(), Some("new prompt"));
    // Existing pre-outage cursors still recover unread old messages.
    established.push_event_for_test(dispatch(message("451", "200", "42", "hint")));
    let recovered = established.poll(None, &[], &old_cursor).unwrap();
    assert_eq!(
        recovered
            .iter()
            .map(|item| item.history.as_ref().unwrap().message_id)
            .collect::<Vec<_>>(),
        vec![440, 450, 451]
    );
}

#[test]
fn malformed_metadata_history_head_does_not_create_a_guessed_baseline() {
    let server = Server::new(|request| {
        if request.path == "/channels/200" {
            let mut metadata = parent();
            metadata["last_message_id"] = json!("0450");
            Reply::json(metadata)
        } else {
            ordinary_reply(request)
        }
    });
    let mut client = server.connect();
    assert!(client.poll(None, &[], &[]).is_err());
    assert!(client.pending.is_empty());
}

#[test]
fn poll_assigns_local_offsets_and_preserves_pending_and_overflow() {
    let server = Server::new(ordinary_reply);
    let mut client = server.connect();
    for index in 0..20 {
        server.push(
            &mut client,
            dispatch(message(
                &(400 + index).to_string(),
                "200",
                "42",
                &index.to_string(),
            )),
        );
    }
    let first = client.poll(Some(17), &[destination()], &history()).unwrap();
    assert_eq!(
        first.iter().map(|item| item.sequence).collect::<Vec<_>>(),
        (17..33).collect::<Vec<_>>()
    );
    assert_eq!(
        client.poll(Some(17), &[destination()], &history()).unwrap()[0]
            .text
            .as_deref(),
        Some("0")
    );
    let mut saved = history();
    saved[0].message_id = 415;
    let next = client.poll(Some(33), &[destination()], &saved).unwrap();
    assert_eq!(
        next.iter().map(|item| item.sequence).collect::<Vec<_>>(),
        vec![33, 34, 35, 36]
    );
    assert_eq!(next[0].text.as_deref(), Some("16"));
    saved[0].message_id = 419;
    assert!(
        client
            .poll(Some(37), &[destination()], &saved)
            .unwrap()
            .is_empty()
    );
    assert!(client.poll(Some(-1), &[destination()], &saved).is_err());
}

#[test]
fn incoming_rejects_other_owner_guild_webhook_dm_and_foreign_channels() {
    let server = Server::new(|request| {
        if request.path == "/channels/301" {
            let mut metadata = conversation_metadata();
            metadata["id"] = json!("301");
            metadata["parent_id"] = json!("999");
            Reply::json(metadata)
        } else if request.path == "/channels/302" {
            let mut metadata = conversation_metadata();
            metadata["id"] = json!("302");
            metadata["topic"] = json!("vendetta:channels:999:42:100:150:200");
            Reply::json(metadata)
        } else {
            ordinary_reply(request)
        }
    });
    let mut client = server.connect();
    let base = message("401", "300", "42", "owned");
    let mut wrong_guild = base.clone();
    wrong_guild["guild_id"] = json!("101");
    let mut dm = base.clone();
    dm["channel_id"] = Value::Null;
    let mut webhook = base.clone();
    webhook["webhook_id"] = json!("42");
    for (index, mut event) in [
        message("401", "300", "43", "outsider"),
        message("401", "300", "123", "bot"),
        message("401", "301", "42", "foreign-parent"),
        message("401", "302", "42", "foreign-owner"),
        message("401", "0300", "42", "noncanonical"),
        wrong_guild,
        dm,
        webhook,
        base,
    ]
    .into_iter()
    .enumerate()
    {
        event["id"] = json!((401 + index).to_string());
        server.push(&mut client, dispatch(event));
    }
    let incoming = client
        .poll(None, &[destination()], &history())
        .unwrap()
        .into_iter()
        .filter(|item| item.authorized)
        .collect::<Vec<_>>();
    assert_eq!(incoming.len(), 1);
    assert_eq!(incoming[0].text.as_deref(), Some("owned"));
    assert_eq!(incoming[0].destination, destination());
}

#[test]
fn metadata_revalidation_prevents_moved_channel_and_wrong_receipt_mutations() {
    let server = Server::new(|request| {
        if request.path == "/channels/300" {
            let mut metadata = conversation_metadata();
            metadata["guild_id"] = json!("101");
            Reply::json(metadata)
        } else {
            ordinary_reply(request)
        }
    });
    let mut client = server.connect();
    let rendered = client.render("private", Format::Plain).unwrap().remove(0);
    assert!(client.send(&destination(), &rendered).is_err());
    assert!(client.delete_topic(&destination()).is_err());
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method == "GET")
    );

    let server = Server::new(|request| {
        if request.path == "/channels/300/messages/400" {
            Reply::json(message("400", "300", "42", "not bot-owned"))
        } else {
            ordinary_reply(request)
        }
    });
    let mut client = server.connect();
    assert!(client.edit(&destination(), "400", &rendered).is_err());
    assert!(client.clear_keyboard(&destination(), "400").is_err());
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method == "GET")
    );
}

#[test]
fn conversation_send_never_performs_implicit_channel_mutations() {
    let server = Server::new(ordinary_reply);
    let mut client = server.connect();
    client
        .send(
            &destination(),
            &client.render("input", Format::Plain).unwrap().remove(0),
        )
        .unwrap();
    let mutations = server
        .requests()
        .into_iter()
        .filter(|request| request.method != "GET")
        .collect::<Vec<_>>();
    assert_eq!(mutations.len(), 1);
    assert_eq!(mutations[0].method, "POST");
    assert_eq!(mutations[0].path, "/channels/300/messages");
}

#[test]
fn referenced_images_and_owner_voice_remain_exact_and_download_without_credentials() {
    let server = Server::new(|request| match request.path.as_str() {
        "/cdn/300/501" | "/cdn/300/502" => Reply::bytes(png(), "image/png"),
        "/cdn/300/503" => Reply::bytes(wav(), "audio/wav"),
        _ => ordinary_reply(request),
    });
    let mut client = server.connect();
    let mut reference = message("401", "300", "123", "original caption");
    reference["attachments"] = json!([attachment("501", "image/png", png().len())]);
    let mut current = message("402", "300", "42", "current caption");
    current["attachments"] = json!([attachment("502", "image/png", png().len())]);
    server.push(&mut client, dispatch(reply_to(current, reference)));
    let mut reference = message("403", "300", "42", "");
    reference["flags"] = json!(8192);
    let mut audio = attachment("503", "audio/wav", wav().len());
    audio["duration_secs"] = json!(0.5);
    reference["attachments"] = json!([audio]);
    server.push(
        &mut client,
        dispatch(reply_to(
            message("404", "300", "42", "about this"),
            reference.clone(),
        )),
    );
    reference["id"] = json!("405");
    server.push(&mut client, dispatch(reference));
    let incoming = client.poll(None, &[destination()], &history()).unwrap();
    assert_eq!(incoming.len(), 3);
    let first = &incoming[0];
    assert_eq!(first.text.as_deref(), Some("current caption"));
    let replied = first.reply_photo.as_ref().unwrap();
    assert_eq!(replied.caption.as_deref(), Some("original caption"));
    assert_eq!(client.download(&replied.photo).unwrap().bytes(), png());
    assert_eq!(
        client
            .download(first.photo.as_ref().unwrap())
            .unwrap()
            .bytes(),
        png()
    );
    client
        .download_voice(incoming[1].reply_voice.as_ref().unwrap())
        .unwrap();
    assert!(incoming[2].text.is_none());
    client
        .download_voice(incoming[2].voice.as_ref().unwrap())
        .unwrap();
    assert!(!replied.photo.id.contains("https"));
    assert_eq!(replied.photo.unique_id, "300:501");
    let downloads = server
        .requests()
        .into_iter()
        .filter(|request| request.path.starts_with("/cdn/"))
        .collect::<Vec<_>>();
    assert_eq!(downloads.len(), 4);
    assert!(downloads.iter().all(|request| {
        !request
            .headers
            .to_ascii_lowercase()
            .contains("authorization:")
    }));
}

#[test]
fn text_replies_carry_the_owners_or_this_bots_replied_to_text() {
    const ORIGINAL: &str = "Opening a chat isn't as snappy as I'd like it to be";
    let server = Server::new(ordinary_reply);
    let mut client = server.connect();
    let owner = message("401", "300", "42", ORIGINAL);
    let current = message("402", "300", "42", "Did you see this?");
    server.push(&mut client, dispatch(reply_to(current, owner)));
    let bot = message("403", "300", "123", "Fixed \\*it\\* in `chat.rs`");
    let current = message("404", "300", "42", "Since when?");
    server.push(&mut client, dispatch(reply_to(current, bot)));
    let current = message("405", "300", "42", "my answer");
    server.push(&mut client, dispatch(reply_to(current, menu())));
    let incoming = client.poll(None, &[destination()], &history()).unwrap();
    assert_eq!(incoming.len(), 3);
    assert!(incoming.iter().all(|item| item.authorized));
    let quoted = |index: usize| {
        incoming[index]
            .reply_text
            .as_ref()
            .map(|reply| (reply.text.as_str(), reply.owner))
    };
    assert_eq!(quoted(0), Some((ORIGINAL, true)));
    assert_eq!(incoming[0].text.as_deref(), Some("Did you see this?"));
    assert_eq!(quoted(1), Some(("Fixed *it* in `chat.rs`", false)));
    // A question menu still takes the reply as its answer, never as a quote.
    assert_eq!(incoming[2].reply_to.as_deref(), Some("400"));
    assert!(incoming[2].reply_text.is_none());
}

#[test]
fn unsupported_or_unavailable_references_never_become_contextless_input() {
    let server = Server::new(ordinary_reply);
    let mut client = server.connect();
    let mut reference = message("401", "300", "123", "caption");
    reference["attachments"] = json!([attachment("501", "image/png", png().len())]);
    let base = reply_to(message("402", "300", "42", "do this"), reference);
    let mut cases = Vec::new();
    for key in ["id", "channel_id", "guild_id"] {
        let mut changed = base.clone();
        changed["referenced_message"][key] = json!("999");
        cases.push(changed);
    }
    for key in ["message_id", "channel_id", "guild_id"] {
        let mut changed = base.clone();
        changed["message_reference"][key] = json!("999");
        cases.push(changed);
    }
    let mut deleted = base.clone();
    deleted["referenced_message"] = Value::Null;
    cases.push(deleted);
    let mut missing = base.clone();
    missing
        .as_object_mut()
        .unwrap()
        .remove("referenced_message");
    cases.push(missing);
    let mut forward = base.clone();
    forward["message_reference"]["type"] = json!(1);
    cases.push(forward);
    let mut snapshot = base.clone();
    snapshot["message_snapshots"] = json!([]);
    cases.push(snapshot);
    let mut webhook = base.clone();
    webhook["referenced_message"]["webhook_id"] = json!("123");
    cases.push(webhook);
    let mut unsupported = base.clone();
    unsupported["referenced_message"]["attachments"][0]["content_type"] = json!("application/pdf");
    cases.push(unsupported);
    let mut multiple = base.clone();
    multiple["referenced_message"]["attachments"]
        .as_array_mut()
        .unwrap()
        .push(attachment("502", "image/png", png().len()));
    cases.push(multiple);
    let mut missing_content = base.clone();
    missing_content["referenced_message"]
        .as_object_mut()
        .unwrap()
        .remove("content");
    cases.push(missing_content);
    for (index, mut case) in cases.into_iter().enumerate() {
        case["id"] = json!((402 + index).to_string());
        server.push(&mut client, dispatch(case));
    }
    assert!(
        client
            .poll(None, &[destination()], &history())
            .unwrap()
            .iter()
            .all(|item| !item.authorized)
    );
}

#[test]
fn invalid_attachments_urls_durations_and_sizes_fail_closed() {
    let server = Server::new(ordinary_reply);
    let mut client = server.connect();
    let base = attachment("501", "image/png", png().len());
    let bad_urls = [
        "http://cdn.discordapp.com/attachments/300/501/file",
        "https://cdn.discordapp.com.evil.example/attachments/300/501/file",
        "https://cdn.discordapp.com@evil.example/attachments/300/501/file",
        "https://cdn.discordapp.com:443/attachments/300/501/file",
        "https://cdn.discordapp.com/attachments/999/501/file",
        "https://cdn.discordapp.com/attachments/300/999/file",
        "https://cdn.discordapp.com/attachments/300/501/file#fragment",
    ];
    for (index, url) in bad_urls.into_iter().enumerate() {
        let mut file = base.clone();
        file["url"] = json!(url);
        let mut current = message(&(402 + index).to_string(), "300", "42", "not contextless");
        current["attachments"] = json!([file]);
        server.push(&mut client, dispatch(current));
    }
    let mut oversized = base.clone();
    oversized["size"] = json!(MAX_IMAGE_BYTES + 1);
    let mut current = message("450", "300", "42", "not contextless");
    current["attachments"] = json!([oversized]);
    server.push(&mut client, dispatch(current));
    let mut voice = message("451", "300", "42", "");
    voice["flags"] = json!(8192);
    let mut file = attachment("501", "audio/ogg", 100);
    file["duration_secs"] = json!(0);
    voice["attachments"] = json!([file]);
    server.push(&mut client, dispatch(voice));
    assert!(
        client
            .poll(None, &[destination()], &history())
            .unwrap()
            .iter()
            .all(|item| !item.authorized)
    );
    assert!(client.files.is_empty());
}

#[test]
fn download_enforces_size_type_redirect_deadline_and_memory_identity() {
    for failure in ["size", "mime", "redirect", "deadline"] {
        let server = Server::new(move |request| {
            if request.path.starts_with("/cdn/") {
                match failure {
                    "size" => Reply::bytes(vec![0; png().len() + 1], "image/png"),
                    "mime" => Reply::bytes(png(), "text/html"),
                    "redirect" => Reply {
                        status: 302,
                        extra_headers: "Location: https://evil.example/private\r\n".into(),
                        ..Reply::bytes(png(), "image/png")
                    },
                    _ => Reply {
                        delay: Duration::from_secs(2),
                        ..Reply::bytes(png(), "image/png")
                    },
                }
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        let mut current = message("401", "300", "42", "");
        current["attachments"] = json!([attachment("501", "image/png", png().len())]);
        server.push(&mut client, dispatch(current));
        let incoming = client.poll(None, &[destination()], &history()).unwrap();
        let photo = incoming[0].photo.as_ref().unwrap();
        client.request_timeout = Duration::from_millis(500);
        assert!(client.download(photo).is_err());
        let mut wrong = photo.clone();
        wrong.unique_id = "300:999".into();
        assert!(client.download(&wrong).is_err());
        let requests = server.requests();
        assert_eq!(
            requests
                .iter()
                .filter(|request| request.path.starts_with("/cdn/"))
                .count(),
            1
        );
    }
}

#[test]
fn question_callbacks_require_ack_owner_exact_bot_source_and_live_control() {
    let server = Server::new(ordinary_reply);
    let mut client = server.connect();
    let mut no_ack = interaction();
    no_ack["_vendetta_ack"] = json!(false);
    let mut wrong_owner = interaction();
    wrong_owner["d"]["member"]["user"]["id"] = json!("43");
    let mut webhook = interaction();
    webhook["d"]["message"]["webhook_id"] = json!("123");
    let mut stale = interaction();
    stale["d"]["data"]["custom_id"] = json!("q:nonce:0:pick-0:9");
    let mut wrong_message = interaction();
    wrong_message["d"]["message"]["author"]["id"] = json!("42");
    for event in [no_ack, wrong_owner, webhook, stale, wrong_message] {
        server.push(&mut client, event);
    }
    assert!(
        client
            .poll(None, &[destination()], &history())
            .unwrap()
            .is_empty()
    );
    let mut selected = interaction();
    selected["d"]["data"] = json!({"component_type": 3, "custom_id": rendering::SELECT_ID, "values": ["q:nonce:0:pick-0:1"]});
    server.push(&mut client, selected);
    let incoming = client.poll(None, &[destination()], &history()).unwrap();
    assert_eq!(
        incoming[0].callback.as_ref().unwrap().data,
        "q:nonce:0:pick-0:1"
    );
    client.answer_callback("700", "Accepted").unwrap();
    assert!(client.answer_callback("700", "duplicate").is_err());
    client.clear_keyboard(&destination(), "400").unwrap();
    let requests = server.requests();
    let followup = requests
        .iter()
        .find(|request| request.path.starts_with("/webhooks/"))
        .unwrap();
    assert_eq!(followup.json()["flags"], components::FLAG | 68);
    assert_eq!(followup.json()["allowed_mentions"], json!({"parse": []}));
    assert!(
        !followup
            .headers
            .to_ascii_lowercase()
            .contains("authorization:")
    );
    assert!(
        requests
            .iter()
            .all(|request| !request.path.starts_with("/interactions/"))
    );
    let cleaned = requests.last().unwrap().json();
    assert!(!has_any_controls(&cleaned));
    assert_eq!(
        components::text_content(&cleaned),
        components::text_content(&menu())
    );
}

/// Review (voice): the router's voice-failure notice carries a `vr:` Retry
/// button. Discord must send it and deliver its press, or the notice is
/// never sent, its intent stays uncertain, and the press is dropped.
#[test]
fn review_voice_retry_button_is_sent_and_its_press_delivered() {
    let server = Server::new(ordinary_reply);
    let mut client = server.connect();
    let target = client.create("topic", Some("250")).unwrap();
    let mut rendered = client
            .render(
                "Transcribing your voice note failed. Retry fetches and transcribes it again, within the hour.",
                Format::Plain,
            )
            .unwrap()
            .remove(0);
    rendered.payload["reply_markup"] =
        json!({"inline_keyboard": [[{"text": "Retry", "callback_data": "vr:0123456789abcdef"}]]});
    let sent = client.send_tracked(&target, &rendered);
    assert!(sent.is_ok(), "{:#}", sent.unwrap_err());
    assert!(
        callback_data("vr:0123456789abcdef"),
        "a Retry press is dropped"
    );
}

/// Review (voice, second pass): a press on the Retry Discord was sent is
/// delivered by the transport itself, through the source-message check
/// against the message as Discord stored it.
#[test]
fn review_a_press_on_the_sent_voice_retry_reaches_the_router() {
    let stored = Arc::new(Mutex::new(None::<Value>));
    let keep = stored.clone();
    let server = Server::new(move |request: &Request| {
        match (request.method.as_str(), request.path.as_str()) {
            ("POST", "/channels/300/messages") => {
                let mut result = message("400", "300", "123", "");
                for key in ["components", "flags"] {
                    if let Some(value) = request.json().get(key) {
                        result[key] = value.clone();
                    }
                }
                *keep.lock() = Some(result.clone());
                Reply::json(result)
            }
            ("GET", "/channels/300/messages/400") => Reply::json(keep.lock().clone().unwrap()),
            _ => ordinary_reply(request),
        }
    });
    let mut client = server.connect();
    let target = client.create("topic", Some("250")).unwrap();
    let mut rendered = client
            .render(
                "Transcribing your voice note failed. Retry fetches and transcribes it again, within the hour.",
                Format::Plain,
            )
            .unwrap()
            .remove(0);
    rendered.payload["reply_markup"] =
        json!({"inline_keyboard": [[{"text": "Retry", "callback_data": "vr:0123456789abcdef"}]]});
    assert_eq!(client.send_tracked(&target, &rendered).unwrap(), "400");
    let mut press = interaction();
    press["d"]["message"] = stored.lock().clone().unwrap();
    press["d"]["data"] = json!({"component_type": 2, "custom_id": "vr:0123456789abcdef"});
    server.push(&mut client, press);
    let incoming = client.poll(None, &[destination()], &history()).unwrap();
    assert_eq!(incoming.len(), 1, "the press was dropped");
    let callback = incoming[0].callback.as_ref().unwrap();
    assert_eq!(
        (callback.data.as_str(), callback.message_id.as_str()),
        ("vr:0123456789abcdef", "400")
    );
}

#[test]
fn escaped_custom_question_prompt_retains_reply_identity() {
    let server = Server::new(ordinary_reply);
    let mut client = server.connect();
    let rendered = client
        .render("Which option?", Format::Question)
        .unwrap()
        .remove(0);
    let mut question = message("400", "300", "123", "");
    question["components"] = rendered.payload["components"].clone();
    question["flags"] = rendered.payload["flags"].clone();
    server.push(
        &mut client,
        dispatch(reply_to(message("401", "300", "42", "my answer"), question)),
    );
    let incoming = client.poll(None, &[destination()], &history()).unwrap();
    assert_eq!(incoming[0].reply_to.as_deref(), Some("400"));
    assert_eq!(incoming[0].text.as_deref(), Some("my answer"));
}

#[test]
fn uncertain_mutations_are_not_retried_and_callbacks_are_consumed() {
    for failure in ["disconnect", "invalid", "rate-limit"] {
        let server = Server::new(move |request| {
            if request.method == "POST"
                && (request.path.contains("/messages") || request.path.contains("/webhooks/"))
            {
                match failure {
                    "disconnect" => Reply {
                        disconnect: true,
                        ..Reply::json(Value::Null)
                    },
                    "invalid" => {
                        Reply::bytes(b"invalid secret response".to_vec(), "application/json")
                    }
                    _ => Reply {
                        status: 429,
                        ..Reply::json(json!({"retry_after": 0}))
                    },
                }
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        let rendered = client.render("once", Format::Plain).unwrap().remove(0);
        let error = client
            .send(&destination(), &rendered)
            .unwrap_err()
            .to_string();
        assert!(!error.contains("secret") && !error.contains("synthetic.bot.token"));
        server.push(&mut client, interaction());
        assert_eq!(
            client
                .poll(None, &[destination()], &history())
                .unwrap()
                .len(),
            1
        );
        assert!(client.answer_callback("700", "accepted").is_err());
        assert!(client.answer_callback("700", "accepted again").is_err());
        let requests = server.requests();
        assert_eq!(
            requests
                .iter()
                .filter(
                    |request| request.method == "POST" && request.path == "/channels/300/messages"
                )
                .count(),
            1
        );
        assert_eq!(
            requests
                .iter()
                .filter(|request| request.path.starts_with("/webhooks/"))
                .count(),
            1
        );
    }
}

#[test]
fn confirmed_rate_limit_retries_once_within_deadline_for_json_and_multipart() {
    let mut posts = 0;
    let server = Server::new(move |request| {
        if request.method == "POST" && request.path == "/channels/300/messages" {
            posts += 1;
            if posts % 2 == 1 {
                return Reply {
                    status: 429,
                    extra_headers: "Retry-After: 0.01\r\n".into(),
                    ..Reply::json(json!({"retry_after": 0.005, "global": true}))
                };
            }
        }
        ordinary_reply(request)
    });
    let mut client = server.connect();
    client
        .send(
            &destination(),
            &client.render("once", Format::Plain).unwrap().remove(0),
        )
        .unwrap();
    client
        .send_image(&destination(), &Image::from_bytes(png()).unwrap(), None)
        .unwrap();
    let posts = server
        .requests()
        .into_iter()
        .filter(|request| request.method == "POST")
        .collect::<Vec<_>>();
    assert_eq!(posts.len(), 4);
    assert_eq!(posts[0].body, posts[1].body);
    assert_eq!(posts[2].body, posts[3].body);

    let server = Server::new(|request| {
        if request.method == "POST" {
            Reply {
                status: 429,
                ..Reply::json(json!({"retry_after": 1.0, "global": false}))
            }
        } else {
            ordinary_reply(request)
        }
    });
    let mut client = server.connect();
    client.request_timeout = Duration::from_millis(500);
    assert!(
        client
            .send(
                &destination(),
                &client
                    .render("not repeated", Format::Plain)
                    .unwrap()
                    .remove(0)
            )
            .is_err()
    );
    assert_eq!(
        server
            .requests()
            .iter()
            .filter(|request| request.method == "POST")
            .count(),
        1
    );
}

#[test]
fn optional_reference_guild_and_nitro_content_keep_authorized_context() {
    let server = Server::new(ordinary_reply);
    let mut client = server.connect();
    let question = message("400", "300", "123", "Vendetta question\\:\nChoose");
    let mut current = reply_to(message("401", "300", "42", &"a".repeat(4000)), question);
    current["message_reference"]
        .as_object_mut()
        .unwrap()
        .remove("guild_id");
    current["referenced_message"]
        .as_object_mut()
        .unwrap()
        .remove("guild_id");
    server.push(&mut client, dispatch(current));
    let incoming = client.poll(None, &[destination()], &history()).unwrap();
    assert_eq!(incoming[0].reply_to.as_deref(), Some("400"));
    assert_eq!(incoming[0].text.as_ref().unwrap().len(), 4000);
    assert!(
        client
            .send(
                &destination(),
                &Rendered {
                    payload: json!({"content": "a".repeat(2001)})
                }
            )
            .is_err()
    );
}

#[test]
fn signed_attachment_memory_is_released_only_after_router_acknowledges_update() {
    let server = Server::new(ordinary_reply);
    let mut client = server.connect();
    let mut current = message("401", "300", "42", "");
    current["attachments"] = json!([attachment("501", "image/png", png().len())]);
    server.push(&mut client, dispatch(current));
    let first = client.poll(Some(17), &[destination()], &history()).unwrap();
    let id = first[0].photo.as_ref().unwrap().id.clone();
    assert_eq!(
        client.poll(Some(17), &[destination()], &history()).unwrap()[0]
            .photo
            .as_ref()
            .unwrap()
            .id,
        id
    );
    assert!(client.files.contains_key(&id));
    let mut saved = history();
    saved[1].message_id = 401;
    assert!(
        client
            .poll(Some(18), &[destination()], &saved)
            .unwrap()
            .is_empty()
    );
    assert!(!client.files.contains_key(&id));
}

#[test]
fn bad_parent_identity_and_noncanonical_destinations_never_mutate() {
    let server = Server::new(|request| {
        if request.path == "/channels/200" {
            let mut wrong = parent();
            wrong["type"] = json!(15);
            Reply::json(wrong)
        } else {
            ordinary_reply(request)
        }
    });
    assert!(
        Discord::connect_for_test(
            &settings(),
            Arc::new(AtomicBool::new(false)),
            &server.endpoint,
            "synthetic.bot.token"
        )
        .is_err()
    );
    let server = Server::new(ordinary_reply);
    let mut client = server.connect();
    let rendered = client.render("private", Format::Plain).unwrap().remove(0);
    for target in [
        Destination {
            channel: "201".into(),
            thread: None,
            group: None,
        },
        Destination {
            channel: "200".into(),
            thread: Some("0300".into()),
            group: Some("250".into()),
        },
        Destination {
            channel: "200".into(),
            thread: Some("200".into()),
            group: Some("250".into()),
        },
        Destination {
            channel: "200".into(),
            thread: Some("150".into()),
            group: Some("250".into()),
        },
        Destination {
            group: Some("250".into()),
            ..root()
        },
        Destination {
            group: None,
            ..destination()
        },
        Destination {
            group: Some("150".into()),
            ..destination()
        },
        Destination {
            group: Some("200".into()),
            ..destination()
        },
        Destination {
            group: Some("0250".into()),
            ..destination()
        },
        Destination {
            thread: Some("250".into()),
            ..destination()
        },
    ] {
        assert!(client.send(&target, &rendered).is_err());
    }
    assert!(client.delete_topic(&root()).is_err());
    assert!(client.rename(&root(), "must remain control").is_err());
    for group in [None, Some("150"), Some("200"), Some("0250")] {
        assert!(client.create("topic", group).is_err());
    }
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method == "GET")
    );
}

#[test]
fn project_creation_preserves_display_name_and_private_setup_permissions() {
    let mut private = overwrites();
    private
        .as_array_mut()
        .unwrap()
        .push(json!({"id": "800", "type": 0, "allow": "0", "deny": "3072"}));
    let expected = private.clone();
    let server = Server::new(move |request| {
        if request.path == "/channels/150" {
            let mut metadata = category();
            metadata["permission_overwrites"] = private.clone();
            Reply::json(metadata)
        } else if request.method == "POST" && request.path == "/guilds/100/channels" {
            let mut metadata = project_category();
            metadata["name"] = request.json()["name"].clone();
            metadata["permission_overwrites"] = private.clone();
            metadata["permission_overwrites"]
                .as_array_mut()
                .unwrap()
                .reverse();
            Reply::json(metadata)
        } else {
            ordinary_reply(request)
        }
    });
    let mut client = server.connect();
    assert!(client.groups_projects());
    assert_eq!(client.create_group("Project / 日本語").unwrap(), "250");
    let mutations = server
        .requests()
        .into_iter()
        .filter(|request| request.method != "GET")
        .collect::<Vec<_>>();
    assert_eq!(mutations.len(), 1);
    assert_eq!(mutations[0].path, "/guilds/100/channels");
    assert_eq!(
        mutations[0].json(),
        json!({
            "name": "Project / 日本語", "type": 4, "permission_overwrites": expected
        })
    );
    for invalid in ["", " \t ", "project\nname", "nul\0name"] {
        assert!(client.create_group(invalid).is_err());
    }
    assert!(server.requests().is_empty());
}

#[test]
fn colliding_project_display_names_never_adopt_an_existing_category() {
    let mut next = 250;
    let server = Server::new(move |request| {
        if request.method == "POST" && request.path == "/guilds/100/channels" {
            let mut metadata = project_category();
            metadata["id"] = json!(next.to_string());
            metadata["name"] = request.json()["name"].clone();
            next += 1;
            Reply::json(metadata)
        } else {
            ordinary_reply(request)
        }
    });
    let mut client = server.connect();
    let prefix = "日".repeat(100);
    let first = client.create_group(&format!("{prefix}a")).unwrap();
    let second = client.create_group(&format!("{prefix}b")).unwrap();
    assert_eq!((first.as_str(), second.as_str()), ("250", "251"));
    let requests = server.requests();
    let creations = requests
        .iter()
        .filter(|request| request.method == "POST")
        .collect::<Vec<_>>();
    assert_eq!(creations.len(), 2);
    assert_eq!(creations[0].json()["name"], prefix);
    assert_eq!(creations[1].json()["name"], prefix);
    assert!(
        !requests
            .iter()
            .any(|request| request.method == "GET" && request.path == "/guilds/100/channels")
    );
}

#[test]
fn project_creation_rejects_unconfirmed_identity_privacy_and_name_without_replay() {
    let mut cases = vec![
        ("id", json!("0250")),
        ("id", json!("150")),
        ("id", json!("200")),
        ("id", Value::Null),
        ("guild_id", json!("101")),
        ("type", json!(0)),
        ("name", json!("different project")),
    ];
    cases.extend(
        unsafe_overwrites()
            .into_iter()
            .map(|value| ("permission_overwrites", value)),
    );
    let mut changed = overwrites();
    changed[0]["deny"] = json!("3072");
    cases.push(("permission_overwrites", changed));
    for (key, value) in cases {
        let server = Server::new(move |request| {
            if request.method == "POST" && request.path == "/guilds/100/channels" {
                let mut metadata = project_category();
                metadata[key] = value.clone();
                Reply::json(metadata)
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        assert!(client.create_group("Project / 日本語").is_err(), "{key}");
        let mutations = server
            .requests()
            .into_iter()
            .filter(|request| request.method != "GET")
            .collect::<Vec<_>>();
        assert_eq!(mutations.len(), 1, "{key}");
        assert_eq!(mutations[0].method, "POST");
        assert_eq!(mutations[0].path, "/guilds/100/channels");
    }
}

#[test]
fn uncertain_project_creation_is_not_replayed_or_deleted() {
    for failure in ["disconnect", "invalid", "server-error"] {
        let server = Server::new(move |request| {
            if request.method == "POST" && request.path == "/guilds/100/channels" {
                match failure {
                    "disconnect" => Reply {
                        disconnect: true,
                        ..Reply::json(Value::Null)
                    },
                    "invalid" => Reply::bytes(b"private response".to_vec(), "application/json"),
                    _ => Reply {
                        status: 503,
                        ..Reply::json(Value::Null)
                    },
                }
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        let error = client
            .create_group("Project / 日本語")
            .unwrap_err()
            .to_string();
        assert!(!error.contains("private response"));
        let mutations = server
            .requests()
            .into_iter()
            .filter(|request| request.method != "GET")
            .collect::<Vec<_>>();
        assert_eq!(mutations.len(), 1);
        assert_eq!(mutations[0].method, "POST");
    }
}

#[test]
fn project_category_identity_is_pinned_without_name_adoption() {
    for (key, value) in [
        ("id", json!("251")),
        ("guild_id", json!("101")),
        ("type", json!(0)),
    ] {
        let server = Server::new(move |request| {
            if request.path == "/channels/250" {
                let mut metadata = project_category();
                metadata[key] = value.clone();
                Reply::json(metadata)
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        assert!(client.create("topic", Some("250")).is_err());
        let rendered = client.render("private", Format::Plain).unwrap().remove(0);
        assert!(client.send(&destination(), &rendered).is_err());
        client.push_event_for_test(interaction());
        client.mark_dirty("300");
        assert!(
            client
                .poll(None, &[destination()], &history())
                .unwrap()
                .is_empty()
        );
        assert!(
            server
                .requests()
                .iter()
                .all(|request| request.method == "GET")
        );
    }
}

#[test]
fn history_and_callbacks_use_saved_group_not_event_metadata_or_category_name() {
    let server = Server::new(|request| {
        if request.path == "/channels/251" {
            let mut metadata = project_category();
            metadata["id"] = json!("251");
            Reply::json(metadata)
        } else {
            ordinary_reply(request)
        }
    });
    let mut client = server.connect();
    let wrong = Destination {
        group: Some("251".into()),
        ..destination()
    };
    let rendered = client.render("private", Format::Plain).unwrap().remove(0);
    assert!(client.send(&wrong, &rendered).is_err());
    let mut event = interaction();
    event["d"]["parent_id"] = json!("251");
    event["d"]["channel"] = json!({"id": "300", "parent_id": "251"});
    client.push_event_for_test(event.clone());
    client.mark_dirty("300");
    assert!(client.poll(None, &[wrong], &history()).unwrap().is_empty());
    client.push_event_for_test(event);
    let incoming = client.poll(None, &[destination()], &history()).unwrap();
    assert_eq!(incoming.len(), 1);
    assert_eq!(incoming[0].destination, destination());
    assert_eq!(client.interactions["700"].destination, destination());
    server.push(
        &mut client,
        dispatch(message("401", "300", "42", "bound input")),
    );
    client.prefer_dirty = true;
    let incoming = client.poll(Some(1), &[destination()], &history()).unwrap();
    assert_eq!(incoming.len(), 1);
    assert_eq!(incoming[0].destination, destination());
    assert_eq!(
        incoming[0].history.as_ref().unwrap().destination,
        destination()
    );
}

#[test]
fn creation_copies_verified_category_overwrites_without_widening_access() {
    let mut restrictive = overwrites();
    restrictive
        .as_array_mut()
        .unwrap()
        .push(json!({"id": "800", "type": 0, "allow": "0", "deny": "3072"}));
    let expected = restrictive.clone();
    let server = Server::new(move |request| {
        if request.path == "/channels/250" {
            let mut metadata = project_category();
            metadata["permission_overwrites"] = restrictive.clone();
            Reply::json(metadata)
        } else if request.method == "POST" && request.path == "/guilds/100/channels" {
            let mut metadata = conversation_metadata();
            let payload = request.json();
            metadata["name"] = payload["name"].clone();
            metadata["permission_overwrites"] = payload["permission_overwrites"].clone();
            Reply::json(metadata)
        } else {
            ordinary_reply(request)
        }
    });
    let mut client = server.connect();
    assert_eq!(
        client.create("✓ Проект / 日本語", Some("250")).unwrap(),
        destination()
    );
    let requests = server.requests();
    let payload = requests
        .iter()
        .find(|request| request.method == "POST")
        .unwrap()
        .json();
    assert_eq!(payload["permission_overwrites"], expected);
    assert_eq!(payload["name"], "✓-проект-日本語");
    assert_eq!(payload["parent_id"], "250");
    assert_eq!(payload["type"], 0);
}

#[test]
fn normalized_unicode_and_status_names_confirm_without_repeated_renames() {
    let current = Arc::new(Mutex::new("initial".to_owned()));
    let stored = current.clone();
    let server = Server::new(move |request| {
        if request.path == "/channels/300" {
            if request.method == "PATCH" {
                let requested = request.json()["name"].as_str().unwrap().to_owned();
                // Exercise equivalent API casing/spacing on receipt and next GET.
                *stored.lock() = requested.to_uppercase().replace('-', " ");
            }
            let mut metadata = conversation_metadata();
            metadata["name"] = json!(stored.lock().clone());
            Reply::json(metadata)
        } else {
            ordinary_reply(request)
        }
    });
    let mut client = server.connect();
    assert!(matches!(
        client.rename(&destination(), "▶ Проект / 日本語").unwrap(),
        RenameOutcome::Applied
    ));
    assert!(matches!(
        client.rename(&destination(), "▶ проект-日本語").unwrap(),
        RenameOutcome::Applied
    ));
    assert_eq!(*current.lock(), "▶ ПРОЕКТ 日本語");
    assert!(matches!(
        client.rename(&destination(), "? Проект / 日本語").unwrap(),
        RenameOutcome::Applied
    ));
    assert!(matches!(
        client.rename(&destination(), "? проект-日本語").unwrap(),
        RenameOutcome::Applied
    ));
    assert_eq!(*current.lock(), "❓ ПРОЕКТ 日本語");
    let mutations = server
        .requests()
        .into_iter()
        .filter(|request| request.method != "GET")
        .collect::<Vec<_>>();
    assert_eq!(mutations.len(), 2);
    assert_eq!(mutations[0].json()["name"], "▶-проект-日本語");
    assert_eq!(mutations[1].json()["name"], "❓-проект-日本語");
    for glyph in ["✓", "⚠", "○", "■"] {
        assert_eq!(
            channel_name(&format!("{glyph} Project / Title")).unwrap(),
            format!("{glyph}-project-title")
        );
    }
    assert_eq!(channel_name(&"日".repeat(128)).unwrap(), "日".repeat(100));
    for invalid in ["", " \t ", "private\nname", "nul\0name"] {
        assert!(client.create(invalid, Some("250")).is_err());
    }
    assert!(server.requests().is_empty());
}

fn unsafe_overwrites() -> Vec<Value> {
    let mut cases = vec![Value::Null, json!({}), json!([])];
    for index in 0..3 {
        let mut missing = overwrites();
        missing.as_array_mut().unwrap().remove(index);
        cases.push(missing);
    }
    for (index, key, value) in [
        (0, "allow", json!("1024")),
        (0, "deny", json!("0")),
        (1, "type", json!(0)),
        (2, "allow", json!("0")),
        (2, "deny", json!("1024")),
        (0, "id", json!("0100")),
        (0, "type", json!("0")),
        (0, "type", json!(2)),
        (0, "allow", json!(0)),
        (0, "allow", json!(null)),
        (0, "allow", json!("")),
        (0, "allow", json!("-1")),
        (0, "allow", json!("18446744073709551616")),
        (0, "deny", json!("view_channel")),
    ] {
        let mut malformed = overwrites();
        malformed[index][key] = value;
        cases.push(malformed);
    }
    for kind in [0, 1] {
        let mut public = overwrites();
        public
            .as_array_mut()
            .unwrap()
            .push(json!({"id": "800", "type": kind, "allow": "1024", "deny": "0"}));
        cases.push(public);
    }
    let mut duplicate = overwrites();
    let owner = duplicate[1].clone();
    duplicate.as_array_mut().unwrap().push(owner);
    cases.push(duplicate);
    let mut missing_bits = overwrites();
    missing_bits[1].as_object_mut().unwrap().remove("deny");
    cases.push(missing_bits);
    cases
}

#[test]
fn nonprivate_or_malformed_permissions_fail_closed_on_every_channel_boundary() {
    for path in [
        "/channels/150",
        "/channels/200",
        "/channels/250",
        "/channels/300",
    ] {
        for permissions in unsafe_overwrites() {
            let changed = Arc::new(AtomicBool::new(false));
            let active = changed.clone();
            let server = Server::new(move |request| {
                if request.path == path && active.load(Ordering::Relaxed) {
                    let mut metadata = match path {
                        "/channels/150" => category(),
                        "/channels/200" => parent(),
                        "/channels/250" => project_category(),
                        _ => conversation_metadata(),
                    };
                    metadata["permission_overwrites"] = permissions.clone();
                    Reply::json(metadata)
                } else {
                    ordinary_reply(request)
                }
            });
            let mut client = server.connect();
            changed.store(true, Ordering::Relaxed);
            let rendered = client.render("private", Format::Plain).unwrap().remove(0);
            assert!(client.send(&destination(), &rendered).is_err(), "{path}");
            assert!(client.rename(&destination(), "new name").is_err(), "{path}");
            assert!(client.delete_topic(&destination()).is_err(), "{path}");
            if path != "/channels/300" {
                assert!(client.create("private", Some("250")).is_err(), "{path}");
            }
            if matches!(path, "/channels/150" | "/channels/200") {
                assert!(client.create_group("Project").is_err(), "{path}");
                assert!(client.send(&root(), &rendered).is_err(), "{path}");
                assert!(
                    Discord::connect_for_test(
                        &settings(),
                        Arc::new(AtomicBool::new(false)),
                        &server.endpoint,
                        "synthetic.bot.token"
                    )
                    .is_err(),
                    "{path}"
                );
            }
            client.push_event_for_test(interaction());
            client.push_event_for_test(dispatch(message("401", "300", "42", "private input")));
            assert!(
                client
                    .poll(None, &[destination()], &history())
                    .unwrap()
                    .is_empty()
            );
            assert!(
                server
                    .requests()
                    .iter()
                    .all(|request| request.method == "GET"),
                "{path}"
            );
        }
    }
}

#[test]
fn category_and_control_identity_are_rechecked_before_mutation() {
    for (path, key, value) in [
        ("/channels/150", "id", json!("151")),
        ("/channels/150", "guild_id", json!("101")),
        ("/channels/150", "type", json!(0)),
        ("/channels/200", "id", json!("201")),
        ("/channels/200", "guild_id", json!("101")),
        ("/channels/200", "type", json!(11)),
        ("/channels/200", "parent_id", json!("151")),
        ("/channels/200", "parent_id", Value::Null),
    ] {
        let changed = Arc::new(AtomicBool::new(false));
        let active = changed.clone();
        let server = Server::new(move |request| {
            if request.path == path && active.load(Ordering::Relaxed) {
                let mut metadata = if path == "/channels/150" {
                    category()
                } else {
                    parent()
                };
                metadata[key] = value.clone();
                Reply::json(metadata)
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        changed.store(true, Ordering::Relaxed);
        assert!(
            client.create("private", Some("250")).is_err(),
            "{path} {key}"
        );
        assert!(client.delete_topic(&destination()).is_err(), "{path} {key}");
        assert!(
            client
                .send(
                    &root(),
                    &client.render("private", Format::Plain).unwrap()[0]
                )
                .is_err()
        );
        assert!(
            Discord::connect_for_test(
                &settings(),
                Arc::new(AtomicBool::new(false)),
                &server.endpoint,
                "synthetic.bot.token"
            )
            .is_err()
        );
        assert!(
            server
                .requests()
                .iter()
                .all(|request| request.method == "GET")
        );
    }
}

#[test]
fn moved_unmarked_spoofed_and_old_thread_channels_are_never_managed() {
    for (key, value) in [
        ("id", json!("301")),
        ("guild_id", json!("101")),
        ("parent_id", json!("200")),
        ("parent_id", json!("150")),
        ("parent_id", json!("251")),
        ("type", json!(11)),
        ("type", json!(4)),
        ("topic", Value::Null),
        ("topic", json!("not managed")),
        ("topic", json!("vendetta:channels:999:42:100:150:200")),
        ("topic", json!("vendetta:channels:123:43:100:150:200")),
        ("topic", json!("vendetta:channels:123:42:101:150:200")),
        ("topic", json!("vendetta:channels:123:42:100:151:200")),
        ("topic", json!("vendetta:channels:123:42:100:150:201")),
        ("topic", json!("vendetta:channels:123:42:100:150:200 extra")),
    ] {
        let server = Server::new(move |request| {
            if request.path == "/channels/300" {
                let mut metadata = conversation_metadata();
                metadata[key] = value.clone();
                Reply::json(metadata)
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        let rendered = client.render("private", Format::Plain).unwrap().remove(0);
        assert!(client.send(&destination(), &rendered).is_err(), "{key}");
        assert!(client.rename(&destination(), "new name").is_err(), "{key}");
        assert!(client.delete_topic(&destination()).is_err(), "{key}");
        assert!(
            client.edit(&destination(), "400", &rendered).is_err(),
            "{key}"
        );
        assert!(
            client.clear_keyboard(&destination(), "400").is_err(),
            "{key}"
        );
        assert!(
            client
                .send_image(&destination(), &Image::from_bytes(png()).unwrap(), None)
                .is_err()
        );
        client.push_event_for_test(interaction());
        client.push_event_for_test(dispatch(message("401", "300", "42", "private input")));
        assert!(
            client
                .poll(None, &[destination()], &history())
                .unwrap()
                .is_empty()
        );
        assert!(
            server
                .requests()
                .iter()
                .all(|request| request.method == "GET")
        );
    }
}

#[test]
fn exact_ownership_marker_cannot_adopt_an_unbound_channel() {
    let server = Server::new(ordinary_reply);
    let mut client = server.connect();
    server.push(
        &mut client,
        dispatch(message("401", "300", "42", "/delete")),
    );
    client.push_event_for_test(interaction());
    // Even a stored history cursor is not binding authority.
    assert!(client.poll(None, &[], &history()).unwrap().is_empty());
    assert!(
        server.requests().iter().all(|request| {
            request.method == "GET" && !request.path.starts_with("/channels/300")
        })
    );
}

#[test]
fn channel_creation_receipt_must_confirm_privacy_scope_and_name() {
    for (key, value) in [
        ("id", json!("200")),
        ("id", json!("150")),
        ("type", json!(11)),
        ("parent_id", json!("200")),
        ("parent_id", json!("150")),
        ("parent_id", json!("251")),
        ("guild_id", json!("101")),
        ("topic", json!("unrelated")),
        ("permission_overwrites", json!([])),
        ("name", json!("unrelated")),
    ] {
        let server = Server::new(move |request| {
            if request.method == "POST" && request.path == "/guilds/100/channels" {
                let mut created = conversation_metadata();
                created[key] = value.clone();
                Reply::json(created)
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        assert!(client.create("topic", Some("250")).is_err(), "{key}");
        let mutations = server
            .requests()
            .into_iter()
            .filter(|request| request.method != "GET")
            .collect::<Vec<_>>();
        assert_eq!(mutations.len(), 1, "{key}");
        assert_eq!(mutations[0].path, "/guilds/100/channels");
        assert_eq!(mutations[0].method, "POST");
    }
}

#[test]
fn uncertain_channel_create_and_delete_are_not_replayed_or_cleaned_up() {
    for failure in ["disconnect", "invalid", "server-error", "wrong-receipt"] {
        let server = Server::new(move |request| {
            if (request.method == "POST" && request.path == "/guilds/100/channels")
                || request.method == "DELETE"
            {
                match failure {
                    "disconnect" => Reply {
                        disconnect: true,
                        ..Reply::json(Value::Null)
                    },
                    "invalid" => {
                        Reply::bytes(b"private invalid response".to_vec(), "application/json")
                    }
                    "server-error" => Reply {
                        status: 503,
                        ..Reply::json(Value::Null)
                    },
                    _ => {
                        let mut metadata = conversation_metadata();
                        metadata["topic"] = json!("unrelated");
                        Reply::json(metadata)
                    }
                }
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        let error = client.create("topic", Some("250")).unwrap_err().to_string();
        assert!(!error.contains("private invalid response"));
        assert!(client.delete_topic(&destination()).is_err());
        // An absent Gateway channel event never deletes or recreates anything.
        assert!(
            client
                .poll(None, &[destination()], &history())
                .unwrap()
                .is_empty()
        );
        let mutations = server
            .requests()
            .into_iter()
            .filter(|request| request.method != "GET")
            .collect::<Vec<_>>();
        assert_eq!(mutations.len(), 2, "{failure}");
        assert_eq!(mutations[0].method, "POST");
        assert_eq!(mutations[0].path, "/guilds/100/channels");
        assert_eq!(mutations[1].method, "DELETE");
        assert_eq!(mutations[1].path, "/channels/300");
    }
}

#[test]
fn renamed_channel_receipt_cannot_change_ownership_or_privacy() {
    for key in [
        "id",
        "guild_id",
        "parent_id",
        "type",
        "name",
        "topic",
        "permission_overwrites",
    ] {
        let server = Server::new(move |request| {
            if request.method == "PATCH" && request.path == "/channels/300" {
                let mut metadata = conversation_metadata();
                metadata["name"] = request.json()["name"].clone();
                metadata[key] = Value::Null;
                Reply::json(metadata)
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        assert!(matches!(
            client.rename(&destination(), "new title").unwrap(),
            RenameOutcome::Uncertain
        ));
        let mutations = server
            .requests()
            .into_iter()
            .filter(|request| request.method != "GET")
            .collect::<Vec<_>>();
        assert_eq!(mutations.len(), 1);
        assert_eq!(mutations[0].method, "PATCH");
    }
}

#[test]
fn rejected_renames_defer_without_blocking_messages_or_fresh_renames() {
    for (failure, expected_delay, rejected_patches) in [
        ("long", Duration::from_secs(600), 1),
        ("repeated", Duration::ZERO, 2),
        ("malformed", UNKNOWN_RATE_LIMIT_DELAY, 1),
        ("invalid-delay", UNKNOWN_RATE_LIMIT_DELAY, 1),
        ("oversized-delay", Duration::MAX, 1),
    ] {
        let mut patches = 0;
        let server = Server::new(move |request| {
            if request.method == "PATCH" && request.path == "/channels/300" {
                patches += 1;
                if patches <= rejected_patches {
                    return match failure {
                        "malformed" => Reply {
                            status: 429,
                            ..Reply::bytes(
                                b"private malformed receipt".to_vec(),
                                "application/json",
                            )
                        },
                        _ => Reply {
                            status: 429,
                            ..Reply::json(json!({
                                "retry_after": match failure {
                                    "long" => 600.0,
                                    "repeated" => 0.0,
                                    "oversized-delay" => 1e30,
                                    _ => -1.0,
                                },
                                "global": false,
                            }))
                        },
                    };
                }
            }
            ordinary_reply(request)
        });
        let mut client = server.connect();
        let outcome = client.rename(&destination(), "new title").unwrap();
        assert!(
            matches!(outcome, RenameOutcome::Deferred(delay) if delay == expected_delay),
            "{failure}"
        );
        let requests = server.requests();
        assert_eq!(
            requests
                .iter()
                .filter(|request| request.method == "PATCH")
                .count(),
            rejected_patches,
            "{failure}"
        );
        let message = client
            .render("still live", Format::Plain)
            .unwrap()
            .remove(0);
        client.send(&destination(), &message).unwrap();
        assert!(matches!(
            client.rename(&destination(), "latest title").unwrap(),
            RenameOutcome::Applied
        ));
        let requests = server.requests();
        let patch = requests
            .iter()
            .find(|request| request.method == "PATCH")
            .unwrap();
        assert_eq!(patch.json()["name"], "latest-title");
        assert_eq!(
            requests
                .iter()
                .filter(|request| request.method == "PATCH")
                .count(),
            1
        );
    }
}

#[test]
fn rename_preflight_failure_does_not_send_or_poison_a_fresh_attempt() {
    let mut failed = false;
    let server = Server::new(move |request| {
        if request.method == "GET" && request.path == "/channels/300" && !failed {
            failed = true;
            return Reply {
                status: 503,
                ..Reply::json(json!({"message": "private upstream failure"}))
            };
        }
        ordinary_reply(request)
    });
    let mut client = server.connect();
    let error = client
        .rename(&destination(), "new title")
        .unwrap_err()
        .to_string();
    assert!(!error.contains("private upstream failure"));
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method == "GET")
    );
    assert!(matches!(
        client.rename(&destination(), "new title").unwrap(),
        RenameOutcome::Applied
    ));
    assert_eq!(
        server
            .requests()
            .iter()
            .filter(|request| request.method == "PATCH")
            .count(),
        1
    );
}

#[test]
fn dropped_rename_receipt_is_uncertain_and_confirmed_only_by_reading() {
    let mut current = conversation_metadata();
    let server = Server::new(move |request| {
        if request.path == "/channels/300" {
            if request.method == "PATCH" {
                current["name"] = request.json()["name"].clone();
                return Reply {
                    disconnect: true,
                    ..Reply::json(Value::Null)
                };
            }
            if request.method == "GET" {
                return Reply::json(current.clone());
            }
        }
        ordinary_reply(request)
    });
    let mut client = server.connect();
    assert!(matches!(
        client.rename(&destination(), "▶ Проект / 日本語").unwrap(),
        RenameOutcome::Uncertain
    ));
    assert_eq!(
        server
            .requests()
            .iter()
            .filter(|request| request.method == "PATCH")
            .count(),
        1
    );
    assert!(
        client
            .confirm_rename(&destination(), "▶ ПРОЕКТ 日本語")
            .unwrap()
    );
    assert!(
        !client
            .confirm_rename(&destination(), "different title")
            .unwrap()
    );
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method == "GET")
    );
}

#[test]
fn rename_confirmation_requires_exact_current_private_group_and_channel() {
    for (path, key) in [
        ("/channels/250", "id"),
        ("/channels/250", "permission_overwrites"),
        ("/channels/300", "id"),
        ("/channels/300", "guild_id"),
        ("/channels/300", "parent_id"),
        ("/channels/300", "topic"),
        ("/channels/300", "permission_overwrites"),
    ] {
        let server = Server::new(move |request| {
            if request.method == "GET" && request.path == path {
                let mut metadata = if path == "/channels/250" {
                    project_category()
                } else {
                    conversation_metadata()
                };
                metadata[key] = Value::Null;
                return Reply::json(metadata);
            }
            ordinary_reply(request)
        });
        let mut client = server.connect();
        assert!(
            client.confirm_rename(&destination(), "topic").is_err(),
            "{path} {key}"
        );
        assert!(
            server
                .requests()
                .iter()
                .all(|request| request.method == "GET")
        );
    }
}

#[test]
fn unconfirmed_rename_response_never_replays_the_patch() {
    for failure in ["invalid", "server-error"] {
        let server = Server::new(move |request| {
            if request.method == "PATCH" && request.path == "/channels/300" {
                return if failure == "invalid" {
                    Reply::bytes(b"private invalid receipt".to_vec(), "application/json")
                } else {
                    Reply {
                        status: 503,
                        ..Reply::json(Value::Null)
                    }
                };
            }
            ordinary_reply(request)
        });
        let mut client = server.connect();
        assert!(matches!(
            client.rename(&destination(), "new title").unwrap(),
            RenameOutcome::Uncertain
        ));
        assert_eq!(
            server
                .requests()
                .iter()
                .filter(|request| request.method == "PATCH")
                .count(),
            1
        );
    }
}

fn dashboard_panel(marker: &str) -> Rendered {
    let mut panel = components::message(vec![components::container(
        vec![
            components::text("## Dashboard\nReady"),
            json!({"type": 1, "components": [
                {"type": 2, "style": 2, "label": "Refresh", "custom_id": "d:refresh"}
            ]}),
            json!({"type": 1, "components": [{
                "type": 3, "custom_id": presentation::DASHBOARD_SELECT_ID,
                "options": [{"label": "Project /one", "value": "d:view:p250:0"}]
            }]}),
            components::text(marker),
        ],
        Some(123),
    )]);
    panel.payload["_vendetta_status"] = json!(true);
    panel
}

fn view_receipt() -> Value {
    let mut receipt = message("800", "200", "123", "");
    receipt["components"] = dashboard_panel(components::VIEW_MARKER).payload["components"].clone();
    receipt["flags"] = json!(components::FLAG | 4 | 64);
    receipt["webhook_id"] = json!("123");
    receipt
}

fn dashboard_event(source: Value) -> Value {
    let mut event = interaction();
    event["d"]["channel_id"] = json!("200");
    event["d"]["message"] = source;
    event["d"]["data"] = json!({"component_type": 3,
            "custom_id": presentation::DASHBOARD_SELECT_ID, "values": ["d:view:p250:0"]});
    event
}

#[test]
fn legacy_status_upgrades_same_id_and_never_removes_v2_or_prior_flags() {
    let mut current = message("400", "300", "123", "Historical status");
    current["embeds"] = json!([{"footer": {"text": "Vendetta agent status"}}]);
    current["flags"] = json!(4096);
    current["pinned"] = json!(true);
    let server = Server::new(move |request| {
        match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/channels/300/messages/400") => Reply::json(current.clone()),
            ("PATCH", "/channels/300/messages/400") => {
                let sent = request.json();
                if sent.get("sticker_ids").is_some() {
                    return Reply {
                        status: 403,
                        ..Reply::json(
                            json!({"code":50080,"message":"Cannot edit stickers within a message"}),
                        )
                    };
                }
                assert_eq!(sent["flags"], components::FLAG | 4096 | 4);
                assert!(sent["content"].is_null());
                assert_eq!(sent["embeds"], json!([]));
                current = status_receipt(&sent);
                Reply::json(current.clone())
            }
            _ => ordinary_reply(request),
        }
    });
    let mut client = server.connect();
    assert!(
        client
            .reconcile_status(&destination(), "400", &status_rendered())
            .unwrap()
    );
    assert!(
        client
            .reconcile_status(&destination(), "400", &status_rendered())
            .unwrap()
    );
    let requests = server.requests();
    assert_eq!(requests.iter().filter(|r| r.method == "PATCH").count(), 1);
    assert!(requests.iter().all(|r| r.method != "POST"));
    let mut edit = status_rendered().payload;
    prepare_edit(&mut edit, &json!({"flags": components::FLAG | 4096}));
    assert_eq!(edit["flags"], components::FLAG | 4096 | 4);
    assert!(edit.get("content").is_none());
}

#[test]
fn recursive_receipt_normalization_preserves_actions_and_visible_state() {
    let panel = dashboard_panel(components::DASHBOARD_MARKER);
    let mut receipt = panel.payload.clone();
    receipt["components"][0]["id"] = json!(19);
    receipt["components"][0]["spoiler"] = json!(false);
    receipt["components"][0]["components"][0]["content"] = json!(" \n## Dashboard\nReady\n ");
    receipt["components"][0]["components"][1]["id"] = json!(25);
    receipt["components"][0]["components"][1]["components"][0]["disabled"] = json!(false);
    receipt["components"][0]["components"][2]["components"][0]["min_values"] = json!(1);
    receipt["components"][0]["components"][2]["components"][0]["max_values"] = json!(1);
    receipt["components"][0]["components"][2]["components"][0]["options"][0]["default"] =
        json!(false);
    assert!(status_matches(&receipt, &panel.payload, "100"));
    assert!(has_control(
        &receipt,
        presentation::DASHBOARD_SELECT_ID,
        "d:view:p250:0"
    ));
    assert!(!has_control(
        &receipt,
        presentation::DASHBOARD_SELECT_ID,
        "d:view:p999:0"
    ));
    receipt["components"][0]["components"][2]["components"][0]["options"][0]["value"] =
        json!("d:view:p250:1");
    assert!(!status_matches(&receipt, &panel.payload, "100"));
    receipt["components"][0]["components"][0]["content"] = json!("Unavailable");
    assert!(!status_matches(&receipt, &panel.payload, "100"));
}

#[test]
fn private_views_require_fresh_origin_receipt_owner_scope_and_live_controls() {
    for case in [
        "valid",
        "changed",
        "foreign-author",
        "foreign-webhook",
        "missing",
        "expired",
        "unknown",
        "nonowner",
    ] {
        let server = Server::new(move |request| {
            if request.path == "/webhooks/123/origin-token/messages/800" {
                let mut receipt = view_receipt();
                match case {
                    "changed" => {
                        receipt["components"][0]["components"][2]["components"][0]["options"][0]["value"] =
                            json!("d:view:p999:0")
                    }
                    "foreign-author" => receipt["author"]["id"] = json!("42"),
                    "foreign-webhook" => receipt["webhook_id"] = json!("999"),
                    "missing" => {
                        return Reply {
                            status: 404,
                            ..Reply::json(Value::Null)
                        };
                    }
                    _ => {}
                }
                return Reply::json(receipt);
            }
            ordinary_reply(request)
        });
        let mut client = server.connect();
        if case != "unknown" {
            client.views.insert(
                "800".into(),
                PrivateView {
                    token: "origin-token".into(),
                    expires: if case == "expired" {
                        Instant::now() - Duration::from_secs(1)
                    } else {
                        Instant::now() + MEMORY_LIFETIME
                    },
                    receipt: view_receipt(),
                },
            );
        }
        let mut event = dashboard_event(view_receipt());
        if case == "nonowner" {
            event["d"]["member"]["user"]["id"] = json!("43");
        }
        let incoming = client.decode(&event, &root(), false).unwrap();
        assert_eq!(incoming.is_some(), case == "valid", "{case}");
        assert_eq!(client.is_private_view("700"), case == "valid", "{case}");
        assert!(!client.is_private_view("800"));
        let requests = server.requests();
        assert!(
            requests
                .iter()
                .all(|r| !r.path.contains("/channels/200/messages/800"))
        );
        for request in requests.iter().filter(|r| r.path.starts_with("/webhooks/")) {
            assert!(
                !request
                    .headers
                    .to_ascii_lowercase()
                    .contains("authorization:")
            );
            if request.method == "POST" {
                assert_eq!(request.json()["flags"], components::FLAG | 4 | 64);
                assert!(!has_any_controls(&request.json()));
            }
        }
        if case != "valid" && case != "nonowner" {
            assert!(client.decode(&event, &root(), false).unwrap().is_none());
            assert!(server.requests().iter().all(|r| r.method != "POST"));
        }
    }
}

#[test]
fn private_view_followup_consumed_before_uncertain_response_and_feedback_is_bounded() {
    let server = Server::new(|request| {
        if request.method == "GET" && request.path == "/channels/200/messages/400" {
            let mut receipt = message("400", "200", "123", "");
            let panel = dashboard_panel(components::DASHBOARD_MARKER);
            receipt["components"] = panel.payload["components"].clone();
            receipt["flags"] = panel.payload["flags"].clone();
            return Reply::json(receipt);
        }
        if request.method == "POST" && request.path.starts_with("/webhooks/") {
            return Reply {
                disconnect: true,
                ..Reply::json(Value::Null)
            };
        }
        ordinary_reply(request)
    });
    let mut client = server.connect();
    let mut source = view_receipt();
    source["id"] = json!("400");
    source.as_object_mut().unwrap().remove("webhook_id");
    source["flags"] = json!(components::FLAG);
    source["components"] =
        dashboard_panel(components::DASHBOARD_MARKER).payload["components"].clone();
    assert!(
        client
            .decode(&dashboard_event(source.clone()), &root(), false)
            .unwrap()
            .is_some()
    );
    let view = dashboard_panel(components::VIEW_MARKER);
    assert!(client.answer_view("700", &view).is_err());
    assert!(client.answer_view("700", &view).is_err());
    assert!(
        client
            .decode(&dashboard_event(source), &root(), false)
            .unwrap()
            .is_none()
    );
    assert!(client.views.is_empty());
    assert_eq!(
        server
            .requests()
            .iter()
            .filter(|r| r.method == "POST")
            .count(),
        1
    );
    for id in 1..MAX_CALLBACKS {
        client
            .view_feedback
            .insert(id.to_string(), Instant::now() + MEMORY_LIFETIME);
    }
    client.reject_view("999", "not-used");
    assert_eq!(client.view_feedback.len(), MAX_CALLBACKS);
    assert!(server.requests().is_empty());
}

#[test]
fn rich_image_context_keeps_caption_and_downloads_native_component_attachments() {
    let server = Server::new(|request| {
        if request.path == "/cdn/300/501" {
            Reply::bytes(png(), "image/png")
        } else {
            ordinary_reply(request)
        }
    });
    let mut client = server.connect();
    let source = gallery_message();
    server.push(
        &mut client,
        dispatch(reply_to(
            message("402", "300", "42", "Use this image"),
            source.clone(),
        )),
    );
    let incoming = client.poll(None, &[destination()], &history()).unwrap();
    assert_eq!(incoming.len(), 1);
    assert!(incoming[0].authorized);
    assert_eq!(incoming[0].text.as_deref(), Some("Use this image"));
    let replied = incoming[0].reply_photo.as_ref().unwrap();
    assert_eq!(replied.caption.as_deref(), Some("Literal *caption*"));
    assert_eq!(replied.photo.unique_id, "300:501");
    assert_eq!(replied.photo.size, None);
    assert_eq!(client.download(&replied.photo).unwrap().bytes(), png());

    let mut proxy = source.clone();
    let media = &mut proxy["components"][1]["items"][0]["media"];
    media["proxy_url"] = media["url"].clone();
    media["url"] = json!("attachment://image.png");
    proxy["components"].as_array_mut().unwrap().remove(0);
    let content = client.content(&proxy, "300", true).unwrap();
    assert!(content.text.is_none());
    assert_eq!(
        client
            .download(content.photo.as_ref().unwrap())
            .unwrap()
            .bytes(),
        png()
    );
    assert!(
        server
            .requests()
            .iter()
            .filter(|request| request.path.starts_with("/cdn/"))
            .all(|request| !request
                .headers
                .to_ascii_lowercase()
                .contains("authorization:"))
    );

    for (index, failure) in [
        "identity",
        "unresolved",
        "multiple",
        "missing-id",
        "mime",
        "unrelated-file",
        "empty-gallery",
    ]
    .iter()
    .enumerate()
    {
        let mut invalid = source.clone();
        let gallery = &mut invalid["components"][1];
        match *failure {
            "identity" => gallery["items"][0]["media"]["attachment_id"] = json!("999"),
            "unresolved" => gallery["items"][0]["media"]["url"] = json!("attachment://image.png"),
            "multiple" => {
                let item = gallery["items"][0].clone();
                gallery["items"].as_array_mut().unwrap().push(item);
            }
            "missing-id" => {
                gallery["items"][0]["media"]
                    .as_object_mut()
                    .unwrap()
                    .remove("attachment_id");
            }
            "mime" => gallery["items"][0]["media"]["content_type"] = json!("text/html"),
            "unrelated-file" => {
                invalid["attachments"] = json!([attachment("502", "image/png", png().len())])
            }
            _ => invalid["components"]
                .as_array_mut()
                .unwrap()
                .push(json!({"type": 12, "items": []})),
        }
        server.push(
            &mut client,
            dispatch(reply_to(
                message(
                    &(403 + index).to_string(),
                    "300",
                    "42",
                    "Must retain the referenced image",
                ),
                invalid,
            )),
        );
    }
    let offset = Some(incoming[0].sequence + 1);
    let mut cursors = history();
    cursors[1].message_id = 402;
    let mut rejected = client.poll(offset, &[destination()], &cursors).unwrap();
    if rejected.is_empty() {
        rejected = client.poll(offset, &[destination()], &cursors).unwrap();
    }
    assert_eq!(rejected.len(), 7);
    assert!(rejected.iter().all(|item| !item.authorized));
}

#[test]
fn native_gallery_download_validates_http_type_bytes_and_unknown_size() {
    for failure in ["type", "bytes", "size"] {
        let server = Server::new(move |request| {
            if request.path == "/cdn/300/501" {
                match failure {
                    "type" => Reply::bytes(png(), "text/html"),
                    "bytes" => Reply::bytes(png(), "image/jpeg"),
                    _ => Reply::bytes(vec![0; MAX_IMAGE_BYTES + 1], "image/png"),
                }
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        let content = client.content(&gallery_message(), "300", true).unwrap();
        let photo = content.photo.unwrap();
        assert!(client.download(&photo).is_err(), "{failure}");
        assert_eq!(
            server
                .requests()
                .iter()
                .filter(|request| request.path.starts_with("/cdn/"))
                .count(),
            1
        );
    }
}

#[test]
fn unconfirmed_native_gallery_identity_never_replays_the_upload() {
    let server = Server::new(|request| {
        if request.headers.contains("multipart/form-data") {
            let mut response: Value =
                serde_json::from_slice(&ordinary_reply(request).body).unwrap();
            let gallery = response["components"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|node| node["type"] == 12)
                .unwrap();
            gallery["items"][0]["media"]
                .as_object_mut()
                .unwrap()
                .remove("attachment_id");
            Reply::json(response)
        } else {
            ordinary_reply(request)
        }
    });
    let mut client = server.connect();
    assert!(
        client
            .send_image(&destination(), &Image::from_bytes(png()).unwrap(), None)
            .is_err()
    );
    assert_eq!(
        server
            .requests()
            .iter()
            .filter(|request| request.method == "POST")
            .count(),
        1
    );
}

#[test]
fn keyboard_cleanup_preserves_native_text_and_media_without_legacy_fallback() {
    let mut question = menu();
    question["attachments"] = json!([attachment("501", "image/png", png().len())]);
    question["components"][0]["components"]
        .as_array_mut()
        .unwrap()
        .insert(
            1,
            json!({"type": 12, "items": [{"media": {"url": "attachment://private-file"}}]}),
        );
    let original = question.clone();
    let server =
        Server::new(
            move |request| match (request.method.as_str(), request.path.as_str()) {
                ("GET", "/channels/300/messages/400") => Reply::json(question.clone()),
                ("PATCH", "/channels/300/messages/400") => {
                    let sent = request.json();
                    assert_ne!(sent["flags"].as_u64().unwrap() & components::FLAG, 0);
                    assert!(sent.get("content").is_none());
                    question["components"] = sent["components"].clone();
                    question["flags"] = sent["flags"].clone();
                    Reply::json(question.clone())
                }
                _ => ordinary_reply(request),
            },
        );
    let mut client = server.connect();
    client.clear_keyboard(&destination(), "400").unwrap();
    let requests = server.requests();
    let sent = requests
        .iter()
        .find(|r| r.method == "PATCH")
        .unwrap()
        .json();
    assert_eq!(
        components::text_content(&sent),
        components::text_content(&original)
    );
    assert!(!has_any_controls(&sent));
    assert_eq!(
        sent["components"][0]["components"][1],
        original["components"][0]["components"][1]
    );
}

#[test]
fn native_output_rejects_malformed_trees_without_losing_text_or_injecting_controls() {
    let server = Server::new(ordinary_reply);
    let client = server.connect();
    let text = "a".repeat(4000);
    let panel = components::message(vec![components::text(text.clone())]);
    assert_eq!(
        components::text_content(&client.payload(&panel, false).unwrap()).unwrap(),
        text
    );
    let mut oversized = panel.payload.clone();
    oversized["components"]
        .as_array_mut()
        .unwrap()
        .push(components::text("b"));
    assert!(
        client
            .payload(&Rendered { payload: oversized }, false)
            .is_err()
    );
    let many = components::message((0..40).map(|_| components::text("a")).collect());
    assert!(client.payload(&many, false).is_ok());
    let mut too_many = many.payload;
    too_many["components"]
        .as_array_mut()
        .unwrap()
        .push(components::text("a"));
    assert!(
        client
            .payload(&Rendered { payload: too_many }, false)
            .is_err()
    );
    let nested = components::message(vec![components::container(
        vec![components::container(
            vec![components::text("must not disappear")],
            None,
        )],
        None,
    )]);
    assert!(client.payload(&nested, false).is_err());
    let mut controls = components::message(vec![components::text("Question")]);
    controls.payload["reply_markup"] = json!({"inline_keyboard": [[
        {"text": "Answer", "callback_data": "q:nonce:0:pick-0:0"}
    ]]});
    assert!(client.payload(&controls, false).is_err());
    let allowed = client.payload(&controls, true).unwrap();
    assert!(has_control(
        &allowed,
        "q:nonce:0:pick-0:0",
        "q:nonce:0:pick-0:0"
    ));
    assert_eq!(
        components::text_content(&allowed).as_deref(),
        Some("Question")
    );
}

#[test]
fn private_view_navigation_reuses_origin_receipt_even_at_capacity() {
    let mut saved = view_receipt();
    let server = Server::new(move |request| {
        if request.method == "GET" && request.path == "/channels/200/messages/400" {
            let mut receipt = message("400", "200", "123", "");
            let panel = dashboard_panel(components::DASHBOARD_MARKER);
            receipt["components"] = panel.payload["components"].clone();
            receipt["flags"] = panel.payload["flags"].clone();
            return Reply::json(receipt);
        }
        if request.path == "/webhooks/123/private-interaction-token"
            || request.path == "/webhooks/123/private-interaction-token/messages/800"
        {
            if matches!(request.method.as_str(), "POST" | "PATCH") {
                let payload = request.json();
                saved["components"] = payload["components"].clone();
                saved["flags"] = payload["flags"].clone();
            }
            return Reply::json(saved.clone());
        }
        ordinary_reply(request)
    });
    let mut client = server.connect();
    let mut source = message("400", "200", "123", "");
    source["components"] =
        dashboard_panel(components::DASHBOARD_MARKER).payload["components"].clone();
    source["flags"] = json!(components::FLAG);
    assert!(
        client
            .decode(&dashboard_event(source.clone()), &root(), false)
            .unwrap()
            .is_some()
    );
    client
        .answer_view("700", &dashboard_panel(components::VIEW_MARKER))
        .unwrap();
    let mut next = dashboard_event(view_receipt());
    next["d"]["id"] = json!("701");
    next["d"]["token"] = json!("next-interaction-token");
    assert!(client.decode(&next, &root(), false).unwrap().is_some());
    assert!(client.is_private_view("701"));
    let requests = server.requests();
    assert_eq!(requests.iter().filter(|r| r.method == "POST").count(), 1);
    for index in 1..MAX_CALLBACKS {
        client.views.insert(
            (1000 + index).to_string(),
            PrivateView {
                token: "unused-origin".into(),
                expires: Instant::now() + MEMORY_LIFETIME,
                receipt: view_receipt(),
            },
        );
    }
    let mut filtered = dashboard_panel(components::VIEW_MARKER);
    filtered.payload["components"][0]["components"][0]["content"] =
        json!("## Ready agents\nOnly the ready conversations.");
    client.answer_view("701", &filtered).unwrap();
    let updated = client.source_message(&root(), "800").unwrap();
    assert_eq!(
        components::text_content(&updated),
        components::text_content(&filtered.payload)
    );
    assert_eq!(client.views.len(), MAX_CALLBACKS);
    let requests = server.requests();
    assert!(
        requests.iter().any(|r| r.method == "PATCH"
            && r.path == "/webhooks/123/private-interaction-token/messages/800")
    );
    assert!(
        requests
            .iter()
            .all(|r| r.method != "POST" && !r.path.contains("next-interaction-token/messages/800"))
    );
    let mut fresh = dashboard_event(source);
    fresh["d"]["id"] = json!("702");
    assert!(client.decode(&fresh, &root(), false).unwrap().is_some());
    assert!(client.answer_view("702", &filtered).is_err());
    assert!(server.requests().iter().all(|r| r.method == "GET"));
    for view in client.views.values_mut() {
        view.expires = Instant::now() - Duration::from_secs(1);
    }
    client.expire_memory();
    assert!(client.views.is_empty());
}

#[test]
fn uncertain_private_view_edit_retires_its_controls_without_replay() {
    let server = Server::new(|request| {
        if request.path == "/webhooks/123/private-interaction-token/messages/800" {
            return Reply {
                disconnect: request.method == "PATCH",
                ..Reply::json(view_receipt())
            };
        }
        ordinary_reply(request)
    });
    let mut client = server.connect();
    client.views.insert(
        "800".into(),
        PrivateView {
            token: "private-interaction-token".into(),
            expires: Instant::now() + MEMORY_LIFETIME,
            receipt: view_receipt(),
        },
    );
    let event = dashboard_event(view_receipt());
    assert!(client.decode(&event, &root(), false).unwrap().is_some());
    assert!(
        client
            .answer_view("700", &dashboard_panel(components::VIEW_MARKER))
            .is_err()
    );
    assert!(!client.views.contains_key("800"));
    assert!(client.decode(&event, &root(), false).unwrap().is_none());
    let requests = server.requests();
    assert_eq!(requests.iter().filter(|r| r.method == "PATCH").count(), 1);
    assert!(requests.iter().all(|r| r.method != "POST"));
}
