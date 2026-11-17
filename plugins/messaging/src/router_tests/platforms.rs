//! The router over Telegram and Discord themselves, and the plugin's own settings.

use super::*;

#[test]
fn discord_sends_the_voice_retry_and_takes_its_press() {
    let (_directory, harness, mut router) = voice_fixture("idle", "heard on retry");
    harness.lock().discord = true;
    harness.lock().discord_callbacks = Some(crate::discord::callback_data);
    harness.lock().fail_transcription = true;
    queue_voice(&router, &harness, 1);
    tick_voice(&mut router).unwrap();
    let token = retry_button(&harness).expect("a Retry button Discord sends");
    assert!(
        router.state.notices.is_empty(),
        "the notice's outcome is certain"
    );
    harness.lock().fail_transcription = false;
    let destination = router.state.topics[0].destination.clone().unwrap();
    click(&harness, 2, destination, &token);
    tick_voice(&mut router).unwrap();
    assert_eq!(mutations(&harness).len(), 1);
    assert_eq!(mutations(&harness)[0].1["text"], "heard on retry");
}

#[test]
#[ignore = "requires an owned loopback Bot API and synthetic snapshot fixture"]
fn personal_telegram_projection_send_smoke() {
    use crate::Transport;
    let endpoint = std::env::var("VENDETTA_HUB_PREVIEW_ENDPOINT").unwrap();
    let path = std::env::var("VENDETTA_HUB_PREVIEW_SNAPSHOT").unwrap();
    let snapshot = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let projection = personal_projection(Ok(snapshot));
    let settings = crate::TelegramSettings {
        owner_id: 42,
        token: vendetta_credentials::TokenSource::Env {
            env: "UNUSED_SYNTHETIC_HUB_TOKEN".into(),
        },
    };
    let mut transport = crate::telegram::Telegram::connect_for_test(
        &settings,
        std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        &endpoint,
        &format!("123:{}", "x".repeat(35)),
    )
    .unwrap();
    let parts = transport.render_styled(&projection).unwrap();
    let joined: String = parts
        .iter()
        .map(|part| part.payload["text"].as_str().unwrap())
        .collect();
    assert_eq!(
        joined, projection.text,
        "Chunking must preserve the complete task list"
    );
    let mut receipts = Vec::new();
    let destination = Destination {
        channel: "42".into(),
        thread: Some("7".into()),
        group: None,
    };
    for part in &parts {
        let text = part.payload["text"].as_str().unwrap();
        assert!(text.encode_utf16().count() <= 4000);
        assert!(part.payload.get("parse_mode").is_none());
        for entity in part.payload["entities"].as_array().unwrap() {
            let end = entity["offset"].as_u64().unwrap() + entity["length"].as_u64().unwrap();
            assert!(end <= text.encode_utf16().count() as u64);
        }
        receipts.push(transport.send_tracked(&destination, part).unwrap());
    }
    println!(
        "HUB_PREVIEW {}",
        json!({"text":projection.text,"receipts":receipts})
    );
}

