//! One connection's HTTP/1.1 requests from a target's CLI that runs on a
//! placeholder login, for the logins the proxy serves beside Claude's:
//! Codex's (`codex`, #298) and Antigravity's (`agy`, #299). Each says what
//! a request becomes ([`Service::plan`]); a forwarded one gets the admin's
//! token and goes to its upstream, streamed back. The token stays in this
//! process's memory; nothing here logs a header value or body.

use crate::forward::{Stats, write_head};
use anyhow::Result;
use serde_json::json;
use std::{
    io::{BufReader, Write},
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};
use vendetta_git_proxy::http::{
    BODY_READ, Framing, HEAD_READ, MAX_BODY, Upstream, discard, framing, header, read_head,
    read_response_head, relay, request_framing,
};

/// What a request becomes.
pub enum Plan<'a> {
    /// Declined with 426, so the client speaks plain HTTP.
    Upgrade,
    /// Answered here from the login ([`Service::local`]).
    Local,
    /// Sent to `upstream` at `target`, with the admin's token.
    Forward {
        upstream: &'a Upstream,
        target: String,
    },
    /// Not on the allow list: 403.
    Refused,
}

pub trait Service {
    type Token;
    /// The CLI, in messages: `Codex`, `Antigravity`.
    const NAME: &'static str;
    /// The login, in the log: `codex`, `agy`.
    const LOG: &'static str;
    /// What a connection past the limit gets.
    const BUSY: &'static str;
    fn plan(&self, method: &str, target: &str, upgrade: bool) -> Plan<'_>;
    /// A token for one request; `None` with no usable login.
    fn token(&self) -> Option<Self::Token>;
    /// What a client gets with no usable login.
    /// Why a request gets no login: none here, naming this host.
    fn unavailable(&self) -> String;
    /// The body of a [`Plan::Local`] answer.
    fn local(&self, token: &Self::Token) -> String;
    /// The headers the login adds after [`rewrite`]'s: its authorization.
    fn credentials(&self, token: &Self::Token) -> Vec<(String, Vec<u8>)>;
}

/// Headers never forwarded: the client's credentials and account, the
/// host, and hop-by-hop headers; `x-forwarded-*` go too. The proxy states
/// its own framing, and asks for an unencoded answer.
const DROPPED: [&str; 16] = [
    "accept-encoding",
    "content-length",
    "transfer-encoding",
    "authorization",
    "chatgpt-account-id",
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
    "openai-organization",
];

/// The request's headers as forwarded: the dropped ones gone, then the
/// framing, the upstream's host, and the login's `credentials`.
pub fn rewrite(
    headers: &[(String, Vec<u8>)],
    framing: Framing,
    host: &str,
    credentials: Vec<(String, Vec<u8>)>,
) -> Vec<(String, Vec<u8>)> {
    let mut out: Vec<(String, Vec<u8>)> = headers
        .iter()
        .filter(|(name, _)| {
            let lower = name.to_ascii_lowercase();
            !DROPPED.contains(&lower.as_str()) && !lower.starts_with("x-forwarded-")
        })
        .cloned()
        .collect();
    match framing {
        Framing::Length(length) => {
            out.push(("Content-Length".into(), length.to_string().into_bytes()))
        }
        Framing::Chunked => out.push(("Transfer-Encoding".into(), b"chunked".to_vec())),
        Framing::None | Framing::Close => {}
    }
    out.push(("Accept-Encoding".into(), b"identity".to_vec()));
    out.push(("Host".into(), host.as_bytes().to_vec()));
    out.extend(credentials);
    out.push(("Connection".into(), b"close".to_vec()));
    out
}

pub struct Connection {
    pub id: String,
    pub head_idle: Duration,
    pub head_deadline: Duration,
    pub stats: Arc<Stats>,
}

fn respond(client: &mut impl Write, status: u16, reason: &str, message: &str) -> Result<()> {
    let body = json!({"error": {"type": "vendetta_proxy", "message": message}}).to_string();
    write!(
        client,
        "HTTP/1.1 {status} {reason}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
        body.len()
    )?;
    client.flush()?;
    Ok(())
}

