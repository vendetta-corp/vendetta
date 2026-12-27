//! Messages and `/stop` sent while an agent cannot take them for a reason that passes by itself.

use super::{
    idle::spoken_marked, outcomes::cancel as press_cancel, question_menus::sent_prompts,
    voice_notes::gated, *,
};

fn set_state(harness: &Arc<Mutex<Harness>>, state: &str) {
    harness.lock().agents[0]["state"] = json!(state);
}

fn ticks(router: &mut Router, count: usize) {
    for _ in 0..count {
        router.tick().unwrap();
    }
}

fn refused(reason: Option<&str>) -> Option<Value> {
    Some(json!({"id": "live-a", "submitted": false, "rejected": true, "reason": reason}))
}

fn said(harness: &Arc<Mutex<Harness>>, text: &str) -> usize {
    let sent = sent_texts(harness);
    sent.iter().filter(|sent| sent.contains(text)).count()
}

/// Shown waiting with why, sent once and in order, and never an error.
#[test]
fn messages_wait_while_the_state_is_unknown_and_go_once_in_order() {
    let (_directory, harness, mut router) = platform_fixture("running", true);
    harness.lock().holds_behind_questions = true;
    router.tick().unwrap();
    set_state(&harness, "unknown");
    let before = sent_texts(&harness).len();
    for (sequence, text) in [(1, "one sentinel"), (2, "two sentinel")] {
        update(&mut router, &harness, sequence, text, false);
        router.tick().unwrap();
    }
    ticks(&mut router, 3);
    assert!(mutations(&harness).is_empty());
    let waits = harness.lock().waits.clone();
    assert!(
        waits
            .iter()
            .all(|(_, why)| why.ends_with("is between two steps")),
        "{waits:?}"
    );
    assert_eq!(waits.len(), 2, "{waits:?}");
    set_state(&harness, "approval");
    router.tick().unwrap();
    let (_, why) = harness.lock().waits.last().cloned().unwrap();
    assert!(why.ends_with("asks for approval"), "{why}");
    set_state(&harness, "running");
    ticks(&mut router, 4);
    let sent = sent_prompts(&harness);
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert!(
        sent[0].contains("one") && sent[1].contains("two"),
        "{sent:?}"
    );
    // The approval's own notice, and none about the messages.
    let notices = sent_texts(&harness).split_off(before);
    assert!(
        notices
            .iter()
            .all(|sent| sent.starts_with("Agent needs approval")),
        "{notices:?}"
    );
}

/// The bridge refused it, or the owner types there: it goes at the next try.
#[test]
fn a_message_refused_as_the_bridge_settles_waits_and_goes_once() {
    for reason in [
        None,
        Some("native_inspection"),
        Some("unknown_state"),
        Some("busy"),
    ] {
        let (_directory, harness, mut router) = fixture("running");
        router.tick().unwrap();
        harness.lock().input_receipt = refused(reason);
        harness.lock().readiness_block = Some("native_inspection".into());
        update(&mut router, &harness, 1, "settling sentinel", false);
        ticks(&mut router, 4);
        // Tried once: not again before the agent reads ready.
        assert_eq!(sent_prompts(&harness).len(), 1, "{reason:?}");
        assert_eq!(router.held_prompts.len(), 1, "{reason:?}");
        harness.lock().input_receipt = None;
        harness.lock().readiness_block = None;
        ticks(&mut router, 3);
        assert_eq!(sent_prompts(&harness).len(), 2, "{reason:?}");
        assert!(router.held_prompts.is_empty(), "{reason:?}");
        assert_eq!(said(&harness, "Nothing was submitted"), 0, "{reason:?}");
    }
}

