//! The app's loopback WebSocket endpoint. Every connection must pair with a
//! one-time code or present a device token before it sees or sends anything.
//! TLS and reachability come from a private proxy such as `tailscale serve`.
use crate::app::{Attachment, AttachmentKind, Hub, OwnerInput};
use crate::app_devices::Store;
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    io::ErrorKind,
    net::{TcpListener, TcpStream},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use tungstenite::{
    Message, WebSocket,
    handshake::server::{ErrorResponse, Request, Response},
    protocol::WebSocketConfig,
};

pub(crate) const PATH: &str = "/v1";
const MAX_CONNECTIONS: usize = 8;
const MAX_MESSAGE_BYTES: usize = 48 * 1024 * 1024;
const HANDSHAKE: Duration = Duration::from_secs(10);
const SLICE: Duration = Duration::from_millis(40);
const PING: Duration = Duration::from_secs(20);
const IDLE: Duration = Duration::from_secs(70);
#[cfg(not(test))]
const REVALIDATE: Duration = Duration::from_secs(5);
#[cfg(test)]
const REVALIDATE: Duration = Duration::from_millis(200);
/// Failed authentications tolerated per window before all attempts wait.
const FAILURES: usize = 10;
const FAILURE_WINDOW: Duration = Duration::from_secs(60);

pub(crate) struct Options {
    pub directory: PathBuf,
    pub control: PathBuf,
    pub personal_hub: bool,
}

struct Shared {
    hub: Arc<Hub>,
    store: Store,
    control: PathBuf,
    personal_hub: bool,
    tasks: Mutex<Option<muxscope_protocol::Client>>,
    failures: Mutex<VecDeque<Instant>>,
    active: AtomicUsize,
    stop: Arc<AtomicBool>,
}

static CONNECTIONS: AtomicU64 = AtomicU64::new(1);

pub(crate) fn start(
    settings: &crate::AppSettings,
    options: &Options,
    hub: Arc<Hub>,
    stop: Arc<AtomicBool>,
) -> Result<std::net::SocketAddr> {
    ensure!(
        settings.listen.ip().is_loopback(),
        "plugins.messaging.app.listen must be a loopback address; publish it privately with a proxy"
    );
    let listener = TcpListener::bind(settings.listen).context("Bind the app endpoint")?;
    listener.set_nonblocking(true)?;
    let address = listener.local_addr()?;
    if let Some(apns) = &settings.apns {
        let sender = crate::apns::start(
            apns.clone(),
            crate::app_devices::store_for(&options.directory),
            stop.clone(),
        )?;
        hub.lock().push = Some(sender);
    }
    let shared = Arc::new(Shared {
        hub,
        store: crate::app_devices::store_for(&options.directory),
        control: options.control.clone(),
        personal_hub: options.personal_hub,
        tasks: Mutex::new(None),
        failures: Mutex::new(VecDeque::new()),
        active: AtomicUsize::new(0),
        stop,
    });
    serve(listener, shared)?;
    Ok(address)
}

fn serve(listener: TcpListener, shared: Arc<Shared>) -> Result<()> {
    thread::Builder::new()
        .name("app-accept".into())
        .spawn(move || {
            while !shared.stop.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        if shared.active.fetch_add(1, Ordering::AcqRel) >= MAX_CONNECTIONS {
                            shared.active.fetch_sub(1, Ordering::AcqRel);
                            continue;
                        }
                        let shared = shared.clone();
                        let spawned = thread::Builder::new().name("app-connection".into()).spawn({
                            let shared = shared.clone();
                            move || {
                                let _ = connection(stream, &shared);
                                shared.active.fetch_sub(1, Ordering::AcqRel);
                            }
                        });
                        if spawned.is_err() {
                            shared.active.fetch_sub(1, Ordering::AcqRel);
                        }
                    }
                    Err(error) if error.kind() == ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(50));
                    }
                    Err(_) => thread::sleep(Duration::from_millis(200)),
                }
            }
        })?;
    Ok(())
}

fn throttled(shared: &Shared) -> bool {
    let mut failures = shared.failures.lock().unwrap_or_else(|p| p.into_inner());
    while failures
        .front()
        .is_some_and(|at| at.elapsed() > FAILURE_WINDOW)
    {
        failures.pop_front();
    }
    failures.len() >= FAILURES
}

fn fail(shared: &Shared) {
    let mut failures = shared.failures.lock().unwrap_or_else(|p| p.into_inner());
    failures.push_back(Instant::now());
}

