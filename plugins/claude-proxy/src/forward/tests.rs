//! Tests for Claude proxy HTTP header filtering and request forwarding.

use super::*;
use std::io::Read;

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
    assert!(matches!(route("GET", "/api/oauth/usage"), Route::Forward));
    assert!(matches!(route("HEAD", "/api/hello"), Route::Hello));
    for (method, path) in [
        ("GET", "/v1/messages"),
        ("POST", "/v1/messages/batches"),
        ("GET", "/api/oauth/profile"),
        ("POST", "/api/oauth/usage"),
        ("GET", "/api/oauth/usage/../profile"),
        ("GET", "/api/oauth/claude_cli/roles"),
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
        id: "sandbox:test".into(),
        head_idle: idle,
        head_deadline: deadline,
        // Nothing listens there: a request that got this far answers 502.
        upstream: Upstream::parse("http://127.0.0.1:1").unwrap(),
        login: Arc::new(Login::new(path, "/bin/false".into(), None)),
        stats: Arc::default(),
        policy: Arc::default(),
        limits: Arc::default(),
        draining: Arc::default(),
        single: false,
        reserve: false,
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
fn the_policy_is_fetched_once_and_then_answered_at_once() {
    // An upstream that answers one request, then is gone.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let upstream = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream);
        let mut head = String::new();
        loop {
            let mut line = String::new();
            std::io::BufRead::read_line(&mut reader, &mut line).unwrap();
            head.push_str(&line);
            if line == "\r\n" {
                break;
            }
        }
        let body = r#"{"restrictions":{}}"#;
        write!(
            reader.get_mut(),
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nset-cookie: x=1\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        head
    });
    let directory = tempfile::tempdir().unwrap();
    let mut context = connection(directory.path(), HEAD_IDLE, HEAD_DEADLINE);
    context.upstream = Upstream::parse(&format!("http://127.0.0.1:{port}")).unwrap();
    let policy = context.policy.clone();
    let ask = |context: Connection| {
        let (mut client, server) = std::os::unix::net::UnixStream::pair().unwrap();
        let served = std::thread::spawn(move || serve(server, &context));
        client
            .write_all(b"GET /api/claude_code/policy_limits HTTP/1.1\r\nAuthorization: Bearer placeholder\r\n\r\n")
            .unwrap();
        client.shutdown(std::net::Shutdown::Write).unwrap();
        let mut answer = String::new();
        client.read_to_string(&mut answer).unwrap();
        served.join().unwrap().unwrap();
        answer
    };
    let first = ask(context);
    let head = upstream.join().unwrap();
    assert!(head.contains("Authorization: Bearer T\r\n"), "{head}");
    assert!(!head.contains("placeholder"), "{head}");
    let kept = "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 19\r\n\r\n{\"restrictions\":{}}";
    assert_eq!(first, kept);
    // The upstream is gone: the kept answer is served.
    let mut again = connection(directory.path(), HEAD_IDLE, HEAD_DEADLINE);
    again.upstream = Upstream::parse(&format!("http://127.0.0.1:{port}")).unwrap();
    again.policy = policy.clone();
    assert_eq!(ask(again), kept);
    // The login has lapsed: the kept answer is still served, so Claude
    // loads its policy and its Mod is heard.
    let lapsed = connection(directory.path(), HEAD_IDLE, HEAD_DEADLINE);
    std::fs::write(
        directory.path().join(".credentials.json"),
        r#"{"claudeAiOauth":{"accessToken":"T","expiresAt":1}}"#,
    )
    .unwrap();
    let mut lapsed = lapsed;
    lapsed.policy = policy;
    assert_eq!(ask(lapsed), kept);
}

#[test]
fn without_a_kept_policy_a_lapsed_login_is_refused() {
    let directory = tempfile::tempdir().unwrap();
    let context = connection(directory.path(), HEAD_IDLE, HEAD_DEADLINE);
    std::fs::write(
        directory.path().join(".credentials.json"),
        r#"{"claudeAiOauth":{"accessToken":"T","expiresAt":1}}"#,
    )
    .unwrap();
    let (mut client, server) = std::os::unix::net::UnixStream::pair().unwrap();
    let served = std::thread::spawn(move || serve(server, &context));
    client
        .write_all(b"GET /api/claude_code/policy_limits HTTP/1.1\r\n\r\n")
        .unwrap();
    client.shutdown(std::net::Shutdown::Write).unwrap();
    let mut answer = String::new();
    client.read_to_string(&mut answer).unwrap();
    served.join().unwrap().unwrap();
    assert!(answer.starts_with("HTTP/1.1 401"), "{answer}");
}

