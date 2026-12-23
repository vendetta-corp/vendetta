//! What waits on a dialog in the agent's terminal: the order a chat's input
//! goes in, what a harness takes past it, and how the owner drops what waits.

use super::question_menus::{cards, mods_dialog, screen_dialog, sent_prompts};
use super::*;

type Chat = (TempDir, Arc<Mutex<Harness>>, Router, Destination);

/// A chat whose `/compact` the terminal of its `provider` agent refused, for
/// a dialog open there: its card shows, the command waits.
fn held_command(provider: &str, telegram: bool, marks: bool) -> Chat {
    let (directory, harness, mut router) = platform_fixture("idle", telegram);
    {
        let mut h = harness.lock();
        h.question_cards = marks;
        h.holds_behind_questions = marks;
        h.agents[0]["provider"] = json!(provider);
    }
    router.tick().unwrap();
    harness.lock().dialog_on_input = Some(screen_dialog(&"e".repeat(32)));
    let destination = router.state.topics[0].destination.clone().unwrap();
    say(&harness, 1, &destination, "/compact");
    router.tick().unwrap();
    assert_eq!(texts(&harness), ["/compact"], "refused once: {provider}");
    assert!(router.state.topics[0].question_pending, "{provider}");
    (directory, harness, router, destination)
}

fn say(harness: &Arc<Mutex<Harness>>, sequence: i64, destination: &Destination, text: &str) {
    let mut message = rich_update(sequence, destination.clone());
    message.text = Some(text.into());
    harness.lock().rich_updates.push(message);
}

/// Each prompt sent, in order, less what a first one carries before it.
fn texts(harness: &Arc<Mutex<Harness>>) -> Vec<String> {
    sent_prompts(harness)
        .iter()
        .map(|sent| sent.lines().last().unwrap_or_default().to_owned())
        .collect()
}

fn said(harness: &Arc<Mutex<Harness>>, text: &str) -> usize {
    harness
        .lock()
        .sent
        .iter()
        .filter(|sent| {
            sent["text"]
                .as_str()
                .is_some_and(|said| said.contains(text))
        })
        .count()
}

fn asked(harness: &Arc<Mutex<Harness>>) -> usize {
    harness
        .lock()
        .calls
        .iter()
        .filter(|(name, args)| name == "read_agent" && args["check_input"] == true)
        .count()
}

/// The dialog closed in the terminal, its agent idle again.
fn closed(harness: &Arc<Mutex<Harness>>) {
    let mut h = harness.lock();
    h.dialog = None;
    h.agents[0]["state"] = json!("idle");
}

fn ticks(router: &mut Router, count: usize) {
    for _ in 0..count {
        router.tick().unwrap();
    }
}

fn cancel(harness: &Arc<Mutex<Harness>>, sequence: i64, destination: &Destination, message: i64) {
    let mut press = rich_update(sequence, destination.clone());
    press.message_id = None;
    press.callback = Some(crate::Callback {
        id: format!("callback-{sequence}"),
        data: crate::CANCEL_WAITING.into(),
        message_id: format!("owner-message-{message}"),
    });
    harness.lock().rich_updates.push(press);
}

const PROVIDERS: [&str; 4] = ["claude", "codex", "omp", "opencode"];

/// The card's answer closes the dialog, and a message comes before the chat
/// looks again: the command that waited still goes first.
#[test]
fn a_message_after_the_cards_answer_waits_behind_the_held_command() {
    for provider in PROVIDERS {
        let (_directory, harness, mut router, destination) = held_command(provider, false, true);
        click(&harness, 2, destination.clone(), &button(&harness, "1"));
        say(&harness, 3, &destination, "sent after it");
        router.tick().unwrap();
        ticks(&mut router, 4);
        assert_eq!(
            texts(&harness),
            ["/compact", "/compact", "sent after it"],
            "{provider}"
        );
        assert!(router.held_prompts.is_empty() && router.state.held_inputs.is_empty());
    }
}

/// The dialog closes whenever it does: what was sent after the command never
/// goes before it.
#[test]
fn a_message_never_passes_the_held_command_as_the_dialog_closes() {
    for provider in PROVIDERS {
        let (_directory, harness, mut router, destination) = held_command(provider, false, true);
        say(&harness, 2, &destination, "sent after it");
        router.tick().unwrap();
        harness.lock().closes_once_asked = true;
        ticks(&mut router, 3);
        assert_eq!(texts(&harness), ["/compact"], "{provider}: still open");
        closed(&harness);
        ticks(&mut router, 4);
        assert_eq!(
            texts(&harness),
            ["/compact", "/compact", "sent after it"],
            "{provider}"
        );
    }
}

