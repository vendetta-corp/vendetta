//! Sends, edits, rate limits, and uncertain mutations against a loopback Discord.

use super::*;
use crate::discord::payload::{has_any_controls, has_control};

#[test]
fn messages_into_a_muted_agents_channel_suppress_notifications() {
    let server = Server::new(ordinary_reply);
    let mut client = server.connect();
    let text = client.render("Done.", Format::Markdown).unwrap().remove(0);
    client.send(&destination(), &text).unwrap();
    client.set_chats(&[crate::Chat {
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
    client.send(&destination(), &text).unwrap();
    let image = Image::from_bytes(png()).unwrap();
    client.send_image(&destination(), &image, None).unwrap();
    client.set_chats(&[]);
    client.set_quiet(true);
    client.send(&destination(), &text).unwrap();
    client.set_quiet(false);
    client.send(&destination(), &text).unwrap();
    let posts: Vec<_> = server
        .requests()
        .into_iter()
        .filter(|request| request.method == "POST" && request.path == "/channels/300/messages")
        .collect();
    assert_eq!(posts.len(), 5);
    assert_ne!(
        posts[3].json()["flags"].as_u64().unwrap() & SUPPRESS_NOTIFICATIONS,
        0
    );
    assert_eq!(
        posts[4].json()["flags"].as_u64().unwrap() & SUPPRESS_NOTIFICATIONS,
        0
    );
    assert_eq!(
        posts[0].json()["flags"].as_u64().unwrap() & SUPPRESS_NOTIFICATIONS,
        0
    );
    assert_ne!(
        posts[1].json()["flags"].as_u64().unwrap() & SUPPRESS_NOTIFICATIONS,
        0
    );
    let body = String::from_utf8_lossy(&posts[2].body);
    let payload: Value = serde_json::from_str(
        body.split("\r\n\r\n")
            .nth(1)
            .unwrap()
            .split("\r\n--")
            .next()
            .unwrap(),
    )
    .unwrap();
    assert_ne!(
        payload["flags"].as_u64().unwrap() & SUPPRESS_NOTIFICATIONS,
        0
    );
}

#[test]
fn an_approval_into_a_muted_agents_channel_sounds_unless_its_turn_is_quiet() {
    let server = Server::new(ordinary_reply);
    let mut client = server.connect();
    let text = client
        .render("Agent needs approval.", Format::Plain)
        .unwrap()
        .remove(0);
    client.set_chats(&[crate::Chat {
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
    client.set_alerting(true);
    client.send(&destination(), &text).unwrap();
    client.set_quiet(true);
    client.send(&destination(), &text).unwrap();
    client.set_quiet(false);
    client.set_alerting(false);
    client.send(&destination(), &text).unwrap();
    let flags: Vec<u64> = server
        .requests()
        .into_iter()
        .filter(|request| request.method == "POST" && request.path == "/channels/300/messages")
        .map(|post| post.json()["flags"].as_u64().unwrap_or(0) & SUPPRESS_NOTIFICATIONS)
        .collect();
    assert_eq!(flags.len(), 3);
    assert_eq!(flags[0], 0);
    assert_ne!(flags[1], 0);
    assert_ne!(flags[2], 0);
}

#[test]
fn transport_routes_exact_mutations_and_never_copies_route_overrides() {
    let server = Server::new(ordinary_reply);
    let mut client = server.connect();
    assert_eq!(client.account(), "channels:123:42:100:150:200");
    let target = client.create("topic", Some("250")).unwrap();
    assert_eq!(target, destination());
    client.rename(&target, &"a".repeat(128)).unwrap();
    let mut rendered = client
        .render("**Final** @everyone", Format::Markdown)
        .unwrap()
        .remove(0);
    rendered.payload["channel_id"] = json!("999");
    rendered.payload["message_reference"] = json!({"message_id": "999"});
    rendered.payload["allowed_mentions"] = json!({"parse": ["everyone"]});
    let mut forged = Rendered {
        payload: rendered.payload.clone(),
    };
    forged.payload["components"] = json!([{"type": 2, "url": "https://evil.example"}]);
    assert!(client.send_tracked(&target, &forged).is_err());
    rendered.payload["reply_markup"] =
        json!({"inline_keyboard": [[{"text": "One", "callback_data": "q:nonce:0:pick-0:0"}]]});
    assert_eq!(client.send_tracked(&target, &rendered).unwrap(), "400");
    client
        .edit(
            &target,
            "400",
            &client.render_progress("literal *progress*").unwrap(),
        )
        .unwrap();
    // A secret card that was hidden comes back with its buttons.
    client.edit(&target, "400", &rendered).unwrap();
    client.clear_keyboard(&target, "400").unwrap();
    assert_eq!(
        client
            .request_reply(&target, "Write another answer")
            .unwrap(),
        "400"
    );
    client
        .send(
            &root(),
            &client.render("root", Format::Plain).unwrap().remove(0),
        )
        .unwrap();
    client
        .send_image(
            &target,
            &Image::from_bytes(png()).unwrap(),
            Some("literal *caption*"),
        )
        .unwrap();
    client.delete_topic(&target).unwrap();
    let requests = server.requests();
    let created = requests
        .iter()
        .find(|request| request.method == "POST" && request.path == "/guilds/100/channels")
        .unwrap()
        .json();
    assert_eq!(
        created,
        json!({
            "name": "topic", "type": 0, "parent_id": "250",
            "topic": "vendetta:channels:123:42:100:150:200",
            "permission_overwrites": overwrites()
        })
    );
    let mutation = requests
        .iter()
        .find(|request| request.method == "POST" && request.path == "/channels/300/messages")
        .unwrap()
        .json();
    assert_eq!(mutation["allowed_mentions"], json!({"parse": []}));
    assert!(mutation.get("channel_id").is_none());
    assert!(mutation.get("message_reference").is_none());
    assert!(has_control(
        &mutation,
        "q:nonce:0:pick-0:0",
        "q:nonce:0:pick-0:0"
    ));
    let edited: Vec<bool> = requests
        .iter()
        .filter(|request| request.method == "PATCH" && request.path.ends_with("/messages/400"))
        .map(|request| {
            let edit = request.json();
            has_control(&edit, "q:nonce:0:pick-0:0", "q:nonce:0:pick-0:0")
        })
        .collect();
    assert_eq!(edited, [false, true, false]);
    let renamed = requests
        .iter()
        .find(|request| request.method == "PATCH" && request.path == "/channels/300")
        .unwrap()
        .json();
    assert_eq!(renamed["name"].as_str().unwrap().chars().count(), 100);
    let multipart = requests
        .iter()
        .find(|request| request.headers.contains("multipart/form-data"))
        .unwrap();
    assert!(
        multipart
            .body
            .windows(png().len())
            .any(|part| part == png())
    );
    assert!(String::from_utf8_lossy(&multipart.body).contains("name=\"files[0]\""));
    assert_eq!(requests.last().unwrap().method, "DELETE");
    assert_eq!(requests.last().unwrap().path, "/channels/300");
}

#[test]
fn conversation_send_never_performs_implicit_channel_mutations() {
    let server = Server::new(ordinary_reply);
    let mut client = server.connect();
    client
        .send(
            &destination(),
            &client.render("input", Format::Plain).unwrap().remove(0),
        )
        .unwrap();
    let mutations = server
        .requests()
        .into_iter()
        .filter(|request| request.method != "GET")
        .collect::<Vec<_>>();
    assert_eq!(mutations.len(), 1);
    assert_eq!(mutations[0].method, "POST");
    assert_eq!(mutations[0].path, "/channels/300/messages");
}

#[test]
fn uncertain_mutations_are_not_retried_and_callbacks_are_consumed() {
    for failure in ["disconnect", "invalid", "rate-limit"] {
        let server = Server::new(move |request| {
            if request.method == "POST"
                && (request.path.contains("/messages") || request.path.contains("/webhooks/"))
            {
                match failure {
                    "disconnect" => Reply {
                        disconnect: true,
                        ..Reply::json(Value::Null)
                    },
                    "invalid" => {
                        Reply::bytes(b"invalid secret response".to_vec(), "application/json")
                    }
                    _ => Reply {
                        status: 429,
                        ..Reply::json(json!({"retry_after": 0}))
                    },
                }
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        let rendered = client.render("once", Format::Plain).unwrap().remove(0);
        let error = client
            .send(&destination(), &rendered)
            .unwrap_err()
            .to_string();
        assert!(!error.contains("secret") && !error.contains("synthetic.bot.token"));
        server.push(&mut client, interaction());
        assert_eq!(
            client
                .poll(None, &[destination()], &history())
                .unwrap()
                .len(),
            1
        );
        assert!(client.answer_callback("700", "accepted").is_err());
        assert!(client.answer_callback("700", "accepted again").is_err());
        let requests = server.requests();
        assert_eq!(
            requests
                .iter()
                .filter(
                    |request| request.method == "POST" && request.path == "/channels/300/messages"
                )
                .count(),
            1
        );
        assert_eq!(
            requests
                .iter()
                .filter(|request| request.path.starts_with("/webhooks/"))
                .count(),
            1
        );
    }
}

#[test]
fn confirmed_rate_limit_retries_once_within_deadline_for_json_and_multipart() {
    let mut posts = 0;
    let server = Server::new(move |request| {
        if request.method == "POST" && request.path == "/channels/300/messages" {
            posts += 1;
            if posts % 2 == 1 {
                return Reply {
                    status: 429,
                    headers: "Retry-After: 0.01\r\n".into(),
                    ..Reply::json(json!({"retry_after": 0.005, "global": true}))
                };
            }
        }
        ordinary_reply(request)
    });
    let mut client = server.connect();
    client
        .send(
            &destination(),
            &client.render("once", Format::Plain).unwrap().remove(0),
        )
        .unwrap();
    client
        .send_image(&destination(), &Image::from_bytes(png()).unwrap(), None)
        .unwrap();
    let posts = server
        .requests()
        .into_iter()
        .filter(|request| request.method == "POST")
        .collect::<Vec<_>>();
    assert_eq!(posts.len(), 4);
    assert_eq!(posts[0].body, posts[1].body);
    assert_eq!(posts[2].body, posts[3].body);

    let server = Server::new(|request| {
        if request.method == "POST" {
            Reply {
                status: 429,
                ..Reply::json(json!({"retry_after": 1.0, "global": false}))
            }
        } else {
            ordinary_reply(request)
        }
    });
    let mut client = server.connect();
    client.request_timeout = Duration::from_millis(500);
    assert!(
        client
            .send(
                &destination(),
                &client
                    .render("not repeated", Format::Plain)
                    .unwrap()
                    .remove(0)
            )
            .is_err()
    );
    assert_eq!(
        server
            .requests()
            .iter()
            .filter(|request| request.method == "POST")
            .count(),
        1
    );
}

#[test]
fn unconfirmed_native_gallery_identity_never_replays_the_upload() {
    let server = Server::new(|request| {
        if request.headers.contains("multipart/form-data") {
            let mut response: Value =
                serde_json::from_slice(&ordinary_reply(request).body).unwrap();
            let gallery = response["components"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|node| node["type"] == 12)
                .unwrap();
            gallery["items"][0]["media"]
                .as_object_mut()
                .unwrap()
                .remove("attachment_id");
            Reply::json(response)
        } else {
            ordinary_reply(request)
        }
    });
    let mut client = server.connect();
    assert!(
        client
            .send_image(&destination(), &Image::from_bytes(png()).unwrap(), None)
            .is_err()
    );
    assert_eq!(
        server
            .requests()
            .iter()
            .filter(|request| request.method == "POST")
            .count(),
        1
    );
}

#[test]
fn keyboard_cleanup_preserves_native_text_and_media_without_legacy_fallback() {
    let mut question = menu();
    question["attachments"] = json!([attachment("501", "image/png", png().len())]);
    question["components"][0]["components"]
        .as_array_mut()
        .unwrap()
        .insert(
            1,
            json!({"type": 12, "items": [{"media": {"url": "attachment://private-file"}}]}),
        );
    let original = question.clone();
    let server =
        Server::new(
            move |request| match (request.method.as_str(), request.path.as_str()) {
                ("GET", "/channels/300/messages/400") => Reply::json(question.clone()),
                ("PATCH", "/channels/300/messages/400") => {
                    let sent = request.json();
                    assert_ne!(sent["flags"].as_u64().unwrap() & components::FLAG, 0);
                    assert!(sent.get("content").is_none());
                    question["components"] = sent["components"].clone();
                    question["flags"] = sent["flags"].clone();
                    Reply::json(question.clone())
                }
                _ => ordinary_reply(request),
            },
        );
    let mut client = server.connect();
    client.clear_keyboard(&destination(), "400").unwrap();
    let requests = server.requests();
    let sent = requests
        .iter()
        .find(|r| r.method == "PATCH")
        .unwrap()
        .json();
    assert_eq!(
        components::text_content(&sent),
        components::text_content(&original)
    );
    assert!(!has_any_controls(&sent));
    assert_eq!(
        sent["components"][0]["components"][1],
        original["components"][0]["components"][1]
    );
}

#[test]
fn a_stop_cuts_a_request_that_sends_nothing_and_leaves_the_message_refused_unsent() {
    let armed = Arc::new(Mutex::new(None::<Arc<AtomicBool>>));
    let hang = armed.clone();
    let server = Server::new(move |request| {
        let mut reply = ordinary_reply(request);
        if request.method == "GET"
            && let Some(stop) = hang.lock().take()
        {
            reply.delay = Duration::from_secs(60);
            reply.stop = Some(stop);
        }
        reply
    });
    // The check of the channel a message goes to.
    let mut client = server.connect();
    let text = client.render("Done.", Format::Markdown).unwrap().remove(0);
    *armed.lock() = Some(client.stop.clone());
    let start = Instant::now();
    let error = client.send(&destination(), &text).unwrap_err();
    let took = start.elapsed();
    eprintln!("a channel's check: the stop took {took:?}");
    assert!(took < Duration::from_secs(2), "{took:?}");
    let refused = error.downcast_ref::<crate::Refused>();
    assert!(refused.is_some_and(|refused| refused.retry_after.is_some()));
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method == "GET")
    );
}

#[test]
fn a_stop_cuts_an_attachments_download() {
    let armed = Arc::new(Mutex::new(None::<Arc<AtomicBool>>));
    let hang = armed.clone();
    let server = Server::new(move |request| {
        if request.path == "/cdn/300/501" {
            return Reply {
                delay: Duration::from_secs(60),
                stop: hang.lock().take(),
                ..Reply::bytes(png(), "image/png")
            };
        }
        ordinary_reply(request)
    });
    let mut client = server.connect();
    let mut current = message("401", "300", "42", "a photo");
    current["attachments"] = json!([attachment("501", "image/png", png().len())]);
    server.push(&mut client, dispatch(current));
    let incoming = client.poll(None, &[destination()], &history()).unwrap();
    *armed.lock() = Some(client.stop.clone());
    let start = Instant::now();
    assert!(
        client
            .download(incoming[0].photo.as_ref().unwrap())
            .is_err()
    );
    let took = start.elapsed();
    eprintln!("an attachment's download: the stop took {took:?}");
    assert!(took < Duration::from_secs(2), "{took:?}");
}

#[test]
fn a_send_the_stop_meets_ends_known_and_the_next_is_refused_unsent() {
    let armed = Arc::new(Mutex::new(None::<Arc<AtomicBool>>));
    let hang = armed.clone();
    let server = Server::new(move |request| {
        let mut reply = ordinary_reply(request);
        if request.method == "POST" {
            reply.delay = Duration::from_millis(300);
            reply.stop = hang.lock().take();
        }
        reply
    });
    let mut client = server.connect();
    let text = client.render("Done.", Format::Markdown).unwrap().remove(0);
    *armed.lock() = Some(client.stop.clone());
    client.send(&destination(), &text).unwrap();
    let error = client.send(&destination(), &text).unwrap_err();
    let refused = error.downcast_ref::<crate::Refused>();
    assert!(refused.is_some_and(|refused| refused.retry_after.is_some()));
    let posts = server.requests();
    let posts = posts.iter().filter(|request| request.method == "POST");
    assert_eq!(posts.count(), 1);
}
