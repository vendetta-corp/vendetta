//! One target's connection: HTTP/1.1 requests from its Claude, checked
//! against the allow list, given the admin's token, and relayed to the
//! upstream, the response streamed back as it arrives. Claude sends no
//! credential of its own on the socket; any it sends is dropped.

use crate::token::Login;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpStream, ToSocketAddrs},
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

/// The largest request body.
pub const MAX_BODY: u64 = 64 * 1024 * 1024;
const MAX_HEAD: usize = 64 * 1024;
const MAX_HEADERS: usize = 128;
/// A response idle this long ends.
const IDLE: Duration = Duration::from_secs(600);
/// A client between requests, idle this long, is closed: an idle connection
/// holds a slot of its uid's.
pub const HEAD_IDLE: Duration = Duration::from_secs(30);
/// From its first byte, a request head must be whole within this.
pub const HEAD_DEADLINE: Duration = Duration::from_secs(10);
/// Each wait for a request head's bytes, so its deadlines are checked.
pub(crate) const HEAD_READ: Duration = Duration::from_millis(500);
/// Each wait for a request body's bytes.
pub(crate) const BODY_READ: Duration = Duration::from_secs(60);
const CONNECT: Duration = Duration::from_secs(30);
pub const OAUTH_BETA: &str = "oauth-2025-04-20";
/// Usage is read from SSE lines and JSON bodies up to this size.
const MAX_TAP: usize = 1024 * 1024;

/// What the proxy forwards: method and path, the query aside.
pub const ALLOWED: [(&str, &str); 4] = [
    ("POST", "/v1/messages"),
    ("POST", "/v1/messages/count_tokens"),
    ("GET", "/api/claude_code/policy_limits"),
    ("GET", "/v1/models"),
];

/// Headers never forwarded: the client's credentials, the host, and
/// hop-by-hop headers. `x-forwarded-*` go too. `accept-encoding` is set to
/// identity, so the usage of each response can be read as it passes. The
/// client's framing headers go too: the proxy states its own.
const DROPPED: [&str; 15] = [
    "accept-encoding",
    "content-length",
    "transfer-encoding",
    "authorization",
    "x-api-key",
    "proxy-authorization",
    "cookie",
    "host",
    "forwarded",
    "connection",
    "keep-alive",
    "proxy-connection",
    "te",
    "upgrade",
    "expect",
];

pub enum Route {
    Forward,
    Hello,
    Refused,
}

pub fn route(method: &str, target: &str) -> Route {
    let path = target.split('?').next().unwrap_or_default();
    if method == "HEAD" && path == "/api/hello" {
        return Route::Hello;
    }
    if ALLOWED.contains(&(method, path)) {
        Route::Forward
    } else {
        Route::Refused
    }
}

/// The request's headers as forwarded: the dropped ones gone, the beta
/// carrying OAuth, then the upstream's host and the admin's token.
fn rewrite(
    headers: &[(String, Vec<u8>)],
    framing: Framing,
    host: &str,
    token: &str,
) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::with_capacity(headers.len() + 3);
    let mut beta = false;
    for (name, value) in headers {
        let lower = name.to_ascii_lowercase();
        if DROPPED.contains(&lower.as_str()) || lower.starts_with("x-forwarded-") {
            continue;
        }
        if lower == "anthropic-beta" {
            beta = true;
            let text = String::from_utf8_lossy(value);
            let mut parts: Vec<&str> = text
                .split(',')
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .collect();
            if !parts.contains(&OAUTH_BETA) {
                parts.push(OAUTH_BETA);
            }
            out.push((name.clone(), parts.join(",").into_bytes()));
            continue;
        }
        out.push((name.clone(), value.clone()));
    }
    if !beta {
        out.push(("anthropic-beta".into(), OAUTH_BETA.as_bytes().to_vec()));
    }
    match framing {
        Framing::Length(length) => {
            out.push(("Content-Length".into(), length.to_string().into_bytes()))
        }
        Framing::Chunked => out.push(("Transfer-Encoding".into(), b"chunked".to_vec())),
        Framing::None | Framing::Close => {}
    }
    out.push(("Accept-Encoding".into(), b"identity".to_vec()));
    out.push(("Host".into(), host.as_bytes().to_vec()));
    out.push((
        "Authorization".into(),
        format!("Bearer {token}").into_bytes(),
    ));
    out.push(("Connection".into(), b"close".to_vec()));
    out
}

/// Where requests go: `https://host[:port]`, or plain `http://` to loopback
/// for tests.
#[derive(Clone)]
pub struct Upstream {
    pub host: String,
    pub port: u16,
    pub tls: Option<Arc<rustls::ClientConfig>>,
}