#[test]
fn a_queued_prompt_keeps_the_order_too() {
    let (_directory, harness, mut router, destination) = held_command("omp", false, true);
    click(&harness, 2, destination.clone(), &button(&harness, "1"));
    say(&harness, 3, &destination, "/q for the next turn");
    ticks(&mut router, 5);
    assert_eq!(
        texts(&harness),
        ["/compact", "/compact", "/queue for the next turn"]
    );
}

/// omp types `/queue`, so a card of its terminal holds it, alone or not: it
/// waits, never refused, and goes by its full name.
#[test]
fn a_queued_prompt_waits_behind_a_card_with_nothing_held_before_it() {
    for unread in [false, true] {
        let (_directory, harness, mut router, destination) = held_command("omp", false, true);
        cancel(&harness, 2, &destination, 1);
        router.tick().unwrap();
        if unread {
            harness.lock().unread_terminals = vec!["live-a".into()];
        }
        say(&harness, 3, &destination, "/q for the next turn");
        ticks(&mut router, 3);
        assert_eq!(texts(&harness), ["/compact"], "{unread}");
        assert_eq!(said(&harness, "Resolve the current native question"), 0);
        assert_eq!(router.held_prompts.len(), 1);
        harness.lock().unread_terminals.clear();
        closed(&harness);
        ticks(&mut router, 3);
        assert_eq!(
            texts(&harness),
            ["/compact", "/queue for the next turn"],
            "{unread}"
        );
    }
}

/// One the terminal refused is tried again by its full name too.
#[test]
fn a_held_alias_is_sent_by_its_full_name() {
    let (_directory, harness, mut router) = fixture("idle");
    harness.lock().agents[0]["provider"] = json!("omp");
    harness.lock().holds_behind_questions = true;
    router.tick().unwrap();
    harness.lock().dialog_on_input = Some(screen_dialog(&"e".repeat(32)));
    say(
        &harness,
        1,
        &destination_of(&router),
        "/q for the next turn",
    );
    ticks(&mut router, 2);
    closed(&harness);
    ticks(&mut router, 3);
    assert_eq!(texts(&harness), ["/queue for the next turn"; 2]);
}

/// A reading that fails is one that tells nothing: what waits is said, can be
/// dropped, and goes once the dialog is seen closed.
#[test]
fn a_reading_that_fails_says_what_waits_and_lets_it_be_dropped() {
    for provider in PROVIDERS {
        let (_directory, harness, mut router, destination) = held_command(provider, true, false);
        router.unread_wait = std::time::Duration::ZERO;
        harness.lock().fail_dialog_reads = true;
        say(&harness, 2, &destination, "sent after it");
        for _ in 0..4 {
            let _ = router.tick();
        }
        assert_eq!(said(&harness, UNREAD), 1, "{provider}");
        assert_eq!(texts(&harness), ["/compact"], "{provider}");
        harness.lock().fail_dialog_reads = false;
        closed(&harness);
        ticks(&mut router, 4);
        assert_eq!(
            texts(&harness),
            ["/compact", "/compact", "sent after it"],
            "{provider}"
        );
    }
    let (_directory, harness, mut router, destination) = held_command("omp", true, false);
    harness.lock().fail_dialog_reads = true;
    say(&harness, 2, &destination, "/stop");
    let _ = router.tick();
    assert_eq!(harness.lock().lifecycle, ["terminated"]);
}

/// What the chat says of a dialog that cannot be checked.
const UNREAD: &str = "It could not be checked just now.";

/// `/stop` never ends an agent known to ask, so the notice promises no end.
#[test]
fn an_unread_terminal_of_an_asking_agent_promises_no_end() {
    for (provider, state, asks, ends) in [
        ("claude", "idle", false, 1),
        ("codex", "idle", true, 0),
        ("codex", "approval", false, 0),
    ] {
        let case = format!("{provider} {state} {asks}");
        let (_directory, harness, mut router, _destination) = held_command(provider, true, false);
        {
            let mut h = harness.lock();
            h.unread_terminals = vec!["live-a".into()];
            h.agents[0]["state"] = json!(state);
            h.agents[0]["question_pending"] = json!(asks);
        }
        router.unread_wait = std::time::Duration::ZERO;
        ticks(&mut router, 3);
        assert_eq!(said(&harness, UNREAD), 1, "{case}");
        assert_eq!(said(&harness, "/stop drops what waits"), 1, "{case}");
        assert_eq!(said(&harness, "ends the agent"), ends, "{case}");
    }
}