fn send(socket: &mut WebSocket<TcpStream>, value: &Value) -> Result<()> {
    socket.send(Message::text(value.to_string()))?;
    Ok(())
}

fn read_json(socket: &mut WebSocket<TcpStream>) -> Result<Option<Value>> {
    match socket.read() {
        Ok(Message::Text(text)) => Ok(Some(
            serde_json::from_str(text.as_str()).context("Invalid app message")?,
        )),
        Ok(Message::Close(_)) => bail!("closed"),
        Ok(_) => Ok(None),
        Err(tungstenite::Error::Io(error))
            if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
        {
            Ok(None)
        }
        Err(error) => Err(error.into()),
    }
}

// The callback signature is fixed by tungstenite.
#[allow(clippy::result_large_err)]
fn only_endpoint(request: &Request, response: Response) -> Result<Response, ErrorResponse> {
    if request.uri().path() == PATH {
        Ok(response)
    } else {
        let mut reject = ErrorResponse::new(Some("Not found".into()));
        *reject.status_mut() = tungstenite::http::StatusCode::NOT_FOUND;
        Err(reject)
    }
}

fn connection(stream: TcpStream, shared: &Shared) -> Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(HANDSHAKE))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    stream.set_nodelay(true)?;
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE_BYTES))
        .max_frame_size(Some(MAX_MESSAGE_BYTES));
    let mut socket = tungstenite::accept_hdr_with_config(stream, only_endpoint, Some(config))?;
    if throttled(shared) {
        thread::sleep(Duration::from_secs(1));
        let _ = send(
            &mut socket,
            &json!({"type":"error","code":"busy","message":"Too many failed attempts; try again shortly"}),
        );
        return Ok(());
    }
    let deadline = Instant::now() + HANDSHAKE;
    let hello = loop {
        ensure!(Instant::now() < deadline, "Handshake timed out");
        if let Some(value) = read_json(&mut socket)? {
            break value;
        }
    };
    let (device, epoch, cursor) = match hello["type"].as_str() {
        Some("pair") => {
            let code = hello["code"].as_str().unwrap_or_default();
            let name = hello["device_name"].as_str().unwrap_or("iPhone");
            match shared.store.redeem(code, name) {
                Ok((device, token)) => {
                    send(
                        &mut socket,
                        &json!({"type":"paired","device":device,"token":token}),
                    )?;
                    (device, String::new(), 0)
                }
                Err(error) => {
                    fail(shared);
                    let _ = send(
                        &mut socket,
                        &json!({"type":"error","code":"pairing","message":error.to_string()}),
                    );
                    return Ok(());
                }
            }
        }
        Some("hello") => {
            let token = hello["token"].as_str().unwrap_or_default();
            let device = shared
                .store
                .read()?
                .authenticate(token)
                .map(|device| device.id.clone());
            let Some(device) = device else {
                fail(shared);
                let _ = send(
                    &mut socket,
                    &json!({"type":"error","code":"unauthorized","message":"This device is not paired"}),
                );
                return Ok(());
            };
            (
                device,
                hello["epoch"].as_str().unwrap_or_default().to_owned(),
                hello["cursor"]
                    .as_str()
                    .and_then(|cursor| cursor.parse().ok())
                    .or_else(|| hello["cursor"].as_u64())
                    .unwrap_or(0),
            )
        }
        _ => {
            fail(shared);
            return Ok(());
        }
    };
    let _ = shared.store.update(|devices| {
        if let Some(record) = devices.devices.iter_mut().find(|d| d.id == device) {
            record.last_seen_ms = crate::app_devices::now_ms();
        }
        Ok(())
    });
    let id = CONNECTIONS.fetch_add(1, Ordering::Relaxed);
    let result = session(&mut socket, shared, id, &device, &epoch, cursor);
    shared.hub.lock().foreground.remove(&id);
    let _ = socket.close(None);
    let _ = socket.flush();
    result
}

