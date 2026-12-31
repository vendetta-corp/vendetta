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
fn a_pull_request_in_a_reply_gets_its_agents_change_link() {
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().agents[0]["annotations"] = json!({"diff": {
        "change": "vendetta://page/diff/change-ab12cd34",
        "change_pr": "https://github.com/me/app/pull/7",
    }});
    router.tick().unwrap();
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch(
            "first",
            &[("reply-1", "Opened https://github.com/me/app/pull/7.")],
            false,
        ),
    );
    router.tick().unwrap();
    let sent = sent_texts(&harness);
    assert!(
        sent.contains(
            &"Opened https://github.com/me/app/pull/7 ([change](vendetta://page/diff/change-ab12cd34)).".to_owned()
        ),
        "{sent:?}"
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
    let host = "wss://host.ts.net:8743/v1";
    router.configure_web_links(vendetta_protocol::WebClient::new(host, None));
    harness.lock().batches.insert(
        Some("first".into()),
        batch("second", &[("reply-2", &text)], false),
    );
    router.tick().unwrap();
    let chat = vendetta_protocol::reference::conversation_hash("conversation-a");
    let reply = vendetta_protocol::reference::reply_anchor("Done.");
    let web =
        format!("See [the fix](https://host.ts.net:8743/?conversation={chat}&reply={reply}).");
    assert!(
        sent_texts(&harness).contains(&web),
        "{:?}",
        sent_texts(&harness)
    );
    // In the web app at an address of its own, which names the server.
    let app = Some("https://web.ts.net");
    router.configure_web_links(vendetta_protocol::WebClient::new(host, app));
    harness.lock().batches.insert(
        Some("second".into()),
        batch("third", &[("reply-3", &text)], false),
    );
    router.tick().unwrap();
    let web = format!(
        "See [the fix](https://web.ts.net/#/at/host.ts.net:8743/conversation/{chat}/reply/{reply})."
    );
    assert!(
        sent_texts(&harness).contains(&web),
        "{:?}",
        sent_texts(&harness)
    );
}

/// A link a sandbox's agent wrote, and one its host wrote before links read
/// the same everywhere, go to the channel the host keeps for that agent.
#[test]
fn a_link_from_inside_a_sandbox_goes_to_its_agents_channel() {
    use vendetta_protocol::reference::{conversation_hash, key_hash, link};
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().status_enabled = true;
    let inside = vendetta_protocol::serialized_key("conversation", &["omp", "session-a"]);
    let key = vendetta_protocol::sandbox_key("shop", &inside).unwrap();
    harness.lock().agents[0]["conversation_key"] = json!(key);
    router.tick().unwrap();
    let thread = router.state.topics[0]
        .destination
        .clone()
        .unwrap()
        .thread
        .unwrap();
    let text = format!(
        "[a]({}) [b]({}) [c]({})",
        link(&conversation_hash(&inside), None),
        link(&key_hash(&key), None),
        link(&conversation_hash("another"), None),
    );
    let base = format!("https://discord.com/channels/1/{thread}");
    assert_eq!(
        router.outbound_references(&text),
        format!("[a]({base}) [b]({base}) c")
    );
}

/// A link made before the agent had a session goes to its channel once it has
/// one, over a restart and past its exit; after `/clear`, to the first
/// conversation's channel still, and nowhere once its key is spent.
#[test]
fn a_link_from_before_the_session_goes_to_its_agents_channel_alone() {
    use vendetta_protocol::reference::{conversation_hash, link};
    let (directory, harness, mut router) = fixture("idle");
    harness.lock().status_enabled = true;
    let process = vendetta_protocol::process_key("boot", "omp", 7, "11");
    let text = format!("[a]({})", link(&conversation_hash(&process), None));
    let conversation =
        |session: &str| vendetta_protocol::serialized_key("conversation", &["omp", session]);
    let list = |conversation: &str, session: &str, early: Value, spent: bool| {
        let mut agent = agent("idle");
        agent["process_key"] = json!(process);
        agent["conversation_key"] = json!(conversation);
        agent["session_id"] = json!(session);
        agent["early_keys"] = early;
        agent["process_key_spent"] = json!(spent);
        agent
    };
    let channel = |router: &Router, key: &str| {
        let mut topics = router.state.topics.iter();
        let topic = topics.find(|topic| topic.conversation_key == key).unwrap();
        let thread = topic.destination.clone().unwrap().thread.unwrap();
        format!("[a](https://discord.com/channels/1/{thread})")
    };
    let (first, second) = (conversation("first"), conversation("second"));

    harness.lock().agents = vec![list(&first, "first", json!([process]), false)];
    router.tick().unwrap();
    let there = channel(&router, &first);
    assert_eq!(router.outbound_references(&text), there);
    drop(router);
    let mut router = reopen(&directory, &harness);
    assert_eq!(router.outbound_references(&text), there, "after a restart");

    harness.lock().agents = vec![list(&second, "second", json!([]), false)];
    router.tick().unwrap();
    assert_ne!(channel(&router, &second), there);
    assert_eq!(router.outbound_references(&text), there, "after a /clear");

    harness.lock().agents = vec![list(&second, "second", json!([]), true)];
    router.tick().unwrap();
    assert_eq!(router.outbound_references(&text), "a", "spent");
}

