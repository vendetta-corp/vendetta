//! Messages that the agent's worker saves before it gives them.

use super::{question_menus::sent_prompts, *};

/// Its worker saves messages, and answers one with `receipt`.
fn saving(state: &str, receipt: Option<Value>) -> (TempDir, Arc<Mutex<Harness>>, Router) {
    let (directory, harness, mut router) = platform_fixture(state, true);
    {
        let mut h = harness.lock();
        h.holds_behind_questions = true;
        h.agents[0]["saves_messages"] = json!(true);
        h.input_receipt = receipt;
    }
    router.tick().unwrap();
    (directory, harness, router)
}

fn waits(why: Option<&str>) -> Option<Value> {
    Some(
        json!({"id":"live-a","submitted":true,"prompt":"request-1","delivery":"waiting","reason":why}),
    )
}

fn say(harness: &Arc<Mutex<Harness>>, router: &Router, sequence: i64, text: &str) {
    let destination = router.state.topics[0].destination.clone().unwrap();
    let mut incoming = rich_update(sequence, destination);
    incoming.message_id = Some(sequence.to_string());
    incoming.text = Some(text.into());
    incoming.request = Some(format!("request-{sequence}"));
    harness.lock().rich_updates.push(incoming);
}

/// Ticks until `done`, as a saved message is sent beside the router.
fn until(router: &mut Router, harness: &Arc<Mutex<Harness>>, done: impl Fn(&Harness) -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        router.tick().unwrap();
        if done(&harness.lock()) {
            return;
        }
        assert!(Instant::now() < end, "{:?}", sent_text(harness));
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Whatever the agent does, its message goes to the worker at once, which says
/// what it waits for; it shows that, and no longer once the worker says so.
#[test]
fn a_saved_message_goes_past_every_state_and_shows_what_it_waits_for() {
    for (state, why, shown) in [
        ("approval", "approval", "asks for approval"),
        ("unknown", "unknown_state", "can't take it this moment"),
        ("running", "busy", ""),
    ] {
        let (_directory, harness, mut router) = saving(state, waits(Some(why)));
        say(&harness, &router, 1, "sentinel");
        until(&mut router, &harness, |h| !h.waits.is_empty());
        assert_eq!(harness.lock().sent_as, ["request-1"], "{state}");
        assert!(router.held_prompts.is_empty(), "{state}");
        let (message, said) = harness.lock().waits.last().cloned().unwrap();
        assert_eq!(message, "1");
        assert!(
            said.starts_with("Waiting: ") && said.ends_with(shown),
            "{said}"
        );
        harness.lock().prompts = vec![json!({"prompt":"request-1","delivery":"read"})];
        router.receipts.due = true;
        until(&mut router, &harness, |h| {
            h.input_deliveries.last() == Some(&("1".into(), Some(crate::app_wire::Receipt::Read)))
        });
        assert_eq!(sent_prompts(&harness).len(), 1, "{state}");
    }
}

/// A try nobody answered is made again under the same request.
#[test]
fn an_unanswered_try_is_made_again_under_the_same_request() {
    let (_directory, harness, mut router) = saving("running", waits(None));
    harness.lock().fail_input = true;
    say(&harness, &router, 1, "sentinel");
    until(&mut router, &harness, |h| {
        h.calls.iter().any(|(name, _)| name == "send_message")
    });
    harness.lock().fail_input = false;
    until(&mut router, &harness, |h| {
        h.input_deliveries.last() == Some(&("1".into(), Some(crate::app_wire::Receipt::Waiting)))
    });
    let requests = harness.lock().sent_as.clone();
    assert!(requests.len() >= 2, "{requests:?}");
    assert!(requests.iter().all(|request| request == "request-1"));
}

/// `/stop` takes back what the worker still keeps, and counts it.
#[test]
fn a_stop_takes_back_what_the_worker_saved() {
    let (_directory, harness, mut router) = saving("running", waits(Some("native_inspection")));
    harness.lock().prompts =
        vec![json!({"prompt":"request-1","delivery":"waiting","why":"native_inspection"})];
    say(&harness, &router, 1, "sentinel");
    until(&mut router, &harness, |h| !h.waits.is_empty());
    say(&harness, &router, 2, "/stop");
    until(&mut router, &harness, |h| {
        h.calls.iter().any(|(name, _)| name == "cancel_prompt")
    });
    until(&mut router, &harness, |h| {
        h.input_deliveries.last() == Some(&("1".into(), Some(crate::app_wire::Receipt::Cancelled)))
    });
    assert_eq!(router.saved_waiting("conversation-a"), 0);
    let dropped = "The message that waited for the agent was dropped.";
    assert!(
        sent_text(&harness)
            .iter()
            .any(|said| said.contains(dropped))
    );
}

/// Where the worker saves nothing, or the message has no request, it is held
/// here as ever.
#[test]
fn a_message_its_worker_does_not_save_is_held_here() {
    for saves in [true, false] {
        let (_directory, harness, mut router) = saving("approval", None);
        harness.lock().agents[0]["saves_messages"] = json!(saves);
        router.tick().unwrap();
        say(&harness, &router, 1, "sentinel");
        if saves {
            harness.lock().rich_updates[0].request = None;
        }
        router.tick().unwrap();
        assert_eq!(router.held_prompts["conversation-a"].len(), 1, "{saves}");
        assert!(sent_prompts(&harness).is_empty(), "{saves}");
    }
}

/// Another platform's message has a name from the router: the worker saves it
/// too, and its chat, which marks no message, is told once that it waits.
#[test]
fn another_platforms_message_waits_in_the_worker_and_its_chat_is_told_once() {
    let (_directory, harness, mut router) = saving("running", waits(Some("busy")));
    harness.lock().holds_behind_questions = false;
    harness.lock().prompts = vec![json!({"prompt":"request-1","delivery":"waiting","why":"busy"})];
    router.passing_wait = Duration::ZERO;
    say(&harness, &router, 1, "sentinel");
    harness.lock().rich_updates[0].request = None;
    for _ in 0..4 {
        router.receipts.due = true;
        router.tick().unwrap();
    }
    assert_eq!(harness.lock().sent_as.len(), 1);
    assert!(router.held_prompts.is_empty());
    let sent = sent_text(&harness);
    let told = sent.iter().filter(|said| said.contains("goes once it can"));
    assert_eq!(told.count(), 1, "{sent:?}");
}

/// A router that stops while a message and one behind it are on their way: the
/// next asks their worker, follows the one it has, and has the other's device
/// send it again. Nothing is sent, refused or explained here.
#[test]
fn a_restart_while_messages_are_on_their_way_loses_none() {
    let (directory, harness, mut router) = saving("running", waits(None));
    harness.lock().fail_input = true;
    say(&harness, &router, 1, "sentinel");
    say(&harness, &router, 2, "second");
    until(&mut router, &harness, |h| !h.sent_as.is_empty());
    assert!(router.state.topics[0].pending.is_some());
    let told = sent_text(&harness).len();
    drop(router);
    {
        let mut h = harness.lock();
        h.fail_input = false;
        h.sent_as.clear();
        h.rich_updates.clear();
        h.prompts = vec![json!({"prompt":"request-1","delivery":"waiting","why":"busy"})];
    }
    let mut router = reopen(&directory, &harness);
    until(&mut router, &harness, |h| !h.lost.is_empty());
    assert_eq!(harness.lock().lost, ["request-2"]);
    assert!(router.state.topics[0].pending.is_none());
    router.receipts.due = true;
    router.tick().unwrap();
    let waits = |h: &Harness| h.waits.last().is_some_and(|(message, _)| message == "1");
    assert!(
        waits(&harness.lock()),
        "{:?} {:?}",
        harness.lock().waits,
        harness.lock().input_deliveries
    );
    assert_eq!(sent_text(&harness).len(), told, "{:?}", sent_text(&harness));
    assert!(harness.lock().sent_as.is_empty());
    drop(router);
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    assert_eq!(harness.lock().lost.len(), 1, "asked for once");
}

/// A send nobody answered in time is asked for, and taken as its worker has it.
#[test]
fn a_send_that_timed_out_stands_as_its_worker_says() {
    for has in [true, false] {
        let (_directory, harness, mut router) = saving("running", None);
        router.send_timeout = Duration::from_millis(50);
        harness.lock().fail_input = true;
        if has {
            harness.lock().prompts = vec![json!({"prompt":"request-1","delivery":"waiting"})];
        }
        say(&harness, &router, 1, "sentinel");
        let outcome = |h: &Harness| h.acknowledgments.last().map(|(_, _, outcome)| *outcome);
        until(&mut router, &harness, |h| outcome(h).is_some());
        let expected = if has {
            InputOutcome::Accepted
        } else {
            InputOutcome::Rejected
        };
        assert_eq!(outcome(&harness.lock()), Some(expected));
        let unsure = sent_text(&harness)
            .iter()
            .any(|said| said.contains("couldn't confirm"));
        assert_eq!(unsure, !has);
    }
}
