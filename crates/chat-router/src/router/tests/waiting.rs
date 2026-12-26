//! What waits for an agent that ends elsewhere: the app's Stop, a restart, or an exit of its own.

use super::albums::quiet_album;
use super::delivery_timeouts::age_pending_delivery;
use super::question_menus::sent_prompts;
use super::voice_notes::gated;
use super::*;

const DROPPED: &str = "The agent was stopped. The message that waited for the agent was dropped.";

fn say(harness: &Arc<Mutex<Harness>>, router: &Router, sequence: i64, text: &str) {
    let destination = router.state.topics[0].destination.clone().unwrap();
    let mut incoming = rich_update(sequence, destination);
    incoming.message_id = Some(sequence.to_string());
    incoming.text = Some(text.into());
    harness.lock().rich_updates.push(incoming);
}

fn said(harness: &Arc<Mutex<Harness>>, words: &str) -> usize {
    let sent = sent_text(harness);
    sent.iter().filter(|text| text.contains(words)).count()
}

/// A chat with `texts` held behind its agent's approval.
fn waiting(telegram: bool, texts: &[&str]) -> (TempDir, Arc<Mutex<Harness>>, Router) {
    let (directory, harness, mut router) = platform_fixture("approval", telegram);
    harness.lock().holds_behind_questions = true;
    router.tick().unwrap();
    for (sequence, text) in (1..).zip(texts) {
        say(&harness, &router, sequence, text);
        router.tick().unwrap();
    }
    assert_eq!(router.held_prompts["conversation-a"].len(), texts.len());
    (directory, harness, router)
}

/// Its process is being ended as `ended` says, and still runs.
fn ending(harness: &Arc<Mutex<Harness>>, ended: &'static str) {
    let mut h = harness.lock();
    h.ended.insert("process-a".into(), ended);
    h.agents[0]["stopping_ms"] = json!(vendetta_protocol::now_ms_i64());
    h.agents[0]["state"] = json!("running");
}

/// Its process exited; its conversation resumes as an idle one.
fn exited(harness: &Arc<Mutex<Harness>>) {
    {
        let mut h = harness.lock();
        h.agents[0].as_object_mut().unwrap().remove("stopping_ms");
        h.agents[0]["state"] = json!("idle");
        h.gone.0 = true;
    }
    prepare_dead_resume(harness);
}

/// The restarted conversation runs in its new process.
fn runs_again(harness: &Arc<Mutex<Harness>>) {
    let mut h = harness.lock();
    h.agents = h.resumed_agents.take().unwrap();
}

fn cancelled(harness: &Arc<Mutex<Harness>>) -> Vec<String> {
    let deliveries = harness.lock().input_deliveries.clone();
    deliveries
        .into_iter()
        .filter(|(_, receipt)| *receipt == Some(crate::app_wire::Receipt::Cancelled))
        .map(|(id, _)| id)
        .collect()
}

/// The app's Stop button, or another chat's /stop: every chat drops what
/// waited, says that the stop did it, and marks each message.
#[test]
fn a_stop_from_elsewhere_drops_what_waited_and_says_so() {
    for telegram in [true, false] {
        for slow in [false, true] {
            let case = format!("telegram={telegram} slow={slow}");
            let (_directory, harness, mut router) = waiting(telegram, &["first", "second"]);
            ending(&harness, "stopped");
            if !slow {
                exited(&harness);
            }
            router.tick().unwrap();
            assert_eq!(
                said(
                    &harness,
                    "The agent was stopped. The 2 messages that waited for the agent were dropped."
                ),
                1,
                "{case} {:?}",
                sent_text(&harness)
            );
            assert_eq!(cancelled(&harness), ["1", "2"], "{case}");
            assert!(router.held_prompts.is_empty(), "{case}");
            assert!(router.state.held_inputs.is_empty(), "{case}");
            if slow {
                exited(&harness);
            }
            for _ in 0..3 {
                router.tick().unwrap();
            }
            assert!(sent_prompts(&harness).is_empty(), "{case}");
            assert!(resume_calls(&harness).is_empty(), "{case}");
        }
    }
}