impl Upstream {
    pub fn parse(url: &str) -> Result<Self> {
        let (tls, rest) = if let Some(rest) = url.strip_prefix("https://") {
            (true, rest)
        } else if let Some(rest) = url.strip_prefix("http://") {
            (false, rest)
        } else {
            bail!("plugins.claude-proxy.upstream must be an https:// URL");
        };
        let authority = rest.trim_end_matches('/');
        ensure!(
            !authority.is_empty() && !authority.contains('/') && !authority.contains('@'),
            "plugins.claude-proxy.upstream is a scheme and host, such as https://api.anthropic.com"
        );
        let (host, port) = match authority.rsplit_once(':') {
            Some((host, port)) if !host.ends_with(']') || authority.starts_with('[') => {
                (host.to_owned(), port.parse().context("upstream port")?)
            }
            _ => (authority.to_owned(), if tls { 443 } else { 80 }),
        };
        let host = host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_owned();
        if !tls {
            let loopback = host == "localhost"
                || host
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|address| address.is_loopback());
            ensure!(
                loopback,
                "plugins.claude-proxy.upstream may use http:// only to a loopback address"
            );
        }
        let tls = tls.then(|| {
            let mut roots = rustls::RootCertStore::empty();
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            let config = rustls::ClientConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .expect("ring supports the default versions")
            .with_root_certificates(roots)
            .with_no_client_auth();
            Arc::new(config)
        });
        Ok(Self { host, port, tls })
    }

    /// The `Host` header's value.
    pub fn authority(&self) -> String {
        let default = if self.tls.is_some() { 443 } else { 80 };
        if self.port == default {
            self.host.clone()
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    pub(crate) fn connect(&self) -> Result<Box<dyn Stream>> {
        let address = (self.host.as_str(), self.port)
            .to_socket_addrs()?
            .next()
            .context("The upstream has no address")?;
        let tcp = TcpStream::connect_timeout(&address, CONNECT)?;
        tcp.set_read_timeout(Some(IDLE))?;
        tcp.set_write_timeout(Some(Duration::from_secs(60)))?;
        tcp.set_nodelay(true)?;
        match &self.tls {
            None => Ok(Box::new(tcp)),
            Some(config) => {
                let name = rustls::pki_types::ServerName::try_from(self.host.clone())?;
                let connection = rustls::ClientConnection::new(config.clone(), name)?;
                Ok(Box::new(rustls::StreamOwned::new(connection, tcp)))
            }
        }
    }
}

pub(crate) trait Stream: Read + Write + Send {}
impl<T: Read + Write + Send> Stream for T {}

/// Counters for one target, shared by its connections.
#[derive(Default)]
pub struct Stats {
    pub requests: std::sync::atomic::AtomicU64,
    pub input_tokens: std::sync::atomic::AtomicU64,
    pub output_tokens: std::sync::atomic::AtomicU64,
    pub last_used_ms: std::sync::atomic::AtomicU64,
}

pub struct Connection {
    pub id: String,
    /// How long a connection may wait for its next request: [`HEAD_IDLE`].
    pub head_idle: Duration,
    /// How long a started request head may take: [`HEAD_DEADLINE`].
    pub head_deadline: Duration,
    pub upstream: Upstream,
    pub login: Arc<Login>,
    pub stats: Arc<Stats>,
}

pub(crate) struct Request {
    pub method: String,
    pub target: String,
    pub headers: Vec<(String, Vec<u8>)>,
}

/// Reads one request head; `Ok(None)` at a clean end between requests, or
/// when no request starts within `idle`. Once one starts, its whole head must
/// come within [`HEAD_DEADLINE`]: a connection that trickles a head never
/// holds its slot for long. The stream's read timeout must be at most
/// [`HEAD_READ`], so each wait ends in time to check.
pub(crate) fn read_head(
    reader: &mut impl BufRead,
    idle: Duration,
    deadline: Duration,
) -> Result<Option<Request>> {
    let waiting = Instant::now();
    let mut started: Option<Instant> = None;
    let mut head = Vec::new();
    loop {
        match started {
            None if waiting.elapsed() >= idle => return Ok(None),
            Some(at) => ensure!(at.elapsed() < deadline, "The request head came too slowly"),
            None => {}
        }
        let available = match reader.fill_buf() {
            Ok(bytes) => bytes,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                continue;
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        };
        if available.is_empty() {
            ensure!(head.is_empty(), "The request ended inside its head");
            return Ok(None);
        }
        started.get_or_insert_with(Instant::now);
        let (take, line_end) = match available.iter().position(|&byte| byte == b'\n') {
            Some(at) => (at + 1, true),
            None => (available.len(), false),
        };
        let line_start = head
            .iter()
            .rposition(|&byte| byte == b'\n')
            .map_or(0, |at| at + 1);
        head.extend_from_slice(&available[..take]);
        reader.consume(take);
        ensure!(head.len() <= MAX_HEAD, "The request head is too large");
        if !line_end {
            continue;
        }
        let line = &head[line_start..];
        if line == b"\r\n" || line == b"\n" {
            if line_start == 0 {
                // A stray line between requests.
                head.clear();
                started = None;
                continue;
            }
            break;
        }
    }
    let mut headers = [httparse::EMPTY_HEADER; MAX_HEADERS];
    let mut parsed = httparse::Request::new(&mut headers);
    ensure!(
        parsed.parse(&head)?.is_complete(),
        "Incomplete request head"
    );
    ensure!(parsed.version == Some(1), "Only HTTP/1.1");
    Ok(Some(Request {
        method: parsed.method.unwrap_or_default().to_owned(),
        target: parsed.path.unwrap_or_default().to_owned(),
        headers: parsed
            .headers
            .iter()
            .map(|header| (header.name.to_owned(), header.value.to_vec()))
            .collect(),
    }))
}

pub(crate) fn header<'a>(headers: &'a [(String, Vec<u8>)], name: &str) -> Option<&'a [u8]> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_slice())
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Framing {
    None,
    Length(u64),
    Chunked,
    Close,
}