/// A session on a host and in its sandbox, each with its own channel: a link
/// naming one copy (`fleet_key`), as the Master is given when there are two,
/// goes to that copy's channel, on a worker joined to a coordinator or not.
#[test]
fn a_link_naming_one_of_two_copies_goes_to_that_copys_channel() {
    use vendetta_protocol::reference::{conversation_hash, link, place_hash};
    const OWN: &str = "00112233aabbccdd";
    for joined in [None, Some(OWN)] {
        let (_directory, harness, mut router) = fixture("idle");
        let host = vendetta_protocol::serialized_key("conversation", &["omp", "session-a"]);
        let boxed = vendetta_protocol::sandbox_key("shop", &host).unwrap();
        {
            let mut harness = harness.lock();
            harness.status_enabled = true;
            harness.fleet_id = joined.map(str::to_owned);
            harness.agents[0]["conversation_key"] = json!(host);
            let mut copy = project_agent("shop", "b");
            copy["conversation_key"] = json!(boxed);
            harness.agents.push(copy);
        }
        router.tick().unwrap();
        let channel = |key: &str| {
            let mut topics = router.state.topics.iter();
            let topic = topics.find(|topic| topic.conversation_key == key).unwrap();
            let thread = topic.destination.clone().unwrap().thread.unwrap();
            format!("https://discord.com/channels/1/{thread}")
        };
        assert_ne!(channel(&host), channel(&boxed));
        for key in [&host, &boxed] {
            let text = format!("[a]({})", link(&place_hash(key, joined), None));
            let wanted = format!("[a]({})", channel(key));
            assert_eq!(router.outbound_references(&text), wanted, "{joined:?}");
        }
        // The hash both share opens the nearest.
        let text = format!("[a]({})", link(&conversation_hash(&host), None));
        let wanted = format!("[a]({})", channel(&host));
        assert_eq!(router.outbound_references(&text), wanted, "{joined:?}");
    }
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

/// It is sent once its agent may be at another turn.
#[test]
fn a_reply_that_says_whether_it_is_quiet_is_sent_so_whatever_its_agent_is() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let mut last = "baseline".to_owned();
    for (at, (agent, reply)) in [(false, true), (true, false)].into_iter().enumerate() {
        let (next, text) = (format!("batch-{at}"), format!("Reply {at}."));
        let mut answer = batch(&next, &[(&format!("reply-{at}"), &text)], false);
        answer["messages"][0]["quiet"] = json!(reply);
        {
            let mut h = harness.lock();
            h.agents[0]["quiet"] = json!(agent);
            h.batches.insert(Some(last), answer);
        }
        router.tick().unwrap();
        let sent = sent_with_quiet(&harness);
        assert!(sent.contains(&(text, reply)), "{sent:?}");
        last = next;
    }
}

/// The texts sent, each with whether the transport's routine switch was on.
fn sent_with_routine(harness: &Arc<Mutex<Harness>>) -> Vec<(String, bool)> {
    let harness = harness.lock();
    harness
        .sent
        .iter()
        .zip(&harness.sent_routine)
        .map(|(message, routine)| {
            (
                message["text"].as_str().unwrap_or_default().to_owned(),
                *routine,
            )
        })
        .collect()
}

#[test]
fn only_a_team_updates_quiet_reply_is_routine_and_a_quiet_schedules_is_not() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    // A team update's turn.
    {
        let mut h = harness.lock();
        h.agents[0]["state"] = json!("running");
        h.agents[0]["quiet"] = json!(true);
    }
    router.tick().unwrap();
    harness.lock().agents[0]["state"] = json!("idle");
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("first", &[("reply-1", "Relayed.")], false),
    );
    router.tick().unwrap();
    let sent = sent_with_routine(&harness);
    assert!(sent.contains(&("Relayed.".to_owned(), true)), "{sent:?}");
    assert!(!harness.lock().routine, "the switch is off again");
    // A quiet schedule's turn, right after it.
    {
        let mut h = harness.lock();
        h.agents[0]["state"] = json!("running");
        h.agents[0]["quiet_schedule"] = json!(true);
    }
    router.tick().unwrap();
    harness.lock().agents[0]["state"] = json!("idle");
    harness.lock().batches.insert(
        Some("first".into()),
        batch("second", &[("reply-2", "Scheduled.")], false),
    );
    router.tick().unwrap();
    let sent = sent_with_routine(&harness);
    assert!(sent.contains(&("Scheduled.".to_owned(), false)), "{sent:?}");
    assert!(!harness.lock().routine);
    // A quiet turn is quiet either way.
    assert!(sent_with_quiet(&harness).contains(&("Scheduled.".to_owned(), true)));
}

