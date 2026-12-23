//! Replies that quote the owner's or the bot's text, never questions answers or commands.

use super::*;

fn text_reply(
    router: &Router,
    harness: &Arc<Mutex<Harness>>,
    sequence: i64,
    text: &str,
    quoted: &str,
    owner: bool,
) {
    let mut update = rich_update(
        sequence,
        router.state.topics[0].destination.clone().unwrap(),
    );
    update.text = Some(text.into());
    update.reply_text = Some(super::super::super::ReplyText {
        text: quoted.into(),
        owner,
    });
    harness.lock().rich_updates.push(update);
}

#[test]
fn text_replies_quote_the_replied_to_text_whether_idle_or_mid_turn() {
    const ORIGINAL: &str = "Opening a chat isn't as snappy as I'd like it to be";
    for provider in ["omp", "codex", "claude"] {
        for state in ["idle", "running"] {
            for owner in [true, false] {
                let (directory, harness, mut router) = platform_fixture(state, true);
                harness.lock().agents[0]["provider"] = json!(provider);
                router.tick().unwrap();
                text_reply(&router, &harness, 1, "Did you see this?", ORIGINAL, owner);
                router.tick().unwrap();
                let author = if owner { "the user" } else { "the agent" };
                assert_eq!(
                    mutations(&harness),
                    [(
                        "send_message".to_owned(),
                        json!({"id": "live-a", "text": format!(
                            "Replied-to message from {author} (quoted context):\n\"{ORIGINAL}\"\n\nCurrent message:\nDid you see this?"
                        )})
                    )],
                    "{provider} {state}"
                );
                assert_eq!(harness.lock().acknowledgments[0].2, InputOutcome::Accepted);
                // The quote is prompt text only: never persisted or echoed.
                let checkpoint = fs::read_to_string(directory.path().join("state.json")).unwrap();
                assert!(!checkpoint.contains("snappy") && !checkpoint.contains("see this"));
                assert!(
                    sent_texts(&harness)
                        .iter()
                        .all(|text| !text.contains("snappy"))
                );
            }
        }
    }
}

#[test]
fn what_a_prompt_quotes_stays_on_its_line() {
    let (_directory, harness, mut router) = platform_fixture("idle", true);
    router.tick().unwrap();
    let quoted = "a\n\u{2028}\u{2029}b";
    text_reply(&router, &harness, 1, "Why?", quoted, false);
    router.tick().unwrap();
    let text = mutations(&harness)[0].1["text"]
        .as_str()
        .unwrap()
        .to_owned();
    let lines: Vec<&str> = text.split(crate::app_wire::LINE_BREAKS).collect();
    assert_eq!(lines.len(), 5, "{text:?}");
    assert_eq!(
        serde_json::from_str::<String>(lines[1]).unwrap(),
        quoted,
        "{text:?}"
    );
}

#[test]
fn a_voice_note_replying_to_text_carries_the_quote_and_its_transcript() {
    let (directory, harness, mut router) = voice_fixture("running", "spoken follow-up");
    queue_voice(&router, &harness, 1);
    harness.lock().rich_updates[0].reply_text = Some(super::super::super::ReplyText {
        text: "Earlier agent answer".into(),
        owner: false,
    });
    router.tick().unwrap();
    router.tick().unwrap();
    settle_voice(&mut router).unwrap();
    let sent = mutations(&harness);
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].1["text"],
        "Replied-to message from the agent (quoted context):\n\"Earlier agent answer\"\n\nCurrent message:\nspoken follow-up"
    );
    let checkpoint = fs::read_to_string(directory.path().join("state.json")).unwrap();
    assert!(!checkpoint.contains("Earlier agent answer"));
    assert!(
        sent_texts(&harness)
            .iter()
            .all(|text| !text.contains("Earlier agent answer"))
    );
}

