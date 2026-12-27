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
            assert!(!router.leaves_input() && router.held_prompts.is_empty());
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
    assert_eq!(
        told(&harness)
            .matches("What you sent goes once it can")
            .count(),
        1
    );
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
    assert!(!router.leaves_input());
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

#[test]
fn a_photo_waits_for_the_listing() {
    for after in 0..LISTINGS {
        let (_directory, harness, mut router) = platform_fixture("running", true);
        router.tick().unwrap();
        let mut photo = rich_update(1, router.state.topics[0].destination.clone().unwrap());
        photo.photo = Some(vendetta_media::RemotePhoto {
            id: "photo".into(),
            unique_id: "photo".into(),
            size: None,
        });
        photo.text = Some("photo sentinel".into());
        harness.lock().photos.insert("photo".into(), image_bytes());
        harness.lock().native_images.insert("live-a".into());
        harness.lock().rich_updates.push(photo);
        harness.lock().fail_listing_after = Some(after);
        ticks(&mut router);
        let harness_now = harness.lock();
        let calls = harness_now.calls.iter();
        let sent: Vec<_> = calls.filter(|(name, _)| name == "send_image").collect();
        let said = &harness_now.input_deliveries;
        assert_eq!(sent.len(), 1, "after {after}: {said:?}");
        assert!(sent[0].1.to_string().contains("photo sentinel"));
    }
}

/// The Stop that the apps queue.
fn app_stop(sequence: i64, router: &Router) -> Incoming {
    let mut stop = rich_update(
        sequence,
        router.state.topics[0].destination.clone().unwrap(),
    );
    stop.message_id = None;
    stop.callback = Some(crate::Callback {
        id: "stop".into(),
        data: crate::STOP_WAITING.into(),
        message_id: String::new(),
    });
    stop
}

fn stop(typed: bool, sequence: i64, router: &mut Router, harness: &Arc<Mutex<Harness>>) {
    if typed {
        update(router, harness, sequence, "/stop", false);
    } else {
        let stop = app_stop(sequence, router);
        harness.lock().rich_updates.push(stop);
    }
}

/// The router holds what waits for an approval, and what comes after joins it.
#[test]
fn a_stop_drops_what_is_held_when_the_listing_fails() {
    for (typed, telegram) in [(true, true), (true, false), (false, true), (false, false)] {
        let (_directory, harness, mut router) = platform_fixture("approval", telegram);
        harness.lock().holds_behind_questions = true;
        router.tick().unwrap();
        update(&mut router, &harness, 1, "one sentinel", false);
        router.tick().unwrap();
        harness.lock().fail_discovery = true;
        update(&mut router, &harness, 2, "two sentinel", false);
        let _ = router.tick();
        assert_eq!(router.held_prompts["conversation-a"].len(), 2);
        stop(typed, 3, &mut router, &harness);
        let _ = router.tick();
        let what = format!("typed {typed}, telegram {telegram}: {}", told(&harness));
        let dropped = "The 2 messages that waited for the agent were dropped.";
        assert_eq!(told(&harness).matches(dropped).count(), 1, "{what}");
        harness.lock().agents[0]["state"] = json!("running");
        harness.lock().fail_discovery = false;
        ticks(&mut router);
        assert!(sent_prompts(&harness).is_empty(), "{what}");
        if !typed {
            update(&mut router, &harness, 4, "after sentinel", false);
            ticks(&mut router);
            assert_eq!(sent_prompts(&harness).len(), 1, "{what}");
        }
    }
}

