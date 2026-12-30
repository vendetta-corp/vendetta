//! Polling, history, owner input, replies, and callbacks against a loopback Discord.

use super::*;
use crate::discord::payload::has_any_controls;

#[test]
fn created_channel_recovers_first_owner_message_before_initial_scan() {
    let server = Server::new(ordinary_reply);
    let mut client = server.connect();
    let target = client.create("new conversation", Some("250")).unwrap();
    let saved = [client.created_cursor(&target).unwrap()];
    drop(client);
    let first = message("401", "300", "42", "first owner prompt");
    server.messages.lock().push(first.clone());
    let mut restarted = server.connect();
    restarted.push_event_for_test(dispatch(first));
    let recovered = restarted.poll(None, &[target], &saved).unwrap();
    assert_eq!(recovered[0].text.as_deref(), Some("first owner prompt"));
    assert!(recovered[0].authorized);
}

#[test]
fn history_baselines_current_head_and_waits_for_ack_before_reading_new_input() {
    let server = Server::new(ordinary_reply);
    server.messages.lock().extend([
        message("400", "200", "42", "/new old"),
        message("401", "200", "42", "old prompt"),
    ]);
    let mut client = server.connect();
    let baseline = client.poll(Some(70), &[], &[]).unwrap();
    assert_eq!(baseline.len(), 1);
    assert!(!baseline[0].authorized);
    assert_eq!(
        baseline[0].history,
        Some(HistoryCursor {
            destination: root(),
            message_id: 401
        })
    );
    server
        .messages
        .lock()
        .push(message("402", "200", "42", "/new recovered"));
    let before = server.requests();
    assert!(
        before
            .iter()
            .any(|request| request.path == "/channels/200/messages?limit=1")
    );
    assert_eq!(
        client.poll(Some(70), &[], &[]).unwrap()[0].history,
        baseline[0].history
    );
    assert!(server.requests().is_empty());
    let saved = [baseline[0].history.clone().unwrap()];
    let recovered = client.poll(Some(71), &[], &saved).unwrap();
    assert_eq!(recovered[0].text.as_deref(), Some("/new recovered"));
    assert_eq!(recovered[0].history.as_ref().unwrap().message_id, 402);
    let mut restarted = server.connect();
    let saved = [recovered[0].history.clone().unwrap()];
    assert!(restarted.poll(Some(72), &[], &saved).unwrap().is_empty());
}

