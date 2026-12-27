//! What the owner writes to the Master in the main chat, beside its own.
use super::{question_menus::sent_prompts, voice_notes::gated, *};

fn set_state(harness: &Arc<Mutex<Harness>>, state: &str) {
    harness.lock().agents[0]["state"] = json!(state);
}

fn ticks(router: &mut Router, count: usize) {
    for _ in 0..count {
        router.tick().unwrap();
    }
}

/// What a chat was told, main or the Master's own, that has `words`.
fn told(harness: &Arc<Mutex<Harness>>, main: bool, words: &str) -> usize {
    let harness = harness.lock();
    assert_eq!(harness.sent.len(), harness.sent_chats.len());
    let sent = harness.sent.iter().zip(&harness.sent_chats);
    sent.filter(|(sent, chat)| {
        chat.thread.is_none() == main
            && sent["text"]
                .as_str()
                .is_some_and(|text| text.contains(words))
    })
    .count()
}

/// The messaging service restarts, as at a deploy: all that waited is said to
/// be lost, whichever chat it came from, and in whichever order.
#[test]
fn what_waits_is_told_of_after_the_service_restarts() {
    for mains in [&[true][..], &[false], &[true, false], &[false, true]] {
        let (directory, harness, mut router) = platform_fixture("running", true);
        configure_master(&harness, &mut router);
        router.tick().unwrap();
        set_state(&harness, "approval");
        for (sequence, main) in (1..).zip(mains) {
            update(&mut router, &harness, sequence, "waits", *main);
            router.tick().unwrap();
        }
        router.persist().unwrap();
        drop(router);
        let mut router = reopen(&directory, &harness);
        router.has_master = true;
        ticks(&mut router, 2);
        let lost = format!("Action needed: {} unsent prompt(s)", mains.len());
        assert_eq!(told(&harness, false, &lost), 1, "{mains:?}");
        assert!(sent_prompts(&harness).is_empty(), "{mains:?}");
    }
}

/// So is what waits behind a voice note of the main chat.
#[test]
fn what_waits_behind_a_voice_note_is_told_of_after_the_service_restarts() {
    let (directory, harness, mut router) = voice_fixture("running", "unused");
    configure_master(&harness, &mut router);
    let (_gate, _, transcriber) = gated("spoken", 1, false);
    router.transcriber = Some(transcriber);
    router.tick().unwrap();
    queue_voice(&router, &harness, 1);
    harness.lock().rich_updates.last_mut().unwrap().destination = destination(None);
    router.tick().unwrap();
    update(&mut router, &harness, 2, "behind it", true);
    router.tick().unwrap();
    assert_eq!(router.spoken[0].held.len(), 1);
    router.persist().unwrap();
    drop(router);
    let mut router = reopen(&directory, &harness);
    router.has_master = true;
    ticks(&mut router, 2);
    assert_eq!(
        told(&harness, false, "Action needed: 1 unsent prompt(s)"),
        1
    );
}

/// A text of one chat never overtakes a voice note the other sent before it,
/// still transcribed.
#[test]
fn a_text_waits_behind_what_the_other_chat_sent_before_it() {
    for (first_main, text_main) in [(false, true), (true, false), (true, true), (false, false)] {
        let case = format!("first in main={first_main}, text in main={text_main}");
        let (_directory, harness, mut router) = voice_fixture("running", "unused");
        configure_master(&harness, &mut router);
        let (gate, _, transcriber) = gated("one spoken", 1, false);
        router.transcriber = Some(transcriber);
        router.tick().unwrap();
        queue_voice(&router, &harness, 1);
        if first_main {
            harness.lock().rich_updates.last_mut().unwrap().destination = destination(None);
        }
        router.tick().unwrap();
        assert_eq!(router.spoken.len(), 1, "{case}");
        set_state(&harness, "unknown");
        update(&mut router, &harness, 2, "two typed", text_main);
        ticks(&mut router, 2);
        set_state(&harness, "idle");
        ticks(&mut router, 3);
        assert!(sent_prompts(&harness).is_empty(), "{case}");
        gate.store(true, Ordering::SeqCst);
        settle_voice(&mut router).unwrap();
        ticks(&mut router, 3);
        let sent = sent_prompts(&harness);
        assert_eq!(sent.len(), 2, "{case} {sent:?}");
        assert!(
            sent[0].contains("one spoken") && sent[1].contains("two typed"),
            "{case} {sent:?}"
        );
    }
}

/// Nor a send of the other still confirming, unless its agent was stopped.
#[test]
fn a_held_text_waits_for_the_other_chats_send() {
    for stopped in [false, true] {
        let (_directory, harness, mut router) = platform_fixture("running", true);
        configure_master(&harness, &mut router);
        router.tick().unwrap();
        set_state(&harness, "unknown");
        update(&mut router, &harness, 2, "two typed", true);
        ticks(&mut router, 2);
        let (key, chat) = {
            let topic = &router.state.topics[0];
            (topic.conversation_key.clone(), topic.destination.clone())
        };
        let mut agent = router.target(&key, false).unwrap();
        if stopped {
            agent.process_key = "process-before".into();
            harness
                .lock()
                .ended
                .insert("process-before".into(), "stopped");
        }
        let (reply, receiver) = std::sync::mpsc::channel();
        router.sending.push(input::InFlightSend {
            update: rich_update(1, chat.unwrap()),
            key,
            agent,
            images_empty: true,
            voice_transcript: None,
            cut: Vec::new(),
            receiver: Some(receiver),
            held: Default::default(),
            again: None,
            missed: 0,
            why: receipts::AWAY,
            cancel: false,
            dropped: false,
        });
        set_state(&harness, "idle");
        ticks(&mut router, 3);
        assert_eq!(sent_prompts(&harness).len(), usize::from(stopped));
        reply
            .send(crate::router::input::Sent {
                result: Ok(json!({"id": "live-a", "submitted": true})),
                standing: Default::default(),
                back: None,
            })
            .unwrap();
        ticks(&mut router, 3);
        assert_eq!(sent_prompts(&harness).len(), 1, "stopped={stopped}");
    }
}

/// `/stop` is answered in the chat it was typed in, also when it ends nothing.
#[test]
fn a_stop_during_an_approval_is_answered_where_it_was_typed() {
    for main in [true, false] {
        let (_directory, harness, mut router) = platform_fixture("running", true);
        configure_master(&harness, &mut router);
        router.tick().unwrap();
        set_state(&harness, "approval");
        update(&mut router, &harness, 1, "waits", true);
        router.tick().unwrap();
        update(&mut router, &harness, 2, "/stop", main);
        ticks(&mut router, 2);
        let words = "waits on an approval, so it was not ended.";
        assert_eq!(told(&harness, main, words), 1, "main={main}");
        assert_eq!(told(&harness, !main, words), 0, "main={main}");
        assert!(router.held_prompts.is_empty(), "main={main}");
        assert!(harness.lock().lifecycle.is_empty(), "main={main}");
    }
}
