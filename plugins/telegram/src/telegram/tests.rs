//! Tests for the Telegram `Transport` send, edit, and reaction paths.

use super::*;
use base64::Engine;
use std::{
    collections::VecDeque,
    sync::{atomic::Ordering, mpsc},
    time::Duration,
};
use vendetta_chat_router::testing::*;

#[test]
fn input_acknowledgement_targets_exact_user_message_over_native_http() {
    for (outcome, emoji) in [
        (InputOutcome::Accepted, "\u{1f44d}"),
        (InputOutcome::Rejected, "\u{1f44e}"),
    ] {
        let server = Server::new(vec![
            identity(),
            reply(200, json!({"ok": true, "result": true})),
        ]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let incoming =
            decode_update(&json!({"update_id": 900, "message": message()}), 42, "123").unwrap();
        assert!(incoming.authorized);
        assert_eq!(incoming.sequence, 900);
        assert_eq!(incoming.message_id.as_deref(), Some("8"));
        bot.acknowledge_input(
            &incoming.destination,
            incoming.message_id.as_deref().unwrap(),
            outcome,
        )
        .unwrap();
        let requests: Vec<_> = server.raw_requests.try_iter().collect();
        assert_eq!(requests.len(), 2);
        assert_eq!(
            requests[1].0,
            format!("/bot{}/setMessageReaction", test_token())
        );
        assert!(requests[1].1.starts_with("POST "));
        assert_eq!(
            serde_json::from_slice::<Value>(&requests[1].2).unwrap(),
            json!({
                "chat_id": 42,
                "message_id": 8,
                "reaction": [{"type": "emoji", "emoji": emoji}],
                "is_big": false,
            })
        );
    }
}

#[test]
fn input_acknowledgement_rejects_failures_without_retry() {
    for outcome in [InputOutcome::Accepted, InputOutcome::Rejected] {
        for reply in [
            reply(200, json!({"ok": true, "result": false})),
            reply(200, json!({"ok": true, "result": {}})),
            reply(400, json!({"ok": false, "error_code": 400})),
            reply(200, json!({"ok": false, "error_code": 400})),
            reply(
                429,
                json!({"ok": false, "error_code": 429, "parameters": {"retry_after": 0}}),
            ),
            reply(
                200,
                json!({"ok": false, "error_code": 429, "parameters": {"retry_after": 0}}),
            ),
            octets(b"invalid json".to_vec()),
            Reply {
                disconnect: true,
                ..octets(Vec::new())
            },
            Reply {
                delay: Duration::from_secs(1),
                ..reply(200, json!({"ok": true, "result": true}))
            },
        ] {
            let server = Server::new(vec![identity(), reply]);
            let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
            bot.client.request_timeout = Duration::from_millis(500);
            let error = bot
                .acknowledge_input(&destination(), "8", outcome)
                .unwrap_err();
            let error = format!("{error:#}");
            assert!(!error.contains(&test_token()) && !error.contains("http"));
            assert_eq!(
                server
                    .requests()
                    .iter()
                    .map(|(method, _)| method.as_str())
                    .collect::<Vec<_>>(),
                ["getMe", "setMessageReaction"]
            );
        }
    }
}

#[test]
fn input_acknowledgement_validates_target_before_network() {
    let server = Server::new(vec![identity()]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    for outcome in [InputOutcome::Accepted, InputOutcome::Rejected] {
        for id in ["", "0", "-1", "08", "+8", " 8", "9223372036854775808"] {
            assert!(
                bot.acknowledge_input(&destination(), id, outcome).is_err(),
                "{id}"
            );
        }
        let mut invalid = vec![destination(); 4];
        invalid[0].channel = "43".into();
        invalid[1].group = Some("7".into());
        invalid[2].thread = Some("0".into());
        invalid[3].thread = Some("07".into());
        for destination in invalid {
            assert!(bot.acknowledge_input(&destination, "8", outcome).is_err());
        }
    }
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn incoming_message_id_excludes_untrusted_updates_and_callback_prompts() {
    let callback = decode_update(
        &json!({"update_id": 900, "callback_query": callback_query()}),
        42,
        "123",
    )
    .unwrap();
    assert!(callback.authorized);
    assert_eq!(callback.callback.unwrap().message_id, "8");
    assert!(callback.message_id.is_none());
    for id in [Value::Null, json!(0), json!(-1), json!("8"), json!(1.5)] {
        let mut message = message();
        message["message_id"] = id;
        let incoming =
            decode_update(&json!({"update_id": 900, "message": message}), 42, "123").unwrap();
        assert_eq!(incoming.sequence, 900);
        assert!(!incoming.authorized);
        assert!(incoming.message_id.is_none());
    }
    let mut reply = message();
    let mut original = message();
    original["message_id"] = json!(99);
    reply["reply_to_message"] = original;
    let incoming = decode_update(&json!({"update_id": 900, "message": reply}), 42, "123").unwrap();
    assert!(incoming.authorized);
    assert_eq!(incoming.message_id.as_deref(), Some("8"));
}

use vendetta_chat_router::testing::http::{self, Reply};

/// `status` with `body`, as the loopback Bot API answers.
fn reply(status: u16, body: Value) -> Reply {
    Reply {
        status,
        ..octets(serde_json::to_vec(&body).unwrap())
    }
}

fn octets(body: Vec<u8>) -> Reply {
    Reply::bytes(body, "application/octet-stream")
}

/// The loopback Bot API: `replies` in turn, then 500s.
struct Server {
    endpoint: String,
    requests: mpsc::Receiver<(String, Value)>,
    raw_requests: mpsc::Receiver<(String, String, Vec<u8>)>,
    _http: http::Server,
}

impl Server {
    fn new(replies: Vec<Reply>) -> Self {
        let (captured, requests) = mpsc::channel();
        let (raw_captured, raw_requests) = mpsc::channel();
        let mut replies: VecDeque<_> = replies.into();
        let http = http::Server::new(move |request| {
            let method = request.path.rsplit('/').next().unwrap().to_owned();
            let _ = captured.send((method, request.json()));
            let _ = raw_captured.send((
                request.path.clone(),
                request.headers.clone(),
                request.body.clone(),
            ));
            replies
                .pop_front()
                .unwrap_or_else(|| reply(500, json!({"ok": false})))
        });
        Self {
            endpoint: http.endpoint.clone(),
            requests,
            raw_requests,
            _http: http,
        }
    }

    fn connect(&self, stop: Arc<AtomicBool>) -> Telegram {
        Telegram::connect_for_test(&settings(), stop, &self.endpoint, &test_token()).unwrap()
    }

    fn requests(&self) -> Vec<(String, Value)> {
        self.requests.try_iter().collect()
    }
}

fn settings() -> TelegramSettings {
    TelegramSettings {
        owner_id: 42,
        token: vendetta_credentials::TokenSource::Env {
            env: "VENDETTA_TEST_TELEGRAM_TOKEN".to_owned(),
        },
    }
}

fn test_token() -> String {
    format!("123:{}", "x".repeat(35))
}

fn identity() -> Reply {
    reply(
        200,
        json!({"ok": true, "result": {"id": 123, "is_bot": true, "has_topics_enabled": true}}),
    )
}

fn sent() -> Reply {
    reply(
        200,
        json!({"ok": true, "result": {"message_id": 8, "chat": {"id": 42}, "message_thread_id": 7}}),
    )
}

fn destination() -> Destination {
    Destination {
        channel: "42".to_owned(),
        thread: Some("7".to_owned()),
        group: None,
    }
}

fn message() -> Value {
    json!({"message_id": 8, "message_thread_id": 7, "date": 1, "chat": {"id": 42, "type": "private"}, "from": {"id": 42, "is_bot": false}, "text": "owner request"})
}

#[test]
fn core_events_cut_a_long_poll_short_and_its_reply_is_used_once() {
    let mut slow = reply(
        200,
        json!({"ok": true, "result": [{"update_id": 10, "message": message()}]}),
    );
    slow.delay = Duration::from_secs(5);
    let server = Server::new(vec![identity(), slow]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    let inbox = Arc::new(Inbox::default());
    bot.set_inbox(inbox.clone());
    let pusher = {
        let inbox = inbox.clone();
        thread::spawn(move || {
            // sleep-ok: lets the long poll get under way first; the stand-in server cannot signal it here
            thread::sleep(Duration::from_millis(50));
            inbox.push(vendetta_protocol::Event::Agents);
        })
    };
    let started = Instant::now();
    assert!(bot.poll(Some(10), &[], &[]).unwrap().is_empty());
    // Not cut short, the poll would wait the reply's 5 s.
    assert!(started.elapsed() < Duration::from_secs(3));
    pusher.join().unwrap();
    inbox.take();
    // The same offset reuses the request already in flight.
    let updates = bot.poll(Some(10), &[], &[]).unwrap();
    assert_eq!(
        updates
            .iter()
            .map(|update| update.sequence)
            .collect::<Vec<_>>(),
        [10]
    );
    let polls = server
        .requests()
        .into_iter()
        .filter(|(method, _)| method == "getUpdates")
        .count();
    assert_eq!(polls, 1);
}

/// A message still owed holds where the polls begin, and is given again after a restart; one that
/// many updates have passed holds nothing.
#[test]
fn telegram_keeps_an_owed_message_and_gives_it_again() {
    let update = |id: i64| json!({"update_id": id, "message": message()});
    let page = |updates: Vec<Value>| reply(200, json!({"ok": true, "result": updates}));
    let server = Server::new(vec![
        identity(),
        page(vec![update(10), update(11)]),
        page(vec![]),
        page(vec![]),
    ]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    bot.keep(&[10]);
    assert!(bot.input_lost(&destination(), "8", "").is_err());
    let updates = bot.poll(Some(11), &[], &[]).unwrap();
    let new: Vec<_> = updates.iter().map(|update| update.sequence).collect();
    assert_eq!(new, [11]);
    let Lost::Here(kept) = bot.input_lost(&destination(), "8", "").unwrap() else {
        panic!("not kept")
    };
    assert_eq!(
        (kept.sequence, kept.text.as_deref()),
        (10, Some("owner request"))
    );
    assert_eq!(kept.request.as_deref(), Some("telegram-123-42-8"));
    bot.poll(Some(10 + KEPT), &[], &[]).unwrap();
    bot.poll(Some(11 + KEPT), &[], &[]).unwrap();
    bot.keep(&[]);
    assert!(matches!(
        bot.input_lost(&destination(), "8", "").unwrap(),
        Lost::Gone
    ));
    let requests = server.requests().into_iter();
    let from: Vec<_> = requests
        .filter(|(method, _)| method == "getUpdates")
        .map(|(_, payload)| payload["offset"].clone())
        .collect();
    assert_eq!(from, [json!(10), json!(10), json!(11 + KEPT)]);
}

/// An album's members come under one id, any other message under its own, within what a worker takes.
#[test]
fn a_message_has_the_same_request_whenever_it_comes() {
    let mut member = message();
    member["media_group_id"] = json!("13579");
    assert_eq!(
        request_of("123", &member).unwrap(),
        "telegram-123-42-g13579"
    );
    member["message_id"] = json!(9);
    assert_eq!(
        request_of("123", &member).unwrap(),
        "telegram-123-42-g13579"
    );
    member["media_group_id"] = json!("a/b");
    assert_eq!(request_of("123", &member), None);
}

#[test]
fn polling_keeps_sequences_but_only_accepts_owner_text() {
    let mut variants = vec![message(); 8];
    variants[1]["from"]["id"] = json!(43);
    variants[2]["from"]["is_bot"] = json!(true);
    variants[3]["chat"]["type"] = json!("supergroup");
    variants[4]["chat"]["id"] = json!(43);
    variants[5]["sender_chat"] = json!({"id": 42});
    variants[6]["photo"] = json!([{"file_id": "media"}]);
    variants[7]["forum_topic_created"] = json!({"name": "service"});
    let mut updates: Vec<_> = variants
        .into_iter()
        .enumerate()
        .map(|(index, message)| json!({"update_id": index as i64 + 10, "message": message}))
        .collect();
    updates.push(json!({"update_id": 18, "edited_message": message()}));
    updates.push(
        json!({"update_id": 19, "callback_query": {"message": message(), "data": "never execute"}}),
    );
    let server = Server::new(vec![
        identity(),
        reply(200, json!({"ok": true, "result": updates})),
        reply(200, json!({"ok": true, "result": []})),
    ]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    let updates = bot.poll(None, &[], &[]).unwrap();
    assert_eq!(
        updates
            .iter()
            .map(|update| update.sequence)
            .collect::<Vec<_>>(),
        (10..20).collect::<Vec<_>>()
    );
    assert_eq!(updates[0].destination, destination());
    assert_eq!(updates[0].text.as_deref(), Some("owner request"));
    assert!(updates[0].authorized);
    assert_eq!(updates[0].message_id.as_deref(), Some("8"));
    assert!(
        updates[1..]
            .iter()
            .all(|update| update.message_id.is_none())
    );
    assert!(
        updates[1..]
            .iter()
            .all(|update| !update.authorized && update.text.is_none())
    );
    bot.poll(Some(20), &[], &[]).unwrap();
    let requests = server.requests();
    assert!(requests[1].1.get("offset").is_none());
    assert_eq!(requests[2].1["offset"], 20);
    assert!(
        requests
            .iter()
            .all(|(_, payload)| payload.get("drop_pending_updates").is_none())
    );
}

#[test]
fn lost_rename_receipt_is_uncertain_and_cannot_be_confirmed_or_replayed() {
    let server = Server::new(vec![
        identity(),
        Reply {
            disconnect: true,
            ..reply(200, json!({"ok": true, "result": true}))
        },
    ]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    assert_eq!(
        bot.rename(&destination(), "updated name").unwrap(),
        RenameOutcome::Uncertain
    );
    assert!(!bot.confirm_rename(&destination(), "updated name").unwrap());
    assert_eq!(
        server
            .requests()
            .iter()
            .map(|request| request.0.as_str())
            .collect::<Vec<_>>(),
        ["getMe", "editForumTopic"]
    );
}

#[test]
fn lifecycle_and_send_cannot_escape_owner_or_topic() {
    let server = Server::new(vec![
        identity(),
        reply(200, json!({"ok": true, "result": {"message_thread_id": 7}})),
        reply(200, json!({"ok": true, "result": true})),
        sent(),
        reply(200, json!({"ok": true, "result": true})),
    ]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    let topic = bot.create("work", None).unwrap();
    assert_eq!(topic, destination());
    assert_eq!(
        bot.rename(&topic, "renamed").unwrap(),
        RenameOutcome::Applied
    );
    let mut rendered = bot
        .render("<b>literal</b>", Format::Plain)
        .unwrap()
        .remove(0);
    rendered.payload["chat_id"] = json!(900);
    rendered.payload["message_thread_id"] = json!(900);
    rendered.payload["parse_mode"] = json!("HTML");
    bot.send(&topic, &rendered).unwrap();
    bot.delete_topic(&topic).unwrap();
    let forbidden = Destination {
        channel: "900".to_owned(),
        thread: topic.thread.clone(),
        group: None,
    };
    assert!(bot.send(&forbidden, &rendered).is_err());
    assert!(bot.rename(&forbidden, "not allowed").is_err());
    assert!(bot.delete_topic(&forbidden).is_err());
    assert!(
        bot.delete_topic(&Destination {
            channel: "42".into(),
            thread: None,
            group: None,
        })
        .is_err()
    );
    let requests = server.requests();
    assert_eq!(
        requests
            .iter()
            .map(|request| request.0.as_str())
            .collect::<Vec<_>>(),
        [
            "getMe",
            "createForumTopic",
            "editForumTopic",
            "sendMessage",
            "deleteForumTopic"
        ]
    );
    assert!(
        requests[1..]
            .iter()
            .all(|(_, payload)| payload["chat_id"] == 42)
    );
    assert!(
        requests[2..]
            .iter()
            .all(|(_, payload)| payload["message_thread_id"] == 7)
    );
    assert_eq!(requests[3].1["text"], "<b>literal</b>");
    assert!(requests[3].1.get("parse_mode").is_none());
}

#[test]
fn topic_deletion_never_retries_a_failed_request() {
    for failure in [
        reply(
            429,
            json!({"ok":false,"error_code":429,"parameters":{"retry_after":1}}),
        ),
        Reply {
            disconnect: true,
            ..reply(200, json!({"ok":true,"result":true}))
        },
        reply(200, json!({"ok":true,"result":false})),
    ] {
        let server = Server::new(vec![
            identity(),
            failure,
            reply(200, json!({"ok":true,"result":true})),
        ]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        assert!(bot.delete_topic(&destination()).is_err());
        assert_eq!(
            server
                .requests()
                .iter()
                .filter(|(name, _)| name == "deleteForumTopic")
                .count(),
            1
        );
    }
}

#[test]
fn clears_only_tracked_keyboard_and_accepts_already_cleared_receipt() {
    let server = Server::new(vec![
        identity(),
        sent(),
        sent(),
        reply(
            400,
            json!({"ok":false,"error_code":400,"description":"Bad Request: message is not modified"}),
        ),
    ]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    let mut menu = bot.render("Choose", Format::Question).unwrap().remove(0);
    menu.payload["reply_markup"] =
        json!({"inline_keyboard":[[{"text":"One","callback_data":"q:opaque"}]]});
    let id = bot.send_tracked(&destination(), &menu).unwrap();
    bot.clear_keyboard(&destination(), &id).unwrap();
    bot.clear_keyboard(&destination(), &id).unwrap();
    let requests = server.requests();
    assert_eq!(
        requests[2],
        (
            "editMessageReplyMarkup".into(),
            json!({
                "chat_id":42,"message_id":8,"reply_markup":{"inline_keyboard":[]},
            })
        )
    );
    assert_eq!(requests[3], requests[2]);
}

#[test]
fn messages_into_a_muted_agents_topic_arrive_without_a_sound() {
    let server = Server::new(vec![
        identity(),
        sent(),
        sent(),
        sent(),
        sent(),
        sent(),
        sent(),
    ]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    let text = bot.render("Done.", Format::Markdown).unwrap().remove(0);
    bot.send(&destination(), &text).unwrap();
    bot.set_chats(&[super::super::Chat {
        early_keys: Vec::new(),
        process_key_spent: false,
        destination: destination(),
        conversation_key: "conversation-a".into(),
        provider: String::new(),
        muted: true,
        kept: false,
        ephemeral: false,
        deletes_ms: None,
        picture: None,
        sandbox: None,
        worker: None,
        local: false,
        checkout: None,
        declared: None,
        shared: None,
        shares: Vec::new(),
        reload_pending: false,
        stale_ms: None,
        master: false,
        managers: Vec::new(),
        ended: None,
        limit_resets_ms: None,
        stopping_ms: None,
        stale_build: None,
        background: None,
        turn_started_ms: None,
        permission_mode: None,
        deletion: None,
    }]);
    bot.send(&destination(), &text).unwrap();
    bot.request_reply(&destination(), "Which one?").unwrap();
    let image = Image::from_bytes(png()).unwrap();
    bot.send_image(&destination(), &image, None).unwrap();
    // So does a quiet turn's message anywhere, while the router says so.
    bot.set_chats(&[]);
    bot.set_quiet(true);
    bot.send(&destination(), &text).unwrap();
    bot.set_quiet(false);
    bot.send(&destination(), &text).unwrap();
    let requests = server.requests();
    assert!(requests[1].1.get("disable_notification").is_none());
    assert_eq!(requests[2].1["disable_notification"], true);
    assert_eq!(requests[3].1["disable_notification"], true);
    assert_eq!(requests[5].1["disable_notification"], true);
    assert!(requests[6].1.get("disable_notification").is_none());
    let raw: Vec<_> = server.raw_requests.try_iter().collect();
    let body = String::from_utf8_lossy(&raw[4].2);
    assert!(
        body.contains("name=\"disable_notification\"\r\n\r\ntrue\r\n"),
        "{body}"
    );
}

#[test]
fn an_approval_into_a_muted_agents_topic_sounds_unless_its_turn_is_quiet() {
    let server = Server::new(vec![identity(), sent(), sent(), sent()]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    let text = bot
        .render("Agent needs approval.", Format::Plain)
        .unwrap()
        .remove(0);
    bot.set_chats(&[super::super::Chat {
        early_keys: Vec::new(),
        process_key_spent: false,
        destination: destination(),
        conversation_key: "conversation-a".into(),
        provider: String::new(),
        muted: true,
        kept: false,
        ephemeral: false,
        deletes_ms: None,
        picture: None,
        sandbox: None,
        worker: None,
        local: false,
        checkout: None,
        declared: None,
        shared: None,
        shares: Vec::new(),
        reload_pending: false,
        stale_ms: None,
        master: false,
        managers: Vec::new(),
        ended: None,
        limit_resets_ms: None,
        stopping_ms: None,
        stale_build: None,
        background: None,
        turn_started_ms: None,
        permission_mode: None,
        deletion: None,
    }]);
    bot.set_alerting(true);
    bot.send(&destination(), &text).unwrap();
    bot.set_quiet(true);
    bot.send(&destination(), &text).unwrap();
    bot.set_quiet(false);
    bot.set_alerting(false);
    bot.send(&destination(), &text).unwrap();
    let requests = server.requests();
    assert!(requests[1].1.get("disable_notification").is_none());
    assert_eq!(requests[2].1["disable_notification"], true);
    assert_eq!(requests[3].1["disable_notification"], true);
}

#[test]
fn tracked_send_receipt_pins_progress_edit_to_message_and_chat() {
    let server = Server::new(vec![identity(), sent(), sent()]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    let initial = bot
        .render_progress("> Considering **30°**.\n\n> Comparing.\n\nChecking.")
        .unwrap();
    let id = bot.send_tracked(&destination(), &initial).unwrap();
    assert_eq!(id, "8");
    let progress = bot
        .render_progress(
            "> Try **45°**.\n\n> Then verify.\n\nUse `1 mm`; [details](https://example.org).",
        )
        .unwrap();
    bot.edit(&destination(), &id, &progress).unwrap();
    let requests = server.requests();
    assert_eq!(requests[1].0, "sendMessage");
    assert_eq!(requests[1].1["chat_id"], 42);
    assert_eq!(requests[1].1["message_thread_id"], 7);
    assert_eq!(
        requests[1].1["text"],
        "Considering 30°.\n\nComparing.\n\nChecking."
    );
    assert_eq!(
        requests[1].1["entities"],
        json!([
            {"type":"blockquote","offset":0,"length":28},
            {"type":"bold","offset":12,"length":3}
        ])
    );
    assert_eq!(
        requests[2],
        (
            "editMessageText".to_owned(),
            json!({
                "chat_id": 42,
                "message_id": 8,
                "text": "Try 45°.\n\nThen verify.\n\nUse 1 mm; details.",
                "entities": [
                    {"type":"blockquote","offset":0,"length":22},
                    {"type":"bold","offset":4,"length":3},
                    {"type":"code","offset":28,"length":4},
                    {"type":"text_link","offset":34,"length":7,"url":"https://example.org"}
                ],
                "link_preview_options": {"is_disabled": true},
            })
        )
    );
}

#[test]
fn tracked_sends_reject_malformed_or_misdirected_receipts() {
    for result in [
        json!(true),
        json!({"message_id": 0, "chat": {"id": 42}, "message_thread_id": 7}),
        json!({"message_id": "8", "chat": {"id": 42}, "message_thread_id": 7}),
        json!({"message_id": 8, "chat": {"id": 43}, "message_thread_id": 7}),
        json!({"message_id": 8, "chat": {"id": 42}, "message_thread_id": 9}),
        json!({"message_id": 8, "chat": {"id": 42}}),
    ] {
        let server = Server::new(vec![
            identity(),
            reply(200, json!({"ok": true, "result": result})),
        ]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let progress = bot.render_progress("working").unwrap();
        let error = bot.send_tracked(&destination(), &progress).unwrap_err();
        assert!(error.to_string().contains("outcome may be uncertain"));
        assert_eq!(server.requests().len(), 2);
    }
}

#[test]
fn edits_reject_wrong_message_chat_topic_and_nonmessage_receipts() {
    for result in [
        json!(true),
        json!({"message_id": 9, "chat": {"id": 42}, "message_thread_id": 7}),
        json!({"message_id": 8, "chat": {"id": 43}, "message_thread_id": 7}),
        json!({"message_id": 8, "chat": {"id": 42}, "message_thread_id": 9}),
        json!({"message_id": 8, "chat": {"id": 42}}),
    ] {
        let server = Server::new(vec![
            identity(),
            reply(200, json!({"ok": true, "result": result})),
        ]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let progress = bot.render_progress("working").unwrap();
        let error = bot.edit(&destination(), "8", &progress).unwrap_err();
        assert!(error.to_string().contains("outcome may be uncertain"));
        let requests = server.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[1].0, "editMessageText");
    }
}

#[test]
fn edits_reject_unsafe_payloads_and_targets_before_network_mutation() {
    let server = Server::new(vec![identity()]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    let progress = bot.render_progress("working").unwrap();
    for id in ["0", "-1", "08", "+8", "8 ", "9223372036854775808"] {
        assert!(bot.edit(&destination(), id, &progress).is_err());
    }
    let mut forbidden = destination();
    forbidden.channel = "43".to_owned();
    assert!(bot.edit(&forbidden, "8", &progress).is_err());
    forbidden = destination();
    forbidden.thread = Some("07".to_owned());
    assert!(bot.edit(&forbidden, "8", &progress).is_err());
    for (key, value) in [
        ("chat_id", json!(43)),
        ("message_thread_id", json!(9)),
        ("message_id", json!(9)),
        ("parse_mode", json!("HTML")),
        ("reply_markup", json!({"inline_keyboard": []})),
        ("entities", json!("not an entity array")),
        ("link_preview_options", json!({"is_disabled": false})),
        ("text", json!("")),
        (
            "text",
            json!("\u{1f680}".repeat(rendering::MAX_UNITS / 2 + 1)),
        ),
    ] {
        let mut invalid = bot.render_progress("working").unwrap();
        invalid.payload[key] = value;
        assert!(bot.edit(&destination(), "8", &invalid).is_err());
    }
    assert_eq!(server.requests().len(), 1);
}

/// A secret card that was hidden comes back with its buttons.
#[test]
fn an_edit_carries_buttons() {
    let result = json!({"message_id": 8, "chat": {"id": 42}, "message_thread_id": 7});
    let server = Server::new(vec![
        identity(),
        reply(200, json!({"ok": true, "result": result})),
    ]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    let markup = json!({"inline_keyboard": [[{"text": "Deny", "callback_data": "sr:t:deny"}]]});
    let mut card = bot.render_progress("card").unwrap();
    card.payload["reply_markup"] = markup.clone();
    bot.edit(&destination(), "8", &card).unwrap();
    assert_eq!(server.requests()[1].1["reply_markup"], markup);
}

#[test]
fn only_exact_not_modified_edit_responses_are_idempotent_success() {
    for description in [
        "Bad Request: message is not modified",
        "Bad Request: message is not modified: specified new message content and reply markup are exactly the same as a current content and reply markup of the message",
    ] {
        let server = Server::new(vec![
            identity(),
            reply(
                400,
                json!({"ok": false, "error_code": 400, "description": description}),
            ),
        ]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let progress = bot.render_progress("working").unwrap();
        bot.edit(&destination(), "8", &progress).unwrap();
        let requests = server.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[1].0, "editMessageText");
    }
    for (status, code, description) in [
        (
            400,
            400,
            "Bad Request: message is not modified; other error",
        ),
        (500, 400, "Bad Request: message is not modified"),
        (400, 403, "Bad Request: message is not modified"),
    ] {
        let server = Server::new(vec![
            identity(),
            reply(
                status,
                json!({"ok": false, "error_code": code, "description": description}),
            ),
        ]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let progress = bot.render_progress("working").unwrap();
        assert!(bot.edit(&destination(), "8", &progress).is_err());
        assert_eq!(server.requests().len(), 2);
    }
    let server = Server::new(vec![
        identity(),
        reply(
            400,
            json!({"ok": false, "error_code": 400, "description": "Bad Request: message is not modified"}),
        ),
    ]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    let progress = bot.render_progress("working").unwrap();
    assert!(bot.send_tracked(&destination(), &progress).is_err());
    assert_eq!(server.requests().len(), 2);
}

#[test]
fn edit_refusals_say_whether_the_message_is_gone_or_nothing_was_sent() {
    for (status, description, gone) in [
        (400, "Bad Request: message to edit not found", true),
        (400, "Bad Request: message can't be edited", true),
        (400, "Bad Request: MESSAGE_TOO_LONG", true),
        (400, "Bad Request: message thread not found", false),
        (403, "Forbidden: bot was blocked by the user", false),
    ] {
        let server = Server::new(vec![
            identity(),
            reply(
                status,
                json!({"ok": false, "error_code": status, "description": description}),
            ),
        ]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let progress = bot.render_progress("working").unwrap();
        let error = bot.edit(&destination(), "8", &progress).unwrap_err();
        assert_eq!(
            error.downcast_ref::<crate::MessageGone>().is_some(),
            gone,
            "{description}"
        );
        assert_eq!(
            error.downcast_ref::<crate::Refused>().is_some(),
            !gone,
            "{description}"
        );
        assert_eq!(server.requests().len(), 2);
    }
    // A send is never told its message is gone: nothing was sent.
    let server = Server::new(vec![
        identity(),
        reply(
            400,
            json!({"ok": false, "error_code": 400, "description": "Bad Request: message to edit not found"}),
        ),
    ]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    let progress = bot.render_progress("working").unwrap();
    let error = bot.send_tracked(&destination(), &progress).unwrap_err();
    assert!(error.downcast_ref::<crate::MessageGone>().is_none());
    assert!(error.downcast_ref::<crate::Refused>().is_some());
}

#[test]
fn uncertain_edits_are_redacted_and_never_replayed_or_sent_as_new() {
    let marker = "private-progress-and-untrusted-response";
    let disconnected = Reply {
        disconnect: true,
        ..sent()
    };
    let malformed = Reply {
        body: format!("<html>{marker}</html>").into_bytes(),
        ..sent()
    };
    for reply in [
        disconnected,
        malformed,
        reply(500, json!({"ok": false, "description": marker})),
        reply(200, json!({"ok": true, "result": null})),
    ] {
        let server = Server::new(vec![identity(), reply]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let progress = bot.render_progress(marker).unwrap();
        let error = format!(
            "{:#}",
            bot.edit(&destination(), "8", &progress).unwrap_err()
        );
        assert!(error.contains("outcome may be uncertain"));
        assert!(!error.contains(marker));
        assert!(!error.contains(&test_token()));
        assert!(!error.contains("http"));
        let requests = server.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[1].0, "editMessageText");
    }
}

#[test]
fn uncertain_sends_never_retry_and_never_expose_response_data() {
    let marker = "untrusted-response-and-private-prompt";
    let mut disconnected = reply(200, json!({}));
    disconnected.disconnect = true;
    let malformed = Reply {
        body: format!("<html>{marker}</html>").into_bytes(),
        ..reply(200, json!({}))
    };
    let oversized = Reply {
        body: vec![b'x'; MAX_RESPONSE as usize + 1],
        ..reply(200, json!({}))
    };
    for reply in [
        reply(500, json!({"ok": false, "description": marker})),
        reply(200, json!({"ok": true, "result": {}})),
        malformed,
        disconnected,
        oversized,
    ] {
        let server = Server::new(vec![identity(), reply]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let rendered = bot.render(marker, Format::Plain).unwrap().remove(0);
        let error = format!("{:#}", bot.send(&destination(), &rendered).unwrap_err());
        assert!(!error.contains(marker));
        assert!(!error.contains(&test_token()));
        assert!(!error.contains("http"));
        assert_eq!(server.requests().len(), 2);
    }
}

#[test]
fn uncertain_topic_creation_does_not_duplicate_topics() {
    for reply in [
        reply(500, json!({"ok": false})),
        reply(200, json!({"ok": true, "result": {}})),
    ] {
        let server = Server::new(vec![identity(), reply]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        assert!(bot.create("topic", None).is_err());
        assert_eq!(
            server
                .requests()
                .iter()
                .filter(|request| request.0 == "createForumTopic")
                .count(),
            1
        );
    }
}

#[test]
fn explicit_rate_limit_retries_once_and_shutdown_prevents_retry() {
    let limited = || {
        reply(
            429,
            json!({"ok": false, "error_code": 429, "parameters": {"retry_after": 0}}),
        )
    };
    let server = Server::new(vec![identity(), limited(), sent()]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    let rendered = bot.render("message", Format::Plain).unwrap().remove(0);
    bot.send(&destination(), &rendered).unwrap();
    let requests = server.requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[1], requests[2]);

    let stop = Arc::new(AtomicBool::new(false));
    let mut response = limited();
    response.stop = Some(stop.clone());
    let server = Server::new(vec![identity(), response]);
    let mut bot = server.connect(stop);
    assert!(bot.send(&destination(), &rendered).is_err());
    assert_eq!(server.requests().len(), 2);
}

#[test]
fn repeated_or_long_rate_limits_do_not_loop_or_sleep_unboundedly() {
    let limited = |delay| {
        reply(
            429,
            json!({"ok": false, "error_code": 429, "parameters": {"retry_after": delay}}),
        )
    };
    let server = Server::new(vec![identity(), limited(0), limited(0)]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    assert!(bot.create("topic", None).is_err());
    assert_eq!(server.requests().len(), 3);
    let server = Server::new(vec![identity(), limited(60)]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    let start = Instant::now();
    assert!(bot.create("topic", None).is_err());
    // Obeyed, the rate limit would sleep 60 s.
    assert!(start.elapsed() < Duration::from_secs(10));
    assert_eq!(server.requests().len(), 2);
}

#[test]
fn explicit_refusals_are_distinguished_from_uncertain_outcomes() {
    let refused = |error: &anyhow::Error| {
        error
            .downcast_ref::<crate::Refused>()
            .map(|refused| refused.retry_after)
    };
    let server = Server::new(vec![
        identity(),
        reply(
            429,
            json!({"ok": false, "error_code": 429, "parameters": {"retry_after": 60}}),
        ),
        reply(
            400,
            json!({"ok": false, "error_code": 400, "description": "Bad Request: IMAGE_PROCESS_FAILED\n"}),
        ),
        reply(502, json!({"ok": false, "error_code": 502})),
    ]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    let rendered = bot.render("message", Format::Plain).unwrap().remove(0);
    let error = bot.send(&destination(), &rendered).unwrap_err();
    assert_eq!(refused(&error), Some(Some(Duration::from_secs(60))));
    let error = bot.send(&destination(), &rendered).unwrap_err();
    assert_eq!(refused(&error), Some(None));
    let line = crate::diagnostic(&error);
    assert!(line.contains("IMAGE_PROCESS_FAILED") && !line.contains('\n'));
    let error = bot.send(&destination(), &rendered).unwrap_err();
    assert_eq!(refused(&error), None);
    assert_eq!(server.requests().len(), 4);
}

#[test]
fn stalled_http_response_obeys_total_deadline() {
    let reply = Reply {
        delay: Duration::from_secs(30),
        ..sent()
    };
    let server = Server::new(vec![identity(), reply]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    bot.client.request_timeout = Duration::from_millis(500);
    let rendered = bot.render("message", Format::Plain).unwrap().remove(0);
    let start = Instant::now();
    assert!(bot.send(&destination(), &rendered).is_err());
    assert!(start.elapsed() < Duration::from_secs(10));
    assert_eq!(server.requests().len(), 2);
}

#[test]
fn mismatched_bot_identity_and_negative_offsets_fail_closed() {
    let server = Server::new(vec![reply(
        200,
        json!({"ok": true, "result": {"id": 999, "is_bot": true, "has_topics_enabled": true}}),
    )]);
    assert!(
        Telegram::connect_for_test(
            &settings(),
            Arc::new(AtomicBool::new(false)),
            &server.endpoint,
            &test_token()
        )
        .is_err()
    );
    let server = Server::new(vec![identity()]);
    let stop = Arc::new(AtomicBool::new(false));
    let mut bot = server.connect(stop.clone());
    assert!(bot.poll(Some(-1), &[], &[]).is_err());
    stop.store(true, Ordering::Relaxed);
    assert!(bot.create("topic", None).is_err());
    assert_eq!(server.requests().len(), 1);
}

fn png() -> Vec<u8> {
    base64::engine::general_purpose::STANDARD
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=")
            .unwrap()
}

fn photo_size(id: &str, width: u64, height: u64) -> Value {
    json!({"file_id": id, "file_unique_id": "unique", "file_size": png().len(), "width": width, "height": height})
}

fn photo_message() -> Value {
    let mut message = message();
    message.as_object_mut().unwrap().remove("text");
    // Largest actual PhotoSize need not be the last entry.
    message["photo"] = json!([
        photo_size("thumbnail", 32, 32),
        photo_size("original", 640, 480),
        photo_size("preview", 64, 64)
    ]);
    message
}

fn file_info(path: &str) -> Value {
    json!({"file_id": "original", "file_unique_id": "unique", "file_size": png().len(), "file_path": path})
}

fn file_reply(info: Value) -> Reply {
    reply(200, json!({"ok": true, "result": info}))
}

fn photo() -> RemotePhoto {
    api::remote_photo(&file_info("photos/image.png")).unwrap()
}

fn callback_query() -> Value {
    let mut message = message();
    message["from"] = json!({"id": 123, "is_bot": true});
    message["reply_markup"] =
        json!({"inline_keyboard": [[{"text": "Choose", "callback_data": "opaque"}]]});
    json!({"id": "query", "from": {"id": 42, "is_bot": false}, "message": message, "chat_instance": "instance", "data": "opaque"})
}

fn wav() -> Vec<u8> {
    let length = 24_000_u32 * 2;
    let mut bytes = Vec::with_capacity(length as usize + 44);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(length + 36).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16_u32.to_le_bytes());
    bytes.extend_from_slice(&1_u16.to_le_bytes());
    bytes.extend_from_slice(&1_u16.to_le_bytes());
    bytes.extend_from_slice(&24_000_u32.to_le_bytes());
    bytes.extend_from_slice(&48_000_u32.to_le_bytes());
    bytes.extend_from_slice(&2_u16.to_le_bytes());
    bytes.extend_from_slice(&16_u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&length.to_le_bytes());
    bytes.resize(length as usize + 44, 0);
    bytes
}

fn voice_message() -> Value {
    let mut message = message();
    message.as_object_mut().unwrap().remove("text");
    message["voice"] = json!({
        "file_id": "voice-file", "file_unique_id": "voice-unique",
        "duration": 1, "mime_type": "audio/ogg", "file_size": 1024
    });
    message
}

fn document_message() -> Value {
    let mut message = message();
    message.as_object_mut().unwrap().remove("text");
    message["document"] = json!({
        "file_id": "original", "file_unique_id": "unique",
        "file_name": "../../$(touch forbidden)\nreport.PDF",
        "mime_type": "application/x-unknown\r\nuntrusted",
        "thumbnail": {"file_id": "never-download-this"}
    });
    message["caption"] = json!("Original\n\"quoted\" caption");
    message
}

#[test]
fn album_identity_survives_bad_media_but_not_author_or_topic_forgery() {
    for bad in ["file", "date", "message-id", "reply", "author", "topic"] {
        let mut message = document_message();
        message["media_group_id"] = json!("album-1");
        match bad {
            "file" => message["document"]["file_id"] = json!(""),
            "date" => message["date"] = json!(0),
            "message-id" => message["message_id"] = json!(0),
            "reply" => message["reply_to_message"] = json!({"document": {}, "from":{"id":43}}),
            "author" => message["from"]["id"] = json!(43),
            "topic" => message["message_thread_id"] = json!(-1),
            _ => unreachable!(),
        }
        let incoming = decode_update(&json!({"update_id":1,"message":message}), 42, "123").unwrap();
        if matches!(bad, "author" | "topic") {
            assert!(!incoming.authorized);
            assert!(incoming.media_group_id.is_none());
        } else {
            assert!(incoming.authorized);
            assert!(incoming.album_invalid);
            assert_eq!(incoming.media_group_id.as_deref(), Some("album-1"));
        }
    }
}

#[test]
fn documents_preserve_untrusted_metadata_and_accept_size_boundaries() {
    for size in [None, Some(0), Some(MAX_DOCUMENT_BYTES as u64)] {
        let mut message = document_message();
        if let Some(size) = size {
            message["document"]["file_size"] = json!(size);
        }
        let incoming = decode_update(&json!({"update_id":1,"message":message}), 42, "123").unwrap();
        assert!(incoming.authorized);
        assert_eq!(incoming.message_id.as_deref(), Some("8"));
        assert_eq!(
            incoming.text.as_deref(),
            Some("Original\n\"quoted\" caption")
        );
        assert!(incoming.photo.is_none());
        let document = incoming.document.unwrap();
        assert_eq!(document.id, "original");
        assert_eq!(document.unique_id, "unique");
        assert_eq!(document.size, size);
        assert_eq!(
            document.file_name.as_deref(),
            Some("../../$(touch forbidden)\nreport.PDF")
        );
        assert_eq!(
            document.mime_type.as_deref(),
            Some("application/x-unknown\r\nuntrusted")
        );
    }
    for (key, value) in [
        ("file_size", json!(MAX_DOCUMENT_BYTES + 1)),
        ("file_size", json!(-1)),
        ("file_size", Value::Null),
        ("file_id", json!("bad\nid")),
        ("file_unique_id", json!("")),
        ("file_name", json!(42)),
        ("mime_type", json!([])),
    ] {
        let mut message = document_message();
        message["document"][key] = value;
        let incoming = decode_update(&json!({"update_id":1,"message":message}), 42, "123").unwrap();
        assert!(!incoming.authorized, "{key}");
        assert!(incoming.document.is_none() && incoming.text.is_none());
    }
    let mut message = document_message();
    message["document"]
        .as_object_mut()
        .unwrap()
        .remove("mime_type");
    message["document"]
        .as_object_mut()
        .unwrap()
        .remove("file_name");
    let incoming = decode_update(&json!({"update_id":1,"message":message}), 42, "123").unwrap();
    let document = incoming.document.unwrap();
    assert!(document.file_name.is_none() && document.mime_type.is_none());
}

#[test]
fn document_replies_preserve_caption_with_mixed_media_and_reject_foreign_context() {
    for author in [
        json!({"id":42,"is_bot":false}),
        json!({"id":123,"is_bot":true}),
    ] {
        for mut current in [
            message(),
            photo_message(),
            voice_message(),
            document_message(),
        ] {
            let mut original = document_message();
            original["from"] = author.clone();
            current["reply_to_message"] = original;
            let incoming =
                decode_update(&json!({"update_id":1,"message":current}), 42, "123").unwrap();
            assert!(incoming.authorized);
            let reply = incoming.reply_document.unwrap();
            assert_eq!(reply.document.id, "original");
            assert_eq!(
                reply.caption.as_deref(),
                Some("Original\n\"quoted\" caption")
            );
        }
    }
    for boundary in [
        "owner", "bot", "chat", "topic", "size", "identity", "caption",
    ] {
        let mut original = document_message();
        match boundary {
            "owner" => original["from"]["id"] = json!(43),
            "bot" => original["from"] = json!({"id":999,"is_bot":true}),
            "chat" => original["chat"]["id"] = json!(43),
            "topic" => original["message_thread_id"] = json!(9),
            "size" => original["document"]["file_size"] = json!(MAX_DOCUMENT_BYTES + 1),
            "identity" => original["document"]["file_unique_id"] = json!(""),
            "caption" => original["caption"] = json!(false),
            _ => unreachable!(),
        }
        let mut current = document_message();
        current["reply_to_message"] = original;
        let incoming = decode_update(&json!({"update_id":1,"message":current}), 42, "123").unwrap();
        assert!(!incoming.authorized, "{boundary}");
        assert!(incoming.document.is_none() && incoming.text.is_none());
    }
}

#[test]
fn document_downloads_preserve_original_bytes_empty_files_and_exact_limit() {
    for bytes in [
        Vec::new(),
        b"PK\0\xff\nraw archive bytes".to_vec(),
        vec![0xa5; MAX_DOCUMENT_BYTES],
    ] {
        let mut info = file_info("documents/original.bin");
        info.as_object_mut().unwrap().remove("file_size");
        // Telegram may rotate file_id; stable unique identity must still match.
        info["file_id"] = json!("rotated-file");
        let server = Server::new(vec![identity(), file_reply(info), octets(bytes.clone())]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let document = api::remote_document(&document_message()["document"], None, None).unwrap();
        assert_eq!(bot.download_document(&document).unwrap(), bytes);
    }
}

#[test]
fn document_download_rejects_mismatch_declared_and_actual_oversize() {
    let document = api::remote_document(&document_message()["document"], None, None).unwrap();
    let server = Server::new(vec![identity()]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    let mut oversized = document.clone();
    oversized.size = Some(MAX_DOCUMENT_BYTES as u64 + 1);
    assert!(bot.download_document(&oversized).is_err());
    assert_eq!(server.requests().len(), 1);
    for (key, value) in [
        ("file_unique_id", json!("foreign")),
        ("file_id", json!("bad\nid")),
        ("file_size", json!(MAX_DOCUMENT_BYTES + 1)),
        ("file_path", json!("../escape")),
    ] {
        let mut info = file_info("documents/original.bin");
        info[key] = value;
        let server = Server::new(vec![identity(), file_reply(info)]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let error = bot.download_document(&document).unwrap_err().to_string();
        assert!(!error.contains(&test_token()) && !error.contains("http"));
        assert_eq!(server.requests().len(), 2);
    }
    for chunked in [false, true] {
        let mut info = file_info("documents/original.bin");
        info.as_object_mut().unwrap().remove("file_size");
        let server = Server::new(vec![
            identity(),
            file_reply(info),
            Reply {
                chunked,
                ..octets(vec![0; MAX_DOCUMENT_BYTES + 1])
            },
        ]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        assert!(bot.download_document(&document).is_err());
        assert_eq!(server.requests().len(), 3);
    }
}

fn voice() -> RemoteVoice {
    remote_voice(&voice_message()["voice"]).unwrap()
}

#[test]
fn photo_reply_retains_owner_image_and_caption_separately_from_new_text() {
    let mut original = photo_message();
    original["caption"] = json!("Original image description");
    let mut reply = message();
    reply["text"] = json!("Explain the highlighted part.");
    reply["reply_to_message"] = original;
    let incoming = decode_update(&json!({"update_id":1,"message":reply}), 42, "123").unwrap();
    assert!(incoming.authorized);
    assert_eq!(
        incoming.text.as_deref(),
        Some("Explain the highlighted part.")
    );
    let referenced = incoming.reply_photo.unwrap();
    assert_eq!(referenced.photo.id, "original");
    assert_eq!(referenced.photo.unique_id, "unique");
    assert_eq!(
        referenced.caption.as_deref(),
        Some("Original image description")
    );
    assert!(incoming.photo.is_none() && incoming.reply_voice.is_none());
    assert!(incoming.reply_to.is_none());
}

#[test]
fn photo_reply_retains_this_bots_image_and_a_distinct_new_image() {
    let mut original = photo_message();
    original["from"] = json!({"id":123,"is_bot":true});
    original["caption"] = json!("Generated image");
    original["reply_markup"] = json!({"inline_keyboard":[]});
    let mut reply = photo_message();
    reply["photo"][1]["file_id"] = json!("new-image");
    reply["caption"] = json!("Compare these images.");
    reply["reply_to_message"] = original;
    let incoming = decode_update(&json!({"update_id":1,"message":reply}), 42, "123").unwrap();
    assert!(incoming.authorized);
    assert_eq!(incoming.text.as_deref(), Some("Compare these images."));
    assert_eq!(incoming.photo.unwrap().id, "new-image");
    let referenced = incoming.reply_photo.unwrap();
    assert_eq!(referenced.photo.id, "original");
    assert_eq!(referenced.caption.as_deref(), Some("Generated image"));
    assert!(incoming.reply_to.is_none());
}

#[test]
fn photo_replies_accept_supported_image_documents_and_absent_captions() {
    for mime in ["image/jpeg", "image/png", "image/webp"] {
        let mut original = message();
        original.as_object_mut().unwrap().remove("text");
        original["document"] = file_info("documents/image");
        original["document"]["mime_type"] = json!(mime);
        original["document"]["thumbnail"] = photo_size("not-the-image", 64, 64);
        original["caption"] = json!("Document description");
        let mut reply = message();
        reply["reply_to_message"] = original;
        let incoming = decode_update(&json!({"update_id":1,"message":reply}), 42, "123").unwrap();
        assert!(incoming.authorized, "{mime}");
        let referenced = incoming.reply_photo.unwrap();
        assert_eq!(referenced.photo.id, "original", "{mime}");
        assert_eq!(referenced.caption.as_deref(), Some("Document description"));
        assert_eq!(incoming.text.as_deref(), Some("owner request"));
    }
    let mut reply = message();
    reply.as_object_mut().unwrap().remove("message_thread_id");
    let mut original = photo_message();
    original
        .as_object_mut()
        .unwrap()
        .remove("message_thread_id");
    reply["reply_to_message"] = original;
    let incoming = decode_update(&json!({"update_id":1,"message":reply}), 42, "123").unwrap();
    assert!(incoming.authorized);
    assert!(incoming.reply_photo.unwrap().caption.is_none());
}

#[test]
fn photo_reply_rejects_foreign_or_malformed_context_without_new_input_fallback() {
    for boundary in [
        "sender",
        "foreign_bot",
        "owner_bot",
        "bot_nonbot",
        "chat",
        "chat_type",
        "topic",
        "missing_topic",
        "message_id",
        "date",
        "edited",
        "service",
        "mixed_text",
        "mixed_voice",
        "mixed_document",
        "null_photo",
        "empty_photo",
        "dimensions",
        "file_id",
        "unique_id",
        "size",
        "caption_type",
        "caption_size",
        "null_document",
    ] {
        let mut original = photo_message();
        match boundary {
            "sender" => original["from"]["id"] = json!(43),
            "foreign_bot" => original["from"] = json!({"id":999,"is_bot":true}),
            "owner_bot" => original["from"]["is_bot"] = json!(true),
            "bot_nonbot" => original["from"] = json!({"id":123,"is_bot":false}),
            "chat" => original["chat"]["id"] = json!(43),
            "chat_type" => original["chat"]["type"] = json!("supergroup"),
            "topic" => original["message_thread_id"] = json!(99),
            "missing_topic" => {
                original
                    .as_object_mut()
                    .unwrap()
                    .remove("message_thread_id");
            }
            "message_id" => original["message_id"] = json!(0),
            "date" => original["date"] = json!(0),
            "edited" => original["edit_date"] = json!(123),
            "service" => original["forum_topic_created"] = json!({"name":"topic"}),
            "mixed_text" => original["text"] = json!("Ambiguous image"),
            "mixed_voice" => original["voice"] = voice_message()["voice"].clone(),
            "mixed_document" => original["document"] = file_info("documents/image"),
            "null_photo" => original["photo"] = Value::Null,
            "empty_photo" => original["photo"] = json!([]),
            "dimensions" => original["photo"][1]["width"] = json!(0),
            "file_id" => original["photo"][1]["file_id"] = json!(""),
            "unique_id" => original["photo"][1]["file_unique_id"] = json!(""),
            "size" => original["photo"][1]["file_size"] = json!(MAX_IMAGE_BYTES + 1),
            "caption_type" => original["caption"] = json!(42),
            "caption_size" => original["caption"] = json!("x".repeat(1025)),
            "null_document" => {
                original.as_object_mut().unwrap().remove("photo");
                original["document"] = Value::Null;
            }
            _ => unreachable!(),
        }
        let mut reply = photo_message();
        reply["caption"] = json!("Must not submit this image or caption alone.");
        reply["reply_to_message"] = original;
        let incoming = decode_update(&json!({"update_id":1,"message":reply}), 42, "123").unwrap();
        assert!(!incoming.authorized, "{boundary}");
        assert!(incoming.reply_photo.is_none(), "{boundary}");
        assert!(
            incoming.photo.is_none() && incoming.text.is_none(),
            "{boundary}"
        );
    }
}

#[test]
fn nested_photo_context_cannot_authorize_outer_input_or_supply_indirect_media() {
    for boundary in ["sender", "bot", "chat", "missing_content", "service"] {
        let mut reply = message();
        reply["reply_to_message"] = photo_message();
        match boundary {
            "sender" => reply["from"]["id"] = json!(43),
            "bot" => reply["from"]["is_bot"] = json!(true),
            "chat" => reply["chat"]["id"] = json!(43),
            "missing_content" => {
                reply.as_object_mut().unwrap().remove("text");
            }
            "service" => reply["forum_topic_created"] = json!({"name":"topic"}),
            _ => unreachable!(),
        }
        let incoming = decode_update(&json!({"update_id":1,"message":reply}), 42, "123").unwrap();
        assert!(!incoming.authorized, "{boundary}");
        assert!(
            incoming.reply_photo.is_none() && incoming.text.is_none(),
            "{boundary}"
        );
    }
    let mut reply = message();
    reply["reply_to_message"] = message();
    reply["reply_to_message"]["reply_to_message"] = photo_message();
    let incoming = decode_update(&json!({"update_id":1,"message":reply}), 42, "123").unwrap();
    assert!(incoming.authorized);
    assert_eq!(incoming.text.as_deref(), Some("owner request"));
    assert!(incoming.reply_photo.is_none());
}

#[test]
fn image_question_replies_preserve_question_identity_for_stale_reply_guards() {
    let mut question = photo_message();
    question["from"] = json!({"id":123,"is_bot":true});
    question["reply_markup"] =
        json!({"inline_keyboard":[[{"text":"One","callback_data":"q:nonce"}]]});
    let mut reply = message();
    reply["reply_to_message"] = question;
    let incoming = decode_update(&json!({"update_id":1,"message":reply}), 42, "123").unwrap();
    assert!(incoming.authorized);
    assert_eq!(incoming.reply_to.as_deref(), Some("8"));
    assert_eq!(incoming.reply_photo.unwrap().photo.id, "original");
}

#[test]
fn voice_reply_retains_the_referenced_note_separately_from_new_text() {
    let mut reply = message();
    reply["message_id"] = json!(2);
    reply["text"] = json!("Explain this recording.");
    reply["reply_to_message"] = voice_message();
    let incoming = decode_update(&json!({"update_id":1,"message":reply}), 42, "123").unwrap();
    assert!(incoming.authorized);
    assert_eq!(incoming.text.as_deref(), Some("Explain this recording."));
    assert_eq!(
        incoming.reply_voice.as_ref().map(|voice| voice.id.as_str()),
        Some("voice-file")
    );
    assert!(incoming.voice.is_none());
    assert!(incoming.reply_to.is_none());
}

#[test]
fn forwarded_voice_and_its_reply_keep_audio_without_trusting_forward_author() {
    let mut forwarded = voice_message();
    forwarded["forward_origin"] =
        json!({"type":"user","date":123,"sender_user":{"id":99,"is_bot":false}});
    forwarded["forward_from"] = json!({"id":99,"is_bot":false});
    forwarded["forward_date"] = json!(123);
    let mut created = message();
    created.as_object_mut().unwrap().remove("text");
    created["forum_topic_created"] = json!({"name":"Owned topic","icon_color":1});
    forwarded["reply_to_message"] = created;
    let incoming = decode_update(&json!({"update_id":1,"message":forwarded}), 42, "123").unwrap();
    assert!(incoming.authorized);
    assert_eq!(incoming.voice.unwrap().id, "voice-file");

    let mut reply = message();
    reply["text"] = json!(".");
    reply["reply_to_message"] = forwarded.clone();
    let incoming = decode_update(&json!({"update_id":2,"message":reply}), 42, "123").unwrap();
    assert!(incoming.authorized);
    assert_eq!(incoming.reply_voice.unwrap().id, "voice-file");
    assert_eq!(incoming.text.as_deref(), Some("."));

    forwarded["from"]["id"] = json!(99);
    forwarded["forward_from"]["id"] = json!(42);
    forwarded["forward_origin"]["sender_user"]["id"] = json!(42);
    let incoming = decode_update(&json!({"update_id":3,"message":forwarded}), 42, "123").unwrap();
    assert!(!incoming.authorized);
    assert!(incoming.voice.is_none());
    reply["reply_to_message"] = forwarded;
    let incoming = decode_update(&json!({"update_id":4,"message":reply}), 42, "123").unwrap();
    assert!(!incoming.authorized);
    assert!(incoming.reply_voice.is_none() && incoming.text.is_none());
}

#[test]
fn voice_reply_rejects_foreign_context_and_malformed_audio_without_text_fallback() {
    for boundary in [
        "sender", "bot", "chat", "topic", "mixed", "duration", "edited",
    ] {
        let mut original = voice_message();
        match boundary {
            "sender" => original["from"]["id"] = json!(43),
            "bot" => original["from"]["is_bot"] = json!(true),
            "chat" => original["chat"]["id"] = json!(43),
            "topic" => original["message_thread_id"] = json!(99),
            "mixed" => original["text"] = json!("Not an audio-only note"),
            "duration" => original["voice"]["duration"] = json!(0),
            "edited" => original["edit_date"] = json!(123),
            _ => unreachable!(),
        }
        let mut reply = message();
        reply["reply_to_message"] = original;
        let incoming = decode_update(&json!({"update_id":1,"message":reply}), 42, "123").unwrap();
        assert!(!incoming.authorized, "{boundary}");
        assert!(incoming.reply_voice.is_none(), "{boundary}");
        assert!(incoming.text.is_none(), "{boundary}");
    }
}

#[test]
fn text_replies_carry_the_replied_to_text_or_the_owners_selection() {
    const ORIGINAL: &str = "Opening a chat isn't as snappy as I'd like it to be";
    let decode =
        |message: Value| decode_update(&json!({"update_id":1,"message":message}), 42, "123");
    let mut original = message();
    original["message_id"] = json!(5);
    original["text"] = json!(ORIGINAL);
    original["edit_date"] = json!(3);
    let mut reply = message();
    reply["text"] = json!("Did you see this?");
    reply["reply_to_message"] = original.clone();
    let incoming = decode(reply.clone()).unwrap();
    assert!(incoming.authorized && incoming.reply_to.is_none());
    assert_eq!(incoming.text.as_deref(), Some("Did you see this?"));
    let quoted = incoming.reply_text.unwrap();
    assert_eq!((quoted.text.as_str(), quoted.owner), (ORIGINAL, true));
    // Only the part the owner selected, when it is part of the message.
    reply["quote"] = json!({"text": "snappy", "position": 26, "is_manual": true});
    assert_eq!(
        decode(reply.clone()).unwrap().reply_text.unwrap().text,
        "snappy"
    );
    reply["quote"]["text"] = json!("not in the message");
    assert_eq!(decode(reply).unwrap().reply_text.unwrap().text, ORIGINAL);

    let mut answer = message();
    answer["from"] = json!({"id":123,"is_bot":true});
    answer["text"] = json!("Chats now open from a cached snapshot.");
    answer["reply_markup"] =
        json!({"inline_keyboard":[[{"text":"Stop","callback_data":"s:nonce:stop"}]]});
    let mut reply = message();
    reply["reply_to_message"] = answer;
    let incoming = decode(reply).unwrap();
    assert!(incoming.authorized && incoming.reply_to.is_none());
    let quoted = incoming.reply_text.unwrap();
    assert_eq!(
        (quoted.text.as_str(), quoted.owner),
        ("Chats now open from a cached snapshot.", false)
    );

    // A voice note replying to text carries the text as well.
    let mut voice = voice_message();
    voice["reply_to_message"] = original.clone();
    let incoming = decode(voice).unwrap();
    assert!(incoming.authorized && incoming.voice.is_some());
    assert_eq!(incoming.reply_text.unwrap().text, ORIGINAL);

    // A topic's service root is no reply at all.
    let mut created = message();
    created.as_object_mut().unwrap().remove("text");
    created["message_id"] = json!(7);
    created["forum_topic_created"] = json!({"name":"Owned topic","icon_color":1});
    let mut reply = message();
    reply["reply_to_message"] = created;
    let incoming = decode(reply).unwrap();
    assert!(incoming.authorized && incoming.reply_text.is_none());

    // Foreign or malformed context fails closed rather than going out bare.
    for boundary in ["sender", "bot", "chat", "topic", "id", "date"] {
        let mut foreign = original.clone();
        match boundary {
            "sender" => foreign["from"]["id"] = json!(43),
            "bot" => foreign["from"] = json!({"id":124,"is_bot":true}),
            "chat" => foreign["chat"]["id"] = json!(43),
            "topic" => foreign["message_thread_id"] = json!(99),
            "id" => foreign["message_id"] = json!(0),
            "date" => {
                foreign.as_object_mut().unwrap().remove("date");
            }
            _ => unreachable!(),
        }
        let mut reply = message();
        reply["reply_to_message"] = foreign;
        let incoming = decode(reply).unwrap();
        assert!(!incoming.authorized, "{boundary}");
        assert!(
            incoming.text.is_none() && incoming.reply_text.is_none(),
            "{boundary}"
        );
    }
}

fn voice_file_info() -> Value {
    json!({
        "file_id": "rotated-voice-file", "file_unique_id": "voice-unique",
        "file_size": wav().len(), "file_path": "voice/note.wav"
    })
}

#[test]
fn polling_accepts_native_owner_voice_without_interpreting_content() {
    let mut unspecified = voice_message();
    unspecified["voice"]
        .as_object_mut()
        .unwrap()
        .remove("mime_type");
    unspecified["voice"]
        .as_object_mut()
        .unwrap()
        .remove("file_size");
    // Longer and larger than anything Vendetta transcribes or fetches:
    // still received, for the router to cut or tell.
    let mut bounded = voice_message();
    bounded["voice"]["duration"] = json!(25 * 60);
    bounded["voice"]["file_size"] = json!(MAX_VOICE_DOWNLOAD + 1);
    let mut root = voice_message();
    root.as_object_mut().unwrap().remove("message_thread_id");
    let server = Server::new(vec![
        identity(),
        reply(
            200,
            json!({"ok": true, "result": [
                {"update_id": 10, "message": voice_message()},
                {"update_id": 11, "message": unspecified},
                {"update_id": 12, "message": bounded},
                {"update_id": 13, "message": root}
            ]}),
        ),
    ]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    let updates = bot.poll(None, &[], &[]).unwrap();
    assert_eq!(updates.len(), 4);
    for incoming in &updates {
        assert!(incoming.authorized);
        assert_eq!(incoming.destination.channel, "42");
        assert!(incoming.text.is_none());
        assert!(incoming.photo.is_none());
        assert!(incoming.callback.is_none());
        assert_eq!(incoming.voice.as_ref().unwrap().id, "voice-file");
        assert_eq!(incoming.voice.as_ref().unwrap().unique_id, "voice-unique");
    }
    assert_eq!(updates[0].destination, destination());
    assert_eq!(updates[0].voice.as_ref().unwrap().duration, 1);
    assert_eq!(updates[0].voice.as_ref().unwrap().size, Some(1024));
    assert_eq!(updates[1].voice.as_ref().unwrap().size, None);
    assert_eq!(updates[2].voice.as_ref().unwrap().duration, 25 * 60);
    assert_eq!(
        updates[2].voice.as_ref().unwrap().size,
        Some(MAX_VOICE_DOWNLOAD as u64 + 1)
    );
    assert!(updates[3].destination.thread.is_none());
}

#[test]
fn voice_authorization_and_mixed_payloads_fail_closed() {
    let mut variants = Vec::new();
    for (key, value) in [
        ("text", json!("/approve")),
        ("photo", json!([photo_size("photo", 1, 1)])),
        (
            "document",
            json!({"file_id": "document", "mime_type": "image/png"}),
        ),
        ("caption", json!("/approve")),
        ("entities", json!([])),
        ("caption_entities", json!([])),
        ("callback_query", callback_query()),
        ("forum_topic_created", json!({"name": "service"})),
        ("sender_chat", json!({"id": 42})),
        ("reply_markup", json!({"inline_keyboard": []})),
        ("edit_date", json!(2)),
        ("message_thread_id", json!(0)),
    ] {
        let mut message = voice_message();
        message[key] = value;
        variants.push(message);
    }
    for (field, key, value) in [
        ("from", "id", json!(43)),
        ("from", "is_bot", json!(true)),
        ("chat", "id", json!(43)),
        ("chat", "type", json!("supergroup")),
    ] {
        let mut message = voice_message();
        message[field][key] = value;
        variants.push(message);
    }
    let mut malformed_with_command = message();
    malformed_with_command["text"] = json!("/approve");
    malformed_with_command["voice"] = Value::Null;
    variants.push(malformed_with_command);
    let mut updates: Vec<_> = variants
        .into_iter()
        .map(|message| json!({"update_id": 1, "message": message}))
        .collect();
    let mut callback = callback_query();
    callback["message"] = voice_message();
    callback["message"]["from"] = json!({"id": 123, "is_bot": true});
    updates.push(json!({"update_id": 1, "callback_query": callback}));
    updates.push(
        json!({"update_id": 1, "message": voice_message(), "callback_query": callback_query()}),
    );
    for update in updates {
        let incoming = decode_update(&update, 42, "123").unwrap();
        assert!(!incoming.authorized, "{update}");
        assert!(
            incoming.text.is_none()
                && incoming.voice.is_none()
                && incoming.photo.is_none()
                && incoming.callback.is_none()
        );
    }
}

#[test]
fn voice_metadata_rejects_invalid_identifiers_types_and_bounds() {
    for (key, value) in [
        ("file_id", json!("")),
        ("file_id", json!("x".repeat(MAX_FILE_ID + 1))),
        ("file_unique_id", json!("foreign\nid")),
        ("file_unique_id", Value::Null),
        ("duration", json!(0)),
        ("duration", json!(-1)),
        ("duration", json!(1.5)),
        ("duration", json!(u64::from(u32::MAX) + 1)),
        ("file_size", json!(MAX_VOICE_REFERENCE + 1)),
        ("file_size", json!(-1)),
        ("file_size", json!("1024")),
        ("mime_type", json!("image/png")),
        ("mime_type", Value::Null),
        ("extra", json!("untrusted")),
    ] {
        let mut message = voice_message();
        message["voice"][key] = value;
        let incoming =
            decode_update(&json!({"update_id": 1, "message": message}), 42, "123").unwrap();
        assert!(!incoming.authorized && incoming.voice.is_none() && incoming.text.is_none());
    }
}

#[test]
fn voice_downloads_pin_unique_identity_and_reject_non_audio() {
    let server = Server::new(vec![
        identity(),
        file_reply(voice_file_info()),
        octets(wav()),
        file_reply(voice_file_info()),
        octets(b"/approve".to_vec()),
    ]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    bot.download_voice(&voice()).unwrap();
    assert!(bot.download_voice(&voice()).is_err());
    let requests = server.requests();
    assert_eq!(
        requests[1],
        ("getFile".to_owned(), json!({"file_id": "voice-file"}))
    );
    let raw: Vec<_> = server.raw_requests.try_iter().collect();
    assert_eq!(
        raw[2].0,
        format!("/file/bot{}/voice/note.wav", test_token())
    );
    assert!(raw[2].1.starts_with("GET ") && raw[2].2.is_empty());
    for (key, value) in [
        ("file_unique_id", json!("foreign")),
        ("file_id", json!("")),
        ("file_size", json!(MAX_AUDIO_BYTES + 1)),
        ("file_path", json!("../secret")),
        ("file_path", json!("https://foreign/voice.ogg")),
        ("file_path", json!("voice/%2e%2e/secret")),
    ] {
        let mut info = voice_file_info();
        info[key] = value;
        let server = Server::new(vec![identity(), file_reply(info)]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let error = format!("{:#}", bot.download_voice(&voice()).err().unwrap());
        assert!(
            !error.contains(&test_token()) && !error.contains("http") && !error.contains("secret")
        );
        assert_eq!(server.requests().len(), 2);
    }
}

#[test]
fn voice_download_enforces_reference_and_stream_bounds() {
    let server = Server::new(vec![identity()]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    let mut invalid = voice();
    invalid.duration = 0;
    assert!(bot.download_voice(&invalid).is_err());
    invalid.duration = 1;
    invalid.size = Some(MAX_VOICE_DOWNLOAD as u64 + 1);
    let oversized = bot.download_voice(&invalid).err().unwrap();
    assert!(crate::oversized_voice(&oversized), "{oversized:#}");
    assert!(format!("{oversized:#}").contains("over 20 MB"));
    assert_eq!(server.requests().len(), 1);
    for chunked in [false, true] {
        let server = Server::new(vec![
            identity(),
            file_reply(voice_file_info()),
            Reply {
                chunked,
                ..octets(vec![0; MAX_VOICE_DOWNLOAD + 1])
            },
        ]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        assert!(bot.download_voice(&voice()).is_err());
        assert_eq!(server.requests().len(), 3);
    }
}

#[test]
fn a_voice_note_telegram_finds_too_big_is_told_as_oversized() {
    let mut no_size = voice();
    no_size.size = None;
    let mut large = voice_file_info();
    large["file_size"] = json!(MAX_VOICE_DOWNLOAD + 1);
    for reply in [
        reply(
            400,
            json!({"ok": false, "error_code": 400, "description": "Bad Request: file is too big"}),
        ),
        file_reply(large),
    ] {
        let server = Server::new(vec![identity(), reply]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let error = bot.download_voice(&no_size).err().unwrap();
        assert!(crate::oversized_voice(&error), "{error:#}");
        // Only getFile went out; the file itself was never asked for.
        assert_eq!(server.requests().len(), 2);
    }
    // No size up front, and a body past the limit, said or streamed.
    let mut sizeless = voice_file_info();
    sizeless.as_object_mut().unwrap().remove("file_size");
    for chunked in [false, true] {
        let server = Server::new(vec![
            identity(),
            file_reply(sizeless.clone()),
            Reply {
                chunked,
                ..octets(vec![0; MAX_VOICE_DOWNLOAD + 1])
            },
        ]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let error = bot.download_voice(&no_size).err().unwrap();
        assert!(crate::oversized_voice(&error), "{error:#}");
    }
    // Another refusal is not mistaken for size.
    let server = Server::new(vec![
        identity(),
        reply(
            400,
            json!({"ok": false, "error_code": 400, "description": "Bad Request: wrong file_id"}),
        ),
    ]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    assert!(!crate::oversized_voice(
        &bot.download_voice(&no_size).err().unwrap()
    ));
}

#[test]
fn voice_download_never_retries_or_exposes_private_errors() {
    let server = Server::new(vec![
        identity(),
        reply(
            429,
            json!({"ok": false, "error_code": 429, "parameters": {"retry_after": 0}}),
        ),
    ]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    assert!(bot.download_voice(&voice()).is_err());
    assert_eq!(server.requests().len(), 2);
    let marker = "private-voice-response";
    for reply in [
        Reply {
            status: 302,
            headers: "Location: http://127.0.0.1:1/stolen\r\n".to_owned(),
            ..octets(marker.as_bytes().to_vec())
        },
        Reply {
            status: 500,
            ..octets(marker.as_bytes().to_vec())
        },
        Reply {
            disconnect: true,
            ..octets(Vec::new())
        },
        Reply {
            delay: Duration::from_secs(30),
            ..octets(wav())
        },
    ] {
        let server = Server::new(vec![identity(), file_reply(voice_file_info()), reply]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        bot.client.request_timeout = Duration::from_millis(500);
        let start = Instant::now();
        let error = format!("{:#}", bot.download_voice(&voice()).err().unwrap());
        assert!(
            !error.contains(marker) && !error.contains(&test_token()) && !error.contains("http")
        );
        assert!(start.elapsed() < Duration::from_secs(10));
        assert_eq!(server.requests().len(), 3);
    }
    let stop = Arc::new(AtomicBool::new(false));
    let server = Server::new(vec![
        identity(),
        Reply {
            stop: Some(stop.clone()),
            ..file_reply(voice_file_info())
        },
    ]);
    let mut bot = server.connect(stop);
    assert!(bot.download_voice(&voice()).is_err());
    assert_eq!(server.requests().len(), 2);
}

#[test]
fn polling_decodes_one_largest_photo_or_image_document_with_optional_caption() {
    let mut captioned = photo_message();
    captioned["caption"] = json!("Explain the image");
    let mut document = message();
    document.as_object_mut().unwrap().remove("text");
    document["document"] = file_info("documents/image.webp");
    document["document"]["mime_type"] = json!("image/webp");
    document["document"]["thumbnail"] = photo_size("never-the-document", 64, 64);
    let mut variants = vec![photo_message(), captioned, document.clone()];
    document["document"]["mime_type"] = json!("application/pdf");
    variants.push(document);
    let mut nested = message();
    nested.as_object_mut().unwrap().remove("text");
    nested["reply_to_message"] = photo_message();
    variants.push(nested);
    let mut oversized = photo_message();
    oversized["photo"][1]["file_size"] = json!(MAX_IMAGE_BYTES + 1);
    variants.push(oversized);
    let mut ambiguous = photo_message();
    ambiguous["text"] = json!("not a text message");
    variants.push(ambiguous);
    let mut wrong_owner = photo_message();
    wrong_owner["from"]["id"] = json!(43);
    variants.push(wrong_owner);
    let mut bot_photo = photo_message();
    bot_photo["from"]["is_bot"] = json!(true);
    variants.push(bot_photo);
    let mut invalid_id = photo_message();
    invalid_id["photo"][1]["file_id"] = json!("x".repeat(MAX_FILE_ID + 1));
    variants.push(invalid_id);
    let mut unknown_media = photo_message();
    unknown_media["video"] = json!({"file_id": "other-media"});
    variants.push(unknown_media);
    let updates: Vec<_> = variants
        .into_iter()
        .enumerate()
        .map(|(index, message)| json!({"update_id": index, "message": message}))
        .collect();
    let server = Server::new(vec![
        identity(),
        reply(200, json!({"ok": true, "result": updates})),
    ]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    let updates = bot.poll(None, &[], &[]).unwrap();
    for update in &updates[..3] {
        assert!(update.authorized);
        assert_eq!(update.destination, destination());
        assert_eq!(update.photo.as_ref().unwrap().id, "original");
        assert!(update.callback.is_none());
    }
    assert!(updates[0].text.is_none());
    assert_eq!(updates[1].text.as_deref(), Some("Explain the image"));
    assert!(updates[2].text.is_none());
    assert!(updates[3].authorized);
    assert_eq!(updates[3].document.as_ref().unwrap().id, "original");
    assert!(updates[3].photo.is_none());
    assert!(updates[4..].iter().all(|update| !update.authorized
        && update.text.is_none()
        && update.photo.is_none()
        && update.callback.is_none()));
}

#[test]
fn callbacks_require_owner_and_this_bots_accessible_private_message() {
    let mut queries = vec![callback_query(); 14];
    queries[1]["from"]["id"] = json!(43);
    queries[2]["from"]["is_bot"] = json!(true);
    queries[3]["message"]["from"]["id"] = json!(999);
    queries[4]["message"]["from"]["is_bot"] = json!(false);
    queries[5]["message"]["chat"]["id"] = json!(43);
    queries[6]["message"]["chat"]["type"] = json!("supergroup");
    queries[7]["inline_message_id"] = json!("inline");
    queries[8]["message"]["date"] = json!(0);
    queries[9]["message"]["edit_date"] = json!(2);
    queries[10]["message"]["forum_topic_created"] = json!({"name": "service"});
    queries[11]["message"]["message_thread_id"] = json!(-7);
    queries[12]["data"] = json!("x".repeat(65));
    queries[13]["id"] = json!("x".repeat(MAX_CALLBACK_ID + 1));
    let mut updates: Vec<_> = queries
        .into_iter()
        .enumerate()
        .map(|(index, query)| json!({"update_id": index, "callback_query": query}))
        .collect();
    let mut other_topic = callback_query();
    other_topic["message"]["message_thread_id"] = json!(9);
    updates.push(json!({"update_id": 14, "callback_query": other_topic}));
    updates
        .push(json!({"update_id": 15, "message": message(), "callback_query": callback_query()}));
    let server = Server::new(vec![
        identity(),
        reply(200, json!({"ok": true, "result": updates})),
    ]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    let updates = bot.poll(None, &[], &[]).unwrap();
    assert!(updates[0].authorized);
    assert_eq!(updates[0].destination, destination());
    assert_eq!(updates[0].callback.as_ref().unwrap().data, "opaque");
    assert!(updates[0].text.is_none() && updates[0].photo.is_none());
    assert!(
        updates[1..14]
            .iter()
            .all(|update| !update.authorized && update.callback.is_none())
    );
    // The router checks token/topic equality; the adapter must not erase or
    // substitute the origin topic when decoding a valid owner's callback.
    assert!(updates[14].authorized);
    assert_eq!(updates[14].destination.thread.as_deref(), Some("9"));
    assert!(!updates[15].authorized);
}

#[test]
fn question_replies_cannot_fall_through_across_topics_or_chats() {
    let mut prompt = message();
    prompt["from"] = json!({"id":123,"is_bot":true});
    prompt["text"] = json!(format!(
        "{}Enter a custom answer.",
        super::super::QUESTION_REPLY_PREFIX
    ));
    let mut original = message();
    original["reply_to_message"] = prompt;
    let mut variants = vec![original; 8];
    variants[1]["reply_to_message"]["message_thread_id"] = json!(9);
    variants[2]["reply_to_message"]["chat"]["id"] = json!(43);
    variants[3]["reply_to_message"]["message_id"] = json!(0);
    variants[4]["reply_to_message"]["text"] = json!("Ordinary assistant answer");
    variants[5]["reply_to_message"]["from"]["id"] = json!(999);
    variants[6]["reply_to_message"]["from"]["is_bot"] = json!(false);
    variants[7]["reply_to_message"]["text"] = json!("Pick an option");
    variants[7]["reply_to_message"]["reply_markup"] =
        json!({"inline_keyboard":[[{"text":"One","callback_data":"q:nonce"}]]});
    let updates: Vec<_> = variants
        .into_iter()
        .enumerate()
        .map(|(index, message)| json!({"update_id":index,"message":message}))
        .collect();
    let server = Server::new(vec![
        identity(),
        reply(200, json!({"ok":true,"result":updates})),
    ]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    let updates = bot.poll(None, &[], &[]).unwrap();
    for index in [0, 7] {
        assert!(updates[index].authorized);
        assert_eq!(updates[index].reply_to.as_deref(), Some("8"));
        assert!(updates[index].reply_text.is_none());
    }
    for update in &updates[1..4] {
        assert!(!update.authorized);
        assert!(update.text.is_none() && update.reply_to.is_none());
    }
    // Other text is quoted context, verified as this bot's or the owner's.
    assert!(updates[4].authorized && updates[4].reply_to.is_none());
    let quoted = updates[4].reply_text.as_ref().unwrap();
    assert_eq!(
        (quoted.text.as_str(), quoted.owner),
        ("Ordinary assistant answer", false)
    );
    for update in &updates[5..7] {
        assert!(!update.authorized);
        assert!(update.text.is_none() && update.reply_text.is_none());
    }
}

#[test]
fn every_long_question_fragment_remains_a_question_reply() {
    let text = "Choose a route \u{1f680}\n".repeat(700);
    let parts = rendering::render(&text, Format::Question);
    let mut recovered = String::new();
    for (index, part) in parts.iter().enumerate() {
        let fragment = part.payload["text"].as_str().unwrap();
        assert!(fragment.encode_utf16().count() <= rendering::MAX_UNITS);
        let mut question = message();
        question["message_id"] = json!(100 + index);
        question["from"] = json!({"id":123,"is_bot":true});
        question["text"] = json!(fragment);
        let mut reply = message();
        reply["reply_to_message"] = question;
        let incoming =
            decode_update(&json!({"update_id":index,"message":reply}), 42, "123").unwrap();
        assert!(incoming.authorized);
        assert_eq!(incoming.reply_to, Some((100 + index).to_string()));
        recovered.push_str(
            fragment
                .strip_prefix(super::super::QUESTION_PREFIX)
                .unwrap(),
        );
    }
    assert_eq!(recovered, text);
}

#[test]
fn downloads_pin_unique_identity_and_validate_actual_image_bytes() {
    let server = Server::new(vec![
        identity(),
        file_reply(file_info("photos/image.png")),
        octets(png()),
        file_reply(file_info("photos/image.png")),
        octets(b"not an image".to_vec()),
    ]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    let image = bot.download(&photo()).unwrap();
    assert_eq!(image.bytes(), png());
    assert_eq!(image.mime(), "image/png");
    assert!(bot.download(&photo()).is_err());
    let raw: Vec<_> = server.raw_requests.try_iter().collect();
    assert_eq!(
        raw[2].0,
        format!("/file/bot{}/photos/image.png", test_token())
    );
    assert!(raw[2].1.starts_with("GET "));
    assert!(raw[2].2.is_empty());
    for key in ["file_unique_id", "file_size"] {
        let mut info = file_info("photos/image.png");
        info[key] = if key == "file_unique_id" {
            json!("foreign")
        } else {
            json!(MAX_IMAGE_BYTES + 1)
        };
        let server = Server::new(vec![identity(), file_reply(info)]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        assert!(bot.download(&photo()).is_err());
        assert_eq!(server.requests().len(), 2);
    }
}

#[test]
fn download_paths_cannot_escape_telegram_file_origin() {
    for path in [
        "../secret",
        "photos/../secret",
        "/photos/image.png",
        "//foreign/image.png",
        "https://foreign/image.png",
        "photos/image.png?token=secret",
        "photos/image.png#fragment",
        "photos/%2e%2e/secret",
        "photos\\image.png",
        "photos//image.png",
        "./image.png",
    ] {
        let server = Server::new(vec![identity(), file_reply(file_info(path))]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let error = format!("{:#}", bot.download(&photo()).err().unwrap());
        assert!(!error.contains(path));
        assert!(!error.contains(&test_token()));
        assert_eq!(server.requests().len(), 2);
    }
}

#[test]
fn image_download_enforces_declared_and_streamed_byte_limits() {
    let server = Server::new(vec![identity()]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    let mut oversized = photo();
    oversized.size = Some(MAX_IMAGE_BYTES as u64 + 1);
    assert!(bot.download(&oversized).is_err());
    assert_eq!(server.requests().len(), 1);

    for chunked in [false, true] {
        let server = Server::new(vec![
            identity(),
            file_reply(file_info("photos/image.png")),
            Reply {
                chunked,
                ..octets(vec![0; MAX_IMAGE_BYTES + 1])
            },
        ]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        assert!(bot.download(&photo()).is_err());
        assert_eq!(server.requests().len(), 3);
    }
    let mut at_limit = png();
    at_limit.resize(MAX_IMAGE_BYTES, 0);
    let mut info = file_info("photos/image.png");
    info["file_size"] = json!(MAX_IMAGE_BYTES);
    let server = Server::new(vec![identity(), file_reply(info), octets(at_limit.clone())]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    let image = bot.download(&photo()).unwrap();
    assert_eq!(image.bytes(), at_limit);
}

#[test]
fn download_redirects_errors_and_deadlines_never_leak_credentials() {
    let marker = "untrusted-file-response";
    for reply in [
        Reply {
            status: 302,
            headers: "Location: http://127.0.0.1:1/stolen\r\n".to_owned(),
            ..octets(marker.as_bytes().to_vec())
        },
        Reply {
            status: 500,
            ..octets(marker.as_bytes().to_vec())
        },
        Reply {
            disconnect: true,
            ..octets(Vec::new())
        },
        Reply {
            delay: Duration::from_secs(30),
            ..octets(png())
        },
    ] {
        let server = Server::new(vec![
            identity(),
            file_reply(file_info("photos/image.png")),
            reply,
        ]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        bot.client.request_timeout = Duration::from_millis(500);
        let start = Instant::now();
        let error = format!("{:#}", bot.download(&photo()).err().unwrap());
        assert!(
            !error.contains(marker) && !error.contains(&test_token()) && !error.contains("http")
        );
        assert!(start.elapsed() < Duration::from_secs(10));
        assert_eq!(server.requests().len(), 3);
    }
}
#[test]
fn webp_previews_upload_as_photos_with_preserved_pixels() {
    let pixels = [255, 0, 0, 255, 0, 0, 255, 128];
    let mut webp = Vec::new();
    image_webp::WebPEncoder::new(&mut webp)
        .encode(&pixels, 2, 1, image_webp::ColorType::Rgba8)
        .unwrap();
    let image = Image::from_bytes(webp).unwrap();
    let server = Server::new(vec![identity(), sent()]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    bot.send_image(&destination(), &image, None).unwrap();
    let raw: Vec<_> = server.raw_requests.try_iter().collect();
    let (path, headers, body) = &raw[1];
    assert!(
        path.ends_with("/sendPhoto"),
        "WebP previews must use the photo viewer"
    );
    let boundary = headers
        .lines()
        .find_map(|header| {
            let (key, value) = header.split_once(':')?;
            key.eq_ignore_ascii_case("content-type").then(|| {
                value
                    .trim()
                    .strip_prefix("multipart/form-data; boundary=")
                    .unwrap()
            })
        })
        .unwrap();
    let header = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"photo\"; filename=\"image.png\"\r\nContent-Type: image/png\r\n\r\n"
    );
    let start = body
        .windows(header.len())
        .position(|part| part == header.as_bytes())
        .unwrap()
        + header.len();
    let suffix = format!("\r\n--{boundary}--\r\n");
    assert!(body.ends_with(suffix.as_bytes()));
    let encoded = &body[start..body.len() - suffix.len()];
    let mut reader = png::Decoder::new(std::io::Cursor::new(encoded))
        .read_info()
        .unwrap();
    let mut decoded = vec![0; reader.output_buffer_size().unwrap()];
    let frame = reader.next_frame(&mut decoded).unwrap();
    assert_eq!(
        (frame.width, frame.height, frame.color_type),
        (2, 1, png::ColorType::Rgba)
    );
    assert_eq!(&decoded[..frame.buffer_size()], pixels);
}

#[test]
fn corrupt_webp_preview_fails_before_upload() {
    let mut bytes = Vec::new();
    image_webp::WebPEncoder::new(&mut bytes)
        .encode(&[255, 0, 0, 0, 0, 255], 2, 1, image_webp::ColorType::Rgb8)
        .unwrap();
    bytes.truncate(bytes.len() - 6);
    let image = Image::from_bytes(bytes).unwrap();
    let server = Server::new(vec![identity()]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    assert!(bot.send_image(&destination(), &image, None).is_err());
    assert_eq!(server.requests().len(), 1);
}

#[test]
fn image_uploads_use_binary_multipart_and_trusted_owner_topic_filename() {
    let mut wide = png();
    wide[16..20].copy_from_slice(&5001_u32.to_be_bytes());
    wide[20..24].copy_from_slice(&5000_u32.to_be_bytes());
    let mut wide_webp = Vec::new();
    image_webp::WebPEncoder::new(&mut wide_webp)
        .encode(&[0; 21 * 3], 21, 1, image_webp::ColorType::Rgb8)
        .unwrap();
    for (bytes, method, field, extension, mime) in [
        (png(), "sendPhoto", "photo", "png", "image/png"),
        (wide, "sendDocument", "document", "png", "image/png"),
        (wide_webp, "sendDocument", "document", "webp", "image/webp"),
    ] {
        let image = Image::from_bytes(bytes.clone()).unwrap();
        let server = Server::new(vec![identity(), sent()]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let caption = "vendetta-image\r\nA \"caption\"";
        bot.send_image(&destination(), &image, Some(caption))
            .unwrap();
        let raw: Vec<_> = server.raw_requests.try_iter().collect();
        let (path, headers, body) = &raw[1];
        assert!(path.ends_with(&format!("/{method}")));
        let boundary = headers
            .lines()
            .find_map(|header| {
                let (key, value) = header.split_once(':')?;
                key.eq_ignore_ascii_case("content-type").then(|| {
                    value
                        .trim()
                        .strip_prefix("multipart/form-data; boundary=")
                        .unwrap()
                        .to_owned()
                })
            })
            .unwrap();
        assert!(!caption.contains(&boundary));
        for (name, value) in [
            ("chat_id", "42"),
            ("message_thread_id", "7"),
            ("caption", caption),
        ] {
            let part = format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            );
            assert!(
                body.windows(part.len())
                    .any(|window| window == part.as_bytes())
            );
        }
        if method == "sendDocument" {
            let field = format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"disable_content_type_detection\"\r\n\r\ntrue\r\n"
            );
            assert!(
                body.windows(field.len())
                    .any(|part| part == field.as_bytes())
            );
        }
        let header = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"image.{extension}\"\r\nContent-Type: {mime}\r\n\r\n"
        );
        let start = body
            .windows(header.len())
            .position(|part| part == header.as_bytes())
            .unwrap()
            + header.len();
        let suffix = format!("\r\n--{boundary}--\r\n");
        assert_eq!(&body[start..body.len() - suffix.len()], bytes);
        assert!(body.ends_with(suffix.as_bytes()));
    }
}

#[test]
fn image_mutations_retry_only_explicit_rate_limits_and_enforce_success_destination() {
    let image = Image::from_bytes(png()).unwrap();
    let limited = || {
        reply(
            429,
            json!({"ok": false, "error_code": 429, "parameters": {"retry_after": 0}}),
        )
    };
    let server = Server::new(vec![identity(), limited(), sent()]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    bot.send_image(&destination(), &image, None).unwrap();
    let raw: Vec<_> = server.raw_requests.try_iter().collect();
    assert_eq!(raw.len(), 3);
    assert_eq!(raw[1].0, raw[2].0);
    assert_eq!(raw[1].2, raw[2].2);

    for reply in [
        reply(500, json!({"ok": false, "description": test_token()})),
        reply(429, json!({"ok": false, "error_code": 500})),
        reply(
            200,
            json!({"ok": true, "result": {"message_id": 8, "chat": {"id": 43}, "message_thread_id": 7}}),
        ),
        reply(
            200,
            json!({"ok": true, "result": {"message_id": 8, "chat": {"id": 42}, "message_thread_id": 9}}),
        ),
        Reply {
            disconnect: true,
            ..sent()
        },
        octets(b"private image response".to_vec()),
        Reply {
            status: 307,
            headers: "Location: http://127.0.0.1:1/stolen\r\n".to_owned(),
            ..sent()
        },
    ] {
        let server = Server::new(vec![identity(), reply]);
        let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
        let error = format!(
            "{:#}",
            bot.send_image(&destination(), &image, None).unwrap_err()
        );
        assert!(
            !error.contains(&test_token())
                && !error.contains("http")
                && !error.contains("private image response")
        );
        assert_eq!(server.requests().len(), 2);
    }
    let server = Server::new(vec![identity(), limited(), limited()]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    assert!(bot.send_image(&destination(), &image, None).is_err());
    assert_eq!(server.requests().len(), 3);
}

#[test]
fn image_and_callback_outbound_validation_prevents_http_requests() {
    let server = Server::new(vec![identity()]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    let image = Image::from_bytes(png()).unwrap();
    let foreign = Destination {
        channel: "43".to_owned(),
        thread: Some("7".to_owned()),
        group: None,
    };
    assert!(bot.send_image(&foreign, &image, None).is_err());
    assert!(
        bot.send_image(&destination(), &image, Some(&"x".repeat(1025)))
            .is_err()
    );
    assert!(bot.answer_callback("", "ok").is_err());
    assert!(
        bot.answer_callback(&"x".repeat(MAX_CALLBACK_ID + 1), "ok")
            .is_err()
    );
    assert!(bot.answer_callback("query", &"x".repeat(201)).is_err());
    assert_eq!(server.requests().len(), 1);

    let server = Server::new(vec![
        identity(),
        reply(200, json!({"ok": true, "result": true})),
        reply(200, json!({"ok": true, "result": false})),
    ]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    bot.answer_callback("query", "Choice accepted").unwrap();
    assert!(bot.answer_callback("query", "").is_err());
    let requests = server.requests();
    assert_eq!(requests[1].0, "answerCallbackQuery");
    assert_eq!(
        requests[1].1,
        json!({"callback_query_id": "query", "text": "Choice accepted"})
    );
}

#[test]
fn sends_allow_only_bounded_callback_buttons_not_arbitrary_reply_markup() {
    let keyboard = json!({"inline_keyboard": [[{"text": "One", "callback_data": "one"}, {"text": "Two", "callback_data": "two"}]]});
    let server = Server::new(vec![identity(), sent()]);
    let mut bot = server.connect(Arc::new(AtomicBool::new(false)));
    let mut rendered = bot.render("Choose", Format::Plain).unwrap().remove(0);
    rendered.payload["reply_markup"] = keyboard.clone();
    rendered.payload["chat_id"] = json!(99);
    rendered.payload["message_thread_id"] = json!(99);
    bot.send(&destination(), &rendered).unwrap();
    for markup in [
        json!({"keyboard": [["One"]]}),
        json!({"inline_keyboard": [[{"text": "Link", "url": "https://example.invalid"}]]}),
        json!({"inline_keyboard": [[{"text": "Mixed", "callback_data": "one", "url": "https://example.invalid"}]]}),
        json!({"inline_keyboard": [[{"text": "App", "web_app": {"url": "https://example.invalid"}}]]}),
        json!({"inline_keyboard": [[{"text": "Long", "callback_data": "x".repeat(65)}]]}),
        json!({"inline_keyboard": [[{"text": "x".repeat(129), "callback_data": "one"}]]}),
        json!({"inline_keyboard": [], "force_reply": true}),
    ] {
        rendered.payload["reply_markup"] = markup;
        assert!(bot.send(&destination(), &rendered).is_err());
    }
    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].1["reply_markup"], keyboard);
    assert_eq!(requests[1].1["chat_id"], 42);
    assert_eq!(requests[1].1["message_thread_id"], 7);
}

/// `reply`, never given: the plugin is told to stop as its request hangs.
fn hung(stop: &Arc<AtomicBool>, reply: Reply) -> Reply {
    Reply {
        delay: Duration::from_secs(60),
        stop: Some(stop.clone()),
        ..reply
    }
}

#[test]
fn a_stop_cuts_a_request_that_sends_nothing() {
    type Hung = fn(&Arc<AtomicBool>) -> Vec<Reply>;
    let cases: [(&str, Hung); 3] = [
        ("getMe", |stop| vec![hung(stop, identity())]),
        ("getFile", |stop| {
            let info = file_reply(file_info("photos/image.png"));
            vec![identity(), hung(stop, info)]
        }),
        ("a download", |stop| {
            let info = file_reply(file_info("photos/image.png"));
            vec![identity(), info, hung(stop, octets(png()))]
        }),
    ];
    for (name, replies) in cases {
        let stop = Arc::new(AtomicBool::new(false));
        let server = Server::new(replies(&stop));
        let start = Instant::now();
        let bot =
            Telegram::connect_for_test(&settings(), stop.clone(), &server.endpoint, &test_token());
        assert!(bot.and_then(|mut bot| bot.download(&photo())).is_err());
        let took = start.elapsed();
        eprintln!("{name}: the stop took {took:?}");
        assert!(stop.load(Ordering::Relaxed));
        assert!(took < Duration::from_secs(2), "{name}: {took:?}");
    }
}

#[test]
fn a_send_the_stop_meets_ends_known_and_the_next_is_refused_unsent() {
    let stop = Arc::new(AtomicBool::new(false));
    let slow = Reply {
        delay: Duration::from_millis(300),
        ..hung(&stop, sent())
    };
    let server = Server::new(vec![identity(), slow, sent()]);
    let mut bot = server.connect(stop);
    let rendered = bot.render("message", Format::Plain).unwrap().remove(0);
    bot.send(&destination(), &rendered).unwrap();
    let error = bot.send(&destination(), &rendered).unwrap_err();
    let refused = error.downcast_ref::<crate::Refused>();
    assert!(refused.is_some_and(|refused| refused.retry_after.is_some()));
    assert_eq!(server.requests().len(), 2);
}

#[test]
fn a_stop_during_a_rate_limit_leaves_the_message_refused_unsent() {
    let stop = Arc::new(AtomicBool::new(false));
    let mut limited = reply(
        429,
        json!({"ok": false, "error_code": 429, "parameters": {"retry_after": 3}}),
    );
    limited.stop = Some(stop.clone());
    let server = Server::new(vec![identity(), limited, sent()]);
    let mut bot = server.connect(stop);
    let rendered = bot.render("message", Format::Plain).unwrap().remove(0);
    let error = bot.send(&destination(), &rendered).unwrap_err();
    let refused = error.downcast_ref::<crate::Refused>();
    assert!(refused.is_some_and(|refused| refused.retry_after.is_some()));
    assert_eq!(server.requests().len(), 2);
}