/// A connection accepted as the proxy began to drain has its request
/// answered, not closed unanswered, and so has the next one it had sent
/// already; the connection ends after them.
#[test]
fn a_connection_taken_while_draining_is_answered() {
    let directory = tempfile::tempdir().unwrap();
    let (mut client, server) = std::os::unix::net::UnixStream::pair().unwrap();
    let context = connection(directory.path(), HEAD_IDLE, HEAD_DEADLINE);
    context.draining.store(true, Ordering::Release);
    let (done, result) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = done.send(serve(server, &context));
    });
    client
        .write_all(
            b"HEAD /api/hello HTTP/1.1\r\nHost: localhost\r\n\r\n"
                .repeat(2)
                .as_slice(),
        )
        .unwrap();
    let mut answer = String::new();
    client.read_to_string(&mut answer).unwrap();
    assert_eq!(answer.matches("HTTP/1.1 200").count(), 2, "{answer:?}");
    assert!(matches!(
        result.recv_timeout(Duration::from_secs(5)),
        Ok(Ok(()))
    ));
}

/// A read no one waits for goes out on a login still good, near its expiry
/// too, and never starts the refresh, which takes a model turn; nor does it
/// count as a use, or reach the API with the header that says so.
#[test]
fn a_read_on_the_login_as_it_is_never_refreshes_it() {
    let directory = tempfile::tempdir().unwrap();
    let ran = directory.path().join("ran");
    let claude = directory.path().join("claude");
    std::fs::write(&claude, format!("#!/bin/sh\necho > '{}'\n", ran.display())).unwrap();
    std::fs::set_permissions(&claude, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let ask = |expires: u64, asked: &str| {
        let upstream = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut context = connection(directory.path(), HEAD_IDLE, HEAD_DEADLINE);
        let path = directory.path().join(".credentials.json");
        std::fs::write(
            &path,
            format!(r#"{{"claudeAiOauth":{{"accessToken":"T","expiresAt":{expires}}}}}"#),
        )
        .unwrap();
        context.login = Arc::new(Login::new(path, claude.clone(), None));
        context.upstream =
            Upstream::parse(&format!("http://{}", upstream.local_addr().unwrap())).unwrap();
        let stats = context.stats.clone();
        let (mut client, server) = std::os::unix::net::UnixStream::pair().unwrap();
        let served = std::thread::spawn(move || serve(server, &context));
        let api = std::thread::spawn(move || {
            let (mut stream, _) = upstream.accept().unwrap();
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                if stream.read(&mut byte).unwrap() == 0 {
                    return String::new();
                }
                head.push(byte[0]);
            }
            stream
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\n{}")
                .unwrap();
            String::from_utf8(head).unwrap()
        });
        client.write_all(format!("{asked}\r\n").as_bytes()).unwrap();
        client.shutdown(std::net::Shutdown::Write).unwrap();
        let mut answer = String::new();
        client.read_to_string(&mut answer).unwrap();
        served.join().unwrap().unwrap();
        (answer, stats.last_used_ms.load(Ordering::Relaxed), api)
    };
    let read = "GET /v1/models?limit=1000 HTTP/1.1\r\n";
    let as_is = format!("{read}{LOGIN_AS_IS}: 1\r\n");
    let soon = crate::token::now_ms() + 60_000;
    let (answer, used, api) = ask(soon, &as_is);
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    assert_eq!(used, 0);
    let head = api.join().unwrap();
    assert!(head.contains("Authorization: Bearer T"), "{head}");
    assert!(!head.contains(LOGIN_AS_IS), "{head}");
    let (answer, ..) = ask(1, &as_is);
    assert!(answer.starts_with("HTTP/1.1 401"), "{answer}");
    assert!(!ran.exists(), "it refreshed the login");
    // Any other read near the expiry does refresh it first.
    let (answer, used, _api) = ask(soon, read);
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    assert!(used > 0 && ran.exists());
    // Nothing but that read is let off: an agent's turn naming the header is a use.
    std::fs::remove_file(&ran).unwrap();
    let turn = "POST /v1/messages HTTP/1.1\r\ncontent-length: 0\r\n";
    let (answer, used, api) = ask(soon, &format!("{turn}{LOGIN_AS_IS}: 1\r\n"));
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    assert!(used > 0 && ran.exists());
    assert!(!api.join().unwrap().contains(LOGIN_AS_IS));
}

/// Where each request may go to another login, a connection carries one and
/// says so; a reserve whose login lapsed answers what Claude retries.
#[test]
fn a_connection_for_one_request_ends_after_it() {
    let directory = tempfile::tempdir().unwrap();
    let ask = |request: &[u8], reserve: bool, lapsed: bool| {
        let mut context = connection(directory.path(), HEAD_IDLE, HEAD_DEADLINE);
        (context.single, context.reserve) = (true, reserve);
        if lapsed {
            std::fs::write(
                directory.path().join(".credentials.json"),
                r#"{"claudeAiOauth":{"accessToken":"T","expiresAt":1}}"#,
            )
            .unwrap();
        }
        let (mut client, server) = std::os::unix::net::UnixStream::pair().unwrap();
        let served = std::thread::spawn(move || serve(server, &context));
        client.write_all(request).unwrap();
        let mut answer = String::new();
        client.read_to_string(&mut answer).unwrap();
        served.join().unwrap().unwrap();
        answer
    };
    let hello = b"HEAD /api/hello HTTP/1.1\r\nHost: localhost\r\n\r\n".repeat(2);
    let answer = ask(&hello, false, false);
    assert_eq!(answer.matches("HTTP/1.1 200").count(), 1, "{answer:?}");
    assert!(answer.contains("connection: close"), "{answer:?}");
    let models = b"GET /v1/models HTTP/1.1\r\nHost: localhost\r\n\r\n";
    let answer = ask(models, true, true);
    assert!(answer.starts_with("HTTP/1.1 503"), "{answer}");
    assert!(answer.contains(RESERVE_UNAVAILABLE), "{answer}");
}

/// A reserve's login revoked before it expired answers what Claude retries.
#[test]
fn a_reserve_the_api_signs_out_answers_503() {
    for (reserve, status) in [(true, "503"), (false, "401")] {
        for path in ["/v1/messages?beta=true", policy::PATH] {
            let api = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let directory = tempfile::tempdir().unwrap();
            let mut context = connection(directory.path(), HEAD_IDLE, HEAD_DEADLINE);
            (context.single, context.reserve) = (true, reserve);
            context.upstream =
                Upstream::parse(&format!("http://{}", api.local_addr().unwrap())).unwrap();
            let api = std::thread::spawn(move || {
                let (mut stream, _) = api.accept().unwrap();
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    stream.read_exact(&mut byte).unwrap();
                    head.push(byte[0]);
                }
                let refused = b"HTTP/1.1 401 Unauthorized\r\ncontent-length: 2\r\n\r\n{}";
                stream.write_all(refused).unwrap();
            });
            let (mut client, server) = std::os::unix::net::UnixStream::pair().unwrap();
            let served = std::thread::spawn(move || serve(server, &context));
            let method = if path == policy::PATH { "GET" } else { "POST" };
            let length = if method == "GET" {
                ""
            } else {
                "content-length: 0\r\n"
            };
            write!(
                client,
                "{method} {path} HTTP/1.1\r\nHost: localhost\r\n{length}\r\n"
            )
            .unwrap();
            let mut answer = String::new();
            client.read_to_string(&mut answer).unwrap();
            served.join().unwrap().unwrap();
            api.join().unwrap();
            assert!(
                answer.starts_with(&format!("HTTP/1.1 {status}")),
                "{path}: {answer}"
            );
        }
    }
}

