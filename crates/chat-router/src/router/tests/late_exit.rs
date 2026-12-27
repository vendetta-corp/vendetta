//! An agent that takes its time to exit after /stop or /delete: what waits, and how it ends.

use super::delivery_timeouts::age_pending_delivery;
use super::expiry::backdate_fences;
use super::question_menus::{last_delivery, sent_prompts};
use super::*;

/// A chat whose agent was told to exit by `command` and still runs.
fn stopping(command: &str) -> (TempDir, Arc<Mutex<Harness>>, Router) {
    stopping_on(true, command)
}

fn stopping_on(telegram: bool, command: &str) -> (TempDir, Arc<Mutex<Harness>>, Router) {
    let (directory, harness, mut router) = platform_fixture("running", telegram);
    router.tick().unwrap();
    harness.lock().close_stopping = true;
    say(&mut router, &harness, 10, command);
    if command == "/delete" && !router.delete_confirmations.is_empty() {
        router.handle(&delete_click(&router, true)).unwrap();
    }
    assert!(matches!(
        router.state.topics[0].pending,
        Some(Pending::Terminate { .. })
    ));
    (directory, harness, router)
}

fn say(router: &mut Router, harness: &Arc<Mutex<Harness>>, sequence: i64, text: &str) {
    update(router, harness, sequence, text, false);
    router.tick().unwrap();
}

/// The exact process exits: its history entry says so, and a resume starts
/// the conversation's next one.
fn exit(harness: &Arc<Mutex<Harness>>) {
    prepare_dead_resume(harness);
    harness.lock().resumed_agents.as_mut().unwrap()[0]["state"] = json!("idle");
}

fn said(harness: &Arc<Mutex<Harness>>, words: &str) -> usize {
    let sent = sent_text(harness);
    sent.iter().filter(|text| text.contains(words)).count()
}

fn closes(harness: &Arc<Mutex<Harness>>) -> usize {
    let mutations = mutations(harness);
    mutations
        .iter()
        .filter(|(name, _)| name == "close_agent")
        .count()
}

#[test]
fn a_stop_ends_the_pause_at_the_exit() {
    let (_directory, harness, mut router) = stopping("/stop");
    router.tick().unwrap();
    assert!(router.state.topics[0].pending.is_some(), "it still runs");
    exit(&harness);
    router.tick().unwrap();
    assert!(router.state.topics[0].pending.is_none());
    assert!(router.state.topics[0].closed);
    assert_eq!(said(&harness, "send a new prompt here to restore it."), 1);
    assert!(resume_calls(&harness).is_empty());
    router.tick().unwrap();
    assert_eq!(said(&harness, "Agent exit confirmed."), 1);
    assert_eq!(closes(&harness), 1);
}

#[test]
fn messages_sent_while_it_stops_restore_the_conversation_in_order() {
    let (directory, harness, mut router) = stopping("/stop");
    say(&mut router, &harness, 11, "first waiting");
    say(&mut router, &harness, 12, "second waiting");
    assert!(sent_prompts(&harness).is_empty());
    assert_eq!(said(&harness, "Held: it goes to the agent once"), 2);
    let stored = fs::read_to_string(directory.path().join("state.json")).unwrap();
    assert!(!stored.contains("waiting\""), "{stored}");
    // Anything but a message is refused, and signals nothing.
    say(&mut router, &harness, 13, "/stop");
    say(&mut router, &harness, 14, "/delete");
    say(&mut router, &harness, 15, "/new");
    assert_eq!(said(&harness, "The agent is still stopping. Nothing"), 3);
    assert_eq!(closes(&harness), 1);
    exit(&harness);
    router.tick().unwrap();
    assert_eq!(said(&harness, "The 2 messages you sent meanwhile go"), 1);
    assert_eq!(resume_calls(&harness).len(), 1);
    let sends: Vec<_> = mutations(&harness)
        .into_iter()
        .filter(|(name, _)| name == "send_message")
        .map(|(_, args)| args)
        .collect();
    assert_eq!(
        sends,
        [
            json!({"id":"resumed","text":"first waiting"}),
            json!({"id":"resumed","text":"second waiting"}),
        ]
    );
    assert!(router.state.held_inputs.is_empty());
    assert!(router.held_prompts.is_empty());
}

