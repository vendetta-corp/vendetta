//! The admin's Codex login for the targets that take the Claude login
//! (#298): one connection's HTTP/1.1 requests from a target's Codex, which
//! runs on a placeholder personal access token with its base URLs on this
//! proxy (`src/worker/codex_bridge.rs`). Codex's one check of that token
//! (`whoami`) is answered here from the login's own claims; requests on the
//! allow list get the admin's ChatGPT token and account and go to ChatGPT,
//! streamed back; WebSockets are declined, so Codex speaks plain HTTP.

pub mod login;

use crate::forward::{Stats, write_head};
use anyhow::Result;
use login::Login;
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

/// Where Codex's base URLs point on the target's side, under its origin:
/// `CODEX_AUTHAPI_BASE_URL`, `openai_base_url`, `chatgpt_base_url`.
pub const AUTHAPI_PATH: &str = "/authapi";
pub const OPENAI_PATH: &str = "/backend-api/codex";
pub const CHATGPT_PATH: &str = "/backend-api/";
/// Codex's check of its personal access token.
pub const WHOAMI: &str = "/authapi/v1/user-auth-credential/whoami";

/// What the proxy forwards: method and path, the query aside. Codex's
/// model calls, its model list, and the plan's usage, nothing else.
pub const ALLOWED: [(&str, &str); 4] = [
    ("POST", "/backend-api/codex/responses"),
    ("POST", "/backend-api/codex/responses/compact"),
    ("GET", "/backend-api/codex/models"),
    ("GET", "/backend-api/wham/usage"),
];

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

pub enum Route {
    Whoami,
    Upgrade,
    Forward,
    Refused,
}

pub fn route(method: &str, target: &str, upgrade: bool) -> Route {
    let path = target.split('?').next().unwrap_or_default();
    if upgrade {
        Route::Upgrade
    } else if method == "GET" && path == WHOAMI {
        Route::Whoami
    } else if ALLOWED.contains(&(method, path)) {
        Route::Forward
    } else {
        Route::Refused
    }
}

/// The request's headers as forwarded: the dropped ones gone, then the
/// upstream's host and the admin's token and account.
pub fn rewrite(
    headers: &[(String, Vec<u8>)],
    framing: Framing,
    host: &str,
    token: &login::Token,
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
    out.push((
        "Authorization".into(),
        format!("Bearer {}", token.access).into_bytes(),
    ));
    out.push((
        "ChatGPT-Account-ID".into(),
        token.account.as_bytes().to_vec(),
    ));
    out.push(("Connection".into(), b"close".to_vec()));
    out
}

/// What `whoami` answers: the login's account, never its token or email.
pub fn whoami(token: &login::Token) -> String {
    json!({
        "email": null,
        "chatgpt_user_id": token.user,
        "chatgpt_account_id": token.account,
        "chatgpt_plan_type": token.plan,
        "chatgpt_account_is_fedramp": false,
    })
    .to_string()
}

pub struct Connection {
    pub id: String,
    pub head_idle: Duration,
    pub head_deadline: Duration,
    pub upstream: Upstream,
    pub login: Arc<Login>,
    pub stats: Arc<Stats>,
}

