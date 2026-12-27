//! Input that comes while the agents can't be listed: it waits, and goes once, in order.

use super::{albums::quiet_album, question_menus::sent_prompts, voice_notes::gated, *};
use crate::app_wire::Receipt;

/// Listings a message's way to its agent takes at most: each fails once in turn.
const LISTINGS: usize = 12;

fn waits(harness: &Arc<Mutex<Harness>>, message: &str) -> bool {
    let harness = harness.lock();
    let mut shown = harness.input_deliveries.iter().rev();
    shown
        .find(|(id, _)| id == message)
        .is_some_and(|(_, receipt)| *receipt == Some(Receipt::Waiting))
}

/// What the chat was told, but for the prompts.
fn told(harness: &Arc<Mutex<Harness>>) -> String {
    sent_texts(harness).join("\n")
}

fn went_in_order(harness: &Arc<Mutex<Harness>>, texts: &[&str], what: &str) {
    let sent = sent_prompts(harness);
    assert_eq!(sent.len(), texts.len(), "{what}: {sent:?}");
    for (sent, text) in sent.iter().zip(texts) {
        assert!(sent.contains(text), "{what}: {sent:?}");
    }
    assert!(!told(harness).contains("not"), "{what}: {}", told(harness));
}

fn ticks(router: &mut Router) {
    for _ in 0..6 {
        let _ = router.tick();
    }
}

#[test]
fn a_listing_that_fails_once_holds_the_message_and_what_came_after() {
    for telegram in [false, true] {
        for after in 0..LISTINGS {
            let (_directory, harness, mut router) = platform_fixture("running", telegram);
            harness.lock().holds_behind_questions = true;
            router.tick().unwrap();
            for (sequence, text) in [(1, "one sentinel"), (2, "two sentinel")] {
                update(&mut router, &harness, sequence, text, false);
            }
            harness.lock().fail_listing_after = Some(after);
            ticks(&mut router);
            let what = format!("telegram {telegram}, after {after}");
            went_in_order(&harness, &["one sentinel", "two sentinel"], &what);
            assert!(!waits(&harness, "owner-message-1"), "{what}");
            assert!(router.untaken.is_none() && router.held_prompts.is_empty());
        }
    }
}

/// As on the coordinator, where the router is made anew once its connection ended.
#[test]
fn a_message_that_waits_for_the_listing_outlives_the_router() {
    let (directory, harness, mut router) = platform_fixture("running", true);
    harness.lock().holds_behind_questions = true;
    router.tick().unwrap();
    update(&mut router, &harness, 1, "one sentinel", false);
    harness.lock().fail_discovery = true;
    let records = delivery_diagnostics::capture(|| {
        for _ in 0..3 {
            assert!(router.tick().is_err());
        }
    });
    let events: Vec<_> = records.iter().map(|record| &record["event"]).collect();
    assert_eq!(events, ["received", "waits"], "said once");
    assert!(waits(&harness, "owner-message-1"));
    let (_, why) = harness.lock().waits.last().cloned().unwrap();
    assert!(why.contains("can't reach its agents"), "{why}");
    update(&mut router, &harness, 2, "two sentinel", false);
    let _ = router.tick();
    assert!(mutations(&harness).is_empty());
    drop(router);
    let mut router = reopen(&directory, &harness);
    harness.lock().fail_discovery = false;
    ticks(&mut router);
    went_in_order(&harness, &["one sentinel", "two sentinel"], "a new router");
    drop(router);
    ticks(&mut reopen(&directory, &harness));
    assert_eq!(sent_prompts(&harness).len(), 2);
}

/// A chat that marks no message is told once, and only of a wait that lasts.
#[test]
fn a_chat_without_marks_is_told_once_of_a_listing_that_keeps_failing() {
    let (_directory, harness, mut router) = fixture("running");
    router.tick().unwrap();
    update(&mut router, &harness, 1, "one sentinel", false);
    harness.lock().fail_discovery = true;
    let _ = router.tick();
    assert!(!told(&harness).contains("Waiting"));
    router.passing_wait = Duration::ZERO;
    for _ in 0..3 {
        let _ = router.tick();
    }
    assert_eq!(told(&harness).matches("Your message goes once").count(), 1);
    harness.lock().fail_discovery = false;
    ticks(&mut router);
    assert_eq!(sent_prompts(&harness).len(), 1);
}