#[test]
fn history_empty_root_and_existing_channel_baseline_without_replaying_old_input() {
    let server = Server::new(ordinary_reply);
    server
        .messages
        .lock()
        .push(message("401", "300", "42", "pre-enable prompt"));
    let mut client = server.connect();
    let empty = client.poll(None, &[destination()], &[]).unwrap();
    assert_eq!(empty[0].history.as_ref().unwrap().message_id, 200);
    let mut saved = vec![empty[0].history.clone().unwrap()];
    client.push_event_for_test(dispatch(message("401", "300", "42", "wakeup only")));
    let baseline = client.poll(Some(1), &[destination()], &saved).unwrap();
    assert_eq!(baseline[0].history.as_ref().unwrap().message_id, 401);
    assert!(!baseline[0].authorized);
    saved.push(baseline[0].history.clone().unwrap());
    let mut restarted = server.connect();
    restarted.push_event_for_test(dispatch(message("401", "300", "42", "never gateway input")));
    assert!(
        restarted
            .poll(None, &[destination()], &saved)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn history_pages_past_one_hundred_and_restart_resumes_at_partial_ack() {
    let server = Server::new(ordinary_reply);
    server.messages.lock().extend(
        (401..=525).map(|id| message(&id.to_string(), "200", "42", &format!("prompt {id}"))),
    );
    let mut client = server.connect();
    let saved = [HistoryCursor {
        destination: root(),
        message_id: 400,
    }];
    let first = client.poll(Some(50), &[], &saved).unwrap();
    assert_eq!(
        first
            .iter()
            .map(|item| item.history.as_ref().unwrap().message_id)
            .collect::<Vec<_>>(),
        (401..=416).collect::<Vec<_>>()
    );
    let mut saved = [first[7].history.clone().unwrap()];
    server.requests();
    let remainder = client.poll(Some(58), &[], &saved).unwrap();
    assert_eq!(remainder[0].history.as_ref().unwrap().message_id, 409);
    assert_eq!(remainder[0].sequence, 58);
    assert!(
        server.requests().is_empty(),
        "unacknowledged batch must not refetch"
    );
    drop(client);
    let mut client = server.connect();
    let mut offset = Some(90);
    let mut ids = Vec::new();
    loop {
        let batch = client.poll(offset, &[], &saved).unwrap();
        if batch.is_empty() {
            break;
        }
        for item in &batch {
            assert!(item.authorized);
            ids.push(item.history.as_ref().unwrap().message_id);
        }
        let last = batch.last().unwrap();
        saved[0] = last.history.clone().unwrap();
        offset = Some(last.sequence + 1);
        // Duplicate live deliveries only request another canonical REST scan.
        client.push_event_for_test(dispatch(message("409", "200", "42", "must not dispatch")));
    }
    assert_eq!(ids, (409..=525).collect::<Vec<_>>());
    assert_eq!(saved[0].message_id, 525);
    assert!(
        server
            .requests()
            .iter()
            .filter(|request| request.path.contains("/messages?"))
            .all(|request| request.path.contains("&after="))
    );
}

/// Discord still has a message that was taken, by its id, with the words it has now; one deleted is
/// gone, and one it can't read is asked for again.
#[test]
fn a_message_is_read_again_by_its_id() {
    let server = Server::new(|request| match request.path.as_str() {
        "/channels/300/messages/401" => {
            let mut edited = message("401", "300", "42", "as edited");
            edited["edited_timestamp"] = json!("2026-09-20T00:00:00Z");
            Reply::json(edited)
        }
        "/channels/300/messages/402" => Reply {
            status: 404,
            ..Reply::json(json!({}))
        },
        "/channels/300/messages/403" => Reply {
            status: 500,
            ..Reply::json(json!({}))
        },
        _ => ordinary_reply(request),
    });
    let mut client = server.connect();
    let Lost::Here(again) = client.input_lost(&destination(), "401", "").unwrap() else {
        panic!("not read")
    };
    assert_eq!(again.text.as_deref(), Some("as edited"));
    assert_eq!(again.request.as_deref(), Some("discord-401"));
    assert!(matches!(
        client.input_lost(&destination(), "402", "").unwrap(),
        Lost::Gone
    ));
    assert!(client.input_lost(&destination(), "403", "").is_err());
}

/// One edited before it was first read is input with the words it has then; an edit of one already
/// taken is none, also after a restart.
#[test]
fn a_message_edited_before_it_is_read_is_input_once() {
    let server = Server::new(ordinary_reply);
    let edited = |words: &str| {
        let mut message = message("401", "300", "42", words);
        message["edited_timestamp"] = json!("2026-09-20T00:00:00Z");
        message
    };
    let mut client = server.connect();
    server.push(&mut client, dispatch(edited("as edited")));
    let taken = client.poll(None, &[destination()], &history()).unwrap();
    assert_eq!(taken.len(), 1);
    assert!(taken[0].authorized);
    assert_eq!(taken[0].text.as_deref(), Some("as edited"));
    assert_eq!(taken[0].request.as_deref(), Some("discord-401"));
    let mut saved = history();
    saved[1] = taken[0].history.clone().unwrap();
    assert_eq!(saved[1].message_id, 401);

    *server.messages.lock() = vec![edited("edited again")];
    let mut update = dispatch(edited("edited again"));
    update["t"] = json!("MESSAGE_UPDATE");
    let next = Some(taken[0].sequence + 1);
    for mut client in [client, server.connect()] {
        server.requests();
        client.push_event_for_test(update.clone());
        // A hint makes the channel itself be read, not only the root.
        client.push_event_for_test(dispatch(edited("edited again")));
        for _ in 0..2 {
            assert!(
                client
                    .poll(next, &[destination()], &saved)
                    .unwrap()
                    .is_empty()
            );
        }
        assert!(
            (server.requests().iter())
                .any(|request| request.path.starts_with("/channels/300/messages?")),
            "the channel was not read"
        );
    }
}

#[test]
fn history_missing_reference_is_fetched_and_edited_reference_does_not_edit_new_input() {
    let server = Server::new(|request| {
        if request.path == "/channels/300/messages/400" {
            let mut progress = message("400", "300", "123", "Vendetta question\\:\nChoose");
            progress["edited_timestamp"] = json!("2026-09-20T00:00:00Z");
            Reply::json(progress)
        } else {
            ordinary_reply(request)
        }
    });
    let mut client = server.connect();
    let mut current = reply_to(message("401", "300", "42", "new answer"), menu());
    current
        .as_object_mut()
        .unwrap()
        .remove("referenced_message");
    server.push(&mut client, dispatch(current.clone()));
    current["id"] = json!("402");
    current["edited_timestamp"] = json!("2026-09-21T00:00:00Z");
    server.push(&mut client, dispatch(current));
    let incoming = client.poll(None, &[destination()], &history()).unwrap();
    assert_eq!(incoming[0].reply_to.as_deref(), Some("400"));
    assert_eq!(incoming[0].text.as_deref(), Some("new answer"));
    assert_eq!(incoming[1].reply_to.as_deref(), Some("400"));
    assert_eq!(incoming[1].history.as_ref().unwrap().message_id, 402);
    assert_eq!(
        server
            .requests()
            .iter()
            .filter(|request| request.path == "/channels/300/messages/400")
            .count(),
        2
    );
}

#[test]
fn history_read_outage_and_missing_reference_outage_preserve_unread_cursor() {
    for reference in [false, true] {
        let mut failed = false;
        let server = Server::new(move |request| {
            let failing = if reference {
                request.path == "/channels/300/messages/400"
            } else {
                request.path.contains("/channels/300/messages?")
            };
            if failing && !failed {
                failed = true;
                Reply {
                    status: 503,
                    ..Reply::json(Value::Null)
                }
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        let mut current = message("401", "300", "42", "retry readonly recovery");
        if reference {
            current = reply_to(current, menu());
            current
                .as_object_mut()
                .unwrap()
                .remove("referenced_message");
        }
        server.push(&mut client, dispatch(current.clone()));
        assert!(client.poll(None, &[destination()], &history()).is_err());
        assert!(client.pending.is_empty());
        assert!(client.files.is_empty());
        let mut restarted = server.connect();
        restarted.push_event_for_test(dispatch(current));
        let recovered = restarted
            .poll(Some(100), &[destination()], &history())
            .unwrap();
        assert_eq!(
            recovered[0].text.as_deref(),
            Some("retry readonly recovery")
        );
        assert_eq!(recovered[0].history.as_ref().unwrap().message_id, 401);
        assert_eq!(recovered[0].reply_to.as_deref(), reference.then_some("400"));
    }
}

#[test]
fn callback_readonly_pin_failures_retain_raw_event_without_reack_or_mutation_replay() {
    for failed_path in ["/channels/300", "/channels/300/messages/400"] {
        let mut failed = false;
        let server = Server::new(move |request| {
            if request.method == "GET" && request.path == failed_path && !failed {
                failed = true;
                Reply {
                    status: 503,
                    ..Reply::json(Value::Null)
                }
            } else {
                ordinary_reply(request)
            }
        });
        let mut client = server.connect();
        client.push_event_for_test(interaction());
        assert!(client.poll(None, &[destination()], &history()).is_err());
        assert_eq!(client.raw.len(), 1);
        let recovered = client.poll(None, &[destination()], &history()).unwrap();
        assert_eq!(recovered[0].callback.as_ref().unwrap().id, "700");
        assert!(recovered[0].history.is_none());
        client.answer_callback("700", "Accepted").unwrap();
        assert!(
            client
                .poll(
                    Some(recovered[0].sequence + 1),
                    &[destination()],
                    &history()
                )
                .unwrap()
                .is_empty()
        );
        let requests = server.requests();
        assert!(
            !requests
                .iter()
                .any(|request| request.path.starts_with("/interactions/"))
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
fn history_excludes_deleted_unbound_and_foreign_destinations_without_mutation() {
    let server = Server::new(|request| {
        if request.path == "/channels/301" {
            let mut foreign = conversation_metadata();
            foreign["id"] = json!("301");
            foreign["parent_id"] = json!("999");
            Reply::json(foreign)
        } else {
            ordinary_reply(request)
        }
    });
    let mut client = server.connect();
    server
        .messages
        .lock()
        .push(message("401", "300", "42", "bound input"));
    client.push_event_for_test(dispatch(message("401", "300", "42", "wake")));
    let recovered = client.poll(None, &[destination()], &history()).unwrap();
    assert_eq!(recovered[0].text.as_deref(), Some("bound input"));
    // Removing a binding discards even the not-yet-acknowledged in-memory input.
    assert!(client.poll(None, &[], &history()).unwrap().is_empty());
    let foreign = Destination {
        channel: "200".into(),
        thread: Some("301".into()),
        group: Some("250".into()),
    };
    let mut restarted = server.connect();
    restarted.push_event_for_test(dispatch(message("401", "301", "42", "foreign")));
    assert!(
        restarted
            .poll(None, &[foreign], &history())
            .unwrap()
            .is_empty()
    );
    let mut restarted = server.connect();
    restarted.push_event_for_test(dispatch(message("401", "302", "42", "deleted")));
    let missing = Destination {
        channel: "200".into(),
        thread: Some("302".into()),
        group: Some("250".into()),
    };
    assert!(
        restarted
            .poll(None, &[missing], &history())
            .unwrap()
            .is_empty()
    );
    assert!(
        server
            .requests()
            .iter()
            .all(|request| request.method == "GET")
    );
}

#[test]
fn history_round_robin_and_callbacks_progress_despite_continuously_dirty_root() {
    let server = Server::new(|request| {
        if request.path == "/channels/301" {
            let mut metadata = conversation_metadata();
            metadata["id"] = json!("301");
            Reply::json(metadata)
        } else {
            ordinary_reply(request)
        }
    });
    let second = Destination {
        channel: "200".into(),
        thread: Some("301".into()),
        group: Some("250".into()),
    };
    let destinations = [destination(), second.clone()];
    let mut saved = history();
    saved.push(HistoryCursor {
        destination: second,
        message_id: 301,
    });
    server
        .messages
        .lock()
        .extend((401..=480).map(|id| message(&id.to_string(), "200", "42", "busy root")));
    server.messages.lock().extend([
        message("501", "300", "42", "quiet channel"),
        message("502", "301", "42", "another quiet channel"),
    ]);
    let mut client = server.connect();
    let mut offset = None;
    let mut seen = Vec::new();
    for iteration in 0..8 {
        client.push_event_for_test(dispatch(message("480", "200", "42", "hint")));
        if iteration == 2 {
            client.push_event_for_test(interaction());
        }
        let batch = client.poll(offset, &destinations, &saved).unwrap();
        for item in &batch {
            if let Some(cursor) = &item.history {
                saved
                    .iter_mut()
                    .find(|stored| stored.destination == cursor.destination)
                    .unwrap()
                    .message_id = cursor.message_id;
            }
            if let Some(text) = &item.text {
                seen.push(text.clone());
            }
            if item.callback.is_some() {
                seen.push("callback".into());
            }
            offset = Some(item.sequence + 1);
        }
    }
    assert!(seen.iter().any(|text| text == "quiet channel"));
    assert!(seen.iter().any(|text| text == "another quiet channel"));
    assert!(seen.iter().any(|text| text == "callback"));
}

#[test]
fn partial_history_read_failure_cannot_acknowledge_past_the_undelivered_reply() {
    let mut failed = false;
    let server = Server::new(move |request| {
        if request.path == "/channels/300/messages/400" && !failed {
            failed = true;
            Reply {
                status: 503,
                ..Reply::json(Value::Null)
            }
        } else {
            ordinary_reply(request)
        }
    });
    let mut client = server.connect();
    server.push(&mut client, dispatch(message("401", "300", "42", "first")));
    let mut reply = reply_to(message("402", "300", "42", "second"), menu());
    reply.as_object_mut().unwrap().remove("referenced_message");
    server.push(&mut client, dispatch(reply));
    assert!(client.poll(Some(20), &[destination()], &history()).is_err());
    let held = client.poll(Some(20), &[destination()], &history()).unwrap();
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].history.as_ref().unwrap().message_id, 401);
    let mut saved = history();
    saved[1] = held[0].history.clone().unwrap();
    client.push_event_for_test(dispatch(message("402", "300", "42", "hint")));
    // The round-robin turn may visit root first; the hint remains queued.
    let mut recovered = client.poll(Some(21), &[destination()], &saved).unwrap();
    if recovered.is_empty() {
        recovered = client.poll(Some(21), &[destination()], &saved).unwrap();
    }
    assert_eq!(recovered[0].text.as_deref(), Some("second"));
    assert_eq!(recovered[0].history.as_ref().unwrap().message_id, 402);
    assert_eq!(recovered[0].reply_to.as_deref(), Some("400"));
}

#[test]
fn missing_history_permission_baselines_metadata_head_and_existing_cursor_never_jumps() {
    let visible = Arc::new(AtomicBool::new(false));
    let readable = visible.clone();
    let server = Server::new(move |request| {
        if request.path == "/channels/200" {
            let mut metadata = parent();
            metadata["last_message_id"] = json!("450");
            Reply::json(metadata)
        } else if request.path.contains("/messages?") && !readable.load(Ordering::Relaxed) {
            Reply::json(json!([]))
        } else {
            ordinary_reply(request)
        }
    });
    server.messages.lock().extend([
        message("440", "200", "42", "old pre-enable prompt"),
        message("450", "200", "42", "old latest prompt"),
    ]);
    let mut client = server.connect();
    let baseline = client.poll(None, &[], &[]).unwrap();
    assert_eq!(baseline[0].history.as_ref().unwrap().message_id, 450);
    assert!(!baseline[0].authorized);
    let mut established = server.connect();
    let old_cursor = [HistoryCursor {
        destination: root(),
        message_id: 430,
    }];
    assert!(established.poll(None, &[], &old_cursor).unwrap().is_empty());
    visible.store(true, Ordering::Relaxed);
    server
        .messages
        .lock()
        .push(message("451", "200", "42", "new prompt"));
    let recovered = client
        .poll(Some(1), &[], &[baseline[0].history.clone().unwrap()])
        .unwrap();
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].text.as_deref(), Some("new prompt"));
    // Existing pre-outage cursors still recover unread old messages.
    established.push_event_for_test(dispatch(message("451", "200", "42", "hint")));
    let recovered = established.poll(None, &[], &old_cursor).unwrap();
    assert_eq!(
        recovered
            .iter()
            .map(|item| item.history.as_ref().unwrap().message_id)
            .collect::<Vec<_>>(),
        vec![440, 450, 451]
    );
}

#[test]
fn malformed_metadata_history_head_does_not_create_a_guessed_baseline() {
    let server = Server::new(|request| {
        if request.path == "/channels/200" {
            let mut metadata = parent();
            metadata["last_message_id"] = json!("0450");
            Reply::json(metadata)
        } else {
            ordinary_reply(request)
        }
    });
    let mut client = server.connect();
    assert!(client.poll(None, &[], &[]).is_err());
    assert!(client.pending.is_empty());
}

#[test]
fn poll_assigns_local_offsets_and_preserves_pending_and_overflow() {
    let server = Server::new(ordinary_reply);
    let mut client = server.connect();
    for index in 0..20 {
        server.push(
            &mut client,
            dispatch(message(
                &(400 + index).to_string(),
                "200",
                "42",
                &index.to_string(),
            )),
        );
    }
    let first = client.poll(Some(17), &[destination()], &history()).unwrap();
    assert_eq!(
        first.iter().map(|item| item.sequence).collect::<Vec<_>>(),
        (17..33).collect::<Vec<_>>()
    );
    assert_eq!(
        client.poll(Some(17), &[destination()], &history()).unwrap()[0]
            .text
            .as_deref(),
        Some("0")
    );
    let mut saved = history();
    saved[0].message_id = 415;
    let next = client.poll(Some(33), &[destination()], &saved).unwrap();
    assert_eq!(
        next.iter().map(|item| item.sequence).collect::<Vec<_>>(),
        vec![33, 34, 35, 36]
    );
    assert_eq!(next[0].text.as_deref(), Some("16"));
    saved[0].message_id = 419;
    assert!(
        client
            .poll(Some(37), &[destination()], &saved)
            .unwrap()
            .is_empty()
    );
    assert!(client.poll(Some(-1), &[destination()], &saved).is_err());
}

#[test]
fn incoming_rejects_other_owner_guild_webhook_dm_and_foreign_channels() {
    let server = Server::new(|request| {
        if request.path == "/channels/301" {
            let mut metadata = conversation_metadata();
            metadata["id"] = json!("301");
            metadata["parent_id"] = json!("999");
            Reply::json(metadata)
        } else if request.path == "/channels/302" {
            let mut metadata = conversation_metadata();
            metadata["id"] = json!("302");
            metadata["topic"] = json!("vendetta:channels:999:42:100:150:200");
            Reply::json(metadata)
        } else {
            ordinary_reply(request)
        }
    });
    let mut client = server.connect();
    let base = message("401", "300", "42", "owned");
    let mut wrong_guild = base.clone();
    wrong_guild["guild_id"] = json!("101");
    let mut dm = base.clone();
    dm["channel_id"] = Value::Null;
    let mut webhook = base.clone();
    webhook["webhook_id"] = json!("42");
    for (index, mut event) in [
        message("401", "300", "43", "outsider"),
        message("401", "300", "123", "bot"),
        message("401", "301", "42", "foreign-parent"),
        message("401", "302", "42", "foreign-owner"),
        message("401", "0300", "42", "noncanonical"),
        wrong_guild,
        dm,
        webhook,
        base,
    ]
    .into_iter()
    .enumerate()
    {
        event["id"] = json!((401 + index).to_string());
        server.push(&mut client, dispatch(event));
    }
    let incoming = client
        .poll(None, &[destination()], &history())
        .unwrap()
        .into_iter()
        .filter(|item| item.authorized)
        .collect::<Vec<_>>();
    assert_eq!(incoming.len(), 1);
    assert_eq!(incoming[0].text.as_deref(), Some("owned"));
    assert_eq!(incoming[0].destination, destination());
}

#[test]
fn text_replies_carry_the_owners_or_this_bots_replied_to_text() {
    const ORIGINAL: &str = "Opening a chat isn't as snappy as I'd like it to be";
    let server = Server::new(ordinary_reply);
    let mut client = server.connect();
    let owner = message("401", "300", "42", ORIGINAL);
    let current = message("402", "300", "42", "Did you see this?");
    server.push(&mut client, dispatch(reply_to(current, owner)));
    let bot = message("403", "300", "123", "Fixed \\*it\\* in `chat.rs`");
    let current = message("404", "300", "42", "Since when?");
    server.push(&mut client, dispatch(reply_to(current, bot)));
    let current = message("405", "300", "42", "my answer");
    server.push(&mut client, dispatch(reply_to(current, menu())));
    let incoming = client.poll(None, &[destination()], &history()).unwrap();
    assert_eq!(incoming.len(), 3);
    assert!(incoming.iter().all(|item| item.authorized));
    let quoted = |index: usize| {
        incoming[index]
            .reply_text
            .as_ref()
            .map(|reply| (reply.text.as_str(), reply.owner))
    };
    assert_eq!(quoted(0), Some((ORIGINAL, true)));
    assert_eq!(incoming[0].text.as_deref(), Some("Did you see this?"));
    assert_eq!(quoted(1), Some(("Fixed *it* in `chat.rs`", false)));
    // A question menu still takes the reply as its answer, never as a quote.
    assert_eq!(incoming[2].reply_to.as_deref(), Some("400"));
    assert!(incoming[2].reply_text.is_none());
}

#[test]
fn unsupported_or_unavailable_references_never_become_contextless_input() {
    let server = Server::new(ordinary_reply);
    let mut client = server.connect();
    let mut reference = message("401", "300", "123", "caption");
    reference["attachments"] = json!([attachment("501", "image/png", png().len())]);
    let base = reply_to(message("402", "300", "42", "do this"), reference);
    let mut cases = Vec::new();
    for key in ["id", "channel_id", "guild_id"] {
        let mut changed = base.clone();
        changed["referenced_message"][key] = json!("999");
        cases.push(changed);
    }
    for key in ["message_id", "channel_id", "guild_id"] {
        let mut changed = base.clone();
        changed["message_reference"][key] = json!("999");
        cases.push(changed);
    }
    let mut deleted = base.clone();
    deleted["referenced_message"] = Value::Null;
    cases.push(deleted);
    let mut missing = base.clone();
    missing
        .as_object_mut()
        .unwrap()
        .remove("referenced_message");
    cases.push(missing);
    let mut forward = base.clone();
    forward["message_reference"]["type"] = json!(1);
    cases.push(forward);
    let mut snapshot = base.clone();
    snapshot["message_snapshots"] = json!([]);
    cases.push(snapshot);
    let mut webhook = base.clone();
    webhook["referenced_message"]["webhook_id"] = json!("123");
    cases.push(webhook);
    let mut unsupported = base.clone();
    unsupported["referenced_message"]["attachments"][0]["content_type"] = json!("application/pdf");
    cases.push(unsupported);
    let mut multiple = base.clone();
    multiple["referenced_message"]["attachments"]
        .as_array_mut()
        .unwrap()
        .push(attachment("502", "image/png", png().len()));
    cases.push(multiple);
    let mut missing_content = base.clone();
    missing_content["referenced_message"]
        .as_object_mut()
        .unwrap()
        .remove("content");
    cases.push(missing_content);
    for (index, mut case) in cases.into_iter().enumerate() {
        case["id"] = json!((402 + index).to_string());
        server.push(&mut client, dispatch(case));
    }
    assert!(
        client
            .poll(None, &[destination()], &history())
            .unwrap()
            .iter()
            .all(|item| !item.authorized)
    );
}

#[test]
fn question_callbacks_require_ack_owner_exact_bot_source_and_live_control() {
    let server = Server::new(ordinary_reply);
    let mut client = server.connect();
    let mut no_ack = interaction();
    no_ack["_vendetta_ack"] = json!(false);
    let mut wrong_owner = interaction();
    wrong_owner["d"]["member"]["user"]["id"] = json!("43");
    let mut webhook = interaction();
    webhook["d"]["message"]["webhook_id"] = json!("123");
    let mut stale = interaction();
    stale["d"]["data"]["custom_id"] = json!("q:nonce:0:pick-0:9");
    let mut wrong_message = interaction();
    wrong_message["d"]["message"]["author"]["id"] = json!("42");
    for event in [no_ack, wrong_owner, webhook, stale, wrong_message] {
        server.push(&mut client, event);
    }
    assert!(
        client
            .poll(None, &[destination()], &history())
            .unwrap()
            .is_empty()
    );
    let mut selected = interaction();
    selected["d"]["data"] = json!({"component_type": 3, "custom_id": rendering::SELECT_ID, "values": ["q:nonce:0:pick-0:1"]});
    server.push(&mut client, selected);
    let incoming = client.poll(None, &[destination()], &history()).unwrap();
    assert_eq!(
        incoming[0].callback.as_ref().unwrap().data,
        "q:nonce:0:pick-0:1"
    );
    client.answer_callback("700", "Accepted").unwrap();
    assert!(client.answer_callback("700", "duplicate").is_err());
    client.clear_keyboard(&destination(), "400").unwrap();
    let requests = server.requests();
    let followup = requests
        .iter()
        .find(|request| request.path.starts_with("/webhooks/"))
        .unwrap();
    assert_eq!(followup.json()["flags"], components::FLAG | 68);
    assert_eq!(followup.json()["allowed_mentions"], json!({"parse": []}));
    assert!(
        !followup
            .headers
            .to_ascii_lowercase()
            .contains("authorization:")
    );
    assert!(
        requests
            .iter()
            .all(|request| !request.path.starts_with("/interactions/"))
    );
    let cleaned = requests.last().unwrap().json();
    assert!(!has_any_controls(&cleaned));
    assert_eq!(
        components::text_content(&cleaned),
        components::text_content(&menu())
    );
}

/// Review (voice): the router's voice-failure notice carries a `vr:` Retry
/// button. Discord must send it and deliver its press, or the notice is
/// never sent, its intent stays uncertain, and the press is dropped.
#[test]
fn review_voice_retry_button_is_sent_and_its_press_delivered() {
    let server = Server::new(ordinary_reply);
    let mut client = server.connect();
    let target = client.create("topic", Some("250")).unwrap();
    let mut rendered = client
            .render(
                "Transcribing your voice note failed. Retry fetches and transcribes it again, within the hour.",
                Format::Plain,
            )
            .unwrap()
            .remove(0);
    rendered.payload["reply_markup"] =
        json!({"inline_keyboard": [[{"text": "Retry", "callback_data": "vr:0123456789abcdef"}]]});
    let sent = client.send_tracked(&target, &rendered);
    assert!(sent.is_ok(), "{:#}", sent.unwrap_err());
    assert!(
        callback_data("vr:0123456789abcdef"),
        "a Retry press is dropped"
    );
}

/// Review (voice, second pass): a press on the Retry Discord was sent is
/// delivered by the transport itself, through the source-message check
/// against the message as Discord stored it.
#[test]
fn review_a_press_on_the_sent_voice_retry_reaches_the_router() {
    let stored = Arc::new(Mutex::new(None::<Value>));
    let keep = stored.clone();
    let server = Server::new(move |request: &Request| {
        match (request.method.as_str(), request.path.as_str()) {
            ("POST", "/channels/300/messages") => {
                let mut result = message("400", "300", "123", "");
                for key in ["components", "flags"] {
                    if let Some(value) = request.json().get(key) {
                        result[key] = value.clone();
                    }
                }
                *keep.lock() = Some(result.clone());
                Reply::json(result)
            }
            ("GET", "/channels/300/messages/400") => Reply::json(keep.lock().clone().unwrap()),
            _ => ordinary_reply(request),
        }
    });
    let mut client = server.connect();
    let target = client.create("topic", Some("250")).unwrap();
    let mut rendered = client
            .render(
                "Transcribing your voice note failed. Retry fetches and transcribes it again, within the hour.",
                Format::Plain,
            )
            .unwrap()
            .remove(0);
    rendered.payload["reply_markup"] =
        json!({"inline_keyboard": [[{"text": "Retry", "callback_data": "vr:0123456789abcdef"}]]});
    assert_eq!(client.send_tracked(&target, &rendered).unwrap(), "400");
    let mut press = interaction();
    press["d"]["message"] = stored.lock().clone().unwrap();
    press["d"]["data"] = json!({"component_type": 2, "custom_id": "vr:0123456789abcdef"});
    server.push(&mut client, press);
    let incoming = client.poll(None, &[destination()], &history()).unwrap();
    assert_eq!(incoming.len(), 1, "the press was dropped");
    let callback = incoming[0].callback.as_ref().unwrap();
    assert_eq!(
        (callback.data.as_str(), callback.message_id.as_str()),
        ("vr:0123456789abcdef", "400")
    );
}

#[test]
fn escaped_custom_question_prompt_retains_reply_identity() {
    let server = Server::new(ordinary_reply);
    let mut client = server.connect();
    let rendered = client
        .render("Which option?", Format::Question)
        .unwrap()
        .remove(0);
    let mut question = message("400", "300", "123", "");
    question["components"] = rendered.payload["components"].clone();
    question["flags"] = rendered.payload["flags"].clone();
    server.push(
        &mut client,
        dispatch(reply_to(message("401", "300", "42", "my answer"), question)),
    );
    let incoming = client.poll(None, &[destination()], &history()).unwrap();
    assert_eq!(incoming[0].reply_to.as_deref(), Some("400"));
    assert_eq!(incoming[0].text.as_deref(), Some("my answer"));
}

#[test]
fn optional_reference_guild_and_nitro_content_keep_authorized_context() {
    let server = Server::new(ordinary_reply);
    let mut client = server.connect();
    let question = message("400", "300", "123", "Vendetta question\\:\nChoose");
    let mut current = reply_to(message("401", "300", "42", &"a".repeat(4000)), question);
    current["message_reference"]
        .as_object_mut()
        .unwrap()
        .remove("guild_id");
    current["referenced_message"]
        .as_object_mut()
        .unwrap()
        .remove("guild_id");
    server.push(&mut client, dispatch(current));
    let incoming = client.poll(None, &[destination()], &history()).unwrap();
    assert_eq!(incoming[0].reply_to.as_deref(), Some("400"));
    assert_eq!(incoming[0].text.as_ref().unwrap().len(), 4000);
    assert!(
        client
            .send(
                &destination(),
                &Rendered {
                    payload: json!({"content": "a".repeat(2001)})
                }
            )
            .is_err()
    );
}

#[test]
fn history_and_callbacks_use_saved_group_not_event_metadata_or_category_name() {
    let server = Server::new(|request| {
        if request.path == "/channels/251" {
            let mut metadata = project_category();
            metadata["id"] = json!("251");
            Reply::json(metadata)
        } else {
            ordinary_reply(request)
        }
    });
    let mut client = server.connect();
    let wrong = Destination {
        group: Some("251".into()),
        ..destination()
    };
    let rendered = client.render("private", Format::Plain).unwrap().remove(0);
    assert!(client.send(&wrong, &rendered).is_err());
    let mut event = interaction();
    event["d"]["parent_id"] = json!("251");
    event["d"]["channel"] = json!({"id": "300", "parent_id": "251"});
    client.push_event_for_test(event.clone());
    client.mark_dirty("300");
    assert!(client.poll(None, &[wrong], &history()).unwrap().is_empty());
    client.push_event_for_test(event);
    let incoming = client.poll(None, &[destination()], &history()).unwrap();
    assert_eq!(incoming.len(), 1);
    assert_eq!(incoming[0].destination, destination());
    assert_eq!(client.interactions["700"].destination, destination());
    server.push(
        &mut client,
        dispatch(message("401", "300", "42", "bound input")),
    );
    client.prefer_dirty = true;
    let incoming = client.poll(Some(1), &[destination()], &history()).unwrap();
    assert_eq!(incoming.len(), 1);
    assert_eq!(incoming[0].destination, destination());
    assert_eq!(
        incoming[0].history.as_ref().unwrap().destination,
        destination()
    );
}