/// A request's body framing, refused when it could be read two ways: both
/// `Transfer-Encoding` and `Content-Length`, either twice, a coding other than
/// `chunked`, or a length that is not plain digits.
pub(crate) fn request_framing(headers: &[(String, Vec<u8>)]) -> Result<Framing> {
    let named = |name: &str| {
        headers
            .iter()
            .filter(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_slice())
            .collect::<Vec<_>>()
    };
    let (codings, lengths) = (named("transfer-encoding"), named("content-length"));
    ensure!(
        codings.is_empty() || lengths.is_empty(),
        "AMBIGUOUS: both Transfer-Encoding and Content-Length"
    );
    ensure!(codings.len() <= 1, "AMBIGUOUS: Transfer-Encoding twice");
    ensure!(lengths.len() <= 1, "AMBIGUOUS: Content-Length twice");
    if let Some(coding) = codings.first() {
        ensure!(
            coding.trim_ascii().eq_ignore_ascii_case(b"chunked"),
            "AMBIGUOUS: a transfer coding other than chunked"
        );
        return Ok(Framing::Chunked);
    }
    if let Some(length) = lengths.first() {
        let text = std::str::from_utf8(length.trim_ascii()).unwrap_or("");
        ensure!(
            !text.is_empty() && text.len() <= 19 && text.bytes().all(|byte| byte.is_ascii_digit()),
            "AMBIGUOUS: a Content-Length that is not a number"
        );
        return Ok(Framing::Length(text.parse()?));
    }
    Ok(Framing::None)
}

pub(crate) fn framing(headers: &[(String, Vec<u8>)], request: bool) -> Result<Framing> {
    if let Some(encoding) = header(headers, "transfer-encoding") {
        ensure!(
            String::from_utf8_lossy(encoding)
                .trim()
                .eq_ignore_ascii_case("chunked"),
            "Only chunked transfer encoding"
        );
        return Ok(Framing::Chunked);
    }
    if let Some(length) = header(headers, "content-length") {
        let length: u64 = std::str::from_utf8(length)?.trim().parse()?;
        return Ok(Framing::Length(length));
    }
    Ok(if request {
        Framing::None
    } else {
        Framing::Close
    })
}

/// Copies one framed body, raw, from `source` to `sink`, flushing after each
/// read so a stream reaches the client as it arrives. Decoded bytes go to
/// `tap`. Returns the decoded size.
pub(crate) fn relay(
    framing: Framing,
    source: &mut impl BufRead,
    sink: &mut impl Write,
    limit: Option<u64>,
    tap: &mut dyn FnMut(&[u8]),
) -> Result<u64> {
    let mut buffer = vec![0u8; 16 * 1024];
    match framing {
        Framing::None => Ok(0),
        Framing::Length(length) => {
            if let Some(limit) = limit {
                ensure!(length <= limit, "TOO_LARGE");
            }
            copy(&mut buffer, source, sink, length, tap)
        }
        Framing::Chunked => {
            let mut total = 0u64;
            loop {
                let mut line = Vec::new();
                source.by_ref().take(4096).read_until(b'\n', &mut line)?;
                ensure!(line.ends_with(b"\n"), "Bad chunk size line");
                sink.write_all(&line)?;
                let size_text = std::str::from_utf8(&line)?.trim();
                let size =
                    u64::from_str_radix(size_text.split(';').next().unwrap_or("").trim(), 16)?;
                if size == 0 {
                    // Trailers, then the empty line.
                    loop {
                        let mut trailer = Vec::new();
                        source.by_ref().take(8192).read_until(b'\n', &mut trailer)?;
                        ensure!(trailer.ends_with(b"\n"), "Bad trailer");
                        sink.write_all(&trailer)?;
                        if trailer == b"\r\n" || trailer == b"\n" {
                            break;
                        }
                    }
                    sink.flush()?;
                    return Ok(total);
                }
                total += size;
                if let Some(limit) = limit {
                    ensure!(total <= limit, "TOO_LARGE");
                }
                copy(&mut buffer, source, sink, size, tap)?;
                let mut end = [0u8; 2];
                source.read_exact(&mut end)?;
                ensure!(&end == b"\r\n", "Bad chunk end");
                sink.write_all(&end)?;
                sink.flush()?;
            }
        }
        Framing::Close => {
            let mut total = 0;
            loop {
                let read = source.read(&mut buffer)?;
                if read == 0 {
                    return Ok(total);
                }
                sink.write_all(&buffer[..read])?;
                sink.flush()?;
                tap(&buffer[..read]);
                total += read as u64;
            }
        }
    }
}

