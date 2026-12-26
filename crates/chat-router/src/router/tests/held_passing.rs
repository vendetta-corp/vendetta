//! Messages and `/stop` sent while an agent cannot take them for a reason that passes by itself.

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

/// The bridge refused it, nothing typed: it goes at the next try.
#[test]
fn a_message_refused_as_the_bridge_settles_waits_and_goes_once() {
    for reason in [None, Some("native_inspection"), Some("unknown_state")] {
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

/// An agent that reads ready and refuses it each time does not take it: said,
/// not tried for ever.
#[test]
fn a_message_refused_again_and_again_by_a_ready_agent_is_said() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    harness.lock().input_receipt = refused(None);
    update(&mut router, &harness, 1, "refused sentinel", false);
    ticks(&mut router, 12);
    assert_eq!(sent_prompts(&harness).len(), 6);
    assert_eq!(said(&harness, "Nothing was submitted"), 1);
    assert!(router.held_prompts.is_empty());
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
