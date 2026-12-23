//! Messages sent while the agent waits on a permission dialog: held, then sent once it closes.

use super::question_menus::sent_prompts;
use super::*;

fn set_state(harness: &Arc<Mutex<Harness>>, state: &str) {
    harness.lock().agents[0]["state"] = json!(state);
}

fn ticks(router: &mut Router, count: usize) {
    for _ in 0..count {
        router.tick().unwrap();
    }
}

#[test]
fn messages_wait_for_an_approval_and_go_once_in_order() {
    for telegram in [true, false] {
        let (directory, harness, mut router) = platform_fixture("approval", telegram);
        router.tick().unwrap();
        update(&mut router, &harness, 1, "first held sentinel", false);
        router.tick().unwrap();
        update(&mut router, &harness, 2, "/compact", false);
        router.tick().unwrap();
        update(&mut router, &harness, 3, "third held sentinel", false);
        ticks(&mut router, 3);
        assert!(mutations(&harness).is_empty(), "nothing goes meanwhile");
        let raw = fs::read_to_string(directory.path().join("state.json")).unwrap();
        assert!(!raw.contains("held sentinel"), "kept in memory only");
        // The dialog's end may read unknown first.
        set_state(&harness, "unknown");
        router.tick().unwrap();
        assert!(mutations(&harness).is_empty());
        set_state(&harness, "running");
        ticks(&mut router, 6);
        let sent = sent_prompts(&harness);
        assert_eq!(sent.len(), 3, "{sent:?}");
        assert!(sent[0].contains("first held sentinel"), "{sent:?}");
        assert!(sent[1].contains("/compact"), "{sent:?}");
        assert!(sent[2].contains("third held sentinel"), "{sent:?}");
    }
}

/// Refused before it was sent, a message that waited says so, and none is
/// called uncertain.
#[test]
fn a_held_message_whose_agent_cannot_be_checked_says_nothing_was_sent() {
    let (_directory, harness, mut router) = fixture("approval");
    harness.lock().fail_messages = true;
    let _ = router.tick();
    update(&mut router, &harness, 1, "held", false);
    let _ = router.tick();
    set_state(&harness, "idle");
    for _ in 0..3 {
        let _ = router.tick();
    }
    assert!(mutations(&harness).is_empty());
    let said = sent_texts(&harness);
    let told = said
        .iter()
        .filter(|text| text.starts_with("Nothing was sent: "));
    assert_eq!(told.count(), 1, "{said:?}");
    assert!(
        !said.iter().any(|text| text.contains("uncertain")),
        "{said:?}"
    );
}

#[test]
fn a_chat_that_marks_no_message_says_it_is_held() {
    let (_directory, harness, mut router) = fixture("approval");
    router.tick().unwrap();
    update(&mut router, &harness, 1, "hello", false);
    router.tick().unwrap();
    let sent = sent_texts(&harness);
    assert!(
        sent.iter()
            .any(|text| text.contains("once the call waiting for approval is done")),
        "{sent:?}"
    );
}

#[test]
fn stop_drops_what_waits_for_an_approval() {
    for telegram in [true, false] {
        let (_directory, harness, mut router) = platform_fixture("approval", telegram);
        router.tick().unwrap();
        update(&mut router, &harness, 1, "dropped sentinel", false);
        router.tick().unwrap();
        update(&mut router, &harness, 2, "/stop", false);
        router.tick().unwrap();
        let said = sent_texts(&harness);
        assert!(
            !said.iter().any(|text| text.contains("uncertain")),
            "{said:?}"
        );
        assert!(
            said.iter().any(|text| text.contains("was dropped")),
            "telegram={telegram} {said:?}"
        );
        set_state(&harness, "idle");
        ticks(&mut router, 3);
        assert!(mutations(&harness).is_empty(), "telegram={telegram}");
    }
}

/// The approval closes as the owner stops the agent: what waited is dropped
/// and said so, whether it exits at once or takes its time, with why its turn
/// goes on.
#[test]
fn a_stop_just_after_an_approval_drops_what_waited_and_says_why_the_turn_goes_on() {
    for slow in [false, true] {
        let (_directory, harness, mut router) = platform_fixture("approval", true);
        router.tick().unwrap();
        update(&mut router, &harness, 1, "dropped sentinel", false);
        router.tick().unwrap();
        set_state(&harness, "running");
        harness.lock().close_stopping = slow;
        harness.lock().close_continues = Some("Its turn may go on.".into());
        update(&mut router, &harness, 2, "/stop", false);
        router.tick().unwrap();
        let said = sent_texts(&harness);
        assert!(
            said.iter()
                .any(|text| text == "The message that waited for the agent was dropped."),
            "slow={slow} {said:?}"
        );
        assert!(
            said.last().unwrap().ends_with(" Its turn may go on."),
            "slow={slow} {said:?}"
        );
        assert!(router.held_prompts.is_empty());
        ticks(&mut router, 3);
        assert!(sent_prompts(&harness).is_empty(), "slow={slow}");
    }
}