/// Serves one connection's requests until it ends.
pub fn serve<S: Service>(
    client: std::os::unix::net::UnixStream,
    context: &Connection,
    service: &S,
) -> Result<()> {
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
        let path = request
            .target
            .split('?')
            .next()
            .unwrap_or_default()
            .to_owned();
        let log = |status: u16, bytes: u64| {
            eprintln!(
                "vendetta-claude-proxy: {} {} {} {} {status} {bytes}B {}ms",
                context.id,
                S::LOG,
                request.method,
                path,
                started.elapsed().as_millis()
            );
        };
        let Ok(request_framing) = request_framing(&request.headers) else {
            respond(
                reader.get_mut(),
                400,
                "Bad Request",
                &format!(
                    "Vendetta's {} proxy takes one Content-Length or chunked transfer encoding",
                    S::NAME
                ),
            )?;
            log(400, 0);
            return Ok(());
        };
        let upgrade = header(&request.headers, "upgrade").is_some();
        let (upstream, target) = match service.plan(&request.method, &request.target, upgrade) {
            Plan::Upgrade => {
                let client = reader.get_mut();
                client.write_all(
                    b"HTTP/1.1 426 Upgrade Required\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                )?;
                client.flush()?;
                log(426, 0);
                return Ok(());
            }
            Plan::Refused => {
                discard(request_framing, &mut reader)?;
                respond(
                    reader.get_mut(),
                    403,
                    "Forbidden",
                    &format!("Vendetta's {} proxy does not forward this path", S::NAME),
                )?;
                log(403, 0);
                continue;
            }
            Plan::Local => (None, String::new()),
            Plan::Forward { upstream, target } => (Some(upstream), target),
        };
        if let Framing::Length(length) = request_framing
            && length > MAX_BODY
        {
            respond(
                reader.get_mut(),
                413,
                "Payload Too Large",
                "The request is too large",
            )?;
            log(413, 0);
            return Ok(());
        }
        let Some(token) = service.token() else {
            discard(request_framing, &mut reader)?;
            respond(
                reader.get_mut(),
                401,
                "Unauthorized",
                &service.unavailable(),
            )?;
            log(401, 0);
            continue;
        };
        let Some(upstream) = upstream else {
            discard(request_framing, &mut reader)?;
            let body = service.local(&token);
            let client = reader.get_mut();
            write!(
                client,
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
                body.len()
            )?;
            client.flush()?;
            log(200, body.len() as u64);
            continue;
        };
        let connected = match upstream.connect() {
            Ok(connected) => connected,
            Err(error) => {
                eprintln!(
                    "vendetta-claude-proxy: {} {} upstream: {error:#}",
                    context.id,
                    S::LOG
                );
                discard(request_framing, &mut reader)?;
                respond(
                    reader.get_mut(),
                    502,
                    "Bad Gateway",
                    &format!("Vendetta's {} proxy could not reach its API", S::NAME),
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
        let mut connected = BufReader::with_capacity(64 * 1024, connected);
        let headers = rewrite(
            &request.headers,
            request_framing,
            &upstream.authority(),
            service.credentials(&token),
        );
        drop(token);
        write_head(connected.get_mut(), &request.method, &target, &headers)?;
        drop(headers);
        match relay(
            request_framing,
            &mut reader,
            connected.get_mut(),
            Some(MAX_BODY),
            &mut |_| {},
        ) {
            Ok(_) => {}
            Err(error) if error.to_string() == "TOO_LARGE" => {
                respond(
                    reader.get_mut(),
                    413,
                    "Payload Too Large",
                    "The request is too large",
                )?;
                log(413, 0);
                return Ok(());
            }
            Err(error) => return Err(error),
        }
        connected.get_mut().flush()?;
        let (status, reason, response_headers) = read_response_head(&mut connected)?;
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
            if matches!(lower.as_str(), "connection" | "keep-alive" | "set-cookie") {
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
        let bytes = relay(response_framing, &mut connected, client, None, &mut |_| {})?;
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
