use super::*;
use crate::audio::tests::fixture_wav;
use crate::http::tests::{accept, fields, read_request, serve};
use std::{
    io::{ErrorKind, Write},
    net::TcpListener,
    path::Path,
    time::{Duration, Instant},
};

fn fixture_source(file: &Path) -> TokenSource {
    TokenSource::Command {
        command: vec!["cat".into(), file.to_str().unwrap().into()],
    }
}

fn fixture_claims(claims: serde_json::Value) -> String {
    let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"RS256","typ":"JWT"}"#);
    let payload = URL_SAFE_NO_PAD.encode(claims.to_string());
    let signature = URL_SAFE_NO_PAD.encode(b"synthetic-signature");
    format!("{header}.{payload}.{signature}")
}

fn fixture_token(account: &str) -> String {
    fixture_claims(serde_json::json!({
        "exp": 4_102_444_800u64,
        "https://api.openai.com/auth": {"chatgpt_account_id": account}
    }))
}

fn settings(token: TokenSource) -> Settings {
    Settings {
        token,
        language: None,
        timeout_seconds: 60,
    }
}

fn upload(backend: &ChatGpt, stop: bool, within: Duration) -> Result<String> {
    backend.upload(
        &fixture_wav(),
        &AtomicBool::new(stop),
        Instant::now() + within,
    )
}

#[test]
fn native_protocol_streams_audio_and_reloads_credentials() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("token");
    let (address, server) = serve(
        2,
        200,
        r#"{"text":"  /cancel as literal dictation  "}"#.into(),
    );
    let backend = ChatGpt::for_test(
        &Settings {
            language: Some("en".into()),
            ..settings(fixture_source(&path))
        },
        address,
    )
    .unwrap();
    let credentials = [
        (fixture_token("account-first"), "account-first"),
        (fixture_token("account-second"), "account-second"),
    ];
    for (token, _) in &credentials {
        std::fs::write(&path, token).unwrap();
        assert_eq!(
            upload(&backend, false, Duration::from_secs(3)).unwrap(),
            "  /cancel as literal dictation  "
        );
    }
    let requests = server.join().unwrap();
    for ((headers, body), (token, account)) in requests.iter().zip(&credentials) {
        let lower = headers.to_ascii_lowercase();
        assert!(headers.starts_with("POST /backend-api/transcribe HTTP/1.1\r\n"));
        assert!(headers.contains(&format!("Bearer {token}\r\n")));
        assert!(lower.contains(&format!("chatgpt-account-id: {account}\r\n")));
        assert!(lower.contains("originator: codex desktop\r\n"));
        assert!(lower.contains("user-agent: codex desktop/26.721 (windows; x64)\r\n"));
        assert_eq!(
            fields(headers, body, &fixture_wav()),
            [("language".to_owned(), "en".to_owned())]
        );
    }
}