fn copy(
    buffer: &mut [u8],
    source: &mut impl BufRead,
    sink: &mut impl Write,
    mut left: u64,
    tap: &mut dyn FnMut(&[u8]),
) -> Result<u64> {
    let mut total = 0;
    while left > 0 {
        let want = buffer.len().min(left as usize);
        let read = source.read(&mut buffer[..want])?;
        ensure!(read > 0, "The body ended early");
        sink.write_all(&buffer[..read])?;
        sink.flush()?;
        tap(&buffer[..read]);
        left -= read as u64;
        total += read as u64;
    }
    Ok(total)
}

/// Reads usage from a response as it passes: SSE `message_start` and
/// `message_delta`, or a whole JSON body.
#[derive(Default)]
pub struct Usage {
    line: Vec<u8>,
    body: Vec<u8>,
    sse: bool,
    overflow: bool,
    pub input: u64,
    pub output: u64,
}

impl Usage {
    pub fn new(sse: bool) -> Self {
        Self {
            sse,
            ..Self::default()
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        if !self.sse {
            if self.body.len() + bytes.len() <= MAX_TAP {
                self.body.extend_from_slice(bytes);
            } else {
                self.overflow = true;
            }
            return;
        }
        for &byte in bytes {
            if byte == b'\n' {
                let line = std::mem::take(&mut self.line);
                if !self.overflow {
                    self.line_done(&line);
                }
                self.overflow = false;
            } else if self.line.len() < MAX_TAP {
                self.line.push(byte);
            } else {
                self.overflow = true;
            }
        }
    }

    fn line_done(&mut self, line: &[u8]) {
        let Some(data) = line.strip_prefix(b"data:") else {
            return;
        };
        let Ok(value) = serde_json::from_slice::<Value>(data.trim_ascii()) else {
            return;
        };
        match value["type"].as_str() {
            Some("message_start") => self.take(&value["message"]["usage"]),
            Some("message_delta") => self.take(&value["usage"]),
            _ => {}
        }
    }

    fn take(&mut self, usage: &Value) {
        if let Some(input) = usage["input_tokens"].as_u64() {
            self.input = input;
        }
        if let Some(output) = usage["output_tokens"].as_u64() {
            self.output = output;
        }
    }

    pub fn finish(&mut self) {
        if !self.sse
            && !self.overflow
            && let Ok(value) = serde_json::from_slice::<Value>(&self.body)
        {
            self.take(&value["usage"]);
        }
    }
}

fn respond(
    client: &mut impl Write,
    status: u16,
    reason: &str,
    kind: &str,
    message: &str,
) -> Result<()> {
    let body = json!({"type": "error", "error": {"type": kind, "message": message}}).to_string();
    write!(
        client,
        "HTTP/1.1 {status} {reason}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
        body.len()
    )?;
    client.flush()?;
    Ok(())
}

pub const LOGIN_UNAVAILABLE: &str = "Muxscope: the owner's Claude login is unavailable; run /login in Claude on the admin's account";

/// Serves one connection's requests until it ends.
pub fn serve(client: std::os::unix::net::UnixStream, context: &Connection) -> Result<()> {
    client.set_write_timeout(Some(Duration::from_secs(60)))?;
    let mut reader = BufReader::with_capacity(64 * 1024, client);
    loop {
        reader.get_ref().set_read_timeout(Some(HEAD_READ))?;
        let Some(request) = read_head(&mut reader, context.head_idle, context.head_deadline)?
        else {
            return Ok(());
        };
        reader.get_ref().set_read_timeout(Some(BODY_READ))?;
        let started = Instant::now();
        let request_framing = match request_framing(&request.headers) {
            Ok(framing) => framing,
            Err(error) => {
                // Its body cannot be told apart from what follows: answer, and
                // close the connection.
                eprintln!("muxscope-claude-proxy: {} refused: {error:#}", context.id);
                respond(
                    reader.get_mut(),
                    400,
                    "Bad Request",
                    "invalid_request_error",
                    "Muxscope's Claude proxy takes one Content-Length or chunked transfer encoding",
                )?;
                return Ok(());
            }
        };
        let path = request
            .target
            .split('?')
            .next()
            .unwrap_or_default()
            .to_owned();
        let log = |status: u16, bytes: u64| {
            eprintln!(
                "muxscope-claude-proxy: {} {} {} {status} {bytes}B {}ms",
                context.id,
                request.method,
                path,
                started.elapsed().as_millis()
            );
        };
        match route(&request.method, &request.target) {
            Route::Hello => {
                discard(request_framing, &mut reader)?;
                let client = reader.get_mut();
                client.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n")?;
                client.flush()?;
                continue;
            }
            Route::Refused => {
                discard(request_framing, &mut reader)?;
                respond(
                    reader.get_mut(),
                    403,
                    "Forbidden",
                    "permission_error",
                    "Muxscope's Claude proxy does not forward this path",
                )?;
                log(403, 0);
                continue;
            }
            Route::Forward => {}
        }
        if let Framing::Length(length) = request_framing
            && length > MAX_BODY
        {
            respond(
                reader.get_mut(),
                413,
                "Payload Too Large",
                "request_too_large",
                "The request is too large",
            )?;
            log(413, 0);
            return Ok(());
        }
        let Some(token) = context.login.for_request() else {
            discard(request_framing, &mut reader)?;
            respond(
                reader.get_mut(),
                401,
                "Unauthorized",
                "authentication_error",
                LOGIN_UNAVAILABLE,
            )?;
            log(401, 0);
            continue;
        };
        let upstream = match context.upstream.connect() {
            Ok(upstream) => upstream,
            Err(error) => {
                eprintln!("muxscope-claude-proxy: {} upstream: {error:#}", context.id);
                discard(request_framing, &mut reader)?;
                respond(
                    reader.get_mut(),
                    502,
                    "Bad Gateway",
                    "api_error",
                    "Muxscope's Claude proxy could not reach the API",
                )?;
                log(502, 0);
                continue;
            }
        };
        context.stats.requests.fetch_add(1, Ordering::Relaxed);
        context
            .stats
            .last_used_ms
            .store(crate::token::now_ms(), Ordering::Relaxed);
        let mut upstream = BufReader::with_capacity(64 * 1024, upstream);
        let headers = rewrite(
            &request.headers,
            request_framing,
            &context.upstream.authority(),
            &token.access,
        );
        drop(token);
        let mut head = format!("{} {} HTTP/1.1\r\n", request.method, request.target).into_bytes();
        for (name, value) in &headers {
            head.extend_from_slice(name.as_bytes());
            head.extend_from_slice(b": ");
            head.extend_from_slice(value);
            head.extend_from_slice(b"\r\n");
        }
        head.extend_from_slice(b"\r\n");
        upstream.get_mut().write_all(&head)?;
        drop(head);
        drop(headers);
        match relay(
            request_framing,
            &mut reader,
            upstream.get_mut(),
            Some(MAX_BODY),
            &mut |_| {},
        ) {
            Ok(_) => {}
            Err(error) if error.to_string() == "TOO_LARGE" => {
                respond(
                    reader.get_mut(),
                    413,
                    "Payload Too Large",
                    "request_too_large",
                    "The request is too large",
                )?;
                log(413, 0);
                return Ok(());
            }
            Err(error) => return Err(error),
        }
        upstream.get_mut().flush()?;
        let (status, reason, response_headers) = read_response_head(&mut upstream)?;
        let no_body = request.method == "HEAD"
            || status == 204
            || status == 304
            || (100..200).contains(&status);
        let response_framing = if no_body {
            Framing::None
        } else {
            framing(&response_headers, false)?
        };
        let mut out = format!("HTTP/1.1 {status} {reason}\r\n").into_bytes();
        for (name, value) in &response_headers {
            let lower = name.to_ascii_lowercase();
            if matches!(lower.as_str(), "connection" | "keep-alive") {
                continue;
            }
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(b": ");
            out.extend_from_slice(value);
            out.extend_from_slice(b"\r\n");
        }
        if response_framing == Framing::Close {
            out.extend_from_slice(b"connection: close\r\n");
        }
        out.extend_from_slice(b"\r\n");
        let client = reader.get_mut();
        client.write_all(&out)?;
        client.flush()?;
        let identity = header(&response_headers, "content-encoding")
            .is_none_or(|encoding| encoding.eq_ignore_ascii_case(b"identity"));
        let sse = header(&response_headers, "content-type")
            .is_some_and(|kind| String::from_utf8_lossy(kind).starts_with("text/event-stream"));
        let mut usage = Usage::new(sse);
        let bytes = relay(
            response_framing,
            &mut upstream,
            client,
            None,
            &mut |bytes| {
                if identity {
                    usage.feed(bytes)
                }
            },
        )?;
        usage.finish();
        context
            .stats
            .input_tokens
            .fetch_add(usage.input, Ordering::Relaxed);
        context
            .stats
            .output_tokens
            .fetch_add(usage.output, Ordering::Relaxed);
        context
            .stats
            .last_used_ms
            .store(crate::token::now_ms(), Ordering::Relaxed);
        log(status, bytes);
        if response_framing == Framing::Close {
            return Ok(());
        }
    }
}

pub(crate) type Headers = Vec<(String, Vec<u8>)>;

/// The upstream's response head: status, reason, and headers.
pub(crate) fn read_response_head(upstream: &mut impl BufRead) -> Result<(u16, String, Headers)> {
    let mut response_head = Vec::new();
    loop {
        let start = response_head.len();
        let read = upstream
            .by_ref()
            .take(MAX_HEAD as u64)
            .read_until(b'\n', &mut response_head)?;
        ensure!(read > 0, "The upstream closed before answering");
        ensure!(
            response_head.len() <= MAX_HEAD,
            "The response head is too large"
        );
        if &response_head[start..] == b"\r\n" {
            break;
        }
    }
    let mut parsed_headers = [httparse::EMPTY_HEADER; MAX_HEADERS];
    let mut parsed = httparse::Response::new(&mut parsed_headers);
    ensure!(
        parsed.parse(&response_head)?.is_complete(),
        "Incomplete response head"
    );
    Ok((
        parsed.code.unwrap_or(502),
        parsed.reason.unwrap_or("").to_owned(),
        parsed
            .headers
            .iter()
            .map(|header| (header.name.to_owned(), header.value.to_vec()))
            .collect(),
    ))
}

/// Reads and drops a request body the proxy answers itself.
pub(crate) fn discard(framing: Framing, reader: &mut impl BufRead) -> Result<()> {
    relay(
        framing,
        reader,
        &mut std::io::sink(),
        Some(MAX_BODY),
        &mut |_| {},
    )
    .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&str, &str)]) -> Vec<(String, Vec<u8>)> {
        pairs
            .iter()
            .map(|(n, v)| (n.to_string(), v.as_bytes().to_vec()))
            .collect()
    }

    #[test]
    fn the_allow_list_is_exact() {
        assert!(matches!(
            route("POST", "/v1/messages?beta=true"),
            Route::Forward
        ));
        assert!(matches!(
            route("POST", "/v1/messages/count_tokens?beta=true"),
            Route::Forward
        ));
        assert!(matches!(
            route("GET", "/api/claude_code/policy_limits"),
            Route::Forward
        ));
        assert!(matches!(
            route("GET", "/v1/models?limit=1000"),
            Route::Forward
        ));
        assert!(matches!(route("HEAD", "/api/hello"), Route::Hello));
        for (method, path) in [
            ("GET", "/v1/messages"),
            ("POST", "/v1/messages/batches"),
            ("GET", "/api/oauth/profile"),
            ("GET", "/api/oauth/usage"),
            ("POST", "/api/oauth/claude_cli/create_api_key"),
            ("POST", "/v1/files"),
            ("POST", "/v1/messages/../files"),
            ("GET", "/api/claude_code/settings"),
            ("POST", "/api/event_logging/v2/batch"),
        ] {
            assert!(
                matches!(route(method, path), Route::Refused),
                "{method} {path}"
            );
        }
    }

    fn connection(directory: &std::path::Path, idle: Duration, deadline: Duration) -> Connection {
        let path = directory.join(".credentials.json");
        std::fs::write(
            &path,
            format!(
                r#"{{"claudeAiOauth":{{"accessToken":"T","expiresAt":{}}}}}"#,
                crate::token::now_ms() + 3_600_000
            ),
        )
        .unwrap();
        Connection {
            id: "machine:test".into(),
            head_idle: idle,
            head_deadline: deadline,
            // Nothing listens there: a request that got this far answers 502.
            upstream: Upstream::parse("http://127.0.0.1:1").unwrap(),
            login: Arc::new(Login::new(path, "/bin/false".into(), None)),
            stats: Arc::default(),
        }
    }

    /// Serves `client`'s other end on a thread; its result within `within`.
    fn served(
        directory: &std::path::Path,
        idle: Duration,
        deadline: Duration,
    ) -> (
        std::os::unix::net::UnixStream,
        std::sync::mpsc::Receiver<Result<()>>,
    ) {
        let (client, server) = std::os::unix::net::UnixStream::pair().unwrap();
        let context = connection(directory, idle, deadline);
        let (done, result) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = done.send(serve(server, &context));
        });
        (client, result)
    }

    #[test]
    fn an_idle_connection_is_closed_soon() {
        let directory = tempfile::tempdir().unwrap();
        let (_client, result) = served(directory.path(), Duration::from_millis(300), HEAD_DEADLINE);
        let ended = result.recv_timeout(Duration::from_secs(5));
        assert!(
            matches!(ended, Ok(Ok(()))),
            "an idle connection stayed: {ended:?}"
        );
    }

    #[test]
    fn a_trickled_head_is_cut_off_at_its_deadline() {
        let directory = tempfile::tempdir().unwrap();
        let (mut client, result) = served(directory.path(), HEAD_IDLE, Duration::from_millis(600));
        client.write_all(b"POST /v1/messages HTTP/1.1\r\n").unwrap();
        let started = Instant::now();
        let mut ended = None;
        while started.elapsed() < Duration::from_secs(5) {
            if client.write_all(b"x").is_err() {
                break;
            }
            if let Ok(outcome) = result.recv_timeout(Duration::from_millis(200)) {
                ended = Some(outcome);
                break;
            }
        }
        let ended = ended.or_else(|| result.recv_timeout(Duration::from_secs(1)).ok());
        assert!(
            ended.as_ref().is_some_and(|outcome| outcome
                .as_ref()
                .is_err_and(|error| error.to_string().contains("too slowly"))),
            "a trickled head held its slot: {ended:?}"
        );
    }

    fn answer_to(request: &[u8]) -> String {
        let directory = tempfile::tempdir().unwrap();
        let (mut client, result) = served(directory.path(), HEAD_IDLE, HEAD_DEADLINE);
        client.write_all(request).unwrap();
        client.shutdown(std::net::Shutdown::Write).unwrap();
        let mut answer = String::new();
        client.read_to_string(&mut answer).unwrap();
        let _ = result.recv_timeout(Duration::from_secs(5));
        answer
    }

    #[test]
    fn ambiguous_framing_is_refused_before_anything_is_sent() {
        for request in [
            &b"POST /v1/messages HTTP/1.1\r\nTransfer-Encoding: chunked\r\nContent-Length: 3\r\n\r\n0\r\n\r\n"[..],
            b"POST /v1/messages HTTP/1.1\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\n{}",
            b"POST /v1/messages HTTP/1.1\r\nContent-Length: 2\r\ncontent-length: 7\r\n\r\n{}",
            b"POST /v1/messages HTTP/1.1\r\nTransfer-Encoding: gzip, chunked\r\n\r\n0\r\n\r\n",
            b"POST /v1/messages HTTP/1.1\r\nContent-Length: +2\r\n\r\n{}",
        ] {
            let answer = answer_to(request);
            assert!(
                answer.starts_with("HTTP/1.1 400"),
                "{:?} was answered {answer:?}",
                String::from_utf8_lossy(request)
            );
        }
        // One length is forwarded, as far as this test's upstream allows.
        let answer = answer_to(b"POST /v1/messages HTTP/1.1\r\nContent-Length: 2\r\n\r\n{}");
        assert!(answer.starts_with("HTTP/1.1 502"), "{answer:?}");
    }

    #[test]
    fn the_upstream_gets_the_proxys_framing_only() {
        let input = headers(&[
            ("Content-Length", "5"),
            ("Transfer-Encoding", "chunked"),
            ("content-length", "9"),
        ]);
        let named = |out: &[(String, Vec<u8>)], name: &str| {
            out.iter()
                .filter(|(n, _)| n.eq_ignore_ascii_case(name))
                .map(|(_, v)| String::from_utf8_lossy(v).into_owned())
                .collect::<Vec<_>>()
        };
        let out = rewrite(&input, Framing::Length(2), "h", "T");
        assert_eq!(named(&out, "content-length"), ["2"]);
        assert!(named(&out, "transfer-encoding").is_empty());
        let out = rewrite(&input, Framing::Chunked, "h", "T");
        assert_eq!(named(&out, "transfer-encoding"), ["chunked"]);
        assert!(named(&out, "content-length").is_empty());
        let out = rewrite(&input, Framing::None, "h", "T");
        assert!(
            named(&out, "transfer-encoding").is_empty() && named(&out, "content-length").is_empty()
        );
    }

    #[test]
    fn rewrite_swaps_credentials_and_keeps_everything_else() {
        let input = headers(&[
            ("Authorization", "Bearer ssh-placeholder"),
            ("x-api-key", "k"),
            ("Cookie", "c"),
            ("Host", "localhost"),
            ("Connection", "keep-alive"),
            ("X-Forwarded-For", "1.2.3.4"),
            (
                "anthropic-beta",
                "claude-code-20250219,interleaved-thinking-2025-05-14",
            ),
            ("anthropic-version", "2023-06-01"),
            ("User-Agent", "claude-cli/2.1.319 (external, cli)"),
            ("content-length", "2"),
            ("Accept-Encoding", "gzip, deflate, br, zstd"),
        ]);
        let out = rewrite(&input, Framing::Length(2), "api.anthropic.com", "TOKEN");
        let get = |name: &str| {
            out.iter()
                .filter(|(n, _)| n.eq_ignore_ascii_case(name))
                .map(|(_, v)| String::from_utf8_lossy(v).into_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(get("authorization"), ["Bearer TOKEN"]);
        assert_eq!(get("host"), ["api.anthropic.com"]);
        assert_eq!(get("connection"), ["close"]);
        assert!(
            get("x-api-key").is_empty()
                && get("cookie").is_empty()
                && get("x-forwarded-for").is_empty()
        );
        assert_eq!(
            get("anthropic-beta"),
            ["claude-code-20250219,interleaved-thinking-2025-05-14,oauth-2025-04-20"]
        );
        assert_eq!(get("anthropic-version"), ["2023-06-01"]);
        assert_eq!(get("user-agent"), ["claude-cli/2.1.319 (external, cli)"]);
        assert_eq!(get("content-length"), ["2"]);
        assert_eq!(get("accept-encoding"), ["identity"]);
        let kept = rewrite(
            &headers(&[("anthropic-beta", "oauth-2025-04-20")]),
            Framing::None,
            "h",
            "T",
        );
        assert_eq!(kept[0].1, b"oauth-2025-04-20");
        let added = rewrite(&[], Framing::None, "h", "T");
        assert_eq!(
            added[0],
            ("anthropic-beta".into(), OAUTH_BETA.as_bytes().to_vec())
        );
    }

    #[test]
    fn chunked_bodies_relay_raw_and_decode_for_the_tap() {
        let raw = b"5\r\nhello\r\n6;x=y\r\n world\r\n0\r\nT: v\r\n\r\nNEXT";
        let mut source = BufReader::new(&raw[..]);
        let mut sink = Vec::new();
        let mut seen = Vec::new();
        let total = relay(Framing::Chunked, &mut source, &mut sink, None, &mut |b| {
            seen.extend_from_slice(b)
        })
        .unwrap();
        assert_eq!(total, 11);
        assert_eq!(seen, b"hello world");
        assert_eq!(sink, &raw[..raw.len() - 4]);
        let mut rest = Vec::new();
        source.read_to_end(&mut rest).unwrap();
        assert_eq!(rest, b"NEXT");
        let mut source = BufReader::new(&b"ff\r\n"[..]);
        let error = relay(
            Framing::Chunked,
            &mut source,
            &mut Vec::new(),
            Some(10),
            &mut |_| {},
        )
        .unwrap_err();
        assert_eq!(error.to_string(), "TOO_LARGE");
        let error = relay(
            Framing::Length(11),
            &mut BufReader::new(&b""[..]),
            &mut Vec::new(),
            Some(10),
            &mut |_| {},
        )
        .unwrap_err();
        assert_eq!(error.to_string(), "TOO_LARGE");
    }

    #[test]
    fn a_length_body_flushes_each_read() {
        struct Counting(Vec<u8>, usize);
        impl Write for Counting {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                self.1 += 1;
                Ok(())
            }
        }
        let mut sink = Counting(Vec::new(), 0);
        let body = vec![7u8; 40 * 1024];
        relay(
            Framing::Length(body.len() as u64),
            &mut BufReader::with_capacity(16, &body[..]),
            &mut sink,
            None,
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(sink.0, body);
        assert!(sink.1 >= 3, "flushed {} times", sink.1);
    }

    #[test]
    fn usage_comes_from_sse_events_split_anywhere_and_from_json() {
        let stream = "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":1000,\"output_tokens\":1}}}\n\n\
                      event: message_delta\ndata: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":100}}\n\n";
        let mut usage = Usage::new(true);
        for piece in stream.as_bytes().chunks(7) {
            usage.feed(piece);
        }
        usage.finish();
        assert_eq!((usage.input, usage.output), (1000, 100));
        let mut usage = Usage::new(false);
        usage.feed(br#"{"usage":{"input_tokens":3,"output_tokens":4}}"#);
        usage.finish();
        assert_eq!((usage.input, usage.output), (3, 4));
    }

    #[test]
    fn upstreams_are_https_or_loopback_http() {
        let upstream = Upstream::parse("https://api.anthropic.com").unwrap();
        assert_eq!(
            (
                upstream.host.as_str(),
                upstream.port,
                upstream.authority().as_str()
            ),
            ("api.anthropic.com", 443, "api.anthropic.com")
        );
        assert!(upstream.tls.is_some());
        let local = Upstream::parse("http://127.0.0.1:8765").unwrap();
        assert_eq!(
            (local.port, local.authority().as_str()),
            (8765, "127.0.0.1:8765")
        );
        assert!(Upstream::parse("http://example.com").is_err());
        assert!(Upstream::parse("ftp://x").is_err());
        assert!(Upstream::parse("https://a/b").is_err());
    }
}