/// The exited agent's last answer is left uncertain on its way: what waited
/// stays held until that settles, and restores the conversation then.
#[test]
fn an_uncertain_last_answer_keeps_what_waited_until_it_settles() {
    let (_directory, harness, mut router) = stopping("/stop");
    say(&mut router, &harness, 11, "first waiting");
    say(&mut router, &harness, 12, "second waiting");
    exit(&harness);
    {
        let mut h = harness.lock();
        h.batches.insert(
            Some("baseline".into()),
            batch(
                "finished",
                &[("last", "LAST ANSWER"), ("later", "LATER ANSWER")],
                false,
            ),
        );
        h.fail_send_at = Some(h.send_attempts + 1);
    }
    let _ = router.tick();
    assert!(matches!(
        router.state.topics[0].pending,
        Some(Pending::Reply { .. })
    ));
    assert_eq!(said(&harness, "conversation once that is settled"), 1);
    say(&mut router, &harness, 13, "third waiting");
    assert!(resume_calls(&harness).is_empty());
    assert!(sent_prompts(&harness).is_empty());
    age_pending_delivery(&mut router);
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert_eq!(said(&harness, "LATER ANSWER"), 1);
    assert_eq!(resume_calls(&harness).len(), 1);
    assert_eq!(
        sent_prompts(&harness),
        ["first waiting", "second waiting", "third waiting"]
    );
    assert_eq!(said(&harness, "Nothing was sent"), 0);
    assert_eq!(said(&harness, "discarded"), 0);
    assert!(router.state.held_inputs.is_empty());
}

/// With nothing waiting, the chat says when a prompt restores the conversation:
/// one before that is refused, and one after it goes.
#[test]
fn an_uncertain_last_answer_says_when_a_prompt_restores_the_conversation() {
    let (_directory, harness, mut router) = stopping("/stop");
    exit(&harness);
    {
        let mut h = harness.lock();
        h.batches.insert(
            Some("baseline".into()),
            batch("finished", &[("last", "LAST ANSWER")], false),
        );
        h.fail_send_at = Some(h.send_attempts + 1);
    }
    let _ = router.tick();
    assert_eq!(said(&harness, "once that is settled, within 15 minutes"), 1);
    assert_eq!(said(&harness, "send a new prompt here"), 0);
    say(&mut router, &harness, 11, "too early");
    assert_eq!(said(&harness, "Nothing was sent"), 1);
    age_pending_delivery(&mut router);
    say(&mut router, &harness, 12, "after it");
    for _ in 0..2 {
        router.tick().unwrap();
    }
    assert_eq!(resume_calls(&harness).len(), 1);
    assert_eq!(sent_prompts(&harness), ["after it"]);
}

#[test]
fn a_message_shown_waiting_for_the_exit_stops_waiting_once_it_went() {
    let (_directory, harness, mut router) = stopping("/stop");
    harness.lock().holds_behind_questions = true;
    let mut message = rich_update(11, router.state.topics[0].destination.clone().unwrap());
    message.text = Some("waiting".into());
    harness.lock().rich_updates.push(message);
    router.tick().unwrap();
    assert_eq!(
        last_delivery(&harness, 11),
        Some(crate::app_wire::Receipt::Waiting)
    );
    exit(&harness);
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert_eq!(sent_prompts(&harness), ["waiting"]);
    assert_eq!(last_delivery(&harness, 11), None);
}

#[test]
fn a_message_whose_restore_stays_unconfirmed_stops_waiting() {
    let (_directory, harness, mut router) = stopping("/stop");
    harness.lock().holds_behind_questions = true;
    say(&mut router, &harness, 11, "waiting");
    let waiting = Some(crate::app_wire::Receipt::Waiting);
    assert_eq!(last_delivery(&harness, 11), waiting);
    exit(&harness);
    {
        let mut harness = harness.lock();
        harness.fail_resume = true;
        harness.resumed_agents = None;
        // An owner's chat ends the wait with the refusal; without that, handing it over must.
        harness.telegram = false;
    }
    let _ = router.tick();
    assert_eq!(resume_calls(&harness).len(), 1);
    assert!(sent_prompts(&harness).is_empty());
    assert!(router.held_prompts.is_empty());
    assert_eq!(last_delivery(&harness, 11), None);
}