#[test]
fn redirects_errors_and_large_responses_do_not_leak_and_only_transient_ones_retry() {
    for status in [302, 401, 429, 500, 200] {
        // 429 and 5xx are tried again, up to RETRIES more times; the rest once.
        let tries = if matches!(status, 429 | 500) {
            1 + crate::http::RETRIES
        } else {
            1
        };
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("token");
        let token = fixture_token("private-account");
        std::fs::write(&path, &token).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let redirect = TcpListener::bind("127.0.0.1:0").unwrap();
        redirect.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let location = redirect.local_addr().unwrap();
        let server = vendetta_instance::spawn(move || {
            for _ in 0..tries {
                let mut stream = accept(&listener);
                read_request(&mut stream);
                // A valid oversized success body must fail because of the byte
                // limit, not merely because a short or malformed body fails JSON.
                let body = if status == 200 {
                    serde_json::json!({"text":"ok","padding":"x".repeat(512 * 1024)}).to_string()
                } else {
                    "private-provider-detail".into()
                };
                write!(stream, "HTTP/1.1 {status} Response\r\nLocation: http://{location}/secret\r\nRetry-After: 0\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
                let _ = stream.write_all(body.as_bytes());
            }
            listener.set_nonblocking(true).unwrap();
            listener
        });
        let backend = ChatGpt::for_test(&settings(fixture_source(&path)), address).unwrap();
        let error = upload(&backend, false, Duration::from_secs(3)).unwrap_err();
        let rendered = format!("{error:#}");
        assert!(!rendered.contains(&token) && !rendered.contains("private-provider-detail"));
        assert_eq!(
            rendered.contains(&format!("tried {tries} times")),
            tries > 1,
            "{rendered}"
        );
        assert_eq!(redirect.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
        assert_eq!(
            server.join().unwrap().accept().unwrap_err().kind(),
            ErrorKind::WouldBlock
        );
    }
}

#[test]
fn a_transient_failure_is_tried_again_and_succeeds() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("token");
    std::fs::write(&path, fixture_token("account")).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = vendetta_instance::spawn(move || {
        for (status, body) in [(503, "busy"), (200, r#"{"text":"hello"}"#)] {
            let mut stream = accept(&listener);
            read_request(&mut stream);
            write!(stream, "HTTP/1.1 {status} Response\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
    });
    let backend = ChatGpt::for_test(&settings(fixture_source(&path)), address).unwrap();
    assert_eq!(
        upload(&backend, false, Duration::from_secs(3)).unwrap(),
        "hello"
    );
    server.join().unwrap();
}

#[test]
fn stalled_service_is_bounded_by_the_operation_deadline() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("token");
    std::fs::write(&path, fixture_token("account")).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let backend = ChatGpt::for_test(
        &settings(fixture_source(&path)),
        listener.local_addr().unwrap(),
    )
    .unwrap();
    let (release, hold) = std::sync::mpsc::channel::<()>();
    let server = vendetta_instance::spawn(move || {
        let mut stream = accept(&listener);
        read_request(&mut stream);
        let _ = hold.recv_timeout(Duration::from_secs(5));
    });
    let start = Instant::now();
    // The deadline covers running the token command, which a Mac may
    // check before its first run.
    let result = upload(&backend, false, Duration::from_secs(1));
    let elapsed = start.elapsed();
    let _ = release.send(());
    server.join().unwrap();
    assert!(result.is_err());
    assert!(elapsed < Duration::from_secs(3));
}

#[test]
fn invalid_subscription_tokens_never_upload_or_leak() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("token");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let backend = ChatGpt::for_test(
        &settings(fixture_source(&path)),
        listener.local_addr().unwrap(),
    )
    .unwrap();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let mut tokens = vec![
        "sk-private-api-key".into(),
        "header.invalid-json.signature".into(),
        fixture_claims(serde_json::json!({"exp": 4_102_444_800u64})),
        fixture_claims(serde_json::json!({
            "https://api.openai.com/auth": {"chatgpt_account_id": "private-account"}
        })),
    ];
    for exp in [0, now] {
        tokens.push(fixture_claims(serde_json::json!({
            "exp": exp,
            "https://api.openai.com/auth": {"chatgpt_account_id": "private-account"}
        })));
    }
    for account in [
        "".to_owned(),
        " ".into(),
        "private-account\r\nInjected: yes".into(),
        "private-é".into(),
        "a".repeat(257),
    ] {
        tokens.push(fixture_token(&account));
    }
    let valid = fixture_token("private-account");
    tokens.push(format!(
        "eA.{}.c2ln",
        URL_SAFE_NO_PAD.encode(
            serde_json::json!({
                "exp": 4_102_444_800u64,
                "https://api.openai.com/auth": {"chatgpt_account_id": "private-account"}
            })
            .to_string()
        )
    ));
    tokens.extend([
        format!("{valid}.extra"),
        format!(".{valid}"),
        format!("{valid}\nInjected: yes"),
        "x".repeat(MAX_TOKEN_BYTES + 1),
    ]);
    for token in tokens {
        std::fs::write(&path, &token).unwrap();
        let error = upload(&backend, false, Duration::from_secs(3)).unwrap_err();
        let rendered = format!("{error:#}");
        assert!(!rendered.contains(&token) && !rendered.contains("private-"));
        assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    }
}

#[test]
fn failed_or_late_token_lookup_never_uploads() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("private-token");
    std::fs::write(&path, fixture_token("account")).unwrap();
    let script = directory.path().join("lookup.sh");
    std::fs::write(&script, "sleep 1\ncat \"$1\"\n").unwrap();
    let failure = directory.path().join("failure.sh");
    std::fs::write(&failure, "cat \"$1\"\nprintf private-detail >&2\nexit 1\n").unwrap();
    let sources = [
        fixture_source(&directory.path().join("private-missing-token")),
        TokenSource::Command {
            command: vec![
                "sh".into(),
                failure.to_str().unwrap().into(),
                path.to_str().unwrap().into(),
            ],
        },
        TokenSource::Command {
            command: vec![
                "sh".into(),
                script.to_str().unwrap().into(),
                path.to_str().unwrap().into(),
            ],
        },
    ];
    for source in sources {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let backend = ChatGpt::for_test(&settings(source), listener.local_addr().unwrap()).unwrap();
        let start = Instant::now();
        let error = upload(&backend, false, Duration::from_millis(100)).unwrap_err();
        assert!(start.elapsed() < Duration::from_secs(1));
        assert!(!format!("{error:#}").contains("private-"));
        assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    }
}

#[test]
fn account_identity_accepts_its_exact_size_limit() {
    let account = "a".repeat(256);
    assert_eq!(account_from_jwt(&fixture_token(&account)).unwrap(), account);
}

#[test]
fn config_cannot_redirect_credentials_or_inject_multipart_fields() {
    let valid = settings(TokenSource::Command {
        command: vec!["cat".into()],
    });
    valid.validate().unwrap();
    for timeout_seconds in [0, 301] {
        assert!(
            Settings {
                timeout_seconds,
                ..valid.clone()
            }
            .validate()
            .is_err()
        );
    }
    assert!(
        Settings {
            language: Some("en\r\n--boundary".into()),
            ..valid.clone()
        }
        .validate()
        .is_err()
    );
    assert!(ChatGpt::for_test(&valid, "192.0.2.1:80".parse().unwrap()).is_err());
}

#[test]
fn cancellation_prevents_audio_upload() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("token");
    std::fs::write(&path, fixture_token("account")).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let backend = ChatGpt::for_test(
        &settings(fixture_source(&path)),
        listener.local_addr().unwrap(),
    )
    .unwrap();
    assert!(upload(&backend, true, Duration::from_secs(1)).is_err());
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
}