/// An ended agent's topic is archived before the chat is told what was
/// dropped: that notice lost on its way holds nothing back.
#[test]
fn a_stop_archives_its_topic_though_what_it_dropped_cannot_be_said() {
    let (_directory, harness, mut router) = platform_fixture("approval", true);
    router.tick().unwrap();
    update(&mut router, &harness, 1, "dropped sentinel", false);
    router.tick().unwrap();
    set_state(&harness, "running");
    {
        let mut h = harness.lock();
        h.fail_send_at = Some(h.send_attempts + 1);
    }
    update(&mut router, &harness, 2, "/stop", false);
    let _ = router.tick();
    assert_eq!(harness.lock().lifecycle, ["terminated"]);
    assert!(router.held_prompts.is_empty());
    assert_eq!(router.state.notices.len(), 1, "the notice is uncertain");
    assert!(router.state.topics[0].closed);
}

/// The last answer of an ended agent left uncertain on its way: the chat still
/// hears that the agent ended and what was dropped, and its topic stays open.
#[test]
fn a_stop_says_what_it_did_though_the_last_answer_is_uncertain() {
    let (_directory, harness, mut router) = platform_fixture("approval", true);
    router.tick().unwrap();
    update(&mut router, &harness, 1, "dropped sentinel", false);
    router.tick().unwrap();
    set_state(&harness, "running");
    {
        let mut h = harness.lock();
        // The answer lies past the pages one tick reads, so /stop comes first.
        let mut cursor = "baseline".to_owned();
        for page in 0..PAGES_PER_TICK {
            let next = format!("page-{page}");
            h.batches.insert(Some(cursor), batch(&next, &[], true));
            cursor = next;
        }
        h.batches.insert(
            Some(cursor),
            batch("finished", &[("last", "LAST ANSWER")], false),
        );
        h.fail_send_at = Some(h.send_attempts + 1);
        h.sent.clear();
    }
    update(&mut router, &harness, 2, "/stop", false);
    let _ = router.tick();
    assert_eq!(harness.lock().lifecycle, ["terminated"]);
    assert!(matches!(
        router.state.topics[0].pending,
        Some(Pending::Reply { .. })
    ));
    assert!(!router.state.topics[0].closed);
    let said: Vec<_> = harness
        .lock()
        .sent
        .iter()
        .filter_map(|message| message["text"].as_str().map(str::to_owned))
        .collect();
    let times = |text: &str| said.iter().filter(|said| said.contains(text)).count();
    assert_eq!(times("dropped"), 1, "{said:?}");
    assert_eq!(times("Agent exit confirmed"), 1, "{said:?}");
    assert_eq!(times("once that is settled"), 1, "{said:?}");
    assert_eq!(times("send a new prompt here"), 0, "{said:?}");
}

/// An answer to a question that is gone stays one: refused, never held to go
/// as an ordinary prompt.
#[test]
fn a_stale_questions_answer_is_not_held_behind_an_approval() {
    let (_directory, harness, mut router) = fixture("approval");
    router.tick().unwrap();
    let mut reply = rich_update(1, router.state.topics[0].destination.clone().unwrap());
    reply.text = Some("Production".into());
    reply.reply_to = Some("old-question".into());
    harness.lock().rich_updates.push(reply);
    router.tick().unwrap();
    assert!(router.held_prompts.is_empty());
    set_state(&harness, "idle");
    ticks(&mut router, 3);
    assert!(mutations(&harness).is_empty());
}

/// The Master's chat keeps its order too: what comes as the dialog closes
/// waits behind what was held.
#[test]
fn the_masters_messages_keep_their_order_behind_an_approval() {
    let (_directory, harness, mut router) = fixture("approval");
    configure_master(&harness, &mut router);
    router.tick().unwrap();
    router.state.topics[0].destination = Some(destination(None));
    for (sequence, text) in [(1, "one sentinel"), (2, "two sentinel")] {
        update(&mut router, &harness, sequence, text, true);
        router.tick().unwrap();
    }
    assert!(mutations(&harness).is_empty());
    set_state(&harness, "idle");
    update(&mut router, &harness, 3, "three sentinel", true);
    ticks(&mut router, 5);
    let sent = sent_prompts(&harness);
    assert_eq!(sent.len(), 3, "{sent:?}");
    for (sent, text) in sent.iter().zip(["one", "two", "three"]) {
        assert!(sent.contains(&format!("{text} sentinel")), "{sent}");
    }
}

