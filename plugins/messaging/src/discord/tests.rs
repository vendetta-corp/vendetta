//! The loopback Discord the tests run against, and fixtures they share.

use super::*;
use base64::Engine;
use parking_lot::Mutex;
use std::{
    io::{ErrorKind, Write},
    net::{TcpListener, TcpStream},
    sync::mpsc,
    thread,
};

mod attachments;
mod channels;
mod inbound;
mod payload;
mod status;
mod transport;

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

fn png() -> Vec<u8> {
    base64::engine::general_purpose::STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jf1sAAAAASUVORK5CYII=").unwrap()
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
