//! One target's connection: HTTP/1.1 requests from its Claude, checked
//! against the allow list, given the admin's token, and relayed to the
//! upstream, the response streamed back as it arrives. Claude sends no
//! credential of its own on the socket; any it sends is dropped.

use crate::{
    limits::PlanLimits,
    policy::{self, Kept, Policy},
    token::Login,
};
use anyhow::Result;
use serde_json::{Value, json};
use std::{
    io::{BufReader, Write},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use vendetta_socket_proxy::http::{
    BODY_READ, Framing, HEAD_READ, LOGIN_AS_IS, MAX_BODY, Upstream, discard, framing, header,
    read_head_until, read_response_head, relay, request_framing,
};
pub use vendetta_socket_proxy::http::{HEAD_DEADLINE, HEAD_IDLE};

pub const OAUTH_BETA: &str = "oauth-2025-04-20";
/// Usage is read from SSE lines and JSON bodies up to this size.
const MAX_TAP: usize = 1024 * 1024;

/// The models the login lists.
const MODELS: &str = "/v1/models";

/// What the proxy forwards: method and path, the query aside.
pub const ALLOWED: [(&str, &str); 5] = [
    ("POST", "/v1/messages"),
    ("POST", "/v1/messages/count_tokens"),
    ("GET", "/api/claude_code/policy_limits"),
    ("GET", MODELS),
    // The login's usage meter, read-only: omp's (#310).
    ("GET", "/api/oauth/usage"),
];

/// Headers never forwarded: the client's credentials, the host, and
/// hop-by-hop headers. `x-forwarded-*` go too. `accept-encoding` is set to
/// identity, so the usage of each response can be read as it passes. The
/// client's framing headers go too: the proxy states its own.
const DROPPED: [&str; 16] = [
    LOGIN_AS_IS,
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
pub(crate) fn rewrite(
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

/// Writes a request head to the upstream.
pub(crate) fn write_head(
    upstream: &mut impl Write,
    method: &str,
    target: &str,
    headers: &[(String, Vec<u8>)],
) -> Result<()> {
    let mut head = format!("{method} {target} HTTP/1.1\r\n").into_bytes();
    for (name, value) in headers {
        head.extend_from_slice(name.as_bytes());
        head.extend_from_slice(b": ");
        head.extend_from_slice(value);
        head.extend_from_slice(b"\r\n");
    }
    head.extend_from_slice(b"\r\n");
    upstream.write_all(&head)?;
    Ok(())
}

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
    pub policy: Arc<Policy>,
    pub limits: Arc<PlanLimits>,
    pub draining: Arc<AtomicBool>,
    /// One request a connection: the next comes on one of its own, which its
    /// worker sends to whichever login serves then, the coordinator's or its
    /// own ([`Self::reserve`]). One kept open would wait on a coordinator that
    /// went meanwhile, or stay on the reserve once it is back.
    pub single: bool,
    /// The login stands in for the coordinator's, which does not answer.
    pub reserve: bool,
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
    last: bool,
) -> Result<()> {
    let body = json!({"type": "error", "error": {"type": kind, "message": message}}).to_string();
    write!(
        client,
        "HTTP/1.1 {status} {reason}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n{}\r\n{body}",
        body.len(),
        if last { "connection: close\r\n" } else { "" }
    )?;
    client.flush()?;
    Ok(())
}

pub const LOGIN_UNAVAILABLE: &str = "Vendetta: the owner's Claude login is unavailable; run /login in Claude on the admin's account";

/// What a reserve with no usable login answers: 503, which Claude retries
/// until the coordinator is back, where a 401 would stop it.
pub const RESERVE_UNAVAILABLE: &str = "Vendetta: the coordinator is unreachable, and this computer's own Claude login has expired or was signed out. On this computer, run claude, then /login.";

fn reserve_unavailable(client: &mut impl Write, last: bool) -> Result<()> {
    let (reason, kind) = ("Service Unavailable", "api_error");
    respond(client, 503, reason, kind, RESERVE_UNAVAILABLE, last)
}

/// Serves one connection's requests until it ends.
pub fn serve(client: std::os::unix::net::UnixStream, context: &Connection) -> Result<()> {
    client.set_write_timeout(Some(Duration::from_secs(60)))?;
    let mut reader = BufReader::with_capacity(64 * 1024, client);
    // Draining ends a connection between its requests, never before its first:
    // one accepted as the proxy began to drain is answered.
    let mut answered = false;
    loop {
        if answered && context.single {
            return Ok(());
        }
        reader.get_ref().set_read_timeout(Some(HEAD_READ))?;
        let Some(request) = read_head_until(
            &mut reader,
            context.head_idle,
            context.head_deadline,
            answered.then_some(&*context.draining),
        )?
        else {
            return Ok(());
        };
        answered = true;
        reader.get_ref().set_read_timeout(Some(BODY_READ))?;
        let started = Instant::now();
        let request_framing = match request_framing(&request.headers) {
            Ok(framing) => framing,
            Err(error) => {
                // Its body cannot be told apart from what follows: answer, and
                // close the connection.
                eprintln!("vendetta-claude-proxy: {} refused: {error:#}", context.id);
                respond(
                    reader.get_mut(),
                    400,
                    "Bad Request",
                    "invalid_request_error",
                    "Vendetta's Claude proxy takes one Content-Length or chunked transfer encoding",
                    context.single,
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
                "vendetta-claude-proxy: {} {} {} {status} {bytes}B {}ms",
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
                client.write_all(if context.single {
                    b"HTTP/1.1 200 OK\r\nconnection: close\r\ncontent-length: 0\r\n\r\n".as_slice()
                } else {
                    b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n"
                })?;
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
                    "Vendetta's Claude proxy does not forward this path",
                    context.single,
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
                context.single,
            )?;
            log(413, 0);
            return Ok(());
        }
        // A kept policy is served whatever the login's state: Claude asks for it
        // once at each start and, refused, refuses its plugins' fetches for the
        // whole session, so a lapsed login would leave the agent unknown, its
        // Mod unheard, after the login is back.
        if request.method == "GET" && path == policy::PATH && request_framing == Framing::None {
            let answer = match context.policy.kept() {
                Kept::Fresh(answer) => Some(answer),
                Kept::Stale(answer) => {
                    if let Some(token) = context.login.for_request() {
                        context.policy.refresh(
                            context.upstream.clone(),
                            request.headers.clone(),
                            request.target.clone(),
                            token.access.clone(),
                        );
                    }
                    Some(answer)
                }
                Kept::None => None,
            };
            if let Some(answer) = answer {
                context
                    .stats
                    .last_used_ms
                    .store(crate::token::now_ms(), Ordering::Relaxed);
                answer.send(reader.get_mut(), context.single)?;
                log(answer.status, answer.body.len() as u64);
                continue;
            }
        }
        // Vendetta's own read of the model list, which no one waits for: on the
        // login as it is, and no use of it. An agent's request is always one.
        let as_is = request.method == "GET"
            && path == MODELS
            && header(&request.headers, LOGIN_AS_IS).is_some();
        let used = || {
            if !as_is {
                context
                    .stats
                    .last_used_ms
                    .store(crate::token::now_ms(), Ordering::Relaxed);
            }
        };
        let token = if as_is {
            context.login.unexpired()
        } else {
            context.login.for_request()
        };
        let Some(token) = token else {
            discard(request_framing, &mut reader)?;
            if context.reserve {
                reserve_unavailable(reader.get_mut(), context.single)?;
                log(503, 0);
                continue;
            }
            let (kind, why) = ("authentication_error", LOGIN_UNAVAILABLE);
            respond(
                reader.get_mut(),
                401,
                "Unauthorized",
                kind,
                why,
                context.single,
            )?;
            log(401, 0);
            continue;
        };
        if request.method == "GET" && path == policy::PATH && request_framing == Framing::None {
            context.stats.requests.fetch_add(1, Ordering::Relaxed);
            let answer = match policy::fetch(
                &context.upstream,
                &request.headers,
                &request.target,
                &token.access,
            ) {
                Ok(answer) if context.reserve && answer.status == 401 => {
                    reserve_unavailable(reader.get_mut(), context.single)?;
                    log(503, 0);
                    continue;
                }
                Ok(answer) => {
                    let answer = Arc::new(answer);
                    context.policy.keep(&answer);
                    answer
                }
                Err(error) => {
                    eprintln!("vendetta-claude-proxy: {} upstream: {error:#}", context.id);
                    respond(
                        reader.get_mut(),
                        502,
                        "Bad Gateway",
                        "api_error",
                        "Vendetta's Claude proxy could not reach the API",
                        context.single,
                    )?;
                    log(502, 0);
                    continue;
                }
            };
            drop(token);
            used();
            answer.send(reader.get_mut(), context.single)?;
            log(answer.status, answer.body.len() as u64);
            continue;
        }
        let upstream = match context.upstream.connect() {
            Ok(upstream) => upstream,
            Err(error) => {
                eprintln!("vendetta-claude-proxy: {} upstream: {error:#}", context.id);
                discard(request_framing, &mut reader)?;
                respond(
                    reader.get_mut(),
                    502,
                    "Bad Gateway",
                    "api_error",
                    "Vendetta's Claude proxy could not reach the API",
                    context.single,
                )?;
                log(502, 0);
                continue;
            }
        };
        context.stats.requests.fetch_add(1, Ordering::Relaxed);
        used();
        let mut upstream = BufReader::with_capacity(64 * 1024, upstream);
        let headers = rewrite(
            &request.headers,
            request_framing,
            &context.upstream.authority(),
            &token.access,
        );
        let served = token.expires_ms;
        drop(token);
        write_head(
            upstream.get_mut(),
            &request.method,
            &request.target,
            &headers,
        )?;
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
                    context.single,
                )?;
                log(413, 0);
                return Ok(());
            }
            Err(error) => return Err(error),
        }
        upstream.get_mut().flush()?;
        let (status, reason, response_headers) = read_response_head(&mut upstream)?;
        // An answer to a login since replaced says nothing of this one.
        if context.login.current().map(|token| token.expires_ms) == Some(served) {
            context
                .limits
                .learn(&response_headers, vendetta_protocol::now_ms_i64());
        }
        // Revoked before it expired: Claude retries here too, where a 401 would stop it.
        if context.reserve && status == 401 {
            reserve_unavailable(reader.get_mut(), context.single)?;
            log(503, 0);
            continue;
        }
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
        if response_framing == Framing::Close
            || context.single
            || context.draining.load(Ordering::Acquire)
        {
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
        used();
        log(status, bytes);
        if response_framing == Framing::Close
            || context.single
            || context.draining.load(Ordering::Acquire)
        {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests;