/// An agent that reads ready and refuses it each time: tried less and less
/// often, never refused, and Cancel takes it back.
#[test]
fn a_message_a_ready_agent_refuses_waits_on_and_is_tried_less_often() {
    let pauses = [1, 2, 3, 4, 5, 6, 40]
        .map(|times| super::super::waiting::between_tries(Duration::from_secs(1), times).as_secs());
    assert_eq!(pauses, [1, 2, 4, 8, 16, 30, 30]);

    for telegram in [false, true] {
        let (_directory, harness, mut router) = platform_fixture("running", telegram);
        harness.lock().holds_behind_questions = telegram;
        router.passing_wait = Duration::ZERO;
        router.retry_after = Duration::from_secs(1000);
        router.tick().unwrap();
        harness.lock().input_receipt = refused(None);
        update(&mut router, &harness, 1, "refused sentinel", false);
        ticks(&mut router, 12);
        // As it came, once more, and not again before its time.
        assert_eq!(sent_prompts(&harness).len(), 2);
        router
            .held_prompts
            .get_mut("conversation-a")
            .unwrap()
            .wait
            .next_try = None;
        ticks(&mut router, 3);
        assert_eq!(sent_prompts(&harness).len(), 3);
        assert_eq!(said(&harness, "Nothing was submitted"), 0);
        let told = "can't take it this moment. Your message goes once it can";
        assert_eq!(said(&harness, told), usize::from(!telegram));
        // One that blocks again meanwhile is tried as soon as it is ready.
        harness.lock().readiness_block = Some("native_inspection".into());
        router.tick().unwrap();
        harness.lock().readiness_block = None;
        if telegram {
            let destination = router.state.topics[0].destination.clone().unwrap();
            press_cancel(&harness, 2, destination, "owner-message-1");
        }
        harness.lock().input_receipt = None;
        ticks(&mut router, 3);
        assert_eq!(sent_prompts(&harness).len(), 3 + usize::from(!telegram));
        // The worker knows by its name that each is a try of the same one.
        let sent_as = harness.lock().sent_as.clone();
        assert_eq!(sent_as.len(), sent_prompts(&harness).len());
        let names: HashSet<String> = sent_as.into_iter().collect();
        assert_eq!(names.len(), 1, "{names:?}");
        assert!(router.held_prompts.is_empty() && router.state.held_inputs.is_empty());
    }
}

/// The reason shown is what is known: not a guess of what the agent does.
#[test]
fn a_waiting_message_says_only_what_is_known() {
    for state in ["running", "idle"] {
        let (_directory, harness, mut router) = platform_fixture(state, true);
        harness.lock().holds_behind_questions = true;
        router.tick().unwrap();
        harness.lock().input_receipt = refused(Some("native_inspection"));
        harness.lock().readiness_block = Some("native_inspection".into());
        update(&mut router, &harness, 1, "sentinel", false);
        ticks(&mut router, 2);
        assert_eq!(
            harness.lock().waits.last().unwrap().1,
            "Waiting: OMP can't take it this moment",
            "{state}"
        );
        let id = harness.lock().agents[0]["id"].as_str().unwrap().to_owned();
        harness.lock().failing_reads.push(id);
        router.tick().unwrap();
        assert_eq!(
            harness.lock().waits.last().unwrap().1,
            "Waiting: Vendetta can't reach OMP"
        );
    }
}

/// What it waits for turned into something that may need the owner: they read
/// what, each message shows it, and a chat that marks none is told once.
#[test]
fn a_wait_that_does_not_pass_by_itself_says_what_is_in_the_way() {
    for telegram in [false, true] {
        let (_directory, harness, mut router) = platform_fixture("unknown", telegram);
        harness.lock().holds_behind_questions = telegram;
        router.tick().unwrap();
        update(&mut router, &harness, 1, "sentinel", false);
        router.tick().unwrap();
        set_state(&harness, "running");
        harness.lock().readiness_block = Some("not_foreground".into());
        router.passing_wait = Duration::ZERO;
        ticks(&mut router, 40);
        let words = "This agent does not own the foreground terminal";
        assert_eq!(
            said(&harness, &format!("{words}. Your message goes once it can")),
            usize::from(!telegram)
        );
        if telegram {
            let (_, why) = harness.lock().waits.last().cloned().unwrap();
            assert_eq!(why, format!("Waiting: {words}"));
        }
        assert!(sent_prompts(&harness).is_empty());
        harness.lock().readiness_block = None;
        ticks(&mut router, 2);
        assert_eq!(sent_prompts(&harness).len(), 1);
    }
}

/// What cannot wait was not sent, and is not told that it waits.
#[test]
fn an_answer_to_an_agent_of_unknown_state_is_told_it_was_not_sent() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    set_state(&harness, "unknown");
    let destination = router.state.topics[0].destination.clone().unwrap();
    let mut answer = rich_update(1, destination);
    answer.text = Some("an answer".into());
    answer.reply_to = Some("a-question".into());
    harness.lock().rich_updates.push(answer);
    ticks(&mut router, 2);
    let told = "Nothing was sent; send it again shortly.";
    assert_eq!(said(&harness, told), 1, "{:?}", sent_texts(&harness));
    assert_eq!(said(&harness, "wait until it is"), 0);
    assert!(router.held_prompts.is_empty());
}

