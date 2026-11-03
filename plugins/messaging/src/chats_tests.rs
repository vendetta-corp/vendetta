// Muted chats and references. Included by `router::tests`.

fn told(harness: &Arc<Mutex<Harness>>) -> Vec<(String, bool)> {
    harness
        .lock()
        .chats
        .clone()
        .unwrap_or_default()
        .into_iter()
        .map(|chat| (chat.conversation_key, chat.muted))
        .collect()
}

#[test]
fn muted_flags_reach_the_transport_from_live_agents_and_from_history() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    assert_eq!(told(&harness), [("conversation-a".to_owned(), false)]);
    harness.lock().agents[0]["muted"] = json!(true);
    router.tick().unwrap();
    assert_eq!(told(&harness), [("conversation-a".to_owned(), true)]);
    // Exited, its chat keeps what history says.
    {
        let mut h = harness.lock();
        h.agents.clear();
        h.history = vec![json!({"conversation_key":"conversation-a","title":"Worker","muted":true})];
    }
    router.tick().unwrap();
    assert_eq!(told(&harness), [("conversation-a".to_owned(), true)]);
    harness.lock().history[0]["muted"] = json!(false);
    router.tick().unwrap();
    assert_eq!(told(&harness), [("conversation-a".to_owned(), false)]);
}

#[test]
fn mute_and_unmute_work_in_an_agent_topic_and_say_what_they_did() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    update(&mut router, &harness, 1, "/mute", false);
    router.tick().unwrap();
    let mutes = |harness: &Arc<Mutex<Harness>>| -> Vec<Value> {
        harness
            .lock()
            .calls
            .iter()
            .filter(|(name, _)| name == "mute_agents")
            .map(|(_, args)| args.clone())
            .collect()
    };
    assert_eq!(
        mutes(&harness),
        [json!({"agents":["conversation-a"],"muted":true})]
    );
    assert_eq!(told(&harness), [("conversation-a".to_owned(), true)]);
    assert!(
        sent_texts(&harness)
            .iter()
            .any(|text| text.starts_with("Muted:")),
        "{:?}",
        sent_texts(&harness)
    );
    assert!(mutations(&harness).is_empty(), "nothing reaches the agent");
    update(&mut router, &harness, 2, "/unmute", false);
    router.tick().unwrap();
    assert_eq!(
        mutes(&harness)[1],
        json!({"agents":["conversation-a"],"muted":false})
    );
    assert_eq!(told(&harness), [("conversation-a".to_owned(), false)]);
    // The root chat has no agent of its own to mute.
    update(&mut router, &harness, 3, "/mute", true);
    router.tick().unwrap();
    assert_eq!(mutes(&harness).len(), 2);
    assert!(
        sent_texts(&harness)
            .iter()
            .any(|text| text.starts_with("Use /mute inside an agent's topic"))
    );
}

#[test]
fn a_mute_made_here_stands_until_the_listing_shows_it() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    harness.lock().mute_lags = true;
    let destination = router.state.topics[0].destination.clone().unwrap();
    router.mute_command(&destination, true).unwrap();
    assert_eq!(told(&harness), [("conversation-a".to_owned(), true)]);
    // A listing read before the worker's change still shows it unmuted.
    router.tick().unwrap();
    assert_eq!(told(&harness), [("conversation-a".to_owned(), true)]);
    harness.lock().agents[0]["muted"] = json!(true);
    router.tick().unwrap();
    assert_eq!(told(&harness), [("conversation-a".to_owned(), true)]);
    // Settled, the listing alone decides again.
    harness.lock().agents[0]["muted"] = json!(false);
    router.tick().unwrap();
    assert_eq!(told(&harness), [("conversation-a".to_owned(), false)]);
}

fn reference_to(text: &str) -> String {
    muxscope_protocol::reference::link(
        &muxscope_protocol::reference::conversation_hash("conversation-a"),
        Some(&muxscope_protocol::reference::reply_anchor(text)),
    )
}

#[test]
fn references_link_to_the_reply_where_the_transport_knows_it() {
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().status_enabled = true;
    router.tick().unwrap();
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("first", &[("reply-1", "  The login fix is done.\n")], false),
    );
    router.tick().unwrap();
    let first = router.state.topics[0].latest_reply.clone().unwrap();
    let thread = router.state.topics[0]
        .destination
        .clone()
        .unwrap()
        .thread
        .unwrap();
    let chat = muxscope_protocol::reference::link(
        &muxscope_protocol::reference::conversation_hash("conversation-a"),
        None,
    );
    let unknown = muxscope_protocol::reference::link(
        &muxscope_protocol::reference::conversation_hash("conversation-a"),
        Some("0000000000000000"),
    );
    let elsewhere = muxscope_protocol::reference::link(
        &muxscope_protocol::reference::conversation_hash("conversation-z"),
        None,
    );
    let text = format!(
        "See [the fix]({}), [the chat]({chat}), [older]({unknown}), and [another]({elsewhere}).",
        reference_to("The login fix is done.")
    );
    harness
        .lock()
        .batches
        .insert(Some("first".into()), batch("second", &[("reply-2", &text)], false));
    router.tick().unwrap();
    let base = format!("https://discord.com/channels/1/{thread}");
    let sent = sent_texts(&harness);
    assert!(
        sent.contains(&format!(
            "See [the fix]({base}/{first}), [the chat]({base}), [older]({base}), and another."
        )),
        "{sent:?}"
    );
    assert_eq!(
        router.state.topics[0].replies,
        [
            chats::ReplyReceipt {
                anchor: muxscope_protocol::reference::reply_anchor("The login fix is done."),
                message_id: first,
            },
            chats::ReplyReceipt {
                anchor: muxscope_protocol::reference::reply_anchor(&text),
                message_id: router.state.topics[0].latest_reply.clone().unwrap(),
            },
        ]
    );
}