/// A `/stop` that waited and was then refused ended nothing: what was sent after
/// it waits for the agent, and a stop from elsewhere drops it.
#[test]
fn a_stop_from_elsewhere_drops_what_waited_behind_a_refused_stop() {
    let (_directory, harness, mut router) = platform_fixture("running", true);
    harness.lock().holds_behind_questions = true;
    router.tick().unwrap();
    harness.lock().agents[0]["state"] = json!("unknown");
    for (sequence, text) in [(1, "/stop"), (2, "later")] {
        say(&harness, &router, sequence, text);
        router.tick().unwrap();
    }
    harness.lock().agents[0]["state"] = json!("approval");
    router.tick().unwrap();
    assert_eq!(said(&harness, "so it was not ended"), 1);
    assert_eq!(router.held_prompts["conversation-a"].len(), 1);
    ending(&harness, "stopped");
    exited(&harness);
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert_eq!(said(&harness, DROPPED), 1, "{:?}", sent_text(&harness));
    assert_eq!(cancelled(&harness), ["2"]);
    assert!(sent_prompts(&harness).is_empty());
    assert!(resume_calls(&harness).is_empty());
}

/// A message sent after the stop is no part of it: it restores the conversation,
/// at once or once the process has exited, whatever waited before it.
#[test]
fn a_message_after_a_stop_from_elsewhere_restores_the_conversation() {
    for slow in [false, true] {
        let (_directory, harness, mut router) = waiting(true, &["before"]);
        ending(&harness, "stopped");
        if !slow {
            exited(&harness);
        }
        // In the same tick the stop is first seen.
        say(&harness, &router, 2, "after");
        router.tick().unwrap();
        if slow {
            // A reset is no message: it is not kept to go as one.
            say(&harness, &router, 3, "/new");
            router.tick().unwrap();
        }
        assert_eq!(said(&harness, DROPPED), 1, "slow={slow}");
        assert_eq!(cancelled(&harness), ["1"], "slow={slow}");
        if slow {
            router.tick().unwrap();
            assert!(sent_prompts(&harness).is_empty(), "it still runs");
            assert_eq!(router.held_prompts["conversation-a"].len(), 1);
            exited(&harness);
        }
        for _ in 0..4 {
            router.tick().unwrap();
        }
        assert_eq!(sent_prompts(&harness), ["after"], "slow={slow}");
        assert_eq!(resume_calls(&harness).len(), 1, "slow={slow}");
        assert_eq!(said(&harness, "was dropped"), 1, "slow={slow}");
    }
}

/// The stopped agent's last answer is left uncertain on its way: a message sent
/// after the stop waits until that settles, and restores the conversation then.
#[test]
fn a_message_after_a_stop_from_elsewhere_waits_for_an_uncertain_last_answer() {
    let (_directory, harness, mut router) = platform_fixture("running", true);
    router.tick().unwrap();
    ending(&harness, "stopped");
    say(&harness, &router, 1, "after");
    router.tick().unwrap();
    assert_eq!(router.held_prompts["conversation-a"].len(), 1);
    {
        let mut h = harness.lock();
        h.batches.insert(
            Some("baseline".into()),
            batch("finished", &[("last", "LAST ANSWER")], false),
        );
        h.fail_send_at = Some(h.send_attempts + 1);
    }
    let _ = router.tick();
    assert!(matches!(
        router.state.topics[0].pending,
        Some(Pending::Reply { .. })
    ));
    exited(&harness);
    for _ in 0..3 {
        let _ = router.tick();
    }
    assert!(resume_calls(&harness).is_empty());
    assert_eq!(router.held_prompts["conversation-a"].len(), 1);
    age_pending_delivery(&mut router);
    for _ in 0..4 {
        router.tick().unwrap();
    }
    assert_eq!(resume_calls(&harness).len(), 1);
    assert_eq!(sent_prompts(&harness), ["after"]);
    assert_eq!(said(&harness, "Nothing was sent"), 0);
    assert_eq!(said(&harness, "dropped"), 0);
}