#[test]
fn omp_tool_images_reach_telegram_topic_without_text_or_replay() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    type Request = (String, String, Vec<u8>);
    // A real loopback Bot API captures binary multipart, not Transport calls.
    struct Server {
        endpoint: String,
        requests: Arc<Mutex<Vec<Request>>>,
        stop: Arc<AtomicBool>,
        worker: Option<std::thread::JoinHandle<()>>,
    }
    impl Drop for Server {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            self.worker.take().unwrap().join().unwrap();
        }
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut server = Server {
        endpoint: format!("http://{}", listener.local_addr().unwrap()),
        requests: Arc::new(Mutex::new(Vec::new())),
        stop: Arc::new(AtomicBool::new(false)),
        worker: None,
    };
    let requests = server.requests.clone();
    let stopping = server.stop.clone();
    server.worker = Some(std::thread::spawn(move || {
        while !stopping.load(Ordering::Acquire) {
            let (mut stream, _) = match listener.accept() {
                Ok(connection) => connection,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(2));
                    continue;
                }
                Err(error) => panic!("{error}"),
            };
            // macOS hands on the listener's nonblocking mode.
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            stream
                .set_write_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut header = Vec::new();
            while !header.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                header.push(byte[0]);
                assert!(header.len() <= 16384);
            }
            let header = String::from_utf8(header).unwrap();
            let path = header
                .lines()
                .next()
                .unwrap()
                .split_whitespace()
                .nth(1)
                .unwrap();
            let method = path.rsplit('/').next().unwrap().to_owned();
            let length: usize = header
                .lines()
                .find_map(|line| {
                    let (key, value) = line.split_once(':')?;
                    key.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse().unwrap())
                })
                .unwrap_or(0);
            assert!(length <= 1024 * 1024);
            let mut body = vec![0; length];
            stream.read_exact(&mut body).unwrap();
            let payload: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let result = match method.as_str() {
                "getMe" => json!({"id":123,"is_bot":true,"has_topics_enabled":true}),
                "getUpdates" => json!([]),
                "createForumTopic" => json!({"message_thread_id":77,"name":"Worker"}),
                "sendPhoto" => {
                    json!({"message_id":900,"chat":{"id":42},"message_thread_id":77})
                }
                "sendMessage" | "editMessageText" | "editMessageReplyMarkup" => {
                    json!({"message_id":100 + requests.lock().len(),"chat":{"id":42},
                               "message_thread_id":payload["message_thread_id"]})
                }
                "editForumTopic" => json!(true),
                "setMessageReaction" => {
                    assert_eq!(payload["chat_id"], "42");
                    assert_eq!(payload["reaction"], json!([{"type":"emoji","emoji":"👍"}]));
                    assert_eq!(payload["is_big"], false);
                    assert!(payload.get("message_thread_id").is_none());
                    json!(true)
                }
                _ => panic!("Unexpected Bot API call: {method}"),
            };
            requests.lock().push((method, header, body));
            let response = serde_json::to_vec(&json!({"ok":true,"result":result})).unwrap();
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", response.len()).unwrap();
            stream.write_all(&response).unwrap();
        }
    }));

    let (directory, _harness, mut fixture_router) = fixture("idle");
    let fallback = std::mem::replace(
        &mut fixture_router.control,
        Backend::script(|_, _| bail!("Unused fixture backend")),
    );
    // The core exports the tool-result image only: the user's image and
    // every tool text stay out of the reply it returns.
    let armed = Arc::new(AtomicBool::new(false));
    let transcript_grew = armed.clone();
    let backend = Backend::script(move |name, args| {
        if name != "read_agent_messages" {
            return fallback.call(name, args);
        }
        let messages = if transcript_grew.load(Ordering::Acquire)
            && args["cursor"].as_str() == Some("before")
        {
            vec![json!({
                "id":"tool-image","text":"",
                "images":[{"mime_type":"image/png","data":STANDARD.encode(image_bytes())}],
                "image_refs":[],"final_reference":null,
            })]
        } else {
            Vec::new()
        };
        let cursor = if transcript_grew.load(Ordering::Acquire) {
            "after"
        } else {
            "before"
        };
        Ok(json!({"id":args["id"],"messages":messages,"cursor":cursor,
                "supported":true,"has_more":false,"reset":false,"untrusted":true}))
    });
    let stop = Arc::new(AtomicBool::new(false));
    let transport = crate::telegram::Telegram::connect_for_test(
        &crate::TelegramSettings {
            owner_id: 42,
            token: vendetta_credentials::TokenSource::Env {
                env: "UNUSED_IMAGE_SMOKE_TOKEN".into(),
            },
        },
        stop.clone(),
        &server.endpoint,
        &format!("123:{}", "x".repeat(35)),
    )
    .unwrap();
    let mut router = Router::open(
        directory.path().join("telegram.json"),
        backend,
        Box::new(transport),
        String::new(),
        stop,
        None,
    )
    .unwrap();
    router.tick().unwrap();
    let prior = final_reference(directory.path(), "previous-final");
    router.state.topics[0].final_reference = Some(prior.clone());
    router.state.topics[0].latest_reply = Some("88".into());
    router.save().unwrap();
    let user_image = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";
    armed.store(true, Ordering::Release);
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(router.state.topics[0].latest_reply.as_deref(), Some("88"));
    assert_eq!(router.state.topics[0].final_reference, Some(prior));
    let captured = server.requests.lock();
    let uploads: Vec<_> = captured
        .iter()
        .filter(|(method, _, _)| method == "sendPhoto" || method == "sendDocument")
        .collect();
    assert_eq!(
        uploads.len(),
        1,
        "Tool preview is delivered once; user image is never sent"
    );
    let (method, headers, body) = uploads[0];
    assert_eq!(method, "sendPhoto");
    let boundary = headers
        .lines()
        .find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case("content-type").then(|| {
                value
                    .trim()
                    .strip_prefix("multipart/form-data; boundary=")
                    .unwrap()
            })
        })
        .unwrap();
    for (name, value) in [("chat_id", "42"), ("message_thread_id", "77")] {
        let part = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
        );
        assert!(
            body.windows(part.len())
                .any(|window| window == part.as_bytes())
        );
    }
    let image_header = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"photo\"; filename=\"image.png\"\r\nContent-Type: image/png\r\n\r\n"
    );
    let start = body
        .windows(image_header.len())
        .position(|part| part == image_header.as_bytes())
        .unwrap()
        + image_header.len();
    let suffix = format!("\r\n--{boundary}--\r\n");
    assert!(body.ends_with(suffix.as_bytes()));
    assert_eq!(&body[start..body.len() - suffix.len()], image_bytes());
    for (_, _, body) in captured.iter() {
        for forbidden in [
            "TOOL_TEXT_MUST_NOT_LEAK",
            "USER_TEXT_MUST_NOT_LEAK",
            user_image,
        ] {
            assert!(
                !body
                    .windows(forbidden.len())
                    .any(|part| part == forbidden.as_bytes())
            );
        }
    }
}

#[test]
fn idle_timeout_settings_validate_partial_defaults_and_reject_invalid_values() {
    let settings: crate::Settings =
        serde_json::from_value(json!({"idle_timeout":{"enabled":false}})).unwrap();
    assert!(!settings.idle_timeout.enabled);
    assert_eq!(settings.idle_timeout.timeout_secs, 21600);
    for value in [
        json!({"timeout_secs":0}),
        json!({"timeout_secs":-1}),
        json!({"timeout_secs":1.5}),
        json!({"timeout_secs":u64::MAX}),
        json!({"unknown":true}),
    ] {
        let decoded = serde_json::from_value::<crate::Settings>(json!({"idle_timeout":value}));
        assert!(
            decoded.is_err() || crate::validate(&decoded.unwrap(), &Default::default()).is_err()
        );
    }
    let settings: crate::Settings = serde_json::from_value(json!({})).unwrap();
    assert!(settings.idle_timeout.enabled);
    assert_eq!(settings.idle_timeout.timeout_secs, 21600);
}