#[test]
fn a_deleted_chat_refuses_while_the_listing_fails() {
    let (_directory, harness, mut router) = platform_fixture("running", true);
    router.tick().unwrap();
    update(&mut router, &harness, 1, "one sentinel", false);
    router.state.topics[0].deleted = true;
    harness.lock().fail_discovery = true;
    let _ = router.tick();
    assert!(router.untaken.is_none());
    harness.lock().fail_discovery = false;
    ticks(&mut router);
    assert!(sent_prompts(&harness).is_empty());
}

#[test]
fn an_album_waits_whole_for_the_listing() {
    for after in 0..LISTINGS {
        let (_directory, harness, mut router) = platform_fixture("running", true);
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        for sequence in 1..=2 {
            let file = (format!("file-{sequence}"), b"sentinel".to_vec());
            harness.lock().documents.extend([file]);
            let mut member = rich_update(sequence, destination.clone());
            member.message_id = Some(sequence.to_string());
            member.media_group_id = Some("album-group".into());
            member.document = Some(remote_document(&format!("file-{sequence}")));
            member.text = Some(format!("caption-{sequence}"));
            harness.lock().rich_updates.push(member);
        }
        update(&mut router, &harness, 3, "after sentinel", false);
        harness.lock().fail_listing_after = Some(after);
        let _ = router.tick();
        quiet_album(&mut router);
        for _ in 0..6 {
            let _ = router.tick();
            quiet_album(&mut router);
        }
        let sent = sent_prompts(&harness);
        assert_eq!(sent.len(), 2, "after {after}: {sent:?} {}", told(&harness));
        assert!(
            sent[0].contains("caption-1") && sent[0].contains("caption-2"),
            "after {after}: {sent:?}"
        );
        assert!(sent[1].contains("after sentinel"), "after {after}");
    }
}

/// Also once it was heard, off the router's thread.
#[test]
fn a_voice_note_waits_for_the_listing() {
    for after in 0..LISTINGS {
        let (_directory, harness, mut router) = voice_fixture("running", "unused");
        let (gate, _, transcriber) = gated("spoken sentinel", 10, false);
        gate.store(true, Ordering::Release);
        router.transcriber = Some(transcriber);
        queue_voice(&router, &harness, 1);
        harness.lock().fail_listing_after = Some(after);
        let started = Instant::now();
        while sent_prompts(&harness).is_empty() && started.elapsed() < Duration::from_secs(10) {
            let _ = router.tick();
        }
        ticks(&mut router);
        let sent = sent_prompts(&harness);
        assert_eq!(sent.len(), 1, "after {after}: {}", told(&harness));
        assert!(sent[0].contains("spoken sentinel"), "after {after}");
    }
}

/// What waited for an approval waits on when the listing fails as it goes.
#[test]
fn a_held_message_waits_on_when_the_listing_fails() {
    for after in 0..LISTINGS {
        let (_directory, harness, mut router) = platform_fixture("approval", true);
        harness.lock().holds_behind_questions = true;
        router.tick().unwrap();
        for (sequence, text) in [(1, "one sentinel"), (2, "two sentinel")] {
            update(&mut router, &harness, sequence, text, false);
            router.tick().unwrap();
        }
        assert_eq!(router.held_prompts["conversation-a"].len(), 2);
        harness.lock().agents[0]["state"] = json!("running");
        harness.lock().fail_listing_after = Some(after);
        ticks(&mut router);
        let sent = sent_prompts(&harness);
        assert_eq!(sent.len(), 2, "after {after}: {sent:?} {}", told(&harness));
        assert!(sent[0].contains("one") && sent[1].contains("two"));
    }
}