/// This chat's /stop or /delete of an agent a Stop is already ending signals
/// nothing again, and finishes with its exit.
#[test]
fn a_stop_or_deletion_of_an_agent_already_stopping_waits_for_its_exit() {
    for command in ["/stop", "/delete"] {
        let (_directory, harness, mut router) = platform_fixture("running", true);
        router.tick().unwrap();
        ending(&harness, "stopped");
        update(&mut router, &harness, 1, command, false);
        router.tick().unwrap();
        if command == "/delete" {
            router.handle(&delete_click(&router, true)).unwrap();
        }
        assert_eq!(said(&harness, "is still stopping"), 1, "{command}");
        assert!(harness.lock().lifecycle.is_empty(), "{command}");
        exited(&harness);
        router.tick().unwrap();
        if command == "/stop" {
            assert_eq!(said(&harness, "Agent exit confirmed."), 1);
        } else {
            assert_eq!(harness.lock().lifecycle, ["conversation deleted"]);
        }
        let closes = harness.lock().calls.clone();
        assert!(!closes.iter().any(|(name, _)| name == "close_agent"));
    }
}

/// A restart keeps the conversation: what waited goes to its new process, once
/// it is there, in order.
#[test]
fn what_waits_goes_to_the_restarted_agent() {
    let (_directory, harness, mut router) = waiting(true, &["first", "second"]);
    ending(&harness, "restarted");
    router.tick().unwrap();
    // Sent while it restarts: after the others.
    say(&harness, &router, 3, "third");
    router.tick().unwrap();
    // Nor does a stop reach it in between.
    update(&mut router, &harness, 4, "/stop", false);
    router.tick().unwrap();
    assert_eq!(said(&harness, "The agent is restarting, so"), 1);
    exited(&harness);
    router.tick().unwrap();
    assert!(sent_prompts(&harness).is_empty());
    assert_eq!(router.held_prompts["conversation-a"].len(), 3);
    runs_again(&harness);
    for _ in 0..5 {
        router.tick().unwrap();
    }
    assert_eq!(sent_prompts(&harness), ["first", "second", "third"]);
    assert!(resume_calls(&harness).is_empty());
    assert!(cancelled(&harness).is_empty());
    assert_eq!(said(&harness, "dropped"), 0);
}

/// The first message of its chat, sent while the agent restarts, leaves the
/// resume to that restart.
#[test]
fn a_message_sent_during_a_restart_does_not_resume_the_conversation_itself() {
    let (_directory, harness, mut router) = platform_fixture("running", true);
    router.tick().unwrap();
    ending(&harness, "restarted");
    say(&harness, &router, 1, "meanwhile");
    // The process a restart brings takes it as it is.
    say(&harness, &router, 2, "/queue later");
    router.tick().unwrap();
    assert_eq!(router.held_prompts["conversation-a"].len(), 2);
    exited(&harness);
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert!(resume_calls(&harness).is_empty());
    assert!(sent_prompts(&harness).is_empty());
    runs_again(&harness);
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert_eq!(sent_prompts(&harness)[0], "meanwhile");
    assert!(router.held_prompts.is_empty());
    assert!(resume_calls(&harness).is_empty());
}

/// Nor does one sent after the old process exited, before the new one is
/// listed. A restart that never brings it back is not waited for twice.
#[test]
fn a_message_between_the_two_processes_of_a_restart_waits_for_the_new_one() {
    for comes_back in [true, false] {
        let (_directory, harness, mut router) = platform_fixture("running", true);
        router.tick().unwrap();
        ending(&harness, "restarted");
        router.tick().unwrap();
        exited(&harness);
        say(&harness, &router, 1, "in the gap");
        router.tick().unwrap();
        assert!(resume_calls(&harness).is_empty(), "{comes_back}");
        assert_eq!(router.held_prompts["conversation-a"].len(), 1);
        if comes_back {
            runs_again(&harness);
        } else {
            router.lost_wait = Duration::ZERO;
        }
        for _ in 0..4 {
            router.tick().unwrap();
        }
        assert_eq!(sent_prompts(&harness), ["in the gap"], "{comes_back}");
        assert_eq!(resume_calls(&harness).len(), usize::from(!comes_back));
    }
}

