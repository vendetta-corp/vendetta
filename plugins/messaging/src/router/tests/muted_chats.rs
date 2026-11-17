//! Muted chats and references.

use super::*;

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
        h.history =
            vec![json!({"conversation_key":"conversation-a","title":"Worker","muted":true})];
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
    router
        .flag_command(&destination, chats::Flag::Mute, true)
        .unwrap();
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
    vendetta_protocol::reference::link(
        &vendetta_protocol::reference::conversation_hash("conversation-a"),
        Some(&vendetta_protocol::reference::reply_anchor(text)),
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
    let chat = vendetta_protocol::reference::link(
        &vendetta_protocol::reference::conversation_hash("conversation-a"),
        None,
    );
    let unknown = vendetta_protocol::reference::link(
        &vendetta_protocol::reference::conversation_hash("conversation-a"),
        Some("0000000000000000"),
    );
    let elsewhere = vendetta_protocol::reference::link(
        &vendetta_protocol::reference::conversation_hash("conversation-z"),
        None,
    );
    let text = format!(
        "See [the fix]({}), [the chat]({chat}), [older]({unknown}), and [another]({elsewhere}).",
        reference_to("The login fix is done.")
    );
    harness.lock().batches.insert(
        Some("first".into()),
        batch("second", &[("reply-2", &text)], false),
    );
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
                anchor: vendetta_protocol::reference::reply_anchor("The login fix is done."),
                message_id: first,
            },
            chats::ReplyReceipt {
                anchor: vendetta_protocol::reference::reply_anchor(&text),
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
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("first", &[("reply-1", &text)], false),
    );
    router.tick().unwrap();
    assert!(sent_texts(&harness).contains(&"See the fix.".to_owned()));
    router.configure_web_links(Some("wss://host.ts.net:8743/v1".into()));
    harness.lock().batches.insert(
        Some("first".into()),
        batch("second", &[("reply-2", &text)], false),
    );
    router.tick().unwrap();
    let web = format!(
        "See [the fix](https://host.ts.net:8743/?conversation={}&reply={}).",
        vendetta_protocol::reference::conversation_hash("conversation-a"),
        vendetta_protocol::reference::reply_anchor("Done."),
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
    hub.lock().push = vec![sender];
    router.tick().unwrap();
    assert_eq!(app_topic(&hub)["muted"], false);
    harness.lock().agents[0]["muted"] = json!(true);
    router.tick().unwrap();
    let topic = app_topic(&hub);
    assert_eq!(topic["muted"], true);
    assert!(
        hub.lock().recorded().iter().any(|(_, event)| {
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
    let long = format!(
        "{}\n\nThe end.",
        "A paragraph of the reply.\n\n".repeat(1600)
    );
    harness.lock().transcript_history = vec![
        // The core cuts long history short; its anchor is over the whole reply.
        json!({"owner":false,"text":"Earlier answer, cut short…","ts_ms":1_700_000_000_000_i64,"key":1,
            "anchor":vendetta_protocol::reference::reply_anchor("Earlier answer.")}),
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
        vendetta_protocol::reference::reply_anchor("Earlier answer.")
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
        vendetta_protocol::reference::reply_anchor(&long)
    );
    assert!(live[1..].iter().all(|part| part.get("anchor").is_none()));
}

#[test]
fn app_messages_list_references_with_their_chats() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    let reply = reference_to("Done.");
    let elsewhere = vendetta_protocol::reference::link(
        &vendetta_protocol::reference::conversation_hash("conversation-z"),
        None,
    );
    let text = format!("See [it]({reply}) and [that]({elsewhere}).");
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("next", &[("m1", &text)], false),
    );
    router.tick().unwrap();
    let message = app_messages(&hub)
        .into_iter()
        .find(|message| message["text"] == text)
        .unwrap();
    assert_eq!(
        message["refs"],
        json!([
            {"link": reply, "topic": topic,
             "anchor": vendetta_protocol::reference::reply_anchor("Done.")},
            {"link": elsewhere},
        ])
    );
    assert_eq!(message["links"], Value::Null, "not web links");
}

fn sent_with_quiet(harness: &Arc<Mutex<Harness>>) -> Vec<(String, bool)> {
    let harness = harness.lock();
    harness
        .sent
        .iter()
        .zip(&harness.sent_quiet)
        .map(|(message, quiet)| {
            (
                message["text"].as_str().unwrap_or_default().to_owned(),
                *quiet,
            )
        })
        .collect()
}

#[test]
fn a_quiet_turns_reply_and_progress_go_quietly_and_its_question_does_not() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    {
        let mut h = harness.lock();
        h.agents[0]["state"] = json!("running");
        h.agents[0]["quiet"] = json!(true);
    }
    commentary(&harness, "turn-1", "Working on the team update");
    router.tick().unwrap();
    harness.lock().agents[0]["state"] = json!("idle");
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("first", &[("reply-1", "Relayed quietly.")], false),
    );
    router.tick().unwrap();
    let sent = sent_with_quiet(&harness);
    let progress = sent
        .iter()
        .find(|(text, _)| text.contains("Working on the team update"))
        .unwrap_or_else(|| panic!("{sent:?}"));
    assert!(progress.1, "a quiet turn's progress is quiet");
    assert!(
        sent.contains(&("Relayed quietly.".to_owned(), true)),
        "{sent:?}"
    );
    assert!(!harness.lock().quiet, "the switch is off again");
    // The same quiet turn's question still notifies.
    harness.lock().agents[0]["state"] = json!("input");
    pending_question(&harness);
    router.tick().unwrap();
    let sent = sent_with_quiet(&harness);
    let question = sent
        .iter()
        .find(|(text, _)| text.contains("Confidential question sentinel"))
        .unwrap_or_else(|| panic!("{sent:?}"));
    assert!(!question.1, "a question notifies");
    // A turn that is not quiet sends as usual.
    {
        let mut h = harness.lock();
        h.agents[0]["state"] = json!("idle");
        h.agents[0]["question_pending"] = json!(false);
        h.questions.clear();
        h.agents[0]["quiet"] = json!(false);
        h.batches.insert(
            Some("first".into()),
            batch("second", &[("reply-2", "Loud reply.")], false),
        );
    }
    router.tick().unwrap();
    assert!(
        sent_with_quiet(&harness).contains(&("Loud reply.".to_owned(), false)),
        "{:?}",
        sent_with_quiet(&harness)
    );
}

