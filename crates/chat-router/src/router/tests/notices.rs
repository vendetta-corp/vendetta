//! Vendetta's own messages whose send can't be confirmed: they hold no chat,
//! and only what the owner must see is shown again.

use super::super::notices::{Ask, Stands};
use super::question_menus::{approval_calls, open_approval};
use super::*;

/// The next send is not confirmed, whether or not it arrives.
fn lose_next(harness: &Arc<Mutex<Harness>>) {
    let mut harness = harness.lock();
    harness.fail_send_at = Some(harness.send_attempts + 1);
}

fn said(harness: &Arc<Mutex<Harness>>, what: &str) -> Vec<String> {
    let mut texts = sent_text(harness);
    texts.retain(|text| text.contains(what));
    texts
}

fn lost(harness: &Arc<Mutex<Harness>>) -> Value {
    harness.lock().lost.last().cloned().expect("a lost send")
}

#[test]
fn an_unconfirmed_notice_is_logged_holds_nothing_and_is_not_repeated() {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    lose_next(&harness);
    update(&mut router, &harness, 1, "/status", false);
    let log = delivery_diagnostics::capture(|| router.tick().unwrap());
    let unconfirmed: Vec<_> = log
        .iter()
        .filter(|line| line["event"] == "notice_unconfirmed")
        .collect();
    assert_eq!(unconfirmed.len(), 1, "{log:?}");
    let kept = lost(&harness)["text"].as_str().unwrap().to_owned();
    assert!(!log.iter().any(|line| line.to_string().contains(&kept)));
    // The chat takes the next message at once.
    update(&mut router, &harness, 2, "next prompt", false);
    router.tick().unwrap();
    assert_eq!(mutations(&harness).len(), 1);
    router.notices_due();
    router.tick().unwrap();
    drop(router);
    reopen(&directory, &harness).tick().unwrap();
    assert!(said(&harness, &kept).is_empty());
}

