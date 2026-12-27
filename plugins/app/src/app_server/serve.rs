//! Accepting connections: the listener, throttling failed handshakes, media
//! links, and reading and writing a WebSocket's frames.
use super::*;
use crate::origin::{Asker, Sent};

pub(super) fn serve(listener: TcpListener, shared: Arc<Shared>) -> Result<()> {
    thread::Builder::new()
        .name("app-accept".into())
        .spawn(move || {
            let heartbeat = vendetta_protocol_rt::Heartbeat::new("App accept", ACCEPT_WATCH);
            while !shared.stop.load(Ordering::Acquire) {
                heartbeat.beat();
                match listener.accept() {
                    Ok((stream, _)) => {
                        if shared.active.fetch_add(1, Ordering::AcqRel)
                            >= MAX_CONNECTIONS + crate::app_media::CONNECTIONS
                        {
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

pub(super) fn throttled(shared: &Shared) -> bool {
    let mut failures = shared.failures.lock().unwrap_or_else(|p| p.into_inner());
    while failures
        .front()
        .is_some_and(|at| at.elapsed() > FAILURE_WINDOW)
    {
        failures.pop_front();
    }
    failures.len() >= FAILURES
}

pub(super) fn fail(shared: &Shared) {
    let mut failures = shared.failures.lock().unwrap_or_else(|p| p.into_inner());
    failures.push_back(Instant::now());
}

/// Whether a media URL's token still grants its copy: unexpired, and its
/// device still paired.
pub(super) fn media_granted(shared: &Shared, token: &str) -> bool {
    let Some(grant) = shared
        .media_urls
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(token, crate::app_devices::now_ms())
    else {
        return false;
    };
    shared.store.read().is_ok_and(|devices| {
        devices
            .devices
            .iter()
            .any(|record| record.id == grant.device)
    })
}

/// The file a media URL's token grants, while its device is paired.
pub(super) fn media_lookup(shared: &Shared, token: &str) -> crate::app_media::Found {
    use crate::app_media::Found;
    let now = crate::app_devices::now_ms();
    let Some(grant) = shared
        .media_urls
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(token, now)
    else {
        return Found::Missing;
    };
    let paired = shared.store.read().is_ok_and(|devices| {
        devices
            .devices
            .iter()
            .any(|record| record.id == grant.device)
    });
    if !paired {
        return Found::Missing;
    }
    match shared.hub.media().open_file(&grant.blob) {
        Some((file, meta)) => Found::File {
            file,
            meta,
            etag: grant.blob.clone(),
            expires_ms: grant.expires_ms,
        },
        None => Found::Gone,
    }
}

/// Frames at least this long go deflated.
pub(super) const DEFLATE_FROM: usize = 2048;

/// The most content keys a client lists as already held.
pub(super) const MAX_KNOWN: usize = 10_000;

pub(super) fn send(socket: &mut WebSocket<TcpStream>, value: &Value) -> Result<()> {
    send_text(socket, value.to_string())
}

/// A frame as JSON text, or, when it is long enough to gain, that text
/// deflated (RFC 1951) in a binary frame.
pub(super) fn send_text(socket: &mut WebSocket<TcpStream>, text: String) -> Result<()> {
    if text.len() >= DEFLATE_FROM {
        use flate2::{Compression, write::DeflateEncoder};
        use std::io::Write;
        let mut encoder =
            DeflateEncoder::new(Vec::with_capacity(text.len() / 4), Compression::default());
        encoder.write_all(text.as_bytes())?;
        socket.send(Message::binary(encoder.finish()?))?;
    } else {
        socket.send(Message::text(text))?;
    }
    Ok(())
}

/// How one connection's frames go: as [`send_text`] sends them, or, once
/// its hello asked for `deflate: "stream"`, each binary, continuing one raw
/// deflate stream to a sync flush, its last four bytes (`00 00 ff ff`) left
/// off. A frame like one before then costs a few bytes: a topic's ~750 B
/// change goes in ~60.
pub(super) struct Sender(Option<flate2::Compress>, pub(super) bool);

/// What a sync flush ends with.
const SYNC_TAIL: [u8; 4] = [0, 0, 0xff, 0xff];

impl Sender {
    pub(super) fn new(stream: bool) -> Self {
        Self(
            stream.then(|| flate2::Compress::new(flate2::Compression::default(), false)),
            true,
        )
    }

    pub(super) fn send(&mut self, socket: &mut WebSocket<TcpStream>, value: &Value) -> Result<()> {
        self.text(socket, value.to_string())
    }

    pub(super) fn text(&mut self, socket: &mut WebSocket<TcpStream>, text: String) -> Result<()> {
        // A connection that turned live edits off never reads them.
        let text = if self.1 {
            text
        } else {
            crate::app::without_edits(&text).unwrap_or(text)
        };
        match &mut self.0 {
            None => send_text(socket, text),
            Some(compress) => {
                socket.send(Message::binary(deflate_sync(compress, text.as_bytes())?))?;
                Ok(())
            }
        }
    }

    /// One event goes as it is; several go as one `events` frame up to `seq`.
    /// `copies` are [`crate::app::State::copies`] of `events`, taken with them.
    pub(super) fn events(
        &mut self,
        socket: &mut WebSocket<TcpStream>,
        events: &[Arc<String>],
        seq: u64,
        copies: &std::collections::HashMap<String, Option<Value>>,
    ) -> Result<()> {
        match events {
            [] => Ok(()),
            [event] => self.text(socket, event.as_str().to_owned()),
            _ => self.text(socket, crate::app::batch(events, seq, copies).to_string()),
        }
    }
}

/// `input` deflated into `compress`'s stream up to a sync flush, the flush's
/// tail left off.
pub(super) fn deflate_sync(compress: &mut flate2::Compress, input: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() / 2 + 64);
    let start = compress.total_in();
    loop {
        if out.len() == out.capacity() {
            out.reserve(out.capacity());
        }
        let read = (compress.total_in() - start) as usize;
        compress.compress_vec(&input[read..], &mut out, flate2::FlushCompress::Sync)?;
        let read = (compress.total_in() - start) as usize;
        // Done once all is read and the flush fit: room was left over.
        if read == input.len() && out.len() < out.capacity() {
            break;
        }
    }
    if out.ends_with(&SYNC_TAIL) {
        out.truncate(out.len() - SYNC_TAIL.len());
    }
    Ok(out)
}

/// What one bounded read brought: a message, a sign the peer is there (a pong
/// to the server's ping, or any other frame), or nothing yet.
pub(super) enum Incoming {
    Json(Value),
    Alive,
    Nothing,
}

pub(super) fn read_incoming(socket: &mut WebSocket<TcpStream>) -> Result<Incoming> {
    match socket.read() {
        Ok(Message::Text(text)) => Ok(Incoming::Json(
            serde_json::from_str(text.as_str()).context("Invalid app message")?,
        )),
        Ok(Message::Close(_)) => bail!("closed"),
        Ok(_) => Ok(Incoming::Alive),
        Err(tungstenite::Error::Io(error))
            if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
        {
            Ok(Incoming::Nothing)
        }
        Err(error) => Err(error.into()),
    }
}

pub(super) fn read_json(socket: &mut WebSocket<TcpStream>) -> Result<Option<Value>> {
    Ok(match read_incoming(socket)? {
        Incoming::Json(value) => Some(value),
        Incoming::Alive | Incoming::Nothing => None,
    })
}

/// How many refused addresses are remembered; more in one minute go unsaid.
pub(super) const REFUSED_SAID: usize = 32;

/// Whether `origin`'s refusal is to be logged: once a minute for each address,
/// so one that keeps trying hides no other.
pub(super) fn first_said(
    said: &mut std::collections::HashMap<String, Instant>,
    origin: &str,
    now: Instant,
) -> bool {
    said.retain(|_, at| now.duration_since(*at) <= FAILURE_WINDOW);
    let first = said.len() < REFUSED_SAID && !said.contains_key(origin);
    if first {
        said.insert(origin.to_owned(), now);
    }
    first
}

/// The page a request comes from, judged by every address allowed now.
fn page(shared: &Shared, sent: &Sent) -> Asker {
    let judged = match shared.pages.judge(sent) {
        Asker::Refused => shared.hub.lock().coordinator_page.judge(sent),
        judged => judged,
    };
    if judged == Asker::Refused {
        let origin = sent.origin.first().copied().unwrap_or_default();
        let origin = String::from_utf8_lossy(&origin[..origin.len().min(200)]);
        let mut said = shared
            .refused_said
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if first_said(&mut said, &origin, Instant::now()) {
            eprintln!("app refused a web page of another address: {origin:?}");
        }
    }
    judged
}

/// Refuses, before the WebSocket opens, a page that may not use this
/// endpoint, and any path but its own. A refused page counts as no failed
/// attempt: a website could otherwise lock the owner's devices out.
// The callback signature is fixed by tungstenite.
#[allow(clippy::result_large_err)]
fn upgrade(
    shared: &Shared,
    request: &Request,
    response: Response,
) -> Result<Response, ErrorResponse> {
    let all = |name: &str| -> Vec<&[u8]> {
        let values = request.headers().get_all(name).iter();
        values.map(|value| value.as_bytes()).collect()
    };
    let sent = Sent {
        origin: all("origin"),
        host: all("host"),
        proto: all("x-forwarded-proto"),
    };
    let refuse = |status, text: &str| {
        let mut reject = ErrorResponse::new(Some(text.into()));
        *reject.status_mut() = status;
        Err(reject)
    };
    if page(shared, &sent) == Asker::Refused {
        refuse(tungstenite::http::StatusCode::FORBIDDEN, "Forbidden")
    } else if request.uri().path() != PATH {
        refuse(tungstenite::http::StatusCode::NOT_FOUND, "Not found")
    } else {
        Ok(response)
    }
}

/// Holds one of a bounded number of slots while alive.
pub(super) struct Slot<'a>(&'a AtomicUsize);

impl<'a> Slot<'a> {
    fn take(counter: &'a AtomicUsize, limit: usize) -> Option<Self> {
        if counter.fetch_add(1, Ordering::AcqRel) >= limit {
            counter.fetch_sub(1, Ordering::AcqRel);
            return None;
        }
        Some(Self(counter))
    }
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

pub(super) fn connection(stream: TcpStream, shared: &Arc<Shared>) -> Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(HANDSHAKE))?;
    stream.set_write_timeout(Some(Duration::from_secs(10)))?;
    stream.set_nodelay(true)?;
    // Players open several media streams; they never take the app's slots.
    if crate::app_media::is_media(&stream)? {
        let Some(_slot) = Slot::take(&shared.media_active, crate::app_media::CONNECTIONS) else {
            return crate::app_media::busy(stream);
        };
        let served = crate::app_media::serve(
            stream,
            |token| media_lookup(shared, token),
            |token| media_granted(shared, token),
            |sent| page(shared, sent),
        );
        // A player cancelling a request closes its connection: only the rest is news.
        if let Err(error) = &served
            && !crate::app_media::reader_left(error)
        {
            eprintln!("app media response ended early: {error:#}");
        }
        return served;
    }
    let Some(_slot) = Slot::take(&shared.app_active, MAX_CONNECTIONS) else {
        return Ok(());
    };
    // A plain page request gets the web client's files; it still holds one of the
    // connection slots, and both its head and its response are time-bounded.
    if let Some(head) = crate::app_web::page_request(&stream)? {
        let Some(root) = &shared.web else {
            return crate::app_web::none_installed(stream, head);
        };
        let policy = crate::app_web::page_policy(&shared.hub.lock().workers);
        return crate::app_web::serve(stream, root, head, &policy);
    }
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE_BYTES))
        .max_frame_size(Some(MAX_MESSAGE_BYTES));
    let judging = shared.clone();
    // The callback signature is fixed by tungstenite.
    #[allow(clippy::result_large_err)]
    let mut socket = tungstenite::accept_hdr_with_config(
        stream,
        move |request: &Request, response: Response| upgrade(&judging, request, response),
        Some(config),
    )?;
    if throttled(shared) {
        thread::sleep(Duration::from_secs(1));
        let _ = send(
            &mut socket,
            &refusal(
                wire::ErrorCode::Busy,
                "Too many failed attempts; try again shortly",
            ),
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
    let opening = match hello["type"].as_str() {
        Some("pair") => serde_json::from_value(hello.clone())
            .ok()
            .map(Opening::Pair),
        Some("hello") => serde_json::from_value(hello.clone())
            .ok()
            .map(Opening::Hello),
        _ => None,
    };
    let (device, epoch, cursor, known, stream, diffs) = match opening {
        Some(Opening::Pair(pair)) => {
            let code = pair.code.as_deref().unwrap_or_default();
            let name = pair.device_name.as_deref().unwrap_or("iPhone");
            match shared.store.redeem(code, name) {
                Ok((device, token)) => {
                    send(
                        &mut socket,
                        &wire::tagged(
                            "paired",
                            &wire::Paired {
                                device: device.clone(),
                                token,
                            },
                        ),
                    )?;
                    (device, String::new(), 0, Vec::new(), false, true)
                }
                Err(error) => {
                    fail(shared);
                    let _ = send(
                        &mut socket,
                        &refusal(wire::ErrorCode::Pairing, &error.to_string()),
                    );
                    return Ok(());
                }
            }
        }
        Some(Opening::Hello(hello)) => {
            let token = hello.token.as_deref().unwrap_or_default();
            let device = shared
                .store
                .read()?
                .authenticate(token)
                .map(|device| device.id.clone());
            let Some(device) = device else {
                fail(shared);
                let _ = send(
                    &mut socket,
                    &refusal(wire::ErrorCode::Unauthorized, "This device is not paired"),
                );
                return Ok(());
            };
            (
                device,
                hello.epoch.unwrap_or_default(),
                hello.cursor.as_ref().map_or(0, wire::Cursor::seq),
                hello.known.unwrap_or_default(),
                hello.deflate.as_deref() == Some("stream"),
                hello.live_diffs != Some(false),
            )
        }
        None => {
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
    let handshake = Handshake {
        epoch,
        cursor,
        known: crate::app::Known::new(
            known
                .into_iter()
                .take(MAX_KNOWN)
                .filter(|key| key.len() <= 128),
            crate::app_devices::now_ms(),
        ),
        stream,
    };
    {
        let mut state = shared.hub.lock();
        state.open.insert(id);
        state.devices.insert(id, device.clone());
        state.set_live_diffs(id, diffs);
    }
    // What the owner's journal shows of the link: never content or errors' text.
    let short: String = device.chars().take(8).collect();
    let opened = Instant::now();
    eprintln!("app connection {id} of device {short} opened");
    let result = session(&mut socket, shared, id, &device, &handshake);
    eprintln!(
        "app connection {id} of device {short} ended after {}s: {}",
        opened.elapsed().as_secs(),
        ending(&result)
    );
    {
        let mut state = shared.hub.lock();
        state.foreground.remove(&id);
        state.command.remove(&id);
        state.no_diffs.remove(&id);
        state.devices.remove(&id);
        state.open.remove(&id);
        state.direct.retain(|item| item.connection != id);
    }
    ui::forget(shared, id);
    voice_closed(shared, id);
    page_state::forget(shared, id);
    log::forget(shared, id);
    shared
        .calls
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .close(id);
    let _ = socket.close(None);
    let _ = socket.flush();
    result
}

/// A connection's first frame.
enum Opening {
    Pair(wire::Pair),
    Hello(wire::Hello),
}

/// An `error` frame without a request.
pub(super) fn refusal(code: wire::ErrorCode, message: &str) -> Value {
    wire::tagged(
        "error",
        &wire::ErrorFrame {
            code,
            request: None,
            id: None,
            reason: None,
            message: message.to_owned(),
        },
    )
}

/// Why a session ended, as one of a few fixed phrases.
pub(super) fn ending(result: &Result<()>) -> &'static str {
    let Err(error) = result else {
        return "closed";
    };
    if error.to_string() == "Idle app connection" {
        return "no frame from the app, not even a pong, for the idle limit";
    }
    match error.downcast_ref::<tungstenite::Error>() {
        Some(tungstenite::Error::Io(io))
            if matches!(io.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
        {
            "a write timed out"
        }
        Some(tungstenite::Error::Io(_)) => "the connection failed",
        Some(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => "closed",
        // What iOS does to a suspended app's socket: the TCP connection ends
        // without a close frame.
        Some(tungstenite::Error::Protocol(
            tungstenite::error::ProtocolError::ResetWithoutClosingHandshake,
        )) => "the app left without closing",
        Some(tungstenite::Error::Protocol(_)) => "a protocol error",
        _ => "an error",
    }
}