/// In Telegram and the app a stop that is refused drops nothing, but where the
/// chat said it would: a dialog that could not be checked for a while.
#[test]
fn a_refused_stop_keeps_what_waits_unless_the_notice_promised_otherwise() {
    for provider in PROVIDERS {
        for refused in ["card", "worker", "promised", "promised, read again"] {
            let case = format!("{provider} {refused}");
            let (_directory, harness, mut router, destination) =
                held_command(provider, true, false);
            say(&harness, 2, &destination, "sent after it");
            router.tick().unwrap();
            if refused != "card" {
                let mut h = harness.lock();
                h.unread_terminals = vec!["live-a".into()];
                h.reject_close = true;
            }
            let promised = refused.starts_with("promised");
            if promised {
                router.unread_wait = std::time::Duration::ZERO;
                ticks(&mut router, 2);
                assert_eq!(said(&harness, UNREAD), 1, "{case}");
            }
            if refused == "promised, read again" {
                harness.lock().unread_terminals.clear();
                ticks(&mut router, 2);
            }
            say(&harness, 3, &destination, "/stop");
            // An open card refuses the stop as an error of its update.
            let _ = router.tick();
            assert!(harness.lock().lifecycle.is_empty(), "{case}");
            let dropped = "The 2 messages that waited for the agent were dropped.";
            assert_eq!(said(&harness, dropped), usize::from(promised), "{case}");
            harness.lock().unread_terminals.clear();
            closed(&harness);
            ticks(&mut router, 4);
            let sent = texts(&harness);
            if promised {
                assert_eq!(sent, ["/compact"], "{case}");
            } else {
                assert_eq!(sent, ["/compact", "/compact", "sent after it"], "{case}");
            }
        }
    }
}

fn destination_of(router: &Router) -> Destination {
    router.state.topics[0].destination.clone().unwrap()
}

/// The card's own reading says when: its worker is asked nothing more while
/// the dialog is open or its terminal cannot be read, and the command goes
/// once after.
#[test]
fn a_held_command_is_tried_once_the_terminal_shows_its_dialog_gone() {
    for provider in PROVIDERS {
        for unread in [false, true] {
            let (_directory, harness, mut router, destination) =
                held_command(provider, false, true);
            if unread {
                harness.lock().unread_terminals = vec!["live-a".into()];
            }
            let before = asked(&harness);
            let cleared = harness.lock().cleared_keyboards.len();
            say(&harness, 2, &destination, "and after it");
            ticks(&mut router, 4);
            assert_eq!(asked(&harness), before, "{provider} {unread}");
            assert_eq!(texts(&harness), ["/compact"], "{provider} {unread}");
            assert_eq!(cards(&harness).len(), 1);
            assert_eq!(harness.lock().cleared_keyboards.len(), cleared);
            harness.lock().unread_terminals.clear();
            closed(&harness);
            ticks(&mut router, 4);
            assert_eq!(
                texts(&harness),
                ["/compact", "/compact", "and after it"],
                "{provider} {unread}"
            );
            assert!(!router.state.topics[0].question_pending);
        }
    }
}

