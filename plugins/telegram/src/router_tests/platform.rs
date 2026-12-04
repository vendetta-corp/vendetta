//! The router over Telegram's adapter itself.

use super::*;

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
    type Request = (String, String, Vec<u8>);
    // A real loopback Bot API captures binary multipart, not Transport calls.
    let requests: Arc<Mutex<Vec<Request>>> = Arc::new(Mutex::new(Vec::new()));
    let kept = requests.clone();
    let server = vendetta_chat_router::testing::http::Server::new(move |request| {
        let requests = &kept;
        let method = request.path.rsplit('/').next().unwrap().to_owned();
        let payload = request.json();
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
        requests
            .lock()
            .push((method, request.headers.clone(), request.body.clone()));
        vendetta_chat_router::testing::http::Reply::json(json!({"ok":true,"result":result}))
    });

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
        false,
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
    let captured = requests.lock();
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