/// An album still collected when the Stop comes, and one that was held.
#[test]
fn a_stop_drops_an_album_that_the_router_took() {
    for (typed, held, telegram) in [
        (true, true, true),
        (true, false, true),
        (true, false, false),
        (false, true, true),
        (false, false, true),
    ] {
        let (_directory, harness, mut router) = platform_fixture("running", telegram);
        router.tick().unwrap();
        let destination = router.state.topics[0].destination.clone().unwrap();
        for sequence in 1..=2 {
            let file = (format!("file-{sequence}"), b"sentinel".to_vec());
            harness.lock().documents.extend([file]);
            let mut member = rich_update(sequence, destination.clone());
            member.message_id = Some(sequence.to_string());
            member.media_group_id = Some("album-group".into());
            member.document = Some(remote_document(&format!("file-{sequence}")));
            harness.lock().rich_updates.push(member);
        }
        router.tick().unwrap();
        harness.lock().fail_discovery = true;
        if held {
            quiet_album(&mut router);
            let _ = router.tick();
            assert_eq!(router.held_prompts["conversation-a"].len(), 1);
        }
        stop(typed, 3, &mut router, &harness);
        let _ = router.tick();
        quiet_album(&mut router);
        let _ = router.tick();
        harness.lock().fail_discovery = false;
        ticks(&mut router);
        let what = format!("typed {typed}, held {held}: {}", told(&harness));
        assert!(sent_prompts(&harness).is_empty(), "{what}");
        assert!(what.contains("The message that waited"), "{what}");
    }
}

#[test]
fn a_stop_drops_a_voice_note_while_the_listing_fails() {
    for (typed, heard) in [(true, true), (true, false), (false, true), (false, false)] {
        let (_directory, harness, mut router) = voice_fixture("running", "unused");
        let (gate, _, transcriber) = gated("spoken sentinel", 10, false);
        router.transcriber = Some(transcriber);
        queue_voice(&router, &harness, 1);
        router.tick().unwrap();
        harness.lock().fail_discovery = true;
        if heard {
            gate.store(true, Ordering::Release);
            let started = Instant::now();
            while router.held_prompts.is_empty() && started.elapsed() < Duration::from_secs(10) {
                let _ = router.tick();
            }
            assert_eq!(router.held_prompts["conversation-a"].len(), 1);
        }
        stop(typed, 2, &mut router, &harness);
        let _ = router.tick();
        gate.store(true, Ordering::Release);
        harness.lock().fail_discovery = false;
        ticks(&mut router);
        let what = format!("typed {typed}, heard {heard}: {}", told(&harness));
        assert!(sent_prompts(&harness).is_empty(), "{what}");
        assert!(what.contains("The message that waited"), "{what}");
    }
}

/// The Stop typed in the chat, and the one the apps queue: also for a router made anew.
#[test]
fn a_stop_takes_back_what_came_before_it_and_only_that() {
    for (typed, anew) in [(true, false), (true, true), (false, false), (false, true)] {
        let (directory, harness, mut router) = platform_fixture("running", true);
        harness.lock().holds_behind_questions = true;
        router.tick().unwrap();
        harness.lock().fail_discovery = true;
        update(&mut router, &harness, 1, "one sentinel", false);
        let _ = router.tick();
        update(&mut router, &harness, 2, "two sentinel", false);
        let _ = router.tick();
        assert!(waits(&harness, "owner-message-1") && waits(&harness, "owner-message-2"));
        if typed {
            update(&mut router, &harness, 3, "/stop", false);
        } else {
            let stop = app_stop(3, &router);
            harness.lock().rich_updates.push(stop);
        }
        update(&mut router, &harness, 4, "after sentinel", false);
        if anew {
            drop(router);
            router = reopen(&directory, &harness);
        }
        // Before the agents can be listed again.
        let _ = router.tick();
        let what = format!("typed {typed}, anew {anew}: {}", told(&harness));
        assert_eq!(
            told(&harness).matches("Stopped before").count(),
            1,
            "{what}"
        );
        assert!(
            told(&harness).contains("Stopped before they were sent."),
            "{what}"
        );
        for message in ["owner-message-1", "owner-message-2"] {
            let harness = harness.lock();
            let mut shown = harness.input_deliveries.iter().rev();
            let shown = shown.find(|(id, _)| id == message).unwrap();
            assert_eq!(shown.1, Some(Receipt::Cancelled), "{what}");
        }
        harness.lock().fail_discovery = false;
        ticks(&mut router);
        let sent = sent_prompts(&harness).join(" ");
        assert!(!sent.contains("one") && !sent.contains("two"), "{sent}");
        assert!(sent.contains("after sentinel"), "{what}");
    }
}

