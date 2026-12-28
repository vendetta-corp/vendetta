//! Messages that come right after a restart, before their agent can take them.

use super::{saved::press_cancel, *};
use crate::app_wire::Receipt;

const UNLINKED: &str = "sandbox_unreachable: The sandbox groceries is not linked yet.";

fn say(harness: &Arc<Mutex<Harness>>, router: &Router, sequence: i64, text: &str) {
    let destination = router.state.topics[0].destination.clone().unwrap();
    let mut incoming = rich_update(sequence, destination);
    incoming.message_id = Some(sequence.to_string());
    incoming.text = Some(text.into());
    incoming.request = Some(format!("request-{sequence}"));
    harness.lock().rich_updates.push(incoming);
}

fn sent(harness: &Arc<Mutex<Harness>>) -> Vec<String> {
    let sent = mutations(harness).into_iter();
    sent.map(|(_, args)| args["text"].as_str().unwrap().to_owned())
        .collect()
}

/// Its agent ended, and restoring it is refused with `refusal`.
fn unlinked(refusal: &str) -> (TempDir, Arc<Mutex<Harness>>, Router) {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    router.retry_after = Duration::ZERO;
    prepare_dead_resume(&harness);
    let mut h = harness.lock();
    h.holds_behind_questions = true;
    h.sandbox_refusal = Some(refusal.into());
    drop(h);
    (directory, harness, router)
}

#[test]
fn a_message_waits_with_its_reason_until_its_sandbox_is_linked_and_goes_once() {
    for refusal in [
        UNLINKED,
        "sandbox_updating: The sandbox groceries is being updated.",
        "worker_unreachable: b is not linked to the coordinator now",
    ] {
        let (_directory, harness, mut router) = unlinked(refusal);
        say(&harness, &router, 1, "one");
        say(&harness, &router, 2, "two");
        for _ in 0..3 {
            router.tick().unwrap();
        }
        assert!(sent(&harness).is_empty());
        {
            let h = harness.lock();
            assert_eq!(
                h.input_deliveries.last(),
                Some(&("2".into(), Some(Receipt::Waiting)))
            );
            assert!(h.cancellables.contains(&"1".to_owned()));
            let why = refusal.split_once(": ").unwrap().1;
            let why = why.trim_end_matches('.').to_lowercase();
            let shown = h.waits.iter().find(|(message, _)| message == "1");
            let (_, shown) = shown.expect("its reason");
            assert_eq!(shown.to_lowercase(), format!("waiting: {why}"));
        }
        assert!(
            sent_texts(&harness).is_empty(),
            "{:?}",
            sent_texts(&harness)
        );
        harness.lock().sandbox_refusal = None;
        for _ in 0..3 {
            router.tick().unwrap();
        }
        assert_eq!(sent(&harness), ["one", "two"], "{refusal}");
        assert!(router.held_prompts.is_empty());
    }
}

#[test]
fn a_waiting_message_that_is_cancelled_or_stopped_never_goes() {
    for stop in [false, true] {
        let (_directory, harness, mut router) = unlinked(UNLINKED);
        say(&harness, &router, 1, "one");
        router.tick().unwrap();
        match stop {
            true => say(&harness, &router, 2, "/stop"),
            false => press_cancel(&harness, &router, 2, "1"),
        }
        router.tick().unwrap();
        harness.lock().sandbox_refusal = None;
        router.tick().unwrap();
        assert!(sent(&harness).is_empty(), "{stop}");
        assert!(router.held_prompts.is_empty(), "{stop}");
        assert_eq!(
            harness.lock().input_deliveries.last(),
            Some(&("1".into(), Some(Receipt::Cancelled))),
            "{stop}"
        );
    }
}