/// The limits the API states on an answer are kept for the login, a refused
/// request's too; the reader gets the answer as it came.
#[test]
fn an_answers_limits_are_kept() {
    for (status, used) in [("200 OK", "0.42"), ("429 Too Many Requests", "1.0")] {
        let api = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let directory = tempfile::tempdir().unwrap();
        let mut context = connection(directory.path(), HEAD_IDLE, HEAD_DEADLINE);
        context.single = true;
        context.upstream =
            Upstream::parse(&format!("http://{}", api.local_addr().unwrap())).unwrap();
        let limits = context.limits.clone();
        let api = std::thread::spawn(move || {
            let (stream, _) = api.accept().unwrap();
            let mut reader = std::io::BufReader::new(stream);
            let mut line = String::new();
            while std::io::BufRead::read_line(&mut reader, &mut line).unwrap() > 2 {
                line.clear();
            }
            write!(
                reader.get_mut(),
                "HTTP/1.1 {status}\r\ncontent-length: 2\r\n\
                 anthropic-ratelimit-unified-5h-utilization: {used}\r\n\
                 anthropic-ratelimit-unified-5h-reset: 1000\r\n\r\n{{}}"
            )
            .unwrap();
        });
        let (mut client, server) = std::os::unix::net::UnixStream::pair().unwrap();
        let served = std::thread::spawn(move || serve(server, &context));
        client
            .write_all(b"POST /v1/messages HTTP/1.1\r\nHost: x\r\ncontent-length: 0\r\n\r\n")
            .unwrap();
        let mut answer = String::new();
        client.read_to_string(&mut answer).unwrap();
        served.join().unwrap().unwrap();
        api.join().unwrap();
        assert!(
            answer.contains(&format!("5h-utilization: {used}")),
            "{answer}"
        );
        let kept: Vec<_> = limits
            .all()
            .into_iter()
            .map(|limit| (limit.name, limit.used_percent))
            .collect();
        let percent = used.parse::<f64>().unwrap() * 100.0;
        assert_eq!(kept, [("5-hour".to_owned(), percent)]);
    }
}