pub const LOGIN_UNAVAILABLE: &str =
    "Vendetta: the owner's Codex login is unavailable; run `codex login` on the admin's account";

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
        let path = request
            .target
            .split('?')
            .next()
            .unwrap_or_default()
            .to_owned();
        let log = |status: u16, bytes: u64| {
            eprintln!(
                "vendetta-claude-proxy: {} codex {} {} {status} {bytes}B {}ms",
                context.id,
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
                "Vendetta's Codex proxy takes one Content-Length or chunked transfer encoding",
            )?;
            log(400, 0);
            return Ok(());
        };
        let upgrade = header(&request.headers, "upgrade").is_some();
        match route(&request.method, &request.target, upgrade) {
            Route::Upgrade => {
                // Codex then speaks plain HTTP for the session.
                let client = reader.get_mut();
                client.write_all(
                    b"HTTP/1.1 426 Upgrade Required\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                )?;
                client.flush()?;
                log(426, 0);
                return Ok(());
            }
            Route::Refused => {
                discard(request_framing, &mut reader)?;
                respond(
                    reader.get_mut(),
                    403,
                    "Forbidden",
                    "Vendetta's Codex proxy does not forward this path",
                )?;
                log(403, 0);
                continue;
            }
            Route::Whoami | Route::Forward => {}
        }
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
        let Some(token) = context.login.for_request() else {
            discard(request_framing, &mut reader)?;
            respond(reader.get_mut(), 401, "Unauthorized", LOGIN_UNAVAILABLE)?;
            log(401, 0);
            continue;
        };
        if matches!(
            route(&request.method, &request.target, false),
            Route::Whoami
        ) {
            discard(request_framing, &mut reader)?;
            let body = whoami(&token);
            let client = reader.get_mut();
            write!(
                client,
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
                body.len()
            )?;
            client.flush()?;
            log(200, body.len() as u64);
            continue;
        }
        let upstream = match context.upstream.connect() {
            Ok(upstream) => upstream,
            Err(error) => {
                eprintln!(
                    "vendetta-claude-proxy: {} codex upstream: {error:#}",
                    context.id
                );
                discard(request_framing, &mut reader)?;
                respond(
                    reader.get_mut(),
                    502,
                    "Bad Gateway",
                    "Vendetta's Codex proxy could not reach ChatGPT",
                )?;
                log(502, 0);
                continue;
            }
        };
        context.stats.requests.fetch_add(1, Ordering::Relaxed);
        context
            .stats
            .last_used_ms
            .store(login::now_ms(), Ordering::Relaxed);
        let mut upstream = BufReader::with_capacity(64 * 1024, upstream);
        let headers = rewrite(
            &request.headers,
            request_framing,
            &context.upstream.authority(),
            &token,
        );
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
        let bytes = relay(response_framing, &mut upstream, client, None, &mut |_| {})?;
        context
            .stats
            .last_used_ms
            .store(login::now_ms(), Ordering::Relaxed);
        log(status, bytes);
        if response_framing == Framing::Close {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token() -> login::Token {
        login::Token {
            access: "real-access".into(),
            expires_ms: None,
            account: "acct-1".into(),
            user: "user-1".into(),
            plan: "pro".into(),
        }
    }

    #[test]
    fn only_codexs_model_calls_and_usage_go_out() {
        assert!(matches!(
            route("POST", "/backend-api/codex/responses", false),
            Route::Forward
        ));
        assert!(matches!(
            route("GET", "/backend-api/codex/models?client_version=1", false),
            Route::Forward
        ));
        assert!(matches!(
            route("GET", "/backend-api/wham/usage", false),
            Route::Forward
        ));
        assert!(matches!(route("GET", WHOAMI, false), Route::Whoami));
        assert!(matches!(
            route("GET", "/backend-api/codex/responses", true),
            Route::Upgrade
        ));
        for (method, path) in [
            ("GET", "/backend-api/ps/plugins/installed"),
            ("POST", "/backend-api/codex/analytics-events/events"),
            ("POST", "/backend-api/files"),
            ("GET", "/backend-api/codex/responses"),
            ("POST", "/v1/messages"),
        ] {
            assert!(
                matches!(route(method, path, false), Route::Refused),
                "{path}"
            );
        }
    }

    #[test]
    fn the_placeholder_and_its_account_give_way_to_the_login() {
        let headers = vec![
            (
                "Authorization".to_owned(),
                b"Bearer at-placeholder".to_vec(),
            ),
            ("ChatGPT-Account-ID".to_owned(), b"acct-x".to_vec()),
            ("Content-Encoding".to_owned(), b"zstd".to_vec()),
            ("session-id".to_owned(), b"s".to_vec()),
            ("X-Forwarded-For".to_owned(), b"1.2.3.4".to_vec()),
        ];
        let out = rewrite(&headers, Framing::Length(3), "chatgpt.com", &token());
        let get = |name: &str| {
            out.iter()
                .filter(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| String::from_utf8_lossy(value).into_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(get("authorization"), ["Bearer real-access"]);
        assert_eq!(get("chatgpt-account-id"), ["acct-1"]);
        assert_eq!(get("content-encoding"), ["zstd"]);
        assert_eq!(get("content-length"), ["3"]);
        assert_eq!(get("host"), ["chatgpt.com"]);
        assert!(get("x-forwarded-for").is_empty());
        let answer: serde_json::Value = serde_json::from_str(&whoami(&token())).unwrap();
        assert_eq!(answer["chatgpt_account_id"], "acct-1");
        assert!(answer["email"].is_null());
        assert!(!whoami(&token()).contains("real-access"));
    }
}