#[test]
fn a_message_waiting_for_the_exit_is_cancelled_and_never_sent() {
    let (_directory, harness, mut router) = stopping("/stop");
    harness.lock().holds_behind_questions = true;
    for (sequence, text) in [(11, "one"), (12, "two")] {
        say(&mut router, &harness, sequence, text);
    }
    let destination = router.state.topics[0].destination.clone().unwrap();
    super::outcomes::cancel(&harness, 13, destination, "owner-message-11");
    router.tick().unwrap();
    let cancelled = Some(crate::app_wire::Receipt::Cancelled);
    assert_eq!(last_delivery(&harness, 11), cancelled);
    exit(&harness);
    for _ in 0..3 {
        router.tick().unwrap();
    }
    assert_eq!(sent_prompts(&harness), ["two"]);
    assert_eq!(last_delivery(&harness, 11), cancelled);
    assert_eq!(last_delivery(&harness, 12), None);
    assert!(router.state.held_inputs.is_empty());
}

#[test]
fn a_restored_terminal_not_ready_keeps_the_rest_waiting_in_order() {
    let (_directory, harness, mut router) = stopping("/stop");
    for (sequence, text) in [(11, "one"), (12, "two"), (13, "three")] {
        say(&mut router, &harness, sequence, text);
    }
    exit(&harness);
    harness.lock().resumed_agents.as_mut().unwrap()[0]["state"] = json!("approval");
    let _ = router.tick();
    assert!(sent_prompts(&harness).is_empty());
    assert_eq!(router.held_prompts["conversation-a"].len(), 3);
    harness.lock().agents[0]["state"] = json!("idle");
    for _ in 0..4 {
        let _ = router.tick();
    }
    assert_eq!(sent_prompts(&harness), ["one", "two", "three"]);
    assert_eq!(resume_calls(&harness).len(), 1);
    assert!(router.state.held_inputs.is_empty());
}

/// The first prompt of a resumed conversation may be on its way already: Cancel
/// says so and leaves its card, as the prompt still goes.
#[test]
fn cancel_leaves_the_first_prompt_of_a_resumed_conversation_waiting() {
    use crate::app_wire::Receipt;
    let (_directory, harness, mut router) = stopping("/stop");
    harness.lock().holds_behind_questions = true;
    say(&mut router, &harness, 11, "one");
    exit(&harness);
    harness.lock().resumed_agents.as_mut().unwrap()[0]["state"] = json!("approval");
    let _ = router.tick();
    assert!(sent_prompts(&harness).is_empty());
    let destination = router.state.topics[0].destination.clone().unwrap();
    super::outcomes::cancel(&harness, 12, destination, "owner-message-11");
    let _ = router.tick();
    let answers = harness.lock().callbacks.clone();
    assert!(
        answers.iter().any(|(_, said)| said.contains("on its way")),
        "{answers:?}"
    );
    let shown = harness.lock().input_deliveries.clone();
    assert!(!shown.is_empty());
    assert!(
        shown
            .iter()
            .all(|(_, delivery)| *delivery == Some(Receipt::Waiting)),
        "{shown:?}"
    );
    harness.lock().agents[0]["state"] = json!("idle");
    for _ in 0..3 {
        let _ = router.tick();
    }
    assert_eq!(sent_prompts(&harness), ["one"]);
}

#[test]
fn an_agent_gone_from_the_listing_keeps_the_pause_until_its_exit_is_proven() {
    let (_directory, harness, mut router) = stopping("/stop");
    harness.lock().agents.clear();
    harness.lock().history.clear();
    say(&mut router, &harness, 11, "waiting");
    assert!(router.state.topics[0].pending.is_some());
    assert_eq!(router.held_prompts["conversation-a"].len(), 1);
    assert_eq!(said(&harness, "changed before readiness"), 0);
    harness.lock().gone.0 = true;
    let _ = router.tick();
    assert!(router.state.topics[0].pending.is_none());
    assert_eq!(said(&harness, "Agent exit confirmed."), 1);
}