#[test]
fn references_use_the_web_client_where_the_transport_has_no_message_links() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let text = format!("See [the fix]({}).", reference_to("Done."));
    harness
        .lock()
        .batches
        .insert(Some("baseline".into()), batch("first", &[("reply-1", &text)], false));
    router.tick().unwrap();
    assert!(sent_texts(&harness).contains(&"See the fix.".to_owned()));
    router.configure_web_links(Some("wss://host.ts.net:8743/v1".into()));
    harness
        .lock()
        .batches
        .insert(Some("first".into()), batch("second", &[("reply-2", &text)], false));
    router.tick().unwrap();
    let web = format!(
        "See [the fix](https://host.ts.net:8743/?conversation={}&reply={}).",
        muxscope_protocol::reference::conversation_hash("conversation-a"),
        muxscope_protocol::reference::reply_anchor("Done."),
    );
    assert!(
        sent_texts(&harness).contains(&web),
        "{:?}",
        sent_texts(&harness)
    );
}

#[test]
fn app_chats_show_muted_and_stay_quiet_but_for_alerts() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    let (sender, receiver) = std::sync::mpsc::sync_channel(8);
    hub.lock().push = Some(sender);
    router.tick().unwrap();
    assert_eq!(app_topic(&hub)["muted"], false);
    harness.lock().agents[0]["muted"] = json!(true);
    router.tick().unwrap();
    let topic = app_topic(&hub);
    assert_eq!(topic["muted"], true);
    assert!(
        hub.lock().events.iter().any(|(_, event)| {
            let event: Value = serde_json::from_str(event).unwrap();
            event["type"] == "topic" && event["topic"]["muted"] == true
        }),
        "every device hears of it"
    );
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("next", &[("m1", "Finished quietly.")], false),
    );
    router.tick().unwrap();
    assert!(
        app_messages(&hub)
            .iter()
            .any(|message| message["text"] == "Finished quietly.")
    );
    assert!(receiver.try_recv().is_err(), "no push for a muted chat");
    assert_eq!(hub.lock().unread(), 0, "the badge leaves it out");
    let destination = router.state.topics[0].destination.clone().unwrap();
    router
        .transport
        .alert(
            Some(&destination),
            7,
            "Time to look",
            crate::app_wire::AlertSound::Bell,
        )
        .unwrap();
    let alert = receiver.try_recv().expect("an alert still sounds");
    assert_eq!(alert.badge, 0);
    harness.lock().agents[0]["muted"] = json!(false);
    router.tick().unwrap();
    assert_eq!(app_topic(&hub)["muted"], false);
    assert!(hub.lock().unread() > 0, "unmuted, its unread counts again");
}

#[test]
fn app_final_replies_carry_their_anchor_live_and_in_history() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    let long = format!("{}\n\nThe end.", "A paragraph of the reply.\n\n".repeat(1600));
    harness.lock().transcript_history = vec![
        // The core cuts long history short; its anchor is over the whole reply.
        json!({"owner":false,"text":"Earlier answer, cut short…","ts_ms":1_700_000_000_000_i64,"key":1,
            "anchor":muxscope_protocol::reference::reply_anchor("Earlier answer.")}),
        json!({"owner":true,"text":"Earlier question?","ts_ms":1_700_000_000_001_i64,"key":2}),
    ];
    router.tick().unwrap();
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("next", &[("m1", &format!("  {long}  "))], false),
    );
    for _ in 0..3 {
        router.tick().unwrap();
    }
    let messages = app_messages(&hub);
    let earlier = messages
        .iter()
        .find(|message| message["text"] == "Earlier answer, cut short…")
        .unwrap();
    assert_eq!(earlier["history"], true);
    assert_eq!(
        earlier["anchor"],
        muxscope_protocol::reference::reply_anchor("Earlier answer.")
    );
    assert!(
        messages
            .iter()
            .find(|message| message["text"] == "Earlier question?")
            .unwrap()
            .get("anchor")
            .is_none()
    );
    let live: Vec<&Value> = messages
        .iter()
        .filter(|message| message["format"] == "markdown" && message.get("history").is_none())
        .collect();
    assert!(live.len() > 1, "a long reply comes in parts");
    assert_eq!(
        live[0]["anchor"],
        muxscope_protocol::reference::reply_anchor(&long)
    );
    assert!(live[1..].iter().all(|part| part.get("anchor").is_none()));
}

#[test]
fn app_messages_list_references_with_their_chats() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    let reply = reference_to("Done.");
    let elsewhere = muxscope_protocol::reference::link(
        &muxscope_protocol::reference::conversation_hash("conversation-z"),
        None,
    );
    let text = format!("See [it]({reply}) and [that]({elsewhere}).");
    harness
        .lock()
        .batches
        .insert(Some("baseline".into()), batch("next", &[("m1", &text)], false));
    router.tick().unwrap();
    let message = app_messages(&hub)
        .into_iter()
        .find(|message| message["text"] == text)
        .unwrap();
    assert_eq!(
        message["refs"],
        json!([
            {"link": reply, "topic": topic,
             "anchor": muxscope_protocol::reference::reply_anchor("Done.")},
            {"link": elsewhere},
        ])
    );
    assert_eq!(message["links"], Value::Null, "not web links");
}