/// Each that waits says so, also behind another chat's.
#[test]
fn every_message_that_waits_shows_it() {
    let (_directory, harness, mut router) = platform_fixture("running", true);
    router.tick().unwrap();
    harness.lock().holds_behind_questions = true;
    let mut other = router.state.topics[0].destination.clone().unwrap();
    other.thread = Some("999".into());
    harness.lock().fail_discovery = true;
    update(&mut router, &harness, 1, "one sentinel", false);
    update(&mut router, &harness, 2, "two sentinel", false);
    let mut elsewhere = rich_update(3, other);
    elsewhere.text = Some("three sentinel".into());
    elsewhere.message_id = Some("owner-message-3".into());
    harness.lock().rich_updates.push(elsewhere);
    for _ in 0..3 {
        let _ = router.tick();
    }
    for message in ["owner-message-1", "owner-message-2", "owner-message-3"] {
        assert!(waits(&harness, message), "{message}");
        let harness = harness.lock();
        let marks = harness.waits.iter().filter(|(id, _)| id == message);
        assert_eq!(marks.count(), 1, "{message}");
    }
}

/// It may never be read, so it holds up no other chat.
#[test]
fn a_listing_that_cannot_be_read_refuses_and_goes_on() {
    let (_directory, harness, mut router) = platform_fixture("running", true);
    router.tick().unwrap();
    let mut odd = harness.lock().agents[0].clone();
    odd["conversation_key"] = json!("");
    harness.lock().agents.push(odd);
    update(&mut router, &harness, 1, "one sentinel", false);
    update(&mut router, &harness, 2, "/help", false);
    let _ = router.tick();
    assert!(!router.leaves_input());
    assert!(
        told(&harness).contains("Nothing was submitted"),
        "{}",
        told(&harness)
    );
    assert!(
        told(&harness).contains("Unknown slash commands"),
        "{}",
        told(&harness)
    );
    assert!(mutations(&harness).is_empty());
}

/// A worker that just started lists no agent of a terminal that has not connected yet: that one is
/// not gone.
#[test]
fn a_message_waits_while_a_worker_that_just_started_lists_not_all_agents() {
    for telegram in [false, true] {
        let (_directory, harness, mut router) = platform_fixture("running", telegram);
        harness.lock().holds_behind_questions = true;
        router.tick().unwrap();
        harness.lock().partial_listing = true;
        update(&mut router, &harness, 1, "one sentinel", false);
        let _ = router.tick();
        update(&mut router, &harness, 2, "two sentinel", false);
        let _ = router.tick();
        assert!(sent_prompts(&harness).is_empty());
        harness.lock().partial_listing = false;
        ticks(&mut router);
        went_in_order(&harness, &["one sentinel", "two sentinel"], "whole again");
    }
}

/// Right after a process was replaced, a listing has both: the one that exited is no second agent.
#[test]
fn a_message_goes_to_the_new_process_while_the_one_it_replaced_is_still_listed() {
    for gone in [true, false] {
        let (_directory, harness, mut router) = platform_fixture("idle", true);
        router.tick().unwrap();
        {
            let mut harness = harness.lock();
            let mut old = harness.agents[0].clone();
            old["id"] = json!("old");
            old["process_key"] = json!("process-replaced");
            old["pid"] = json!(4_000_001);
            harness.agents.insert(0, old);
            if gone {
                harness.gone_processes.push("process-replaced".into());
            }
        }
        update(&mut router, &harness, 1, "one sentinel", false);
        ticks(&mut router);
        assert_eq!(
            sent_prompts(&harness).len(),
            usize::from(gone),
            "gone {gone}"
        );
    }
}