/// The restart met the launch of the agent for a message, which its device sent again: it waits.
/// With the agent of that launch, not listed yet.
fn relaunching() -> (TempDir, Arc<Mutex<Harness>>, Router, Vec<Value>) {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    prepare_dead_resume(&harness);
    let launched = harness.lock().resumed_agents.take().unwrap();
    say(&harness, &router, 1, "sentinel");
    let topic = &router.state.topics[0];
    let (destination, previous_process) = (
        topic.destination.clone().unwrap(),
        topic.process_key.clone(),
    );
    let update = harness.lock().rich_updates.pop().unwrap();
    router.owe(&update);
    router.state.offset = Some(2);
    router.state.update = Some(UpdateClaim {
        sequence: 1,
        destination,
    });
    router.state.topics[0].pending = Some(Pending::Resume {
        sequence: 1,
        previous_process,
    });
    router.persist().unwrap();
    drop(router);
    harness.lock().prompts = Vec::new();
    let mut router = reopen(&directory, &harness);
    let end = Instant::now() + Duration::from_secs(20);
    while harness.lock().lost.is_empty() {
        router.tick().unwrap();
        assert!(Instant::now() < end);
    }
    assert_eq!(harness.lock().lost, ["request-1"]);
    let mut again = update;
    again.sequence = 2;
    harness.lock().rich_updates.push(again);
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert!(sent(&harness).is_empty());
    (directory, harness, router, launched)
}

/// The restart met the launch of the agent for a message: its device sends it again, and it goes
/// to the agent of that launch. Nothing is launched beside it, and the chat says nothing of it.
#[test]
fn a_restart_during_a_launch_loses_no_message_and_launches_once() {
    let (_directory, harness, mut router, launched) = relaunching();
    harness.lock().agents = launched;
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert_eq!(sent(&harness), ["sentinel"]);
    assert!(resume_calls(&harness).is_empty());
    assert!(
        sent_texts(&harness).is_empty(),
        "{:?}",
        sent_texts(&harness)
    );
}

/// Its worker saves messages, and has the chat only in its history, not yet as ended.
#[test]
fn a_message_to_a_chat_not_known_to_have_ended_is_saved_by_its_worker() {
    let (_directory, harness, mut router) = platform_fixture("idle", true);
    harness.lock().agents[0]["saves_messages"] = json!(true);
    router.tick().unwrap();
    prepare_dead_resume(&harness);
    {
        let mut h = harness.lock();
        h.history[0]["saves_messages"] = json!(true);
        h.history[0]["exited"] = json!(false);
        h.input_receipt = Some(
            json!({"id":"archive-a","submitted":true,"prompt":"request-1","delivery":"waiting"}),
        );
    }
    say(&harness, &router, 1, "sentinel");
    let end = Instant::now() + Duration::from_secs(20);
    while harness.lock().sent_as.is_empty() {
        router.tick().unwrap();
        assert!(Instant::now() < end);
    }
    assert_eq!(harness.lock().sent_as, ["request-1"]);
    assert!(router.held_prompts.is_empty() && resume_calls(&harness).is_empty());
}

