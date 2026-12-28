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

/// The owner's /delete, its Yes/No controls, and reactions, over the real
/// adapter and a loopback Bot API: what Telegram itself is asked, in order.
#[test]
fn delete_controls_and_reactions_over_the_bot_api() {
    #[derive(Default)]
    struct Bot {
        updates: Vec<Value>,
        messages: BTreeMap<i64, Value>,
        calls: Vec<(String, Value)>,
        failed_reactions: HashSet<i64>,
    }
    let bot = Arc::new(Mutex::new(Bot::default()));
    let served = bot.clone();
    let server = vendetta_chat_router::testing::http::Server::new(move |request| {
        let mut bot = served.lock();
        let method = request.path.rsplit('/').next().unwrap().to_owned();
        let payload = request.json();
        bot.calls.push((method.clone(), payload.clone()));
        let result = match method.as_str() {
            "getMe" => json!({"id":123,"is_bot":true,"has_topics_enabled":true,
                              "username":"OwnedBot"}),
            "getUpdates" => {
                let offset = payload["offset"].as_i64().unwrap_or(0);
                json!(
                    bot.updates
                        .iter()
                        .filter(|update| update["update_id"].as_i64().unwrap() >= offset)
                        .collect::<Vec<_>>()
                )
            }
            "createForumTopic" => json!({"message_thread_id":77,"name":payload["name"]}),
            "sendMessage" => {
                let id = 500 + bot.messages.len() as i64;
                let mut message = payload.clone();
                let fields = message.as_object_mut().unwrap();
                fields.remove("chat_id");
                fields.insert("message_id".into(), json!(id));
                fields.insert("date".into(), json!(1));
                fields.insert("chat".into(), json!({"id":42,"type":"private"}));
                fields.insert("from".into(), json!({"id":123,"is_bot":true}));
                bot.messages.insert(id, message.clone());
                message
            }
            "editMessageText" | "editMessageReplyMarkup" => {
                let id = payload["message_id"].as_i64().unwrap();
                let message = bot.messages.get_mut(&id).unwrap();
                for (key, value) in payload.as_object().unwrap() {
                    if key != "chat_id" {
                        message[key] = value.clone();
                    }
                }
                message.clone()
            }
            "setMessageReaction" => {
                assert_eq!(payload["chat_id"], json!(42));
                assert!(payload.get("message_thread_id").is_none());
                assert_eq!(payload["is_big"], false);
                if bot
                    .failed_reactions
                    .contains(&payload["message_id"].as_i64().unwrap())
                {
                    return vendetta_chat_router::testing::http::Reply::json(
                        json!({"ok":false,"error_code":500,"description":"Owned failure"}),
                    );
                }
                json!(true)
            }
            "answerCallbackQuery" | "editForumTopic" | "deleteForumTopic" => json!(true),
            _ => panic!("Unexpected Bot API call: {method}"),
        };
        vendetta_chat_router::testing::http::Reply::json(json!({"ok":true,"result":result}))
    });
    let (directory, harness, mut fixture_router) = fixture("idle");
    let backend = std::mem::replace(
        &mut fixture_router.control,
        Backend::script(|_, _| bail!("Unused fixture backend")),
    );
    let stop = Arc::new(AtomicBool::new(false));
    let transport = crate::telegram::Telegram::connect_for_test(
        &crate::TelegramSettings {
            owner_id: 42,
            token: vendetta_credentials::TokenSource::Env {
                env: "UNUSED_DELETE_SMOKE_TOKEN".into(),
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
    let calls = |bot: &Arc<Mutex<Bot>>, method: &str| -> Vec<Value> {
        bot.lock()
            .calls
            .iter()
            .filter(|(name, _)| name == method)
            .map(|(_, payload)| payload.clone())
            .collect()
    };
    assert_eq!(calls(&bot, "createForumTopic").len(), 1);
    let text = |bot: &Arc<Mutex<Bot>>, text: &str| {
        let mut bot = bot.lock();
        let sequence = bot.updates.len() as i64 + 1;
        bot.updates.push(json!({"update_id":sequence,"message":{
            "message_id":1000 + sequence,"date":1,"chat":{"id":42,"type":"private"},
            "message_thread_id":77,"from":{"id":42,"is_bot":false},"text":text}}));
        1000 + sequence
    };
    let click =
        |bot: &Arc<Mutex<Bot>>, confirmation: &Value, choice: &str, owner: i64, thread: i64| {
            let mut bot = bot.lock();
            let sequence = bot.updates.len() as i64 + 1;
            let data = confirmation["reply_markup"]["inline_keyboard"]
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|row| row.as_array().unwrap())
                .find(|button| button["text"] == choice)
                .unwrap()["callback_data"]
                .clone();
            let mut message = confirmation.clone();
            message["message_thread_id"] = json!(thread);
            bot.updates
                .push(json!({"update_id":sequence,"callback_query":{
            "id":format!("click-{sequence}"),"from":{"id":owner,"is_bot":false},
            "message":message,"chat_instance":"owned","data":data}}));
            format!("click-{sequence}")
        };
    let confirmation = |bot: &Arc<Mutex<Bot>>| -> Value {
        bot.lock()
            .messages
            .values()
            .rev()
            .find(|message| message.to_string().contains("Yes, delete"))
            .cloned()
            .unwrap()
    };
    let reactions = |bot: &Arc<Mutex<Bot>>| -> Vec<(i64, String)> {
        calls(bot, "setMessageReaction")
            .iter()
            .map(|payload| {
                (
                    payload["message_id"].as_i64().unwrap(),
                    payload["reaction"][0]["emoji"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    };

    // No keeps the agent, answers the press, and resolves its controls.
    text(&bot, "/delete");
    router.tick().unwrap();
    let cancelled = confirmation(&bot);
    let pressed = click(&bot, &cancelled, "No, keep", 42, 77);
    router.tick().unwrap();
    assert!(
        calls(&bot, "answerCallbackQuery")
            .iter()
            .any(|payload| payload["callback_query_id"] == pressed)
    );
    let resolved = bot.lock().messages[&cancelled["message_id"].as_i64().unwrap()].clone();
    assert!(
        resolved["reply_markup"]["inline_keyboard"]
            .as_array()
            .is_none_or(Vec::is_empty),
        "{resolved}"
    );
    assert!(
        resolved["text"]
            .as_str()
            .unwrap()
            .to_lowercase()
            .contains("cancel")
    );
    assert!(harness.lock().lifecycle.is_empty());

    // A refused prompt is marked 👎; its reaction failing stops nothing, and
    // the next prompt is accepted and marked 👍.
    let refused = text(&bot, "OWNED_INVALID_PROMPT\u{1}");
    bot.lock().failed_reactions.insert(refused);
    router.tick().unwrap();
    let accepted = text(&bot, "OWNED_ACCEPTED_PROMPT");
    router.tick().unwrap();
    assert_eq!(
        reactions(&bot),
        [(refused, "👎".to_owned()), (accepted, "👍".to_owned())]
    );
    assert_eq!(mutations(&harness).len(), 1);

    // Presses by another user or from another topic do nothing.
    text(&bot, "/delete");
    router.tick().unwrap();
    let confirmed = confirmation(&bot);
    assert_ne!(confirmed["message_id"], cancelled["message_id"]);
    click(&bot, &confirmed, "Yes, delete", 43, 77);
    let _ = router.tick();
    click(&bot, &confirmed, "Yes, delete", 42, 78);
    let _ = router.tick();
    assert!(harness.lock().lifecycle.is_empty());
    assert!(calls(&bot, "deleteForumTopic").is_empty());

    // Yes answers the press and resolves its controls before the agent ends
    // and its topic goes; pressing it again deletes nothing more.
    // The worker plans no history deletion here: the topic of one kept already as
    // that was asked goes on its own.
    harness.lock().agents[0]["kept"] = json!(true);
    harness.lock().refuse_history_plan = true;
    let start = bot.lock().calls.len();
    let pressed = click(&bot, &confirmed, "Yes, delete", 42, 77);
    for _ in 0..5 {
        router.tick().unwrap();
    }
    assert!(harness.lock().lifecycle.contains(&"terminated"));
    let after: Vec<_> = bot.lock().calls[start..].to_vec();
    let deletion = after
        .iter()
        .position(|(method, _)| method == "deleteForumTopic")
        .expect("The topic was not deleted");
    assert_eq!(after[deletion].1["message_thread_id"], json!(77));
    let before = &after[..deletion];
    assert!(before.iter().any(|(method, payload)| {
        method == "answerCallbackQuery" && payload["callback_query_id"] == pressed
    }));
    assert!(before.iter().any(|(method, payload)| {
        method.starts_with("editMessage")
            && payload["message_id"] == confirmed["message_id"]
            && payload["reply_markup"]["inline_keyboard"]
                .as_array()
                .is_none_or(Vec::is_empty)
    }));
    click(&bot, &confirmed, "Yes, delete", 42, 77);
    let _ = router.tick();
    router.tick().unwrap();
    assert_eq!(calls(&bot, "deleteForumTopic").len(), 1);
    assert_eq!(calls(&bot, "createForumTopic").len(), 1);
    assert_eq!(
        harness
            .lock()
            .lifecycle
            .iter()
            .filter(|event| **event == "terminated")
            .count(),
        1
    );
}

/// A photo whose `getFile` hangs as the plugin is told to stop: the router ends at once, and its
/// next run takes the photo again, as Telegram still gives it, and says what became of it.
#[test]
fn a_stop_cuts_a_photos_download_and_the_next_run_takes_it_again() {
    use vendetta_chat_router::testing::http::Reply;
    let stop = Arc::new(AtomicBool::new(false));
    let calls: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
    // One for each run: the first sits in its hung request.
    let serve = |stopping: Arc<AtomicBool>, hangs: bool| {
        let served = calls.clone();
        vendetta_chat_router::testing::http::Server::new(move |request| {
            let method = request.path.rsplit('/').next().unwrap().to_owned();
            let payload = request.json();
            served.lock().push((method.clone(), payload.clone()));
            let result = match method.as_str() {
                "getMe" => json!({"id":123,"is_bot":true,"has_topics_enabled":true}),
                "getUpdates" if payload["offset"].as_i64().unwrap_or(0) <= 1 => json!([
                    {"update_id":1,"message":{"message_id":1001,"date":1,"message_thread_id":77,
                        "chat":{"id":42,"type":"private"},"from":{"id":42,"is_bot":false},
                        "photo":[{"file_id":"photo","file_unique_id":"unique","file_size":70,
                            "width":1,"height":1}]}}
                ]),
                "getUpdates" => json!([]),
                "createForumTopic" => json!({"message_thread_id":77,"name":payload["name"]}),
                "sendMessage" => json!({"message_id":500,"chat":{"id":42},"message_thread_id":77}),
                "getFile" if !hangs => {
                    return Reply::json(
                        json!({"ok":false,"error_code":400,"description":"Bad Request: no such file"}),
                    );
                }
                "getFile" => {
                    return Reply {
                        delay: Duration::from_secs(60),
                        stop: Some(stopping.clone()),
                        ..Reply::json(Value::Null)
                    };
                }
                _ => json!(true),
            };
            Reply::json(json!({"ok":true,"result":result}))
        })
    };
    let hanging = serve(stop.clone(), true);
    let (directory, harness, mut fixture_router) = fixture("idle");
    let backend = std::mem::replace(
        &mut fixture_router.control,
        Backend::script(|_, _| bail!("Unused fixture backend")),
    );
    let run = |server: &vendetta_chat_router::testing::http::Server,
               backend: Backend,
               stop: Arc<AtomicBool>| {
        let transport = crate::telegram::Telegram::connect_for_test(
            &crate::TelegramSettings {
                owner_id: 42,
                token: vendetta_credentials::TokenSource::Env {
                    env: "UNUSED_STOP_TOKEN".into(),
                },
            },
            stop.clone(),
            &server.endpoint,
            &format!("123:{}", "x".repeat(35)),
        )
        .unwrap();
        let path = directory.path().join("telegram.json");
        Router::open(path, backend, Box::new(transport), false, stop, None).unwrap()
    };
    let mut router = run(&hanging, backend, stop.clone());
    let started = Instant::now();
    while !stop.load(Ordering::Acquire) {
        assert!(started.elapsed() < Duration::from_secs(20), "no download");
        let _ = router.tick();
    }
    let took = started.elapsed();
    eprintln!("a photo's download: the stop took {took:?}");
    assert!(took < Duration::from_secs(4), "{took:?}");
    let backend = std::mem::replace(
        &mut router.control,
        Backend::script(|_, _| bail!("Unused fixture backend")),
    );
    drop(router);
    let told = || {
        let calls = calls.lock();
        let texts = calls.iter().filter(|(method, _)| method == "sendMessage");
        texts
            .filter_map(|(_, payload)| payload["text"].as_str().map(str::to_owned))
            .collect::<Vec<_>>()
    };
    assert_eq!(told(), [""; 0]);
    let server = serve(Arc::default(), false);
    let mut router = run(&server, backend, Arc::default());
    let started = Instant::now();
    while told().is_empty() {
        assert!(started.elapsed() < Duration::from_secs(20), "nothing said");
        let _ = router.tick();
    }
    assert!(
        told()[0].contains("could not be downloaded"),
        "{:?}",
        told()
    );
    let asked = calls
        .lock()
        .iter()
        .filter(|(method, _)| method == "getFile")
        .count();
    assert_eq!(asked, 2);
    assert!(mutations(&harness).is_empty());
}

/// A dialog its terminal shows, answered by a press on its card here.
#[test]
fn a_press_answers_a_dialog_of_the_agents_terminal() {
    let (_directory, harness, mut router) = fixture("input");
    harness.lock().telegram = true;
    harness.lock().dialog = Some(json!({
        "id": "d".repeat(32), "question": "Allow this command?",
        "options": [{"label": "Yes"}, {"label": "No"}], "answer": {"kind": "pick"},
    }));
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    let data = button(&harness, "2");
    click(&harness, 1, destination, &data);
    router.tick().unwrap();
    let harness = harness.lock();
    let calls = harness.calls.iter();
    let answers: Vec<_> = calls
        .filter(|(name, _)| name == "answer_agent_dialog")
        .map(|(_, args)| (&args["dialog_id"], &args["option"]))
        .collect();
    assert_eq!(answers, [(&json!("d".repeat(32)), &json!(1))]);
}