#[test]
fn any_turns_progress_goes_quietly_and_its_reply_does_not() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    harness.lock().agents[0]["state"] = json!("running");
    commentary(&harness, "turn-1", "By V I'll take it you mean B");
    router.tick().unwrap();
    harness.lock().agents[0]["state"] = json!("idle");
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("first", &[("reply-1", "It means B.")], false),
    );
    router.tick().unwrap();
    let sent = sent_with_quiet(&harness);
    let progress = sent
        .iter()
        .find(|(text, _)| text.contains("By V I'll take it you mean B"))
        .unwrap_or_else(|| panic!("{sent:?}"));
    assert!(progress.1, "a turn's in-between response notifies no one");
    assert!(
        sent.contains(&("It means B.".to_owned(), false)),
        "{sent:?}"
    );
    assert!(!harness.lock().quiet, "the switch is off again");
}

#[test]
fn app_quiet_turns_push_nothing_for_their_reply_but_do_for_their_question() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    let (sender, receiver) = std::sync::mpsc::sync_channel(8);
    hub.lock().push = vec![sender];
    router.tick().unwrap();
    harness.lock().agents[0]["quiet"] = json!(true);
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("next", &[("m1", "Quiet relay reply.")], false),
    );
    router.tick().unwrap();
    assert!(
        app_messages(&hub)
            .iter()
            .any(|message| message["text"] == "Quiet relay reply."),
        "the reply shows"
    );
    assert!(receiver.try_recv().is_err(), "no push for a quiet reply");
    assert!(hub.lock().unread() > 0, "it still counts unread");
    harness.lock().agents[0]["state"] = json!("input");
    pending_question(&harness);
    router.tick().unwrap();
    let push = receiver.try_recv().expect("a quiet turn's question pushes");
    assert!(push.question, "{push:?}");
}

fn told_kept(harness: &Arc<Mutex<Harness>>) -> Vec<(String, bool, Option<i64>)> {
    harness
        .lock()
        .chats
        .clone()
        .unwrap_or_default()
        .into_iter()
        .map(|chat| (chat.conversation_key, chat.kept, chat.deletes_ms))
        .collect()
}