/// An album waits for the restarted agent as a message does, whether the
/// restart began before it or while it waited behind a voice note.
#[test]
fn an_album_sent_over_a_restart_goes_to_the_new_process() {
    for behind_a_voice in [false, true] {
        let (_directory, harness, mut router, gate) = transcribing();
        if !behind_a_voice {
            gate.store(true, Ordering::SeqCst);
            settle_voice(&mut router).unwrap();
            for _ in 0..3 {
                router.tick().unwrap();
            }
            assert_eq!(sent_prompts(&harness), ["spoken", "behind it"]);
            ending(&harness, "restarted");
        }
        let topic = &router.state.topics[0];
        let mut album = rich_update(3, topic.destination.clone().unwrap());
        album.text = Some("the album".into());
        album.media_group_id = Some("album".into());
        album.album_target = Some((topic.conversation_key.clone(), topic.process_key.clone()));
        router.dispatch_collected_input(&album).unwrap();
        ending(&harness, "restarted");
        exited(&harness);
        runs_again(&harness);
        gate.store(true, Ordering::SeqCst);
        settle_voice(&mut router).unwrap();
        for _ in 0..4 {
            router.tick().unwrap();
        }
        let sent = sent_prompts(&harness);
        assert_eq!(sent.len(), 3, "{behind_a_voice} {sent:?}");
        assert!(sent[2].contains("the album"), "{sent:?}");
        assert!(resume_calls(&harness).is_empty());
    }
}

/// So does one still collected as the restart completes: begun before it or
/// between its two processes, in the agent's chat or the Master's root chat.
#[test]
fn an_album_collected_over_a_restart_goes_to_the_new_process() {
    for case in 0..8 {
        let (root, between, seen_earlier) = (case & 1 != 0, case & 2 != 0, case & 4 != 0);
        let case = format!("root={root} between={between} seen_earlier={seen_earlier}");
        let (_directory, harness, mut router) = platform_fixture("running", true);
        if root {
            configure_master(&harness, &mut router);
            router.configure_master_start(true);
        }
        router.tick().unwrap();
        let chat = if root {
            destination(None)
        } else {
            router.state.topics[0].destination.clone().unwrap()
        };
        let mut album = rich_update(1, chat);
        album.message_id = Some("1".into());
        album.text = Some("the album".into());
        album.media_group_id = Some("album".into());
        if !between {
            router.collect_album(&album).unwrap();
        }
        ending(&harness, "restarted");
        router.tick().unwrap();
        exited(&harness);
        if between {
            router.collect_album(&album).unwrap();
        }
        runs_again(&harness);
        if seen_earlier {
            router.tick().unwrap();
        }
        assert_eq!(router.albums.len(), 1, "{case}");
        quiet_album(&mut router);
        for _ in 0..3 {
            router.tick().unwrap();
        }
        let sent = sent_prompts(&harness);
        assert_eq!(sent.len(), 1, "{case} {:?}", sent_text(&harness));
        assert!(sent[0].contains("the album"), "{case} {sent:?}");
        assert!(resume_calls(&harness).is_empty(), "{case}");
        assert_eq!(master_launch_count(&harness), 0, "{case}");
    }
}

/// The root chat starts no Master while the Master's restart brings it back.
#[test]
fn a_root_message_waits_for_a_restarting_master() {
    for own_chat in [true, false] {
        let (_directory, harness, mut router) = platform_fixture("running", true);
        configure_master(&harness, &mut router);
        router.configure_master_start(true);
        router.tick().unwrap();
        if own_chat {
            router.state.topics[0].destination = Some(destination(None));
        }
        ending(&harness, "restarted");
        router.tick().unwrap();
        exited(&harness);
        update(&mut router, &harness, 1, "in the gap", true);
        router.tick().unwrap();
        assert_eq!(master_launch_count(&harness), 0, "{own_chat}");
        assert!(resume_calls(&harness).is_empty());
        assert_eq!(router.held_prompts.len(), usize::from(own_chat));
        assert_eq!(
            said(&harness, "The Master is restarting."),
            usize::from(!own_chat)
        );
        runs_again(&harness);
        for _ in 0..3 {
            router.tick().unwrap();
        }
        let sent = sent_prompts(&harness);
        assert_eq!(sent.len(), usize::from(own_chat), "{sent:?}");
        assert_eq!(master_launch_count(&harness), 0);
        if own_chat {
            continue;
        }
        // One that never comes back is started after a while.
        router.master_start_timeout = Duration::ZERO;
        harness.lock().agents.clear();
        router.lost_wait = Duration::ZERO;
        update(&mut router, &harness, 2, "much later", true);
        let _ = router.tick();
        assert_eq!(master_launch_count(&harness), 1);
    }
}