/// A card alone holds nothing omp and OpenCode take natively, whether the
/// terminal can be read or not: a message, a photo, a voice note.
#[test]
fn a_native_message_passes_a_card_with_nothing_held_before_it() {
    for provider in ["omp", "opencode"] {
        for unread in [false, true] {
            let (_directory, harness, mut router, destination) =
                held_command(provider, false, true);
            if unread {
                harness.lock().unread_terminals = vec!["live-a".into()];
            }
            cancel(&harness, 2, &destination, 1);
            router.tick().unwrap();
            assert!(router.held_prompts.is_empty());
            {
                let mut h = harness.lock();
                h.native_images.insert("live-a".into());
                h.photos.insert("photo".into(), image_bytes());
                h.voices.insert(
                    "private-voice-file".into(),
                    STANDARD
                        .decode("UklGRiYAAABXQVZFZm10IBAAAAABAAEAwF0AAIC7AAACABAAZGF0YQIAAAAAAA==")
                        .unwrap(),
                );
            }
            router.transcriber = Some(Arc::new(FakeTranscriber {
                harness: harness.clone(),
                text: "spoken prompt".into(),
            }));
            say(&harness, 3, &destination, "past the selector");
            let mut photo = rich_update(4, destination.clone());
            photo.text = Some("look".into());
            photo.photo = Some(vendetta_media::RemotePhoto {
                id: "photo".into(),
                unique_id: "private-photo".into(),
                size: None,
            });
            harness.lock().rich_updates.push(photo);
            ticks(&mut router, 2);
            queue_voice(&router, &harness, 5);
            ticks(&mut router, 2);
            settle_voice(&mut router).unwrap();
            ticks(&mut router, 2);
            let sent = texts(&harness);
            assert_eq!(sent[..2], ["/compact", "past the selector"], "{sent:?}");
            assert!(
                sent.len() == 3 && sent[2].contains("spoken prompt"),
                "{provider} {unread}: {sent:?}"
            );
            assert_eq!(
                mutations_named(&harness, "send_image"),
                1,
                "{provider} {unread}"
            );
            assert!(router.state.topics[0].question_pending, "its card stays");
            assert_eq!(cards(&harness).len(), 1);
        }
    }
}

fn mutations_named(harness: &Arc<Mutex<Harness>>, name: &str) -> usize {
    harness
        .lock()
        .calls
        .iter()
        .filter(|(called, _)| called == name)
        .count()
}

/// Nothing told the chat the dialog closed: it looks while something waits.
#[test]
fn a_command_whose_dialog_closed_unseen_still_goes_once() {
    let (_directory, harness, mut router) = fixture("input");
    {
        let mut h = harness.lock();
        h.question_cards = true;
        h.holds_behind_questions = true;
        h.agents[0]["provider"] = json!("claude");
        h.dialog = Some(mods_dialog(&"d".repeat(32)));
    }
    router.set_inbox(Arc::new(crate::inbox::Inbox::default()));
    ticks(&mut router, 3);
    let destination = destination_of(&router);
    say(&harness, 1, &destination, "sent first");
    router.tick().unwrap();
    say(&harness, 2, &destination, "/compact");
    router.tick().unwrap();
    cancel(&harness, 3, &destination, 1);
    ticks(&mut router, 2);
    assert!(texts(&harness).is_empty());
    harness.lock().dialog = None;
    ticks(&mut router, 5);
    assert_eq!(texts(&harness), ["/compact"]);
}

/// "Leave it" with a command waiting: it waits on, and the next message,
/// behind it, brings the buttons back.
#[test]
fn a_dialog_left_open_keeps_the_command_and_the_next_message_brings_its_card_back() {
    for provider in PROVIDERS {
        let (_directory, harness, mut router, destination) = held_command(provider, false, true);
        click(&harness, 2, destination.clone(), &button(&harness, "4"));
        ticks(&mut router, 3);
        assert_eq!(said(&harness, "Left it open in "), 1);
        assert_eq!(cards(&harness).len(), 1, "no card while left");
        assert_eq!(texts(&harness), ["/compact"]);
        say(&harness, 3, &destination, "the next one");
        ticks(&mut router, 2);
        assert_eq!(cards(&harness).len(), 2, "{provider}: its buttons back");
        assert_eq!(texts(&harness), ["/compact"]);
        closed(&harness);
        ticks(&mut router, 4);
        assert_eq!(
            texts(&harness),
            ["/compact", "/compact", "the next one"],
            "{provider}"
        );
    }
}

/// Claude's own question on a model switch, which its Mod cannot see.
#[test]
fn a_message_waits_behind_claudes_model_question_while_its_terminal_cannot_be_read() {
    let (_directory, harness, mut router) = platform_fixture("idle", false);
    {
        let mut h = harness.lock();
        h.question_cards = true;
        h.holds_behind_questions = true;
        h.agents[0]["provider"] = json!("claude");
    }
    router.tick().unwrap();
    harness.lock().dialog_on_input = Some(json!({"id": "e".repeat(32), "header": "/model",
        "question": "Switch model?", "asks": true,
        "options": [{"label": "Yes, switch to Haiku 5.5"}, {"label": "No, go back"},
                    {"label": "Cancel (Esc)"}, {"label": "Leave it"}],
        "answer": {"kind": "screen", "picks": 2}}));
    let destination = router.state.topics[0].destination.clone().unwrap();
    say(&harness, 1, &destination, "sent while it asks");
    router.tick().unwrap();
    let shown = cards(&harness).len();
    let cleared = harness.lock().cleared_keyboards.len();
    assert_eq!(shown, 1, "its card");
    harness.lock().unread_terminals = vec!["live-a".into()];
    ticks(&mut router, 3);
    assert!(router.state.topics[0].question_pending, "the card stays");
    assert_eq!(cards(&harness).len(), shown);
    assert_eq!(harness.lock().cleared_keyboards.len(), cleared);
    assert_eq!(texts(&harness), ["sent while it asks"], "the refused one");
    harness.lock().unread_terminals.clear();
    closed(&harness);
    ticks(&mut router, 4);
    assert_eq!(
        texts(&harness),
        ["sent while it asks", "sent while it asks"]
    );
}