#[test]
fn only_a_flagged_reply_is_sent_flagged() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    harness.lock().agents[0]["flagged"] = json!(true);
    harness.lock().batches.insert(
        Some("baseline".into()),
        batch("first", &[("reply-1", "Needs you.")], false),
    );
    router.tick().unwrap();
    assert_eq!(harness.lock().sent_flagged.last(), Some(&true));
    assert!(!harness.lock().flagged, "the switch is off again");
    harness.lock().agents[0]["flagged"] = json!(false);
    harness.lock().batches.insert(
        Some("first".into()),
        batch("second", &[("reply-2", "Done.")], false),
    );
    router.tick().unwrap();
    assert_eq!(harness.lock().sent_flagged.last(), Some(&false));
}

#[test]
fn a_mark_a_send_left_set_does_not_outlive_its_tick() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    {
        let mut h = harness.lock();
        h.quiet = true;
        h.routine = true;
    }
    router.tick().unwrap();
    let h = harness.lock();
    assert!(!h.quiet && !h.routine, "every tick starts with both off");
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

fn sent_with_alerting(harness: &Arc<Mutex<Harness>>) -> Vec<(String, bool)> {
    let harness = harness.lock();
    harness
        .sent
        .iter()
        .zip(&harness.sent_alerting)
        .map(|(message, alerting)| {
            (
                message["text"].as_str().unwrap_or_default().to_owned(),
                *alerting,
            )
        })
        .collect()
}

#[test]
fn a_muted_members_approval_sounds_and_nothing_else_it_sends_does() {
    // Telegram and Discord get a notice; the app gets the card with its buttons.
    // An agent the owner muted alone stays silent.
    for (buttons, member) in [(false, true), (true, true), (false, false), (true, false)] {
        let (_directory, harness, mut router) = fixture("idle");
        {
            let mut h = harness.lock();
            h.approval_buttons = buttons;
            h.agents[0]["muted"] = json!(true);
            if member {
                h.agents[0]["managers"] = json!(["conversation-lead"]);
            }
        }
        router.tick().unwrap();
        let before = harness.lock().sent.len();
        {
            let mut h = harness.lock();
            h.agents[0]["state"] = json!("approval");
            h.approvals = vec![json!({"id": "a".repeat(32), "tool": "Bash",
                "input": {"command": "rm -f build.log", "description": "Remove the log"},
                "full": {"command": "rm -f build.log"}, "whole": true,
                "reason": "rm can delete files"})];
        }
        router.tick().unwrap();
        let approval = sent_with_alerting(&harness)[before..].to_vec();
        let wanted = if buttons {
            "Approval needed"
        } else {
            "Agent needs approval"
        };
        assert!(
            approval.iter().any(|(text, _)| text.contains(wanted)),
            "{approval:?}"
        );
        assert!(
            approval.iter().all(|(_, alerting)| *alerting == member),
            "{approval:?}"
        );
        assert!(
            !harness.lock().alerting,
            "the switch stays on after the approval"
        );

        // Its reply once the approval is over goes as any muted chat's.
        {
            let mut h = harness.lock();
            h.approvals.clear();
            h.agents[0]["state"] = json!("idle");
            h.batches.insert(
                Some("baseline".into()),
                batch("first", &[("reply-1", "Removed the log.")], false),
            );
        }
        let before = harness.lock().sent.len();
        router.tick().unwrap();
        let after = sent_with_alerting(&harness)[before..].to_vec();
        assert!(
            after.iter().any(|(text, _)| text == "Removed the log."),
            "{after:?}"
        );
        assert!(after.iter().all(|(_, alerting)| !*alerting), "{after:?}");
    }
}

#[test]
fn a_muted_members_sign_in_sounds_as_its_approval_does_and_its_question_does_not() {
    for owner_only in [true, false] {
        let (_directory, harness, mut router) = fixture("idle");
        {
            let mut h = harness.lock();
            h.agents[0]["muted"] = json!(true);
            h.agents[0]["managers"] = json!(["conversation-lead"]);
            h.agents[0]["pane"] = json!("");
        }
        router.tick().unwrap();
        let before = harness.lock().sent.len();
        {
            let mut h = harness.lock();
            h.agents[0]["state"] = json!("input");
            h.agents[0]["question_pending"] = json!(true);
            h.agents[0]["owner_only"] = json!(owner_only);
        }
        router.tick().unwrap();
        let sent = sent_with_alerting(&harness)[before..].to_vec();
        let wanted = if owner_only {
            "sign-in or setup screen"
        } else {
            "structured question"
        };
        assert!(
            sent.iter()
                .any(|(text, alerting)| text.contains(wanted) && *alerting == owner_only),
            "{owner_only}: {sent:?}"
        );
    }
}