/// An agent that outlived its stop, and that a listing misses or cannot name
/// for a moment, keeps what waits for it.
#[test]
fn what_waits_for_an_agent_that_outlived_a_stop_survives_a_missed_listing() {
    for fails in [false, true] {
        let (_directory, harness, mut router) = waiting(true, &["first"]);
        {
            let mut h = harness.lock();
            h.ended.insert("process-a".into(), "stopped");
            let long_ago = vendetta_protocol::now_ms_i64() - 16 * 60 * 1000;
            h.agents[0]["stopping_ms"] = json!(long_ago);
        }
        router.tick().unwrap();
        let listed = harness.lock().agents.clone();
        if fails {
            harness.lock().fail_discovery = true;
            say(&harness, &router, 2, "second");
        } else {
            harness.lock().agents.clear();
        }
        let _ = router.tick();
        assert_eq!(said(&harness, "dropped"), 0, "fails={fails}");
        assert!(router.held_prompts.contains_key("conversation-a"));
        harness.lock().fail_discovery = false;
        harness.lock().agents = listed;
        harness.lock().agents[0]["state"] = json!("idle");
        for _ in 0..3 {
            let _ = router.tick();
        }
        assert_eq!(sent_prompts(&harness)[0], "first", "fails={fails}");
    }
}

/// What cannot restore the conversation is not promised to wait for a Stop.
#[test]
fn a_queued_prompt_is_refused_while_a_stop_from_elsewhere_ends_the_agent() {
    let (_directory, harness, mut router) = platform_fixture("running", true);
    router.tick().unwrap();
    ending(&harness, "stopped");
    say(&harness, &router, 1, "/queue later");
    router.tick().unwrap();
    assert_eq!(said(&harness, "/queue needs a running agent"), 1);
    assert!(router.held_prompts.is_empty());
}

/// An agent that a Stop does not end in 15 minutes runs on: it gets what
/// waited and what comes after, and a new /stop signals it again.
#[test]
fn an_agent_that_outlives_a_stop_takes_messages_and_another_stop() {
    let (_directory, harness, mut router) = platform_fixture("running", true);
    router.tick().unwrap();
    ending(&harness, "stopped");
    say(&harness, &router, 1, "waits");
    router.tick().unwrap();
    router.tick().unwrap();
    assert!(sent_prompts(&harness).is_empty());
    let long_ago = vendetta_protocol::now_ms_i64() - 16 * 60 * 1000;
    harness.lock().agents[0]["stopping_ms"] = json!(long_ago);
    // Said once it goes, not while something else holds it.
    harness.lock().agents[0]["state"] = json!("approval");
    router.tick().unwrap();
    assert_eq!(said(&harness, "What waited here goes to it now."), 0);
    harness.lock().agents[0]["state"] = json!("running");
    router.tick().unwrap();
    assert_eq!(said(&harness, "What waited here goes to it now."), 1);
    say(&harness, &router, 2, "after");
    router.tick().unwrap();
    assert_eq!(sent_prompts(&harness), ["waits", "after"]);
    assert_eq!(said(&harness, "dropped"), 0);
    // What waits behind an approval then is not the old stop's to drop.
    harness.lock().holds_behind_questions = true;
    harness.lock().agents[0]["state"] = json!("approval");
    say(&harness, &router, 3, "behind it");
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(router.held_prompts["conversation-a"].len(), 1);
    harness.lock().agents[0]["state"] = json!("running");
    router.tick().unwrap();
    say(&harness, &router, 4, "/stop");
    router.tick().unwrap();
    assert_eq!(harness.lock().lifecycle, ["terminated"]);
}

/// A restart that did not resume the conversation: what waited restores it, at
/// once when the worker says so, else after a while.
#[test]
fn what_waits_for_a_restart_that_never_comes_back_restores_the_conversation() {
    for said_so in [true, false] {
        let (_directory, harness, mut router) = waiting(true, &["first"]);
        ending(&harness, "restarted");
        router.tick().unwrap();
        exited(&harness);
        if said_so {
            harness.lock().ended.insert("process-a".into(), "unresumed");
        } else {
            router.lost_wait = Duration::ZERO;
        }
        for _ in 0..4 {
            router.tick().unwrap();
        }
        assert_eq!(sent_prompts(&harness), ["first"], "{said_so}");
        assert_eq!(resume_calls(&harness).len(), 1, "{said_so}");
    }
}