/// The main chat is the Master's as much as its own: what is written in either
/// waits for its state, or its permission dialog, and goes once, in order.
#[test]
fn what_the_main_chat_sends_the_master_waits_too() {
    for state in ["unknown", "approval"] {
        let (_directory, harness, mut router) = fixture("running");
        configure_master(&harness, &mut router);
        router.tick().unwrap();
        assert_ne!(
            router.state.topics[0].destination,
            Some(destination(None)),
            "{state}"
        );
        set_state(&harness, state);
        for (sequence, text, main) in [
            (1, "one sentinel", true),
            (2, "two sentinel", false),
            (3, "three sentinel", true),
        ] {
            update(&mut router, &harness, sequence, text, main);
            router.tick().unwrap();
        }
        ticks(&mut router, 3);
        assert!(mutations(&harness).is_empty(), "{state}");
        assert_eq!(router.held_prompts["conversation-a"].len(), 3, "{state}");
        set_state(&harness, "idle");
        // One that comes as the state is known overtakes none.
        update(&mut router, &harness, 4, "four sentinel", true);
        ticks(&mut router, 6);
        let sent = sent_prompts(&harness);
        assert_eq!(sent.len(), 4, "{state} {sent:?}");
        for (sent, text) in sent.iter().zip(["one", "two", "three", "four"]) {
            assert!(sent.contains(&format!("{text} sentinel")), "{state} {sent}");
        }
        assert!(router.held_prompts.is_empty(), "{state}");
        assert_eq!(said(&harness, "Nothing was sent"), 0, "{state}");
    }
}

/// A voice note, and a marked message, transcribed as the state is unknown.
#[test]
fn what_was_spoken_waits_while_the_state_is_unknown() {
    for marked in [false, true] {
        let (_directory, harness, mut router) = voice_fixture("idle", "unused");
        let (gate, _, transcriber) = gated("spoken", 1, false);
        router.transcriber = Some(transcriber);
        if marked {
            spoken_marked(&router, &harness, 1, None);
        } else {
            queue_voice(&router, &harness, 1);
        }
        router.tick().unwrap();
        assert_eq!(router.spoken.len(), 1);
        set_state(&harness, "unknown");
        gate.store(true, Ordering::SeqCst);
        settle_voice(&mut router).unwrap();
        ticks(&mut router, 2);
        assert_eq!(router.held_prompts["conversation-a"].len(), 1, "{marked}");
        set_state(&harness, "idle");
        router.tick().unwrap();
        settle_voice(&mut router).unwrap();
        let sent = sent_prompts(&harness);
        assert!(sent.len() == 1 && sent[0].contains("spoken"), "{sent:?}");
        assert_eq!(
            said(&harness, "not submitted") + said(&harness, "not sent"),
            0
        );
    }
}

/// One whose outcome is not known is no refusal: never sent again.
#[test]
fn an_unclear_outcome_is_never_tried_again() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    harness.lock().input_receipt = Some(json!({"id": "live-a", "submitted": false}));
    update(&mut router, &harness, 1, "unclear sentinel", false);
    ticks(&mut router, 5);
    assert_eq!(sent_prompts(&harness).len(), 1);
    assert!(router.held_prompts.is_empty());
}

#[test]
fn a_chat_that_marks_no_message_is_told_once_of_a_wait_that_lasts() {
    let (_directory, harness, mut router) = fixture("unknown");
    router.tick().unwrap();
    update(&mut router, &harness, 1, "hello", false);
    ticks(&mut router, 3);
    assert_eq!(said(&harness, "Waiting: "), 0);
    router.passing_wait = Duration::ZERO;
    ticks(&mut router, 3);
    assert_eq!(
        said(
            &harness,
            "does not say what it is doing. Your message goes once it can"
        ),
        1
    );
}

/// `/stop` drops what waits at once, and is carried out when the state is
/// known, before what was sent after it.
#[test]
fn a_stop_during_a_passing_state_is_taken_and_follows() {
    // Discord's interrupts the turn.
    let (_directory, harness, mut router) = platform_fixture("running", false);
    router.tick().unwrap();
    set_state(&harness, "unknown");
    for (sequence, text) in [(1, "dropped sentinel"), (2, "/stop"), (3, "later sentinel")] {
        update(&mut router, &harness, sequence, text, false);
        router.tick().unwrap();
    }
    assert_eq!(
        said(&harness, "was dropped. The stop follows as soon as"),
        1
    );
    assert!(mutations(&harness).is_empty());
    set_state(&harness, "running");
    ticks(&mut router, 3);
    assert_eq!(said(&harness, "Interrupt sent"), 1);
    let names: Vec<String> = mutations(&harness)
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    assert_eq!(names, ["interrupt_agent", "send_message"]);
    let sent = sent_prompts(&harness);
    assert!(
        sent.len() == 1 && sent[0].contains("later sentinel"),
        "{sent:?}"
    );

    // Telegram's and the apps' ends the agent.
    let (_directory, harness, mut router) = platform_fixture("running", true);
    router.tick().unwrap();
    set_state(&harness, "unknown");
    update(&mut router, &harness, 1, "/stop", false);
    ticks(&mut router, 2);
    assert!(harness.lock().lifecycle.is_empty());
    set_state(&harness, "running");
    ticks(&mut router, 2);
    assert_eq!(harness.lock().lifecycle, ["terminated"]);
}