/// A terminal that stays unread is told once, with what waits, and the owner
/// can cancel what waits, or `/stop`, all the same.
#[test]
fn a_terminal_that_stays_unread_says_what_waits_and_lets_it_be_dropped() {
    // The app: Cancel on the message.
    let (_directory, harness, mut router, destination) = held_command("omp", false, true);
    harness.lock().unread_terminals = vec!["live-a".into()];
    say(&harness, 2, &destination, "sent after it");
    ticks(&mut router, 3);
    assert_eq!(said(&harness, UNREAD), 0, "not at once");
    router.unread_wait = std::time::Duration::ZERO;
    ticks(&mut router, 3);
    assert_eq!(said(&harness, UNREAD), 1);
    assert_eq!(
        said(
            &harness,
            "Your 2 messages wait in order until Vendetta sees the dialog in OMP's terminal closed."
        ),
        1
    );
    assert_eq!(said(&harness, "Cancel on a message drops it"), 1);
    // Checked again, still open, and not: said once for the card.
    for _ in 0..2 {
        harness.lock().unread_terminals.clear();
        ticks(&mut router, 2);
        harness.lock().unread_terminals = vec!["live-a".into()];
        ticks(&mut router, 2);
    }
    assert_eq!(said(&harness, UNREAD), 1);
    cancel(&harness, 3, &destination, 1);
    ticks(&mut router, 3);
    assert_eq!(texts(&harness), ["/compact", "sent after it"]);

    // Discord: an idle agent has no turn to stop, only what waits.
    let (_directory, harness, mut router, destination) = held_command("omp", false, false);
    assert_eq!(
        said(&harness, "Messages you send meanwhile wait behind it."),
        1
    );
    harness.lock().unread_terminals = vec!["live-a".into()];
    router.unread_wait = std::time::Duration::ZERO;
    ticks(&mut router, 2);
    assert_eq!(
        said(&harness, "/stop, once the agent is idle, drops what waits."),
        1
    );
    say(&harness, 2, &destination, "/stop");
    router.tick().unwrap();
    assert_eq!(
        said(
            &harness,
            "The message that waited for the agent was dropped."
        ),
        1
    );
    assert!(router.held_prompts.is_empty() && router.state.held_inputs.is_empty());
    say(&harness, 3, &destination, "goes natively");
    ticks(&mut router, 2);
    assert_eq!(texts(&harness), ["/compact", "goes natively"]);

    // Mid-turn it stops the turn, and says what still waits.
    let (_directory, harness, mut router, destination) = held_command("omp", false, false);
    harness.lock().agents[0]["state"] = json!("running");
    say(&harness, 2, &destination, "/stop");
    router.tick().unwrap();
    assert_eq!(said(&harness, "Interrupt sent."), 1);
    assert_eq!(
        said(&harness, "Your message still waits for its terminal"),
        1
    );
    assert_eq!(router.held_prompts.len(), 1);

    // Telegram: `/stop` ends the agent, a card or not, and says what it drops.
    let (_directory, harness, mut router, destination) = held_command("omp", true, false);
    harness.lock().unread_terminals = vec!["live-a".into()];
    say(&harness, 3, &destination, "sent after it");
    router.tick().unwrap();
    say(&harness, 4, &destination, "/stop");
    ticks(&mut router, 2);
    assert_eq!(harness.lock().lifecycle, ["terminated"]);
    assert_eq!(
        said(
            &harness,
            "The 2 messages that waited for the agent were dropped."
        ),
        1
    );
    assert_eq!(said(&harness, "binding changed"), 0);
    assert!(router.held_prompts.is_empty() && router.state.held_inputs.is_empty());
    assert_eq!(texts(&harness), ["/compact"]);
}