/// Nor does what comes after such a restart wait for a process nobody starts: a
/// message, and a voice note transcribed meanwhile.
#[test]
fn a_message_after_a_restart_that_failed_restores_the_conversation() {
    let (_directory, harness, mut router) = platform_fixture("running", true);
    router.tick().unwrap();
    exited(&harness);
    harness.lock().ended.insert("process-a".into(), "unresumed");
    router.tick().unwrap();
    say(&harness, &router, 1, "resume it");
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert_eq!(sent_prompts(&harness), ["resume it"]);
    assert_eq!(resume_calls(&harness).len(), 1);
    assert_eq!(said(&harness, "Held: "), 0);

    let (_directory, harness, mut router, gate) = transcribing();
    exited(&harness);
    harness.lock().ended.insert("process-a".into(), "unresumed");
    gate.store(true, Ordering::SeqCst);
    settle_voice(&mut router).unwrap();
    for _ in 0..4 {
        router.tick().unwrap();
        let _ = settle_voice(&mut router);
    }
    assert_eq!(sent_prompts(&harness), ["spoken", "behind it"]);
    assert_eq!(resume_calls(&harness).len(), 1);
}

/// An agent that exits by itself: what waited restores the conversation, as a
/// message sent now does. One only missing from a listing keeps it waiting.
#[test]
fn what_waits_for_an_agent_that_exited_restores_the_conversation() {
    let (_directory, harness, mut router) = waiting(true, &["first", "second"]);
    let listed = std::mem::take(&mut harness.lock().agents);
    router.tick().unwrap();
    assert_eq!(router.held_prompts["conversation-a"].len(), 2);
    harness.lock().agents = listed;
    router.tick().unwrap();
    exited(&harness);
    for _ in 0..4 {
        router.tick().unwrap();
    }
    assert_eq!(sent_prompts(&harness), ["first", "second"]);
    assert_eq!(resume_calls(&harness).len(), 1);
    assert!(cancelled(&harness).is_empty());
    assert_eq!(said(&harness, "dropped"), 0);
}

/// Once for each message: one whose agent exits again starts no third.
#[test]
fn what_waits_restores_a_conversation_whose_agent_exits_only_once() {
    let (_directory, harness, mut router) = waiting(true, &["first"]);
    exited(&harness);
    harness.lock().resumed_agents.as_mut().unwrap()[0]["state"] = json!("unknown");
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(resume_calls(&harness).len(), 1);
    assert_eq!(router.held_prompts["conversation-a"].len(), 1);
    exited(&harness);
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert_eq!(resume_calls(&harness).len(), 1);
    assert!(sent_prompts(&harness).is_empty());
    assert_eq!(
        said(
            &harness,
            "The agent exited before what waited here could go."
        ),
        1,
        "{:?}",
        sent_text(&harness)
    );
}

/// A voice note heard once its agent has exited restores the conversation too,
/// but not one that a Stop ended.
#[test]
fn a_voice_note_heard_after_its_agent_exited_restores_the_conversation() {
    let (_directory, harness, mut router, gate) = transcribing();
    exited(&harness);
    gate.store(true, Ordering::SeqCst);
    settle_voice(&mut router).unwrap();
    for _ in 0..4 {
        router.tick().unwrap();
        let _ = settle_voice(&mut router);
    }
    assert_eq!(sent_prompts(&harness), ["spoken", "behind it"]);
    assert_eq!(resume_calls(&harness).len(), 1);
}

#[test]
fn what_waits_for_an_agent_never_found_again_ends_after_a_while() {
    let (_directory, harness, mut router) = waiting(true, &["first"]);
    harness.lock().agents.clear();
    router.lost_wait = Duration::ZERO;
    router.tick().unwrap();
    assert_eq!(said(&harness, "The agent can no longer be found."), 1);
    assert_eq!(cancelled(&harness), ["1"]);
}

/// A chat whose voice note is still being transcribed, with a message behind it.
fn transcribing() -> (TempDir, Arc<Mutex<Harness>>, Router, Arc<AtomicBool>) {
    transcribing_on(true)
}