/// The agents can't be listed as its launch is under way: it waits for that agent, and no second
/// one is launched, though the process before is gone.
#[test]
fn a_collected_message_whose_launch_is_under_way_launches_no_second_agent() {
    let (_directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    router.retry_after = Duration::ZERO;
    prepare_dead_resume(&harness);
    let launched = harness.lock().resumed_agents.take().unwrap();
    harness.lock().gone = (true, false);
    say(&harness, &router, 1, "sentinel");
    let update = harness.lock().rich_updates.pop().unwrap();
    router.state.offset = Some(2);
    router.state.topics[0].pending = Some(Pending::Resume {
        sequence: 1,
        previous_process: router.state.topics[0].process_key.clone(),
    });
    router.hold_unlisted(&update).unwrap();
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert!(resume_calls(&harness).is_empty() && sent(&harness).is_empty());
    harness.lock().agents = launched;
    router.tick().unwrap();
    assert_eq!(sent(&harness), ["sentinel"]);
    assert!(resume_calls(&harness).is_empty());
}

/// A `/stop` meanwhile drops it, though whether that launch came is not known.
#[test]
fn a_stop_after_a_restart_during_a_launch_drops_what_waits() {
    let (_directory, harness, mut router, launched) = relaunching();
    say(&harness, &router, 3, "/stop");
    router.tick().unwrap();
    assert!(router.held_prompts.is_empty());
    let told = sent_texts(&harness).join(" ");
    assert!(
        told.contains("dropped. Its agent may still be starting"),
        "{told}"
    );
    assert!(!told.contains("exit confirmed"), "{told}");
    assert!(matches!(
        router.state.topics[0].pending,
        Some(Pending::Resume { .. })
    ));
    harness.lock().agents = launched;
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert!(sent(&harness).is_empty() && resume_calls(&harness).is_empty());
}

/// Launched for a message, and not listed in time: after a `/stop`, the next message waits for that
/// launch, and never makes another.
#[test]
fn a_stop_forgets_no_launch_that_may_be_on_its_way() {
    let (_directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    router.retry_after = Duration::ZERO;
    prepare_dead_resume(&harness);
    let launched = harness.lock().resumed_agents.take().unwrap();
    say(&harness, &router, 1, "first");
    let update = harness.lock().rich_updates.pop().unwrap();
    let late = router
        .prompt_target(0, 1, Duration::ZERO, None)
        .unwrap_err();
    router.state.offset = Some(2);
    assert!(router.hold_not_yet(&update, &late).unwrap());
    say(&harness, &router, 2, "/stop");
    router.tick().unwrap();
    assert!(router.held_prompts.is_empty());
    let told = sent_texts(&harness).join(" ");
    assert!(!told.contains("exit confirmed"), "{told}");
    say(&harness, &router, 3, "next");
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert_eq!(resume_calls(&harness).len(), 1);
    harness.lock().agents = launched;
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert_eq!(sent(&harness), ["next"]);
    assert_eq!(resume_calls(&harness).len(), 1);
}

/// The agent runs, and no list has it. Stopped from elsewhere, it is not started again for what
/// waited, whether its worker says who ended it or only its history does.
#[test]
fn a_stop_from_elsewhere_drops_what_waits_for_an_agent_not_listed() {
    for told_by_worker in [true, false] {
        let (_directory, harness, mut router) = platform_fixture("idle", true);
        router.tick().unwrap();
        router.retry_after = Duration::ZERO;
        prepare_dead_resume(&harness);
        harness.lock().history[0]["exited"] = json!(false);
        say(&harness, &router, 1, "one");
        for _ in 0..3 {
            router.tick().unwrap();
        }
        assert_eq!(router.held_prompts.len(), 1);
        {
            let mut h = harness.lock();
            h.history[0]["exited"] = json!(true);
            if told_by_worker {
                h.gone = (true, false);
                h.ended.insert("process-a".into(), "stopped");
            } else {
                h.history[0]["closed"] = json!(true);
            }
        }
        for _ in 0..3 {
            router.tick().unwrap();
        }
        assert!(router.held_prompts.is_empty(), "{told_by_worker}");
        assert!(resume_calls(&harness).is_empty() && sent(&harness).is_empty());
        let told = sent_texts(&harness).join(" ");
        assert!(told.contains("The agent was stopped."), "{told}");
    }
}

/// Closed before the message was sent: that is no reason to drop it.
#[test]
fn a_message_to_a_chat_stopped_before_it_goes_once_it_can() {
    let (_directory, harness, mut router) = unlinked(UNLINKED);
    {
        let mut h = harness.lock();
        h.history[0]["closed"] = json!(true);
        h.gone = (true, false);
        h.ended.insert("process-a".into(), "stopped");
    }
    say(&harness, &router, 1, "one");
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert_eq!(router.held_prompts.len(), 1);
    harness.lock().sandbox_refusal = None;
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert_eq!(sent(&harness), ["one"]);
}