#[test]
fn a_conversation_resumed_elsewhere_gets_what_waited_and_is_not_deleted() {
    for command in ["/stop", "/delete"] {
        let (_directory, harness, mut router) = stopping(command);
        if command == "/stop" {
            say(&mut router, &harness, 11, "waiting");
        }
        exit(&harness);
        {
            let mut h = harness.lock();
            h.agents = h.resumed_agents.take().unwrap();
        }
        for _ in 0..3 {
            router.tick().unwrap();
        }
        assert!(router.state.topics[0].pending.is_none(), "{command}");
        assert!(resume_calls(&harness).is_empty());
        assert_eq!(closes(&harness), 1);
        assert!(harness.lock().lifecycle.is_empty());
        assert!(harness.lock().deleted_topics.is_empty());
        if command == "/stop" {
            assert_eq!(sent_prompts(&harness), ["waiting"]);
        } else {
            assert_eq!(said(&harness, "so nothing was deleted"), 1);
        }
    }
}

#[test]
fn a_deletion_finishes_once_its_agent_has_exited() {
    for (telegram, restarted) in [(true, false), (true, true), (false, false)] {
        let (directory, harness, mut router) = stopping_on(telegram, "/delete");
        assert_eq!(said(&harness, "are deleted once it has exited."), 1);
        say(&mut router, &harness, 11, "too late");
        assert_eq!(said(&harness, "Nothing was sent."), 1);
        assert!(harness.lock().lifecycle.is_empty());
        assert!(harness.lock().deleted_topics.is_empty());
        if restarted {
            drop(router);
            router = reopen(&directory, &harness);
        }
        exit(&harness);
        router.tick().unwrap();
        assert_eq!(harness.lock().lifecycle, ["conversation deleted"]);
        assert!(router.state.topics[0].pending.is_none());
        assert!(resume_calls(&harness).is_empty());
        assert!(sent_prompts(&harness).is_empty());
        assert_eq!(closes(&harness), 1);
    }
}

#[test]
fn what_waits_through_a_restart_is_said_to_be_unsent_and_the_pause_still_ends() {
    let (directory, harness, mut router) = stopping("/stop");
    say(&mut router, &harness, 11, "waiting");
    drop(router);
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    assert_eq!(said(&harness, "1 unsent prompt(s)"), 1);
    exit(&harness);
    router.tick().unwrap();
    assert!(router.state.topics[0].pending.is_none());
    assert!(sent_prompts(&harness).is_empty());
}

#[test]
fn what_waits_for_an_agent_that_never_exits_goes_to_it_after_the_timeout() {
    let (_directory, harness, mut router) = stopping("/stop");
    let now = vendetta_protocol::now_ms_i64();
    harness.lock().agents[0]["stopping_ms"] = json!(now);
    harness.lock().ended.insert("process-a".into(), "stopped");
    say(&mut router, &harness, 11, "waiting");
    router.tick().unwrap();
    backdate_fences(&mut router);
    harness.lock().agents[0]["stopping_ms"] = json!(now - 16 * 60 * 1000);
    harness.lock().agents[0]["state"] = json!("idle");
    router.tick().unwrap();
    assert_eq!(said(&harness, "An earlier stop here"), 1);
    assert_eq!(
        mutations(&harness).last().unwrap(),
        &(
            "send_message".into(),
            json!({"id":"live-a","text":"waiting"})
        )
    );
}

#[test]
fn a_stop_whose_answer_was_lost_drops_what_came_before_it_at_the_exit() {
    let (_directory, harness, mut router) = platform_fixture("running", true);
    router.tick().unwrap();
    harness.lock().fail_close = true;
    let destination = router.state.topics[0].destination.clone().unwrap();
    let mut earlier = rich_update(5, destination);
    earlier.text = Some("earlier".into());
    assert!(
        router
            .hold_input(&earlier, "conversation-a", "process-a", "")
            .unwrap()
    );
    update(&mut router, &harness, 10, "/stop", false);
    let _ = router.tick();
    assert!(router.state.topics[0].pending.is_some());
    let _ = router.tick();
    say(&mut router, &harness, 11, "later");
    exit(&harness);
    router.tick().unwrap();
    assert_eq!(
        said(
            &harness,
            "The message that waited for the agent was dropped."
        ),
        1
    );
    assert_eq!(sent_prompts(&harness), ["later"]);
}