fn transcribing_on(telegram: bool) -> (TempDir, Arc<Mutex<Harness>>, Router, Arc<AtomicBool>) {
    let (directory, harness, mut router) = voice_fixture("idle", "unused");
    harness.lock().telegram = telegram;
    harness.lock().holds_behind_questions = true;
    let (gate, _, transcriber) = gated("spoken", 1, false);
    router.transcriber = Some(transcriber);
    queue_voice(&router, &harness, 1);
    router.tick().unwrap();
    say(&harness, &router, 2, "behind it");
    router.tick().unwrap();
    assert_eq!(router.spoken.len(), 1);
    (directory, harness, router, gate)
}

/// A stop drops a voice note that is still transcribed and what waits behind
/// it: neither restarts the agent. A typed /stop waits for neither.
#[test]
fn a_stop_drops_a_voice_note_and_what_waits_behind_it() {
    for typed in [true, false] {
        let (_directory, harness, mut router, gate) = transcribing();
        if typed {
            update(&mut router, &harness, 3, "/stop", false);
        } else {
            ending(&harness, "stopped");
        }
        // Heard as the stop comes, for the button's.
        gate.store(!typed, Ordering::SeqCst);
        router.tick().unwrap();
        settle_voice(&mut router).unwrap();
        assert_eq!(
            said(
                &harness,
                "The 2 messages that waited for the agent were dropped."
            ),
            1,
            "typed={typed} {:?}",
            sent_text(&harness)
        );
        assert!(router.state.spoken.is_empty() && router.state.held_inputs.is_empty());
        if typed {
            assert_eq!(harness.lock().lifecycle, ["terminated"]);
        } else {
            exited(&harness);
        }
        gate.store(true, Ordering::SeqCst);
        for _ in 0..3 {
            router.tick().unwrap();
        }
        assert!(sent_prompts(&harness).is_empty(), "typed={typed}");
        assert!(resume_calls(&harness).is_empty(), "typed={typed}");
        assert_eq!(said(&harness, "could not check the agent"), 0);
    }
}

#[test]
fn a_voice_note_goes_to_the_agent_restarted_meanwhile() {
    let (_directory, harness, mut router, gate) = transcribing();
    ending(&harness, "restarted");
    exited(&harness);
    runs_again(&harness);
    gate.store(true, Ordering::SeqCst);
    settle_voice(&mut router).unwrap();
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert_eq!(sent_prompts(&harness), ["spoken", "behind it"]);
}

/// A voice note heard while the restart still ends the agent, or before its new
/// process is listed, goes to that one.
#[test]
fn a_voice_note_heard_during_a_restart_waits_for_the_new_process() {
    for gone in [false, true] {
        let (_directory, harness, mut router, gate) = transcribing();
        ending(&harness, "restarted");
        if gone {
            exited(&harness);
        }
        gate.store(true, Ordering::SeqCst);
        settle_voice(&mut router).unwrap();
        router.tick().unwrap();
        assert!(sent_prompts(&harness).is_empty(), "gone={gone}");
        assert_eq!(router.held_prompts["conversation-a"].len(), 2);
        if !gone {
            exited(&harness);
        }
        runs_again(&harness);
        for _ in 0..3 {
            router.tick().unwrap();
            let _ = settle_voice(&mut router);
        }
        assert_eq!(
            sent_prompts(&harness),
            ["spoken", "behind it"],
            "gone={gone} {:?}",
            sent_text(&harness)
        );
        assert!(resume_calls(&harness).is_empty());
    }
}

/// A conversation restored by a message that its agent does not take yet.
fn resuming() -> (TempDir, Arc<Mutex<Harness>>, Router) {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    prepare_dead_resume(&harness);
    harness.lock().resumed_agents.as_mut().unwrap()[0]["state"] = json!("approval");
    update(&mut router, &harness, 1, "restores it", false);
    let _ = router.tick();
    assert!(matches!(
        router.state.topics[0].pending,
        Some(Pending::Resume { .. })
    ));
    assert_eq!(router.held_prompts["conversation-a"].len(), 1);
    (directory, harness, router)
}