#[test]
fn kept_flags_and_deletion_times_reach_the_transport_from_agents_and_history() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    assert_eq!(
        told_kept(&harness),
        [("conversation-a".to_owned(), false, None)]
    );
    harness.lock().agents[0]["kept"] = json!(true);
    router.tick().unwrap();
    assert_eq!(
        told_kept(&harness),
        [("conversation-a".to_owned(), true, None)]
    );
    // Exited, its chat shows what history says, and when auto-delete removes it.
    {
        let mut h = harness.lock();
        h.agents.clear();
        h.history = vec![json!({"conversation_key":"conversation-a","title":"Worker",
            "exited":true,"kept":false,"deletes_ms":1_700_000_000_000_i64})];
    }
    router.tick().unwrap();
    assert_eq!(
        told_kept(&harness),
        [("conversation-a".to_owned(), false, Some(1_700_000_000_000))]
    );
    harness.lock().history[0]["deletes_ms"] = json!(1_700_000_100_000_i64);
    router.tick().unwrap();
    assert_eq!(
        told_kept(&harness),
        [("conversation-a".to_owned(), false, Some(1_700_000_100_000))]
    );
    harness.lock().history[0]["kept"] = json!(true);
    router.tick().unwrap();
    assert_eq!(
        told_kept(&harness),
        [("conversation-a".to_owned(), true, None)],
        "a kept conversation is never deleted"
    );
}

#[test]
fn keep_and_unkeep_work_in_a_stopped_agents_topic_and_say_what_they_did() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    {
        let mut h = harness.lock();
        h.agents.clear();
        h.history = vec![json!({"conversation_key":"conversation-a","title":"Worker",
            "exited":true,"kept":false,"deletes_ms":1_700_000_000_000_i64})];
    }
    router.tick().unwrap();
    update(&mut router, &harness, 1, "/keep", false);
    router.tick().unwrap();
    let keeps = |harness: &Arc<Mutex<Harness>>| -> Vec<Value> {
        harness
            .lock()
            .calls
            .iter()
            .filter(|(name, _)| name == "keep_agents")
            .map(|(_, args)| args.clone())
            .collect()
    };
    assert_eq!(
        keeps(&harness),
        [json!({"agents":["conversation-a"],"kept":true})]
    );
    assert_eq!(
        told_kept(&harness),
        [("conversation-a".to_owned(), true, None)]
    );
    assert!(
        sent_texts(&harness)
            .iter()
            .any(|text| text.starts_with("Kept:")),
        "{:?}",
        sent_texts(&harness)
    );
    assert!(mutations(&harness).is_empty(), "nothing reaches the agent");
    update(&mut router, &harness, 2, "/unkeep", false);
    router.tick().unwrap();
    assert_eq!(
        keeps(&harness)[1],
        json!({"agents":["conversation-a"],"kept":false})
    );
    assert!(!told_kept(&harness)[0].1);
    assert!(
        sent_texts(&harness)
            .iter()
            .any(|text| text.starts_with("No longer kept:"))
    );
    // The root chat has no conversation of its own to keep.
    update(&mut router, &harness, 3, "/keep", true);
    router.tick().unwrap();
    assert_eq!(keeps(&harness).len(), 2);
    assert!(
        sent_texts(&harness)
            .iter()
            .any(|text| text.starts_with("Use /keep inside an agent's topic"))
    );
}

#[test]
fn a_keep_made_here_stands_until_the_listing_shows_it() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    harness.lock().mute_lags = true;
    let destination = router.state.topics[0].destination.clone().unwrap();
    router
        .flag_command(&destination, chats::Flag::Keep, true)
        .unwrap();
    assert!(told_kept(&harness)[0].1);
    router.tick().unwrap();
    assert!(told_kept(&harness)[0].1);
    harness.lock().agents[0]["kept"] = json!(true);
    router.tick().unwrap();
    harness.lock().agents[0]["kept"] = json!(false);
    router.tick().unwrap();
    assert!(!told_kept(&harness)[0].1, "settled, the listing decides");
}