/// What refuses a stop or a deletion before the agent is signaled says why:
/// nothing was attempted, so nothing is called uncertain, and the chat goes on.
#[test]
fn a_stop_or_deletion_refused_before_the_signal_says_why() {
    for command in ["/stop", "/delete"] {
        for (case, why) in [
            ("approval", "The agent waits on an approval, so"),
            ("question", "The agent waits on a question, so"),
            ("unknown", "What the agent does now is unknown, so"),
            ("discovery", "The agent could not be checked, so"),
            ("replaced", "Another agent runs this chat's conversation"),
            ("unlisted", "nothing confirms that it exited"),
        ] {
            // A stop waits until the state is known.
            if (command, case) == ("/stop", "unknown") {
                continue;
            }
            let case_name = format!("{command} {case}");
            let (_directory, harness, mut router) = platform_fixture("running", true);
            router.tick().unwrap();
            if command == "/delete" {
                say(&mut router, &harness, 10, command);
            }
            {
                let mut h = harness.lock();
                match case {
                    "approval" | "unknown" => h.agents[0]["state"] = json!(case),
                    "question" => h.agents[0]["question_pending"] = json!(true),
                    "discovery" => h.fail_discovery = true,
                    "replaced" => h.agents[0]["process_key"] = json!("process-other"),
                    _ => h.agents.clear(),
                }
            }
            let asked = if command == "/delete" {
                delete_click(&router, true)
            } else {
                let mut typed =
                    rich_update(10, router.state.topics[0].destination.clone().unwrap());
                typed.text = Some(command.into());
                typed
            };
            router.handle(&asked).unwrap();
            assert_eq!(said(&harness, why), 1, "{case_name}");
            assert_eq!(said(&harness, "uncertain"), 0, "{case_name}");
            assert!(router.state.topics[0].pending.is_none(), "{case_name}");
            assert_eq!(closes(&harness), 0, "{case_name}");
        }
    }
}

/// What cannot restore the conversation is not promised to wait for the exit.
#[test]
fn what_cannot_restore_the_conversation_is_refused_while_it_stops() {
    let (_directory, harness, mut router) = stopping("/stop");
    say(&mut router, &harness, 11, "/queue later");
    assert_eq!(said(&harness, "/queue needs a running agent"), 1);
    router.state.topics[0].session_known = false;
    say(&mut router, &harness, 12, "hello");
    assert_eq!(said(&harness, "a message cannot restore it"), 1);
    assert!(router.held_prompts.is_empty());
    exit(&harness);
    let _ = router.tick();
    assert_eq!(said(&harness, "a prompt here cannot restore it."), 1);
    assert_eq!(said(&harness, "uncertain"), 0);
    assert!(resume_calls(&harness).is_empty());
}