/// Sent in the very tick that the state is known again, a message still goes
/// after the stop: to the agent, or to its restored conversation.
#[test]
fn a_message_sent_as_a_waiting_stop_is_due_goes_after_it() {
    for telegram in [false, true] {
        let (_directory, harness, mut router) = platform_fixture("running", telegram);
        router.tick().unwrap();
        set_state(&harness, "unknown");
        update(&mut router, &harness, 1, "/stop", false);
        router.tick().unwrap();
        set_state(&harness, "running");
        for (sequence, text) in [(2, "later"), (3, "last")] {
            update(&mut router, &harness, sequence, text, false);
        }
        router.tick().unwrap();
        let first = mutations(&harness)[0].0.clone();
        if telegram {
            assert_eq!(harness.lock().lifecycle, ["terminated"]);
            assert!(sent_prompts(&harness).is_empty());
            harness.lock().gone.0 = true;
            harness.lock().agents = vec![agent("idle")];
            prepare_dead_resume(&harness);
        } else {
            assert_eq!(first, "interrupt_agent");
        }
        ticks(&mut router, 4);
        assert_eq!(sent_prompts(&harness), ["later", "last"], "{telegram}");
        assert_eq!(resume_calls(&harness).len(), usize::from(telegram));
        assert_eq!(said(&harness, "dropped"), 0);
        assert!(router.state.held_inputs.is_empty());
    }
}

/// The worker's answer to the interrupt is lost: what the stop dropped is said.
#[test]
fn a_stop_whose_answer_is_lost_still_says_what_it_dropped() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    harness.lock().input_receipt = refused(Some("native_inspection"));
    harness.lock().readiness_block = Some("native_inspection".into());
    update(&mut router, &harness, 1, "sentinel", false);
    ticks(&mut router, 2);
    harness.lock().fail_interrupt = true;
    update(&mut router, &harness, 2, "/stop", false);
    let _ = router.tick();
    let dropped = "The message that waited for the agent was dropped.";
    assert_eq!(said(&harness, dropped), 1, "{:?}", sent_texts(&harness));
    assert_eq!(said(&harness, "its outcome may be uncertain"), 1);
    assert!(router.held_prompts.is_empty());
}

/// As the chat was told, also where a `/stop` ends no agent.
#[test]
fn a_stop_drops_what_waits_for_a_ready_agent() {
    for state in ["running", "idle"] {
        let (_directory, harness, mut router) = fixture(state);
        router.passing_wait = Duration::ZERO;
        router.tick().unwrap();
        harness.lock().input_receipt = refused(Some("native_inspection"));
        harness.lock().readiness_block = Some("native_inspection".into());
        update(&mut router, &harness, 1, "sentinel", false);
        ticks(&mut router, 2);
        assert_eq!(said(&harness, "/stop drops what waits."), 1);
        update(&mut router, &harness, 2, "/stop", false);
        router.tick().unwrap();
        assert_eq!(
            said(
                &harness,
                "The message that waited for the agent was dropped."
            ),
            1,
            "{state}"
        );
        harness.lock().input_receipt = None;
        harness.lock().readiness_block = None;
        ticks(&mut router, 3);
        assert_eq!(sent_prompts(&harness).len(), 1, "{state}");
        let interrupted = mutations(&harness)
            .iter()
            .any(|(name, _)| name == "interrupt_agent");
        assert_eq!(interrupted, state == "running");
    }
}

#[test]
fn a_stop_whose_agent_stays_unknown_is_said() {
    let (_directory, harness, mut router) = fixture("unknown");
    router.tick().unwrap();
    router.stop_wait = Duration::ZERO;
    update(&mut router, &harness, 1, "/stop", false);
    ticks(&mut router, 3);
    assert_eq!(said(&harness, "Not stopped: "), 1);
    assert!(router.held_stops.is_empty() && router.state.held_inputs.is_empty());
}

/// Its chat goes on as another conversation's: the stop goes along.
#[test]
fn a_waiting_stop_follows_its_chats_key() {
    let (_directory, harness, mut router) = fixture("unknown");
    router.tick().unwrap();
    update(&mut router, &harness, 1, "/stop", false);
    router.tick().unwrap();
    let old = router.state.topics[0].conversation_key.clone();
    let process = router.held_stops[&old].process_key.clone();
    router.carry_waiting(&old, "another");
    assert_eq!(router.held_stops.len(), 1);
    assert_eq!(router.held_stops["another"].process_key, process);
}