/// The core's auto-delete pass deletes a stopped conversation as a confirmed
/// manual deletion does: the history entry goes, and one request per bound
/// topic reaches the router of its platform, ready, its process proven gone.
fn auto_delete(router: &mut Router, harness: &Arc<Mutex<Harness>>) -> Destination {
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    // The agent stops, and auto-delete will remove it once it has been
    // stopped long enough.
    {
        let mut h = harness.lock();
        h.agents.clear();
        h.history = vec![json!({"conversation_key":"conversation-a","title":"Worker",
            "exited":true,"kept":false,"deletes_ms":1_700_000_000_000_i64})];
    }
    router.tick().unwrap();
    assert!(!router.state.topics[0].deleted);
    harness.lock().history.clear();
    local_request(router, harness, DeletionState::Ready);
    router.tick().unwrap();
    destination
}

#[test]
fn auto_delete_removes_a_telegram_topic_or_discord_channel_as_a_manual_delete_does() {
    for platform in ["telegram", "discord"] {
        let (_directory, harness, mut router) = platform_fixture("idle", platform == "telegram");
        harness.lock().discord = platform == "discord";
        let destination = auto_delete(&mut router, &harness);
        let h = harness.lock();
        assert_eq!(h.deleted_topics, [destination], "{platform}");
        assert!(router.state.topics[0].deleted, "{platform}");
        assert_eq!(h.deletions[0].state, DeletionState::Deleted, "{platform}");
        assert!(
            h.calls
                .iter()
                .all(|(name, _)| !matches!(name.as_str(), "close_agent" | "close_idle_agent")),
            "{platform}: a stopped agent is never closed"
        );
        drop(h);
        // Never recreated or deleted again.
        router.tick().unwrap();
        assert_eq!(harness.lock().deleted_topics.len(), 1, "{platform}");
        assert_eq!(harness.lock().creates, 1, "{platform}");
    }
}

#[test]
fn auto_delete_removes_the_app_chat_as_a_manual_delete_does() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    let topic = app_topic(&hub)["id"].as_str().unwrap().to_owned();
    {
        let mut h = harness.lock();
        h.agents.clear();
        h.history = vec![json!({"conversation_key":"conversation-a","title":"Worker",
            "exited":true,"kept":false,"deletes_ms":1_700_000_000_000_i64})];
    }
    router.tick().unwrap();
    assert_eq!(app_topic(&hub)["deletes_ms"], 1_700_000_000_000_i64);
    assert_eq!(app_topic(&hub)["kept"], false);
    let cursor = hub.lock().seq;
    harness.lock().history.clear();
    local_request(&mut router, &harness, DeletionState::Ready);
    router.tick().unwrap();
    assert!(router.state.topics[0].deleted);
    assert_eq!(harness.lock().deletions[0].state, DeletionState::Deleted);
    let state = hub.lock();
    assert!(state.topic(&topic).is_none());
    assert!(state.recorded().iter().any(|(seq, event)| {
        let event: Value = serde_json::from_str(event).unwrap();
        *seq > cursor && event["type"] == "topic_deleted" && event["topic"] == topic
    }));
}

#[test]
fn app_chats_show_kept_and_when_auto_delete_removes_them() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    assert_eq!(app_topic(&hub)["kept"], false);
    assert!(app_topic(&hub).get("deletes_ms").is_none());
    let cursor = hub.lock().seq;
    harness.lock().agents[0]["kept"] = json!(true);
    router.tick().unwrap();
    assert_eq!(app_topic(&hub)["kept"], true);
    assert!(
        hub.lock().recorded().iter().any(|(seq, event)| {
            let event: Value = serde_json::from_str(event).unwrap();
            *seq > cursor && event["type"] == "topic" && event["topic"]["kept"] == true
        }),
        "every device hears of it"
    );
}

#[test]
fn app_chats_show_a_session_waiting_to_reload_for_new_tools() {
    let (_directory, harness, hub, mut router) = app_fixture("idle");
    router.tick().unwrap();
    assert_eq!(app_topic(&hub)["reload_pending"], false);
    let cursor = hub.lock().seq;
    harness.lock().agents[0]["reload_pending"] = json!(true);
    router.tick().unwrap();
    assert_eq!(app_topic(&hub)["reload_pending"], true);
    assert!(
        hub.lock().recorded().iter().any(|(seq, event)| {
            let event: Value = serde_json::from_str(event).unwrap();
            *seq > cursor && event["type"] == "topic" && event["topic"]["reload_pending"] == true
        }),
        "every device hears of it"
    );
    harness.lock().agents[0]["reload_pending"] = json!(false);
    router.tick().unwrap();
    assert_eq!(app_topic(&hub)["reload_pending"], false);
}