#[test]
fn a_collected_input_refused_before_it_was_sent_says_so() {
    let (_directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    let mut queued = rich_update(10, router.state.topics[0].destination.clone().unwrap());
    queued.text = Some("/queue later".into());
    harness.lock().agents.clear();
    router.dispatch_collected_input(&queued).unwrap();
    assert_eq!(said(&harness, "Nothing was sent:"), 1);
    assert_eq!(said(&harness, "uncertain"), 0);
}

/// A conversation the owner keeps once they sent /delete stays; one they kept
/// already goes, as they asked for that one.
#[test]
fn a_conversation_kept_after_its_deletion_was_asked_stays() {
    for before in [false, true] {
        let (_directory, harness, mut router) = platform_fixture("running", true);
        harness.lock().agents[0]["kept"] = json!(before);
        router.tick().unwrap();
        harness.lock().close_stopping = true;
        say(&mut router, &harness, 10, "/delete");
        router.handle(&delete_click(&router, true)).unwrap();
        exit(&harness);
        harness.lock().history[0]["kept"] = json!(true);
        router.tick().unwrap();
        let deleted = harness.lock().lifecycle.clone();
        assert!(router.state.topics[0].pending.is_none());
        if before {
            assert_eq!(deleted, ["conversation deleted"]);
            continue;
        }
        assert!(deleted.is_empty(), "{deleted:?}");
        assert!(!router.state.topics[0].deleted);
        assert_eq!(
            said(
                &harness,
                "nothing was deleted: the owner keeps this conversation"
            ),
            1
        );
    }
}

/// Whether the owner keeps it can't be told when its deletion can't be planned:
/// its chat stays, until they send /delete again.
#[test]
fn a_late_deletion_that_cannot_be_planned_keeps_its_chat() {
    let (directory, harness, mut router) = stopping("/delete");
    exit(&harness);
    harness.lock().history[0]["kept"] = json!(true);
    harness.lock().refuse_history_plan = true;
    router.tick().unwrap();
    assert!(harness.lock().lifecycle.is_empty());
    assert!(harness.lock().deleted_topics.is_empty());
    let topic = &router.state.topics[0];
    assert!(topic.pending.is_none() && !topic.deleted);
    assert_eq!(said(&harness, "nothing was deleted: "), 1);
    say(&mut router, &harness, 11, "/delete");
    router.handle(&delete_click(&router, true)).unwrap();
    assert_eq!(harness.lock().deleted_topics.len(), 1);
    assert!(router.state.topics[0].deleted);
    drop(router);
    assert!(reopen(&directory, &harness).state.topics[0].deleted);
}

/// An older version reads no field it doesn't know: `kept` is saved only when
/// it says something.
#[test]
fn a_late_deletion_is_saved_without_a_mark_that_is_not_there() {
    let (directory, _harness, _router) = stopping("/delete");
    let saved = std::fs::read_to_string(directory.path().join("state.json")).unwrap();
    assert!(saved.contains("terminate") && !saved.contains("\"kept\""));
}

#[test]
fn a_late_deletion_that_fails_is_said_and_not_tried_again() {
    let (directory, harness, mut router) = stopping("/delete");
    exit(&harness);
    harness.lock().fail_history_deletion = Some(directory.path().join("state.json"));
    assert!(router.tick().is_err());
    for _ in 0..2 {
        router.tick().unwrap();
    }
    assert_eq!(harness.lock().lifecycle, ["deletion failed"]);
    assert_eq!(said(&harness, "It is not tried again."), 1);
    assert_eq!(said(&harness, "interrupted"), 0);
    let topic = &router.state.topics[0];
    assert!(topic.pending.is_none() && !topic.deleted);
}

/// Wherever the history fails before the deletion is handed over, the intent
/// stays, through a restart as well.
#[test]
fn a_late_deletion_is_kept_until_it_is_handed_over() {
    let mut interrupted = 0;
    for answers in 0..5 {
        let (directory, harness, mut router) = stopping("/delete");
        exit(&harness);
        harness.lock().history_answers = Some(answers);
        let _ = router.tick();
        harness.lock().history_answers = None;
        if harness.lock().lifecycle.is_empty() {
            interrupted += 1;
            assert!(matches!(
                router.state.topics[0].pending,
                Some(Pending::Terminate { delete: true, .. })
            ));
            drop(router);
            router = reopen(&directory, &harness);
            let _ = router.tick();
        }
        assert_eq!(
            harness.lock().lifecycle,
            ["conversation deleted"],
            "{answers}"
        );
        assert!(router.state.topics[0].pending.is_none());
        assert!(harness.lock().deleted_topics.is_empty());
    }
    assert!(interrupted >= 2, "{interrupted}");
}

/// The history has the new run before the listing does.
fn runs_unlisted(harness: &Arc<Mutex<Harness>>) {
    let mut h = harness.lock();
    let mut entry = h.history[0].clone();
    entry["id"] = json!("live-again");
    entry["process_key"] = json!("process-resumed");
    entry["exited"] = json!(false);
    h.history.push(entry);
}

#[test]
fn a_conversation_only_the_history_has_running_keeps_its_chat() {
    // Late, and at once.
    for late in [true, false] {
        let (_directory, harness, mut router) = if late {
            stopping("/delete")
        } else {
            let (directory, harness, mut router) = platform_fixture("running", true);
            router.tick().unwrap();
            say(&mut router, &harness, 10, "/delete");
            (directory, harness, router)
        };
        exit(&harness);
        runs_unlisted(&harness);
        if !late {
            router.handle(&delete_click(&router, true)).unwrap();
        }
        router.tick().unwrap();
        assert_eq!(said(&harness, "so nothing was deleted"), 1, "{late}");
        assert!(harness.lock().lifecycle.is_empty());
        assert!(harness.lock().deleted_topics.is_empty());
        assert!(!router.state.topics[0].deleted);
        assert!(router.state.topics[0].pending.is_none());
    }
}

#[test]
fn what_waits_goes_once_the_listing_has_the_new_run() {
    let (_directory, harness, mut router) = stopping("/stop");
    say(&mut router, &harness, 11, "waiting");
    exit(&harness);
    runs_unlisted(&harness);
    router.tick().unwrap();
    assert!(router.state.topics[0].pending.is_some());
    assert!(!router.state.topics[0].closed);
    {
        let mut h = harness.lock();
        h.agents = h.resumed_agents.take().unwrap();
    }
    for _ in 0..2 {
        router.tick().unwrap();
    }
    assert_eq!(sent_prompts(&harness), ["waiting"]);
    assert!(resume_calls(&harness).is_empty());
}

#[test]
fn an_album_first_in_line_goes_to_a_conversation_resumed_elsewhere() {
    let (_directory, harness, mut router) = stopping("/stop");
    let topic = &router.state.topics[0];
    let mut album = rich_update(11, topic.destination.clone().unwrap());
    album.text = Some("the album".into());
    album.media_group_id = Some("album".into());
    album.album_target = Some((topic.conversation_key.clone(), topic.process_key.clone()));
    router.dispatch_collected_input(&album).unwrap();
    assert_eq!(router.held_prompts["conversation-a"].len(), 1);
    exit(&harness);
    {
        let mut h = harness.lock();
        h.agents = h.resumed_agents.take().unwrap();
    }
    for _ in 0..2 {
        router.tick().unwrap();
    }
    assert_eq!(
        sent_prompts(&harness),
        ["Album member 1 caption (quoted): \"the album\"\n"]
    );
    assert_eq!(said(&harness, "was replaced"), 0);
}

#[test]
fn the_masters_chat_does_not_promise_to_hold_messages() {
    let (_directory, harness, mut router) = platform_fixture("running", true);
    configure_master(&harness, &mut router);
    router.tick().unwrap();
    harness.lock().close_stopping = true;
    for (sequence, text) in [(10, "/stop"), (11, "meanwhile")] {
        update(&mut router, &harness, sequence, text, true);
        router.tick().unwrap();
    }
    assert_eq!(said(&harness, "before it has exited are refused."), 1);
    assert_eq!(said(&harness, "meanwhile wait"), 0);
    assert_eq!(said(&harness, "The agent is still stopping. Nothing"), 1);
    assert!(router.held_prompts.is_empty());
}

/// The deletion asked for elsewhere waits for the stop, not for the next event.
#[test]
fn a_chat_deleted_elsewhere_while_its_agent_stops_goes_after_the_exit() {
    for command in ["/stop", "/delete"] {
        let (_directory, harness, mut router) = stopping(command);
        let inbox = Arc::new(crate::inbox::Inbox::default());
        router.set_inbox(inbox.clone());
        local_request(&mut router, &harness, DeletionState::Ready);
        {
            let mut h = harness.lock();
            h.history.clear();
            h.gone.0 = true;
        }
        // The listing still shows the process.
        let _ = router.tick();
        assert!(!router.state.topics[0].deleted, "{command}");
        harness.lock().agents.clear();
        inbox.push(vendetta_protocol::Event::Agents);
        for _ in 0..3 {
            let _ = router.tick();
        }
        assert!(router.state.topics[0].deleted, "{command}");
        assert_eq!(harness.lock().deleted_topics.len(), 1, "{command}");
    }
}