/// The dialog opened after the worker's own check: the agent's bridge refuses
/// the message, naming no approval, and the agent reads as asking.
#[test]
fn a_message_the_agents_bridge_refuses_for_an_approval_waits() {
    for reason in [None, Some("native_inspection")] {
        let (_directory, harness, mut router) = fixture("running");
        router.tick().unwrap();
        {
            let mut harness = harness.lock();
            harness.input_receipt = Some(
                json!({"id": "live-a", "submitted": false, "rejected": true, "reason": reason}),
            );
        }
        update(&mut router, &harness, 1, "refused sentinel", false);
        router.tick().unwrap();
        assert!(router.held_prompts.is_empty(), "no dialog: refused");
        harness.lock().agents_on_input = Some(vec![agent("approval")]);
        update(&mut router, &harness, 2, "overtaken sentinel", false);
        router.tick().unwrap();
        assert_eq!(router.held_prompts.len(), 1);
        harness.lock().input_receipt = None;
        set_state(&harness, "running");
        ticks(&mut router, 3);
        let sent = sent_prompts(&harness);
        assert_eq!(sent.len(), 3, "{sent:?}");
        assert!(sent[2].contains("overtaken sentinel"));
    }
}

#[test]
fn a_message_an_approval_overtakes_waits_behind_it() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    {
        let mut harness = harness.lock();
        harness.input_receipt = Some(
            json!({"id": "live-a", "submitted": false, "rejected": true, "reason": "approval"}),
        );
        harness.readiness_block = Some("approval".into());
    }
    update(&mut router, &harness, 1, "overtaken sentinel", false);
    router.tick().unwrap();
    // Refused by the worker, so it reached no agent.
    assert_eq!(sent_prompts(&harness).len(), 1);
    set_state(&harness, "approval");
    {
        let mut harness = harness.lock();
        harness.input_receipt = None;
        harness.readiness_block = None;
    }
    ticks(&mut router, 2);
    assert_eq!(sent_prompts(&harness).len(), 1);
    set_state(&harness, "running");
    ticks(&mut router, 3);
    let sent = sent_prompts(&harness);
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert!(sent[1].contains("overtaken sentinel"));
}

/// Held, a reset would reach the agent as an ordinary prompt.
#[test]
fn a_reset_is_refused_while_messages_wait() {
    for master in [true, false] {
        let (_directory, harness, mut router) = platform_fixture("approval", true);
        if master {
            configure_master(&harness, &mut router);
        }
        router.tick().unwrap();
        if master {
            router.state.topics[0].destination = Some(destination(None));
        }
        update(&mut router, &harness, 1, "held sentinel", master);
        router.tick().unwrap();
        update(&mut router, &harness, 2, "/new", master);
        router.tick().unwrap();
        set_state(&harness, "idle");
        ticks(&mut router, 4);
        let sent = sent_prompts(&harness);
        assert_eq!(sent.len(), 1, "master={master} {sent:?}");
        assert!(sent[0].contains("held sentinel"));
        let said = sent_texts(&harness);
        assert!(
            said.iter().any(|text| text.contains("/new was not run")),
            "{said:?}"
        );
    }
}

#[test]
fn a_document_an_approval_overtakes_waits_and_goes_once() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    let mut message = rich_update(1, router.state.topics[0].destination.clone().unwrap());
    message.text = Some("document sentinel".into());
    message.document = Some(remote_document("report"));
    harness
        .lock()
        .documents
        .insert("report".into(), b"contents".to_vec());
    harness.lock().after_document = Some(vec![agent("approval")]);
    harness.lock().rich_updates.push(message);
    router.tick().unwrap();
    assert!(mutations(&harness).is_empty());
    assert_eq!(router.held_prompts.len(), 1);
    set_state(&harness, "idle");
    ticks(&mut router, 3);
    let sent = sent_prompts(&harness);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].contains("document sentinel"));
}

#[test]
fn a_message_waits_when_an_approval_opens_before_the_chats_first_read() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    router.state.topics[0].cursor = None;
    let mut message = rich_update(1, router.state.topics[0].destination.clone().unwrap());
    message.text = Some("early sentinel".into());
    harness.lock().after_baseline = Some(vec![agent("approval")]);
    router.handle(&message).unwrap();
    assert!(harness.lock().after_baseline.is_none(), "it opened there");
    assert!(mutations(&harness).is_empty());
    assert_eq!(router.held_prompts.len(), 1);
    set_state(&harness, "idle");
    ticks(&mut router, 3);
    let sent = sent_prompts(&harness);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].contains("early sentinel"));
}

/// An agent that takes no reset from chat says so at once, held or not.
#[test]
fn a_reset_an_agent_never_takes_says_why_while_messages_wait() {
    let (_directory, harness, mut router) = platform_fixture("approval", true);
    harness.lock().agents[0]["provider"] = json!("claude");
    router.tick().unwrap();
    router.state.topics[0].provider = "claude".into();
    update(&mut router, &harness, 1, "held sentinel", false);
    router.tick().unwrap();
    assert_eq!(router.held_prompts.len(), 1);
    update(&mut router, &harness, 2, "/new", false);
    router.tick().unwrap();
    assert_eq!(router.held_prompts.values().next().unwrap().len(), 1);
    let refusal = router
        .harnesses()
        .get("claude")
        .unwrap()
        .reset_refusal
        .clone()
        .unwrap();
    let said = sent_texts(&harness);
    assert!(said.iter().any(|text| text.contains(&refusal)), "{said:?}");
}
