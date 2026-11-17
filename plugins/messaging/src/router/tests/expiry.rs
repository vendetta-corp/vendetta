//! Fences and notice intents that expire without replay.

use super::*;

fn backdate_fences(router: &mut Router) {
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
    router.save().unwrap();
    assert!(router.tick().is_err());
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
    let persisted: Value =
        serde_json::from_slice(&fs::read(directory.path().join("state.json")).unwrap()).unwrap();
    assert_eq!(
        persisted["topics"][0]["retired_operations"][0]["disposition"],
        "expired"
    );
    // The checkpoint stays valid for the next process.
    drop(router);
    reopen(&directory, &harness);
}

#[test]
fn uncertain_input_expires_once_with_a_notice_and_is_never_resent() {
    let (_directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    router.state.topics[0].pending = Some(Pending::Input { sequence: 0 });
    router.save().unwrap();
    assert!(router.tick().is_err());
    assert!(router.tick().is_err());
    assert!(router.state.topics[0].pending.is_some());
    assert!(
        !sent_text(&harness)
            .iter()
            .any(|text| text.contains("could not be confirmed"))
    );
    backdate_fences(&mut router);
    router.tick().unwrap();
    router.tick().unwrap();
    assert!(router.state.topics[0].pending.is_none());
    let notices: Vec<_> = sent_text(&harness)
        .into_iter()
        .filter(|text| text.contains("prompt delivery here could not be confirmed"))
        .collect();
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(mutations(&harness).is_empty());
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
    router.save().unwrap();
    router.tick().ok();
    assert!(router.notice_pending(&destination));
    let sent = harness.lock().sent.len();
    backdate_fences(&mut router);
    router.tick().unwrap();
    assert!(router.state.notices.is_empty());
    assert_eq!(harness.lock().sent.len(), sent);
}