/// A resumed agent stopped before it took its first message: that message never
/// went, so the chat is not left blocked by it.
#[test]
fn a_resumed_agent_stopped_before_it_was_ready_leaves_its_chat_open() {
    let (_directory, harness, mut router) = resuming();
    {
        let mut h = harness.lock();
        h.ended.insert("process-resumed".into(), "stopped");
        h.gone.0 = true;
        h.agents.clear();
        let mut again = agent("idle");
        again["id"] = json!("again");
        again["process_key"] = json!("process-again");
        h.resumed_agents = Some(vec![again]);
        h.history[0]["process_key"] = json!("process-resumed");
    }
    router.tick().unwrap();
    assert_eq!(said(&harness, DROPPED), 1);
    assert!(router.state.topics[0].pending.is_none());
    update(&mut router, &harness, 2, "goes", false);
    for _ in 0..4 {
        let _ = router.tick();
    }
    assert_eq!(
        sent_prompts(&harness),
        ["goes"],
        "{:?}",
        sent_text(&harness)
    );
}

/// The chat's own /stop ends a resumed agent that is not ready.
#[test]
fn a_typed_stop_ends_a_resumed_agent_that_is_not_ready() {
    let (_directory, harness, mut router) = resuming();
    harness.lock().agents[0]["state"] = json!("running");
    // It can be stopped, but takes no message yet.
    harness.lock().readiness_block = Some("unavailable".into());
    update(&mut router, &harness, 2, "/stop", false);
    let _ = router.tick();
    assert_eq!(
        harness.lock().lifecycle,
        ["terminated"],
        "{:?}",
        sent_text(&harness)
    );
    assert_eq!(
        said(
            &harness,
            "The message that waited for the agent was dropped."
        ),
        1
    );
    assert!(router.state.topics[0].pending.is_none());
}

/// A conversation that comes under its key's other form, as the coordinator's
/// relay moves, keeps what waits for its agent.
#[test]
fn what_waits_follows_its_conversations_key() {
    const A: &str = "00112233aabbccdd";
    const B: &str = "ffeeddccbbaa9988";
    let inner = vendetta_protocol::serialized_key("conversation", &["omp", "session-a"]);
    let process = vendetta_protocol::process_key("boot", "omp", 7, "1");
    let (_directory, harness, mut router) = platform_fixture("approval", true);
    {
        let mut h = harness.lock();
        h.fleet_id = Some(A.into());
        h.agents[0]["conversation_key"] = json!(vendetta_protocol::worker_key(B, &inner).unwrap());
        h.agents[0]["process_key"] = json!(vendetta_protocol::worker_key(B, &process).unwrap());
    }
    router.tick().unwrap();
    say(&harness, &router, 1, "waits");
    router.tick().unwrap();
    assert_eq!(router.held_prompts.len(), 1);
    {
        let mut h = harness.lock();
        h.fleet_id = Some(B.into());
        h.agents[0]["conversation_key"] = json!(inner);
        h.agents[0]["process_key"] = json!(process);
    }
    router.tick().unwrap();
    router.tick().unwrap();
    assert!(router.held_prompts.contains_key(&inner));
    harness.lock().agents[0]["state"] = json!("idle");
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert_eq!(sent_prompts(&harness), ["waits"]);
    assert!(cancelled(&harness).is_empty());
}

/// Discord's /stop waits for no transcription either: it interrupts the turn,
/// or, with none, drops the voice note and what waits behind it.
#[test]
fn a_discord_stop_does_not_wait_for_a_voice_note() {
    for state in ["running", "idle"] {
        let (_directory, harness, mut router, gate) = transcribing_on(false);
        harness.lock().agents[0]["state"] = json!(state);
        update(&mut router, &harness, 3, "/stop", false);
        router.tick().unwrap();
        let interrupts = mutations(&harness);
        assert_eq!(interrupts.len(), usize::from(state == "running"), "{state}");
        harness.lock().agents[0]["state"] = json!("idle");
        gate.store(true, Ordering::SeqCst);
        settle_voice(&mut router).unwrap();
        for _ in 0..3 {
            router.tick().unwrap();
        }
        if state == "running" {
            assert_eq!(said(&harness, "is still transcribed and then goes"), 1);
            assert_eq!(sent_prompts(&harness), ["spoken", "behind it"]);
        } else {
            assert_eq!(said(&harness, "The 2 messages that waited"), 1);
            assert!(sent_prompts(&harness).is_empty());
        }
    }
}
