//! Fences and notice intents that expire without replay.

use super::question_menus::sent_prompts;
use super::*;

pub(super) fn backdate_fences(router: &mut Router) {
    let past = Instant::now()
        .checked_sub(fence_expiry::FENCE_TIMEOUT)
        .unwrap();
    for first in router.fence_seen.values_mut() {
        *first = past;
    }
}

#[test]
fn uncertain_topic_deletion_expires_as_deleted_without_another_request() {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    router.state.topics[0].pending = Some(Pending::DeleteTopic { sequence: 0 });
    router.persist().unwrap();
    router.tick().unwrap();
    assert!(router.state.topics[0].pending.is_some());
    backdate_fences(&mut router);
    router.tick().unwrap();
    let topic = &router.state.topics[0];
    assert!(topic.deleted && topic.closed && topic.pending.is_none());
    assert_eq!(topic.retired_operations.len(), 1);
    assert!(harness.lock().deleted_topics.is_empty());
    assert!(
        !sent_text(&harness)
            .iter()
            .any(|text| text.contains("could not be confirmed"))
    );
    let persisted: Value = on_disk(&directory.path().join("state.json"));
    assert_eq!(
        persisted["topics"][0]["retired_operations"][0]["disposition"],
        "expired"
    );
    // The checkpoint stays valid for the next process.
    drop(router);
    reopen(&directory, &harness);
}

#[test]
fn unconfirmed_input_settles_at_the_first_look_with_one_notice_and_is_never_resent() {
    let (directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    router.state.topics[0].pending = Some(Pending::Input { sequence: 0 });
    router.persist().unwrap();
    router.tick().unwrap();
    router.tick().unwrap();
    assert!(router.state.topics[0].pending.is_none());
    let notices: Vec<_> = sent_text(&harness)
        .into_iter()
        .filter(|text| text.contains("may not have arrived"))
        .collect();
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(mutations(&harness).is_empty());
    let persisted: Value = on_disk(&directory.path().join("state.json"));
    assert_eq!(
        persisted["topics"][0]["retired_operations"][0]["disposition"],
        "unconfirmed"
    );
    drop(router);
    reopen(&directory, &harness);
}

#[test]
fn uncertain_notice_intents_expire_without_resending() {
    let (_directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    let destination = router.state.topics[0].destination.clone().unwrap();
    router.state.notices.push(NoticeIntent {
        destination: destination.clone(),
        chunk: 0,
    });
    router.persist().unwrap();
    router.tick().ok();
    assert!(router.notice_pending(&destination));
    let sent = harness.lock().sent.len();
    backdate_fences(&mut router);
    router.tick().unwrap();
    assert!(router.state.notices.is_empty());
    assert_eq!(harness.lock().sent.len(), sent);
}

/// The next send gets no answer: whether it arrived is not known.
fn lose_next(harness: &Arc<Mutex<Harness>>) {
    let mut harness = harness.lock();
    harness.fail_send_at = Some(harness.send_attempts + 1);
}

/// Whatever became of a notice of ours, the owner's next message goes, once,
/// and the chat shows the answer. The notice isn't repeated.
#[test]
fn the_owners_message_goes_though_a_notice_before_it_was_not_confirmed() {
    for telegram in [true, false] {
        let (_directory, harness, mut router) = platform_fixture("idle", telegram);
        router.tick().unwrap();
        lose_next(&harness);
        update(&mut router, &harness, 1, "/help", false);
        let _ = router.tick();
        assert_eq!(router.state.notices.len(), 1, "telegram={telegram}");
        update(&mut router, &harness, 2, "next prompt", false);
        let _ = router.tick();
        assert_eq!(
            sent_prompts(&harness),
            ["next prompt"],
            "telegram={telegram}"
        );
        assert!(router.state.notices.is_empty(), "telegram={telegram}");
        harness.lock().batches.insert(
            Some("baseline".into()),
            batch("next", &[("m1", "the reply")], false),
        );
        router.tick().unwrap();
        router.tick().unwrap();
        let said = sent_texts(&harness);
        assert!(said.iter().any(|text| text == "the reply"), "{said:?}");
        assert!(
            !said.iter().any(|text| text.contains("/status")),
            "{said:?}"
        );
        assert_eq!(sent_prompts(&harness).len(), 1, "telegram={telegram}");
    }
}

/// A command is answered too: the lost notice keeps no later one from the chat.
#[test]
fn a_command_is_answered_though_a_notice_before_it_was_not_confirmed() {
    for telegram in [true, false] {
        let (_directory, harness, mut router) = platform_fixture("idle", telegram);
        router.tick().unwrap();
        lose_next(&harness);
        update(&mut router, &harness, 1, "/help", false);
        let _ = router.tick();
        update(&mut router, &harness, 2, "/help", false);
        let _ = router.tick();
        let said = sent_texts(&harness);
        let answers = said.iter().filter(|text| text.contains("/status"));
        assert_eq!(answers.count(), 1, "telegram={telegram} {said:?}");
    }
}

/// A message that waits goes in its turn, though the chat may never have
/// heard that it waits.
#[test]
fn a_message_that_waits_goes_though_its_notice_was_not_confirmed() {
    let (_directory, harness, mut router) = fixture("approval");
    router.tick().unwrap();
    lose_next(&harness);
    update(&mut router, &harness, 1, "waits", false);
    let _ = router.tick();
    assert_eq!(router.state.notices.len(), 1);
    assert!(sent_prompts(&harness).is_empty());
    harness.lock().agents[0]["state"] = json!("idle");
    for _ in 0..3 {
        let _ = router.tick();
    }
    assert_eq!(sent_prompts(&harness), ["waits"]);
}

/// A question whose card was lost is shown once the owner writes: their message
/// waits for its answer, so there must be something to answer. It is shown and
/// answered once.
#[test]
fn a_question_whose_card_was_not_confirmed_is_shown_to_an_owner_who_writes() {
    for telegram in [true, false] {
        let (_directory, harness, mut router) = platform_fixture("idle", telegram);
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        pending_question(&harness);
        harness.lock().agents[0]["state"] = json!("input");
        lose_next(&harness);
        let _ = router.tick();
        assert!(harness.lock().tracked.is_empty(), "telegram={telegram}");
        update(&mut router, &harness, 1, "waits", false);
        for _ in 0..4 {
            let _ = router.tick();
        }
        assert_eq!(harness.lock().tracked.len(), 1, "telegram={telegram}");
        assert!(sent_prompts(&harness).is_empty(), "telegram={telegram}");
        let data = button(&harness, "1");
        click(&harness, 2, destination.clone(), &data);
        router.tick().unwrap();
        click(&harness, 3, destination, &data);
        let _ = router.tick();
        assert_eq!(native_answers(&harness).len(), 1, "telegram={telegram}");
        {
            let mut harness = harness.lock();
            harness.questions.clear();
            harness.agents[0]["question_pending"] = json!(false);
        }
        harness.lock().agents[0]["state"] = json!("idle");
        for _ in 0..3 {
            let _ = router.tick();
        }
        assert_eq!(sent_prompts(&harness), ["waits"], "telegram={telegram}");
        assert_eq!(harness.lock().tracked.len(), 1, "telegram={telegram}");
    }
}