fn session(
    socket: &mut WebSocket<TcpStream>,
    shared: &Shared,
    connection: u64,
    device: &str,
    epoch: &str,
    cursor: u64,
) -> Result<()> {
    socket.get_ref().set_read_timeout(Some(SLICE))?;
    let mut cursor = {
        let state = shared.hub.lock();
        match state.events_after(epoch, cursor) {
            Some(events) => {
                send(
                    socket,
                    &json!({"type":"welcome","epoch":state.epoch,"seq":state.seq,"device":device,
                            "personal_hub":shared.personal_hub}),
                )?;
                for event in events {
                    socket.send(Message::text(event.as_str()))?;
                }
            }
            None => {
                let mut snapshot = state.snapshot();
                snapshot["device"] = json!(device);
                snapshot["personal_hub"] = json!(shared.personal_hub);
                send(socket, &snapshot)?;
            }
        }
        state.seq
    };
    let mut epoch = shared.hub.lock().epoch.clone();
    let mut last_frame = Instant::now();
    let mut last_ping = Instant::now();
    let mut last_check = Instant::now();
    while !shared.stop.load(Ordering::Acquire) {
        match read_json(socket) {
            Ok(Some(value)) => {
                last_frame = Instant::now();
                let reply = handle(shared, connection, device, &value);
                if let Some(reply) = reply {
                    send(socket, &reply)?;
                }
            }
            Ok(None) => {}
            Err(error) => {
                if error.to_string() == "closed" {
                    return Ok(());
                }
                // Malformed JSON is reported; transport errors end the session.
                if error.downcast_ref::<serde_json::Error>().is_some()
                    || error.to_string() == "Invalid app message"
                {
                    send(
                        socket,
                        &json!({"type":"error","code":"invalid","message":"Invalid message"}),
                    )?;
                    continue;
                }
                return Err(error);
            }
        }
        if last_frame.elapsed() > IDLE {
            bail!("Idle app connection");
        }
        if last_ping.elapsed() > PING {
            socket.send(Message::Ping(Vec::new().into()))?;
            last_ping = Instant::now();
        }
        if last_check.elapsed() > REVALIDATE {
            last_check = Instant::now();
            if !shared
                .store
                .read()?
                .devices
                .iter()
                .any(|record| record.id == device)
            {
                let _ = send(
                    socket,
                    &json!({"type":"error","code":"unauthorized","message":"This device was revoked"}),
                );
                return Ok(());
            }
        }
        let (events, direct, resync) = {
            let mut state = shared.hub.lock();
            if state.epoch != epoch {
                epoch = state.epoch.clone();
            }
            let direct: Vec<Value> = {
                let mut mine = Vec::new();
                state.direct.retain(|item| {
                    if item.connection == connection {
                        mine.push(item.payload.clone());
                        false
                    } else {
                        true
                    }
                });
                mine
            };
            match state.events_after(&epoch, cursor) {
                Some(events) => {
                    cursor = state.seq;
                    (events, direct, None)
                }
                None => {
                    cursor = state.seq;
                    (Vec::new(), direct, Some(state.snapshot()))
                }
            }
        };
        if let Some(snapshot) = resync {
            send(socket, &snapshot)?;
        }
        for event in events {
            socket.send(Message::text(event.as_str()))?;
        }
        for payload in direct {
            send(socket, &payload)?;
        }
        socket.flush()?;
    }
    Ok(())
}

fn topic_arg(value: &Value) -> Result<Option<String>> {
    match &value["topic"] {
        Value::Null => Ok(None),
        Value::String(topic) => Ok(Some(topic.clone())),
        _ => bail!("Invalid topic"),
    }
}