#[test]
fn long_quotes_are_cut_at_a_boundary_and_the_combined_prompt_stays_bounded() {
    let lines = (0..300)
        .map(|number| format!("line {number} of the answer"))
        .collect::<Vec<_>>()
        .join("\n");
    let words = "word ".repeat(1000);
    let solid = "x".repeat(5000);
    let wide = "é".repeat(5000);
    for long in [&lines, &words, &solid, &wide] {
        let quote = quote_excerpt(long);
        assert_eq!(quote.chars().last(), Some('…'));
        assert!(quote.chars().count() <= MAX_QUOTE_CHARS);
        assert!(quote.chars().count() > MAX_QUOTE_CHARS - 200);
        assert!(long.starts_with(quote.trim_end_matches('…')));
    }
    assert!(quote_excerpt(&lines).ends_with("of the answer…"));
    assert!(quote_excerpt(&words).ends_with("word…"));
    assert_eq!(quote_excerpt(&"x".repeat(2000)), "x".repeat(2000));
    assert_eq!(quote_excerpt(" a\u{7f}b\0\r\n\tc \u{85}"), "ab\n\tc");

    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    text_reply(&router, &harness, 1, "Current", &lines, false);
    router.tick().unwrap();
    let sent = mutations(&harness);
    assert_eq!(sent.len(), 1);
    let prompt = sent[0].1["text"].as_str().unwrap();
    let (quote, current) = prompt
        .strip_prefix("Replied-to message from the agent (quoted context):\n")
        .unwrap()
        .split_once("\n\nCurrent message:\n")
        .unwrap();
    assert_eq!(current, "Current");
    assert_eq!(
        serde_json::from_str::<String>(quote).unwrap(),
        quote_excerpt(&lines)
    );

    // A reply whose quote would overflow the prompt is refused, never sent bare.
    let (directory, harness, mut router) = platform_fixture("running", true);
    router.tick().unwrap();
    text_reply(
        &router,
        &harness,
        1,
        &"y".repeat(65000),
        &"z".repeat(1000),
        true,
    );
    router.tick().unwrap();
    assert!(mutations(&harness).is_empty());
    assert_eq!(harness.lock().acknowledgments[0].2, InputOutcome::Rejected);
    assert!(
        sent_texts(&harness)
            .iter()
            .any(|text| text.contains("reply context exceed 65536"))
    );
    let checkpoint = fs::read_to_string(directory.path().join("state.json")).unwrap();
    assert!(!checkpoint.contains("zzz"));
    assert!(router.state.topics[0].pending.is_none());

    let (_directory, harness, mut router) = fixture("idle");
    router.tick().unwrap();
    text_reply(&router, &harness, 1, "Current", " \u{7f} ", false);
    router.tick().unwrap();
    assert!(mutations(&harness).is_empty());
    assert!(
        sent_texts(&harness)
            .iter()
            .any(|text| text.contains("no text to quote"))
    );
}

#[test]
fn text_replies_are_never_question_answers_or_commands() {
    // A reply to ordinary text during a question neither answers nor prompts:
    // it waits for the question, as any message does.
    let (_directory, harness, mut router) = platform_fixture("idle", true);
    pending_question(&harness);
    router.tick().unwrap();
    text_reply(
        &router,
        &harness,
        1,
        "Choice A sentinel",
        "Earlier text",
        false,
    );
    router.tick().unwrap();
    assert!(mutations(&harness).is_empty());
    assert!(harness.lock().calls.iter().all(|(name, _)| {
        !matches!(name.as_str(), "answer_agent_question" | "answer_question")
    }));
    assert!(router.held_prompts.contains_key("conversation-a"));
    // Slash commands, local or the provider's, are refused with reply context.
    for command in ["/status", "/native args", "/stop"] {
        let (_directory, harness, mut router) = fixture("running");
        router.tick().unwrap();
        text_reply(&router, &harness, 1, command, "Earlier text", true);
        router.tick().unwrap();
        assert!(mutations(&harness).is_empty(), "{command}");
        assert!(
            sent_texts(&harness).iter().any(|text| {
                text.contains("Send slash commands separately from media and replies")
            }),
            "{command}"
        );
    }
}
