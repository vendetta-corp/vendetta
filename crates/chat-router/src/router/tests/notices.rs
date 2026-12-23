//! Vendetta's own messages whose send can't be confirmed: they hold no chat,
//! and only what the owner must see is shown again.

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
