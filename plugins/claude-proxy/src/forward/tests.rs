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