#[test]
fn what_says_a_message_was_not_sent_is_shown_again_until_confirmed_and_holds_nothing() {
    let (_directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    harness.lock().reject_input = true;
    lose_next(&harness);
    update(&mut router, &harness, 1, "refused prompt", false);
    router.tick().unwrap();
    let text = lost(&harness)["text"].as_str().unwrap().to_owned();
    assert!(text.contains("Nothing was submitted"), "{text}");
    harness.lock().reject_input = false;
    update(&mut router, &harness, 2, "next prompt", false);
    router.tick().unwrap();
    assert_eq!(mutations(&harness).len(), 2, "the next message goes");
    assert!(said(&harness, &text).is_empty(), "not at once");
    // Once more without a confirmation, then with one.
    lose_next(&harness);
    router.notices_due();
    router.tick().unwrap();
    assert!(said(&harness, &text).is_empty());
    router.notices_due();
    router.tick().unwrap();
    let shown = said(&harness, &text);
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert!(shown[0].starts_with("From a moment ago, shown again"));
    router.notices_due();
    router.tick().unwrap();
    assert_eq!(said(&harness, &text).len(), 1, "confirmed");
    assert!(router.state.notices.is_empty());
}

#[test]
fn what_is_never_confirmed_is_given_up() {
    let (_directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    harness.lock().reject_input = true;
    lose_next(&harness);
    update(&mut router, &harness, 1, "refused prompt", false);
    router.tick().unwrap();
    for _ in 0..20 {
        lose_next(&harness);
        router.notices_due();
        router.tick().unwrap();
    }
    assert!(harness.lock().lost.len() < 10);
    assert!(router.state.notices.is_empty() && router.owed.is_empty());
}

#[test]
fn a_restart_before_a_notice_was_confirmed_says_so_once() {
    for known in [true, false] {
        let (directory, harness, mut router) = platform_fixture("idle", true);
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        if known {
            harness.lock().reject_input = true;
            lose_next(&harness);
            update(&mut router, &harness, 1, "refused prompt", false);
            router.tick().unwrap();
        } else {
            // It ended in the middle of the send.
            router.state.notices.push(NoticeIntent {
                destination,
                chunk: 0,
            });
            router.persist().unwrap();
        }
        drop(router);
        let mut router = reopen(&directory, &harness);
        router.tick().unwrap();
        router.tick().unwrap();
        drop(router);
        reopen(&directory, &harness).tick().unwrap();
        let shown = said(&harness, "restarted before it could confirm");
        assert_eq!(shown.len(), 1, "{shown:?}");
        assert!(
            !fs::read_to_string(directory.path().join("state.json"))
                .unwrap()
                .contains("refused prompt")
        );
    }
}

#[test]
fn an_unconfirmed_approval_is_shown_again_and_either_copy_answers_it() {
    for confirmed in [false, true] {
        let (directory, harness, mut router) = fixture("idle");
        harness.lock().approval_buttons = true;
        router.tick().unwrap();
        open_approval(&harness, &"a".repeat(32));
        lose_next(&harness);
        router.tick().unwrap();
        let card = lost(&harness);
        assert!(card["approval"].is_object(), "{card}");
        router.tick().unwrap();
        assert!(harness.lock().tracked.is_empty(), "not at once");
        if confirmed {
            // A restart forgets no card either.
            drop(router);
            router = reopen(&directory, &harness);
            router.tick().unwrap();
            assert_eq!(harness.lock().tracked.len(), 1);
            assert_eq!(harness.lock().sent.last(), Some(&card));
            router.notices_due();
            router.tick().unwrap();
            assert_eq!(harness.lock().tracked.len(), 1, "confirmed");
        } else {
            let destination = router.state.topics[0].destination.clone().unwrap();
            harness
                .lock()
                .tracked
                .push((destination, "lost-copy".into()));
        }
        let destination = router.state.topics[0].destination.clone().unwrap();
        let data = card["reply_markup"]["inline_keyboard"][0][0]["callback_data"].clone();
        click(&harness, 1, destination, data.as_str().unwrap());
        router.tick().unwrap();
        assert_eq!(approval_calls(&harness).len(), 1);
        let shown = harness.lock().tracked[0].1.clone();
        use crate::app_wire::ApprovalDecision;
        assert_eq!(harness.lock().settled, [(shown, ApprovalDecision::Allowed)]);
        router.notices_due();
        router.tick().unwrap();
        assert_eq!(harness.lock().tracked.len(), 1, "not shown once answered");
    }
}

#[test]
fn an_unconfirmed_question_is_shown_again_and_its_lost_copy_answers_it() {
    for confirmed in [false, true] {
        let (_directory, harness, mut router) = fixture("input");
        lose_next(&harness);
        pending_question(&harness);
        router.tick().unwrap();
        let card = lost(&harness);
        assert!(card["reply_markup"].is_object(), "{card}");
        router.tick().unwrap();
        assert!(harness.lock().tracked.is_empty(), "not at once");
        let destination = router.state.topics[0].destination.clone().unwrap();
        if confirmed {
            router.notices_due();
            router.tick().unwrap();
            assert_eq!(harness.lock().sent.last(), Some(&card));
            router.notices_due();
            router.tick().unwrap();
            assert_eq!(harness.lock().tracked.len(), 1, "confirmed");
        } else {
            harness
                .lock()
                .tracked
                .push((destination.clone(), "lost-copy".into()));
        }
        let first = &card["reply_markup"]["inline_keyboard"][0][0]["callback_data"];
        click(&harness, 1, destination, first.as_str().unwrap());
        router.tick().unwrap();
        assert_eq!(native_answers(&harness).len(), 1);
        router.notices_due();
        router.tick().unwrap();
        assert_eq!(harness.lock().tracked.len(), 1, "not shown once answered");
    }
}

#[test]
fn an_unconfirmed_question_is_shown_after_a_restart() {
    let (directory, harness, mut router) = fixture("input");
    lose_next(&harness);
    pending_question(&harness);
    router.tick().unwrap();
    let card = lost(&harness);
    drop(router);
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(harness.lock().tracked.len(), 1);
    assert_eq!(harness.lock().sent.last(), Some(&card));
}

#[test]
fn an_unconfirmed_dialog_of_the_terminal_is_told_again() {
    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    {
        let mut h = harness.lock();
        h.dialog = Some(json!({"id": "d".repeat(32), "question": "Switch model?", "options": []}));
        h.agents[0]["state"] = json!("input");
        h.agents[0]["updated_ms"] = json!(5);
    }
    lose_next(&harness);
    router.tick().unwrap();
    router.tick().unwrap();
    assert!(said(&harness, "Switch model?").is_empty());
    router.notices_due();
    router.tick().unwrap();
    router.notices_due();
    router.tick().unwrap();
    assert_eq!(said(&harness, "Switch model?").len(), 1);
}

#[test]
fn what_no_longer_stands_is_not_shown_again() {
    let (_directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    // The agent waits for an approval only its terminal shows.
    let approval = |state: &str| {
        let mut h = harness.lock();
        h.agents[0]["state"] = json!(state);
        let now = h.agents[0]["updated_ms"].as_i64().unwrap_or_default() + 1;
        h.agents[0]["updated_ms"] = json!(now);
    };
    lose_next(&harness);
    approval("approval");
    router.tick().unwrap();
    let text = lost(&harness)["text"].as_str().unwrap().to_owned();
    // A message sent now waits, and says so.
    lose_next(&harness);
    update(&mut router, &harness, 1, "waits", false);
    router.tick().unwrap();
    assert!(
        lost(&harness)["text"]
            .as_str()
            .unwrap()
            .starts_with("Held:")
    );
    approval("idle");
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(mutations(&harness).len(), 1);
    router.notices_due();
    router.tick().unwrap();
    assert!(said(&harness, &text).is_empty());
    assert!(said(&harness, "Held:").is_empty());
    assert!(router.owed.is_empty() && router.state.notices.is_empty());
}

#[test]
fn an_unconfirmed_secret_card_is_shown_again_and_its_lost_copy_answers_it() {
    let (directory, harness, mut router) = platform_fixture("running", true);
    router.configure_secret_approvals(true);
    router.tick().unwrap();
    let request = secrets::tests::request("r1", "Release", "publish", "gh release");
    let mut request = serde_json::to_value(request).unwrap();
    request["expires_ms"] = json!(4_000_000_000_000_u64);
    harness.lock().secret_requests = vec![request];
    router.secrets.due = true;
    lose_next(&harness);
    router.tick().unwrap();
    let card = lost(&harness);
    assert!(card.to_string().contains("k:"), "{card}");
    assert!(harness.lock().tracked.is_empty());
    // Again after a restart, under the same buttons.
    drop(router);
    let mut router = reopen(&directory, &harness);
    router.configure_secret_approvals(true);
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(harness.lock().tracked.len(), 1);
    let buttons = |card: &Value| card["reply_markup"].clone();
    assert_eq!(buttons(harness.lock().sent.last().unwrap()), buttons(&card));
    // Pressed on the copy that was not confirmed.
    let destination = router.state.topics[0].destination.clone().unwrap();
    harness
        .lock()
        .tracked
        .push((destination.clone(), "lost-copy".into()));
    let deny = card["reply_markup"]["inline_keyboard"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|row| row.as_array().unwrap())
        .find_map(|button| {
            let data = button["callback_data"].as_str().unwrap();
            data.ends_with(":deny").then(|| data.to_owned())
        })
        .unwrap();
    click(&harness, 1, destination, &deny);
    router.tick().unwrap();
    assert_eq!(harness.lock().secret_decisions.len(), 1);
    assert_eq!(harness.lock().secret_decisions[0]["allow"], false);
}

#[test]
fn an_unconfirmed_question_whether_to_delete_deletes_nothing_and_says_so() {
    let (_directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    lose_next(&harness);
    update(&mut router, &harness, 1, "/delete", false);
    router.tick().unwrap();
    assert!(lost(&harness)["reply_markup"].is_object());
    assert_eq!(said(&harness, "Nothing was deleted").len(), 1);
    assert!(router.delete_confirmations.is_empty());
    assert!(!router.state.topics[0].deleted);
}

/// An insisted notice is on disk as owed before anything else happens.
#[test]
fn what_is_owed_is_marked_at_once() {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    lose_next(&harness);
    router.insist(&destination, "Nothing was sent.").unwrap();
    let saved: Value =
        serde_json::from_slice(&fs::read(directory.path().join("state.json")).unwrap()).unwrap();
    assert_eq!(saved["notices"].as_array().unwrap().len(), 1);
}

fn grouped() -> (TempDir, Arc<Mutex<Harness>>, Router) {
    let (directory, harness, mut router) = fixture("idle");
    {
        let mut h = harness.lock();
        h.groups_projects = true;
        h.group_state_path = Some(directory.path().join("state.json"));
        h.agents[0]["project_id"] = json!("one");
        h.agents[0]["project_name"] = json!("one");
    }
    router.tick().unwrap();
    (directory, harness, router)
}

/// A chat that moves to another group takes along what it is still to be told,
/// and what waits there.
#[test]
fn what_is_owed_and_what_waits_follow_a_chat_to_another_group() {
    let (directory, harness, mut router) = grouped();
    let before = router.state.topics[0].destination.clone().unwrap();
    harness.lock().agents[0]["state"] = json!("approval");
    router.tick().unwrap();
    update(&mut router, &harness, 1, "waits", false);
    router.tick().unwrap();
    lose_next(&harness);
    router.insist(&before, "Nothing was sent.").unwrap();
    {
        let mut h = harness.lock();
        h.agents[0]["project_id"] = json!("two");
        h.agents[0]["project_name"] = json!("two");
        h.agents[0]["project"] = json!("two");
    }
    router.tick().unwrap();
    let after = router.state.topics[0].destination.clone().unwrap();
    assert_ne!(before.group, after.group);
    assert_eq!(router.owed[0].destination, after);
    assert_eq!(router.state.notices.len(), 1);
    assert_eq!(router.state.notices[0].destination, after);
    router.persist().unwrap();
    harness.lock().agents[0]["state"] = json!("idle");
    router.tick().unwrap();
    router.tick().unwrap();
    assert_eq!(mutations(&harness).len(), 1, "{:?}", sent_text(&harness));
    router.notices_due();
    router.tick().unwrap();
    assert_eq!(said(&harness, "Nothing was sent.").len(), 1);
    assert!(said(&harness, "restarted before").is_empty());
    drop(router);
    reopen(&directory, &harness).tick().unwrap();
}

/// A voice note being heard as its chat moves goes to the agent all the same,
/// with what was sent after it.
#[test]
fn a_voice_note_and_what_waits_behind_it_follow_a_chat_to_another_group() {
    let (_directory, harness, mut router) = grouped();
    let (gate, _, transcriber) = voice_notes::gated("spoken first", 10, false);
    router.transcriber = Some(transcriber);
    crate::router::harness::record_voice(&harness);
    queue_voice(&router, &harness, 1);
    router.tick().unwrap();
    update(&mut router, &harness, 2, "behind it", false);
    router.tick().unwrap();
    assert_eq!(router.spoken.len(), 1);
    let before = router.state.topics[0].destination.clone().unwrap();
    {
        let mut h = harness.lock();
        for key in ["project_id", "project_name", "project"] {
            h.agents[0][key] = json!("two");
        }
    }
    router.tick().unwrap();
    assert_ne!(router.state.topics[0].destination, Some(before));
    gate.store(true, Ordering::SeqCst);
    settle_voice(&mut router).unwrap();
    assert!(said(&harness, "Vendetta restarted").is_empty());
    let sent = mutations(&harness);
    assert_eq!(sent.len(), 2, "{sent:?} {:?}", sent_text(&harness));
    assert_eq!(sent[1].1["text"], "behind it");
}

/// Stopped before it could be sent, what the owner must know is told of after
/// the restart, and so is one a restart already cut off.
#[test]
fn a_stop_before_a_notice_goes_is_told_after_the_restart() {
    for lost in [false, true] {
        let (directory, harness, mut router) = platform_fixture("idle", true);
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        if lost {
            router.state.notices.push(NoticeIntent {
                destination: destination.clone(),
                chunk: 0,
            });
        }
        router.stop.store(true, Ordering::Release);
        if lost {
            assert!(router.show_owed().is_err());
        } else {
            assert!(router.insist(&destination, "Nothing was sent.").is_err());
        }
        drop(router);
        reopen(&directory, &harness).tick().unwrap();
        let shown = said(&harness, "restarted before it could confirm");
        assert_eq!(shown.len(), 1, "{lost} {shown:?}");
    }
}

/// Said again for another reason, a text stands as long as that one.
#[test]
fn a_text_owed_twice_stands_for_its_newest_reason() {
    let (_directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    for stands in [Stands::Session("closed".into()), Stands::Always] {
        lose_next(&harness);
        router
            .insist_while(&destination, "Use its buttons.", stands)
            .unwrap();
    }
    router.notices_due();
    router.tick().unwrap();
    assert_eq!(said(&harness, "Use its buttons.").len(), 1);
}

/// A chat that is gone is told nothing, and its mark keeps nothing from loading.
#[test]
fn a_chat_that_is_gone_is_owed_nothing() {
    let (directory, harness, mut router) = grouped();
    let gone = router.state.topics[0].destination.clone().unwrap();
    lose_next(&harness);
    router.insist(&gone, "Nothing was sent.").unwrap();
    // As a share that ended takes its chat.
    harness.lock().agents.clear();
    router.delete_bound_topic(0, 0).unwrap();
    router.state.topics.remove(0);
    assert!(router.owed.is_empty() && router.state.notices.is_empty());
    router.persist().unwrap();
    drop(router);
    // Cut off before that was saved.
    let path = directory.path().join("state.json");
    let mut saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    saved["notices"] = json!([{"destination": gone, "chunk": 0}]);
    fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
    let mut router = reopen(&directory, &harness);
    router.tick().unwrap();
    assert!(router.state.notices.is_empty());
    assert!(said(&harness, "restarted before").is_empty());
}

/// Answered or closed, an approval or dialog has nothing read for it any more,
/// and one confirmed leaves another's repeat alone.
#[test]
fn what_is_settled_is_not_due_again() {
    for ends in ["closed", "restarted", "pressed"] {
        let (_directory, harness, mut router) = fixture("idle");
        harness.lock().approval_buttons = true;
        router.tick().unwrap();
        open_approval(&harness, &"a".repeat(32));
        lose_next(&harness);
        router.tick().unwrap();
        let first = harness.lock().approvals[0].clone();
        let mut second = first.clone();
        second["id"] = json!("b".repeat(32));
        harness.lock().approvals = vec![first.clone(), second];
        let now = harness.lock().agents[0]["updated_ms"].as_i64().unwrap_or(0) + 1;
        harness.lock().agents[0]["updated_ms"] = json!(now);
        router.tick().unwrap();
        assert_eq!(harness.lock().tracked.len(), 1, "the second's card");
        assert_eq!(router.asks_again.len(), 1, "the first is still to come");
        if ends != "pressed" {
            let mut h = harness.lock();
            h.approvals.clear();
            if ends == "restarted" {
                h.agents[0]["process_key"] = json!("process-b");
            }
            h.agents[0]["state"] = json!("idle");
            h.agents[0]["updated_ms"] = json!(now + 1);
        } else {
            let card = lost(&harness);
            let data = card["reply_markup"]["inline_keyboard"][0][0]["callback_data"].clone();
            let destination = router.state.topics[0].destination.clone().unwrap();
            click(&harness, 1, destination, data.as_str().unwrap());
        }
        router.tick().unwrap();
        assert!(router.asks_again.is_empty(), "{ends}");
    }
}

/// A note stays one where its prompt is not confirmed: replied to the menu, it
/// is no answer.
#[test]
fn a_note_whose_prompt_is_unconfirmed_is_not_taken_for_the_answer() {
    let (_directory, harness, mut router) = fixture("input");
    harness.lock().agents[0]["provider"] = json!("omp");
    pending_question(&harness);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    let menu = harness.lock().tracked.last().unwrap().1.clone();
    lose_next(&harness);
    click(
        &harness,
        1,
        destination.clone(),
        &button(&harness, "Add / edit note"),
    );
    router.tick().unwrap();
    assert_eq!(said(&harness, "Reply to the question itself").len(), 1);
    let mut note = rich_update(2, destination);
    note.text = Some("only a note".into());
    note.reply_to = Some(menu);
    harness.lock().rich_updates.push(note);
    router.tick().unwrap();
    assert!(native_answers(&harness).is_empty());
    assert!(!router.questions.is_empty());
}

/// One chat's unconfirmed card holds back no other's.
#[test]
fn an_unconfirmed_secret_card_delays_no_other() {
    let (_directory, harness, mut router) = platform_fixture("running", true);
    router.configure_secret_approvals(true);
    router.tick().unwrap();
    let request = |id: &str| {
        let request = secrets::tests::request(id, "Release", "publish", "gh release");
        let mut request = serde_json::to_value(request).unwrap();
        request["expires_ms"] = json!(4_000_000_000_000_u64);
        request
    };
    harness.lock().secret_requests = vec![request("r1")];
    router.secrets.due = true;
    lose_next(&harness);
    router.tick().unwrap();
    assert!(harness.lock().tracked.is_empty());
    harness.lock().secret_requests.push(request("r2"));
    router.secrets.due = true;
    router.tick().unwrap();
    assert_eq!(harness.lock().tracked.len(), 1, "the second at once");
}

/// A conversation whose key changes keeps what it is still to be asked and told.
#[test]
fn what_is_owed_follows_a_conversation_to_its_new_key() {
    let (_directory, harness, mut router) = platform_fixture("approval", true);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    let old = router.state.topics[0].conversation_key.clone();
    lose_next(&harness);
    let stands = Stands::Approval(old.clone());
    router
        .insist_while(&destination, "It waits.", stands)
        .unwrap();
    router.asked(Ask::Approval, &old, false);
    router.rekey_notices(&old, "new");
    router.state.topics[0].conversation_key = "new".into();
    router.notices_due();
    assert!(router.ask_due("new") && !router.ask_due(&old));
    router.show_owed().unwrap();
    assert_eq!(said(&harness, "It waits.").len(), 1);
}