fn handle(shared: &Shared, connection: u64, device: &str, value: &Value) -> Option<Value> {
    let kind = value["type"].as_str().unwrap_or_default();
    let result = (|| -> Result<Option<Value>> {
        match kind {
            "ping" => Ok(Some(json!({"type":"pong"}))),
            "send" => {
                let client_id = value["client_id"]
                    .as_str()
                    .filter(|id| !id.is_empty() && id.len() <= 64)
                    .context("Missing client message ID")?
                    .to_owned();
                let outcome = (|| -> Result<String> {
                    let mut attachments = Vec::new();
                    for attachment in value["attachments"].as_array().into_iter().flatten() {
                        let kind = match attachment["kind"].as_str() {
                            Some("photo") => AttachmentKind::Photo,
                            Some("voice") => AttachmentKind::Voice,
                            Some("document") => AttachmentKind::Document,
                            _ => bail!("Unsupported attachment"),
                        };
                        let mime = attachment["mime"]
                            .as_str()
                            .unwrap_or("application/octet-stream")
                            .to_owned();
                        let bytes = STANDARD
                            .decode(attachment["data"].as_str().unwrap_or_default())
                            .context("Invalid attachment encoding")?;
                        crate::app::validate_upload(kind, &mime, &bytes)?;
                        attachments.push(Attachment {
                            kind,
                            mime,
                            bytes,
                            file_name: attachment["file_name"]
                                .as_str()
                                .filter(|name| name.len() <= 255 && !name.contains(['/', '\0']))
                                .map(str::to_owned),
                            duration: attachment["duration"].as_u64().map(|d| d as u32),
                        });
                    }
                    shared.hub.submit(OwnerInput {
                        client_id: client_id.clone(),
                        topic: topic_arg(value)?,
                        text: value["text"]
                            .as_str()
                            .filter(|text| !text.trim().is_empty())
                            .map(str::to_owned),
                        reply_to: value["reply_to"].as_str().map(str::to_owned),
                        attachments,
                    })
                })();
                Ok(Some(match outcome {
                    Ok(id) => json!({"type":"sent","client_id":client_id,"id":id}),
                    Err(error) => {
                        json!({"type":"send_failed","client_id":client_id,"message":error.to_string()})
                    }
                }))
            }
            "press" => {
                let message = value["message"].as_str().context("Missing message")?;
                let data = value["data"].as_str().context("Missing choice")?;
                shared
                    .hub
                    .press(connection, topic_arg(value)?, message, data)?;
                Ok(None)
            }
            "read" => {
                let upto = value["upto"]
                    .as_str()
                    .and_then(|id| id.parse().ok())
                    .context("Invalid read marker")?;
                let topic = topic_arg(value)?;
                shared.hub.lock().mark_read(topic.as_deref(), upto)?;
                shared.hub.changed.notify_all();
                Ok(None)
            }
            "fetch" => {
                let id = value["blob"].as_str().context("Missing attachment")?;
                let state = shared.hub.lock();
                let blob = state
                    .blobs
                    .get(id)
                    .context("The attachment is no longer available")?;
                Ok(Some(json!({
                    "type":"blob","blob":id,"mime":blob.mime,"file_name":blob.file_name,
                    "duration":blob.duration,"owner":blob.owner,"topic":blob.topic,
                    "data":STANDARD.encode(blob.bytes.as_slice()),
                })))
            }
            "presence" => {
                let mut state = shared.hub.lock();
                if value["foreground"] == true {
                    state.foreground.insert(connection, topic_arg(value)?);
                } else {
                    state.foreground.remove(&connection);
                }
                Ok(None)
            }
            "push_token" => {
                let token = value["token"]
                    .as_str()
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                ensure!(
                    crate::app_devices::valid_push_token(&token),
                    "Invalid push token"
                );
                let sandbox = value["sandbox"].as_bool().unwrap_or(false);
                shared.store.update(|devices| {
                    // A token belongs to exactly one paired device.
                    for record in devices.devices.iter_mut() {
                        if record.push.as_ref().is_some_and(|push| push.token == token) {
                            record.push = None;
                        }
                    }
                    let record = devices
                        .devices
                        .iter_mut()
                        .find(|record| record.id == device)
                        .context("This device was revoked")?;
                    record.push = Some(crate::app_devices::PushToken {
                        token: token.clone(),
                        sandbox,
                    });
                    Ok(())
                })?;
                Ok(Some(json!({"type":"push_registered"})))
            }
            "tasks" => Ok(Some(tasks(shared))),
            _ => bail!("Unsupported request"),
        }
    })();
    match result {
        Ok(reply) => reply,
        Err(error) => Some(
            json!({"type":"error","code":"request","request":kind,"message":error.to_string()}),
        ),
    }
}

/// The read-only personal hub projection for the Master's task view.
fn tasks(shared: &Shared) -> Value {
    if !shared.personal_hub {
        return json!({"type":"tasks","available":false,"message":"The personal hub is not configured"});
    }
    let mut client = shared.tasks.lock().unwrap_or_else(|p| p.into_inner());
    let result = (|| -> Result<Value> {
        if client.as_ref().is_none_or(|client| client.closed()) {
            *client = Some(muxscope_protocol::Client::connect(
                &shared.control,
                "messaging",
            )?);
        }
        client
            .as_ref()
            .expect("connected")
            .call("hub_projection", json!({}))
    })();
    match result {
        Ok(projection) => {
            // The router's projection resolves dates in the hub's own time zone.
            let rendered = crate::router::personal_projection(Ok(projection));
            json!({"type":"tasks","available":true,"text":rendered.text,"bold":rendered.bold})
        }
        Err(_) => {
            *client = None;
            json!({"type":"tasks","available":false,"message":"Personal tasks are unavailable right now"})
        }
    }
}

#[cfg(test)]
mod tests;
