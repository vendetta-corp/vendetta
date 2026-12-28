//! Codex transcripts as the worker reads them: completed replies and their
//! references, progress, and history.

use super::support::*;
use serde_json::{Value, json};
use std::{fs, io::Write, path::Path};
use vendetta_harness::MAX_SCAN_BYTES;
use vendetta_harness::wire::{HistoryContent, HistoryEntry, ToolCall};
use vendetta_protocol::{FinalReference, MAX_MESSAGE_ID_BYTES, ProgressContent};

// The bounds the served reader keeps, as these tests reach them.
const MAX_TEXT_BYTES: usize = 256 * 1024;

both! {
    fn codex_final_references_preserve_whole_markdown_and_skip_private_sources() {
    let dir = tempdir();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    write!(file, "{}", codex_header("refs", dir.path())).unwrap();
    let private = "![private](local://../private.png)";
    write!(
        file,
        "{}",
        codex_message(
            Some("history"),
            "final_answer",
            json!([{"type":"output_text","text":private}])
        )
    )
    .unwrap();
    let base = read("codex", "refs", "conversation", Some(file.path()), None).unwrap();
    assert!(base.messages.is_empty());
    write!(
        file,
        "{}",
        codex_message(
            Some("commentary"),
            "commentary",
            json!([{"type":"output_text","text":private}])
        )
    )
    .unwrap();
    writeln!(
        file,
        "{}",
        json!({"type":"response_item","payload":{
            "type":"function_call_output","output":private}})
    )
    .unwrap();
    writeln!(
        file,
        "{}",
        json!({"type":"response_item","payload":{
            "type":"message","role":"user","phase":"final_answer",
            "content":[{"type":"output_text","text":private}]}})
    )
    .unwrap();
    let text = format!(
        "```markdown\n{}\n![example](/private/image.png)\n```\n\
            [real](local://later.png) ![remote](https://example.com/image.png) /tmp/plain.png",
        "x".repeat(MAX_TEXT_BYTES)
    );
    write!(
        file,
        "{}",
        codex_message(
            Some("final"),
            "final_answer",
            json!([{"type":"reasoning","text":private},{"type":"output_text","text":text}])
        )
    )
    .unwrap();
    let first = read(
        "codex",
        "refs",
        "conversation",
        Some(file.path()),
        Some(&base.cursor),
    )
    .unwrap();
    assert!(first.messages[0].image_refs.is_empty());
    let second = read(
        "codex",
        "refs",
        "conversation",
        Some(file.path()),
        Some(&first.cursor),
    )
    .unwrap();
    assert_eq!(
        format!("{}{}", first.messages[0].text, second.messages[0].text),
        text
    );
    assert_eq!(second.messages[0].image_refs, ["local://later.png"]);
    assert!(second.messages[0].images.is_empty());
    let end = read(
        "codex",
        "refs",
        "conversation",
        Some(file.path()),
        Some(&second.cursor),
    )
    .unwrap();
    assert!(end.messages.is_empty());
}

    fn codex_reads_a_launched_chat_from_its_process_start() {
    let dir = tempdir();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    write!(file, "{}", codex_header("start", dir.path())).unwrap();
    let prompt = |file: &mut tempfile::NamedTempFile, at: &str, text: &str| {
        // Codex logs its instructions and each prompt as user messages, and
        // the prompt once more as its `user_message` event.
        writeln!(file, "{}", json!({"timestamp":at,"type":"response_item","payload":{
            "type":"message","role":"user",
            "content":[{"type":"input_text","text":"<environment_context>x</environment_context>"}]}}))
        .unwrap();
        writeln!(file, "{}", json!({"timestamp":at,"type":"event_msg","payload":{
            "type":"user_message","message":text}}))
        .unwrap();
    };
    // A turn before this process: resumed history.
    prompt(&mut file, "2026-11-28T10:00:00.000Z", "Earlier");
    write!(file, "{}", codex_message(Some("old"), "final_answer",
        json!([{"type":"output_text","text":"old reply"}]))).unwrap();
    let since = chrono::DateTime::parse_from_rfc3339("2026-11-28T10:05:00.000Z")
        .unwrap()
        .timestamp_millis();
    // Instructions logged at start, then the first prompt and its reply, all
    // written before the chat read anything.
    writeln!(file, "{}", json!({"timestamp":"2026-11-28T10:05:01.000Z","type":"response_item",
        "payload":{"type":"message","role":"user",
        "content":[{"type":"input_text","text":"<user_instructions>x</user_instructions>"}]}}))
    .unwrap();
    prompt(&mut file, "2026-11-28T10:05:02.000Z", "First");
    write!(file, "{}", codex_message(Some("first"), "final_answer",
        json!([{"type":"output_text","text":"first reply"}]))).unwrap();
    // From the transcript's end the first reply is behind.
    let end = read("codex", "start", "c", Some(file.path()), None).unwrap();
    let after = read("codex", "start", "c", Some(file.path()), Some(&end.cursor)).unwrap();
    assert!(after.messages.is_empty());
    // From the process's start it comes, once, and the older turn never.
    let cursor = read_since("start", "c", Some(file.path()), since);
    let got = read("codex", "start", "c", Some(file.path()), Some(&cursor)).unwrap();
    assert_eq!(
        got.messages.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(),
        ["first reply"]
    );
    let again = read("codex", "start", "c", Some(file.path()), Some(&got.cursor)).unwrap();
    assert!(again.messages.is_empty());
}

    fn codex_history_uses_the_prompt_event_once() {
    let dir = tempdir();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    write!(file, "{}", codex_header("hist", dir.path())).unwrap();
    writeln!(
            file,
            "{}",
            json!({"timestamp":"2026-10-13T17:31:26.830Z","type":"response_item","payload":{
            "type":"message","role":"user","content":[{"type":"input_text","text":"<environment_context>x</environment_context>\nFix it"}]}})
        )
        .unwrap();
    writeln!(
        file,
        "{}",
        json!({"timestamp":"2026-10-13T17:31:26.830Z","type":"event_msg","payload":{
            "type":"user_message","message":"Fix it"}})
    )
    .unwrap();
    write!(
        file,
        "{}",
        codex_message(
            Some("final"),
            "final_answer",
            json!([{"type":"output_text","text":"Fixed"}])
        )
    )
    .unwrap();
    // The next prompt as Codex 0.179 logs it.
    writeln!(file, "{}", json!({"timestamp":"2026-12-21T23:24:21.081Z","ordinal":8,"type":"event_msg","payload":{
        "type":"item_completed","thread_id":"hist","turn_id":"two","item":{"type":"UserMessage","id":"i",
        "client_id":"c","content":[{"type":"text","text":"Now test it","text_elements":[]}]},
        "started_at_ms":1,"completed_at_ms":1}}))
    .unwrap();
    let entries = history("codex", "hist", Some(file.path()), 10, false)
        .unwrap()
        .unwrap();
    let shown: Vec<_> = entries
        .iter()
        .map(|entry| (entry.owner, entry.text.as_str()))
        .collect();
    assert_eq!(
        shown,
        [(true, "Fix it"), (false, "Fixed"), (true, "Now test it")]
    );
}

    // 0.179's question that does not wait: said beside the turn, which goes on.
    fn codex_says_what_it_asks_without_waiting_once_and_its_turn_goes_on() {
    let dir = tempdir();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    write!(file, "{}", codex_header("ask", dir.path())).unwrap();
    writeln!(file, "{}", json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"t"}}))
        .unwrap();
    let base = read("codex", "ask", "c", Some(file.path()), None).unwrap();
    let text = "Which way?\n- Left\n- Right";
    for record in [
        json!({"type":"response_item","payload":{"type":"function_call","id":"f","call_id":"a1",
            "name":"request_user_input_async","arguments":"{}"}}),
        json!({"type":"event_msg","payload":{"type":"item_completed","turn_id":"t","item":{
            "type":"AgentMessage","id":"a1","content":[{"type":"Text","text":text}],
            "phase":"final_answer","delivery":"async",
            "questions":[{"title":"Which way?","options":["Left","Right"]}]}}}),
        json!({"type":"response_item","payload":{"type":"function_call_output","call_id":"a1",
            "output":"{\"accepted\":true}"}}),
        // Every other message is an event too, and a record of its own.
        json!({"type":"event_msg","payload":{"type":"item_completed","turn_id":"t","item":{
            "type":"AgentMessage","id":"m1","content":[{"type":"Text","text":"On it"}]}}}),
        json!({"type":"event_msg","payload":{"type":"item_completed","turn_id":"t","item":{
            "type":"UserMessage","id":"u1","content":[{"type":"text","text":
            "<send_user_message_question_reply>{\"questionItemId\":\"a1\",\"question\":\"Which way?\",\"answer\":\"Left\"}</send_user_message_question_reply>"}]}}}),
    ] {
        writeln!(file, "{record}").unwrap();
    }
    write!(file, "{}", codex_message(None, "commentary", json!([{"type":"output_text","text":"Going on"}])))
        .unwrap();
    let got = read("codex", "ask", "c", Some(file.path()), Some(&base.cursor)).unwrap();
    let said: Vec<_> = got.messages.iter().map(|m| (m.id.as_str(), m.text.as_str())).collect();
    assert_eq!(said, [("a1", text)]);
    let spoken = got.messages[0].final_reference.as_ref().unwrap();
    assert_eq!(read_final(spoken).unwrap(), text);
    let entries = history("codex", "ask", Some(file.path()), 10, false).unwrap().unwrap();
    let shown: Vec<_> = entries.iter().map(|entry| (entry.owner, entry.text.as_str())).collect();
    assert_eq!(shown, [(false, text), (true, "> Which way?\n\nLeft")]);
}

    fn progress_codex_uses_explicit_turns_and_never_reasoning_or_event_duplicates() {
    let dir = tempdir();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    write!(file, "{}", codex_header("codex-progress", dir.path())).unwrap();
    writeln!(
        file,
        "{}",
        json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"turn-one"}})
    )
    .unwrap();
    write!(
        file,
        "{}",
        codex_message(
            None,
            "commentary",
            json!([{"type":"output_text","text":"History"}])
        )
    )
    .unwrap();
    let base = read_progress(
        "codex",
        "codex-progress",
        "conversation",
        Some(file.path()),
        None,
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
            edits: false,
        },
    )
    .unwrap();
    assert_eq!(base.turn_id.as_deref(), Some("turn-one"));
    assert!(base.text.is_empty());
    writeln!(
        file,
        "{}",
        json!({"type":"event_msg","payload":{"type":"turn_started","turn_id":"turn-two"}})
    )
    .unwrap();
    writeln!(
        file,
        "{}",
        json!({"type":"event_msg","payload":{"type":"user_message","message":"PRIVATE_USER"}})
    )
    .unwrap();
    writeln!(
        file,
        "{}",
        json!({"type":"turn_context","payload":{"turn_id":"turn-two"}})
    )
    .unwrap();
    for role in ["user", "tool", "developer"] {
        writeln!(file, "{}", json!({"type":"response_item","payload":{"type":"message","role":role,"phase":"commentary","content":[{"type":"output_text","text":"PRIVATE_ROLE"}]}})).unwrap();
    }
    writeln!(file, "{}", json!({"type":"event_msg","payload":{"type":"agent_message","phase":"commentary","message":"PRIVATE_DUPLICATE"}})).unwrap();
    writeln!(file, "{}", json!({"type":"response_item","payload":{"type":"function_call_output","output":"PRIVATE_RESULT"}})).unwrap();
    write!(
        file,
        "{}",
        codex_message(
            None,
            "analysis",
            json!([{"type":"output_text","text":"PRIVATE_ANALYSIS"}])
        )
    )
    .unwrap();
    write!(file, "{}", codex_message(None, "commentary", json!([
            {"type":"reasoning","text":"PRIVATE_REASONING"}, {"type":"output_text","text":"Codex update"}
        ]))).unwrap();
    let result = read_progress(
        "codex",
        "codex-progress",
        "conversation",
        Some(file.path()),
        Some(&base.cursor),
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
            edits: false,
        },
    )
    .unwrap();
    assert_eq!(result.turn_id.as_deref(), Some("turn-two"));
    assert_eq!(result.text, "\n\nCodex update");
    write!(
        file,
        "{}",
        codex_message(
            None,
            "final_answer",
            json!([{"type":"output_text","text":"FINAL"}])
        )
    )
    .unwrap();
    let finished = read_progress(
        "codex",
        "codex-progress",
        "conversation",
        Some(file.path()),
        Some(&result.cursor),
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
            edits: false,
        },
    )
    .unwrap();
    assert!(finished.text.is_empty());
}

    fn progress_codex_excludes_function_activity_arguments_and_output() {
    let dir = tempdir();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    write!(file, "{}", codex_header("tool-progress", dir.path())).unwrap();
    writeln!(
        file,
        "{}",
        json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"turn"}})
    )
    .unwrap();
    let base = read_progress(
        "codex",
        "tool-progress",
        "conversation",
        Some(file.path()),
        None,
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
            edits: false,
        },
    )
    .unwrap();
    for (kind, name) in [
        ("function_call", "exec_command"),
        ("custom_tool_call", "apply_patch"),
    ] {
        writeln!(file, "{}", json!({"type":"response_item","payload":{
                "type":kind,"name":name,"call_id":"call","arguments":"PRIVATE_ARGUMENT","input":"PRIVATE_INPUT",
            }})).unwrap();
        writeln!(
            file,
            "{}",
            json!({"type":"response_item","payload":{
                "type":format!("{kind}_output"),"call_id":"call","output":"PRIVATE_OUTPUT",
            }})
        )
        .unwrap();
    }
    writeln!(
        file,
        "{}",
        json!({"type":"response_item","payload":{
            "type":"function_call","name":"unsafe\nPRIVATE_NAME","arguments":"PRIVATE_ARGUMENT",
        }})
    )
    .unwrap();
    let tools = read_progress(
        "codex",
        "tool-progress",
        "conversation",
        Some(file.path()),
        Some(&base.cursor),
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
            edits: false,
        },
    )
    .unwrap();
    assert!(tools.text.is_empty());
    let unchanged = read_progress(
        "codex",
        "tool-progress",
        "conversation",
        Some(file.path()),
        Some(&tools.cursor),
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
            edits: false,
        },
    )
    .unwrap();
    assert!(unchanged.text.is_empty());
}

    fn final_reference_large_transcript_and_newer_partial_append() {
    let dir = tempdir();
    let provider = "codex";
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        let header = codex_header("large-final", dir.path());
        let padding = format!(
            "{}\n",
            json!({
                "type":"custom", "padding":"x".repeat(MAX_SCAN_BYTES as usize)
            })
        );
        write!(file, "{header}{padding}").unwrap();
        let base = read(
            provider,
            "large-final",
            "conversation",
            Some(file.path()),
            None,
        )
        .unwrap();
        let record = codex_message(
                Some("target"),
                "final_answer",
                json!([{"type":"output_text","text":"Exact full final"}]),
            );
        write!(file, "{record}").unwrap();
        let result = read(
            provider,
            "large-final",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
        )
        .unwrap();
        let reference = result.messages[0].final_reference.as_ref().unwrap();
        assert_eq!(read_final(reference).unwrap(), "Exact full final");
        write!(file, "{{\"type\":\"unfinished").unwrap();
        assert_eq!(read_final(reference).unwrap(), "Exact full final");


}

    fn final_reference_multipart_restart_and_exact_identity() {
    let dir = tempdir();
    let provider = "codex";
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        let header = codex_header("final-reference", dir.path());
        write!(file, "{header}").unwrap();
        let base = read(
            provider,
            "final-reference",
            "conversation",
            Some(file.path()),
            None,
        )
        .unwrap();
        let text = format!("{}\nEXACT END", "文".repeat(MAX_TEXT_BYTES / 3 + 1));
        let record = codex_message(
                Some("full-final"),
                "final_answer",
                json!([
                    {"type":"reasoning","text":"PRIVATE_REASONING"},
                    {"type":"output_text","text":text}
                ]),
            );
        write!(file, "{record}").unwrap();
        let first = read(
            provider,
            "final-reference",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
        )
        .unwrap();
        assert!(first.has_more);
        assert!(first.messages[0].final_reference.is_none());
        let last = read(
            provider,
            "final-reference",
            "conversation",
            Some(file.path()),
            Some(&first.cursor),
        )
        .unwrap();
        assert_eq!(
            first.messages[0].text.clone() + &last.messages[0].text,
            text
        );
        let reference = last.messages[0].final_reference.as_ref().unwrap();
        let persisted = serde_json::to_string(reference).unwrap();
        assert!(!persisted.contains("EXACT END"));
        assert!(!persisted.contains("PRIVATE_REASONING"));
        let restored: FinalReference = serde_json::from_str(&persisted).unwrap();
        assert_eq!(read_final(&restored).unwrap(), text);
        assert!(
            read(
                provider,
                "final-reference",
                "conversation",
                Some(file.path()),
                None
            )
            .unwrap()
            .messages
            .is_empty()
        );
        let mut wrong = restored.clone();
        wrong.session_id = "wrong-session".into();
        assert!(read_final(&wrong).is_err());
        wrong = restored.clone();
        wrong.conversation = "wrong-conversation".into();
        assert!(read_final(&wrong).is_err());
        fs::write(
            file.path(),
            format!("{header}{}", record.replace("EXACT END", "CHANGED END")),
        )
        .unwrap();
        assert!(read_final(&restored).is_err());
        fs::write(file.path(), format!("{header}{record}{record}")).unwrap();
        // Unchanged inode plus exact offset still identifies the delivered
        // record, even when a later record reuses its provider ID.
        assert_eq!(read_final(&restored).unwrap(), text);

}

    fn oversized_provider_ids_use_bounded_stable_fallbacks() {
    let dir = tempdir();
    let oversized_id = "x".repeat(MAX_MESSAGE_ID_BYTES + 1);
    let provider = "codex";
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        let (header, message) = (
                codex_header("ids", dir.path()),
                codex_message(
                    Some(&oversized_id),
                    "final_answer",
                    json!([{"type":"output_text","text":"visible"}]),
                ),
            );
        write!(file, "{header}").unwrap();
        let baseline = read(provider, "ids", "conversation", Some(file.path()), None).unwrap();
        write!(file, "{message}").unwrap();
        let delta = read(
            provider,
            "ids",
            "conversation",
            Some(file.path()),
            Some(&baseline.cursor),
        )
        .unwrap();
        assert_eq!(delta.messages[0].text, "visible");
        assert!(delta.messages[0].id.len() <= MAX_MESSAGE_ID_BYTES);
        let replay = read(
            provider,
            "ids",
            "conversation",
            Some(file.path()),
            Some(&baseline.cursor),
        )
        .unwrap();
        assert_eq!(delta.messages, replay.messages);

}

    fn progress_content_selection_preserves_order_and_excludes_private_payloads() {
    let provider = "codex";
        for commentary in [false, true] {
            for reasoning in [false, true] {
                let dir = tempdir();
                let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
                write!(file, "{}", codex_header("selection", dir.path())).unwrap();
                    writeln!(
                        file,
                        "{}",
                        json!({"type":"event_msg","payload":{
                            "type":"task_started","turn_id":"turn"
                        }})
                    )
                    .unwrap();
                    write!(
                        file,
                        "{}",
                        codex_message(
                            None,
                            "commentary",
                            json!([
                                {"type":"output_text","text":"Before"}
                            ])
                        )
                    )
                    .unwrap();
                    for record in [
                        json!({"type":"event_msg","payload":{"type":"agent_reasoning","text":"Consider"}}),
                        json!({"type":"response_item","payload":{"type":"reasoning",
                                "summary":[{"type":"summary_text","text":"Consider"},{"type":"text","text":"PRIVATE_OTHER"}],
                                "encrypted_content":"PRIVATE_ENCRYPTED","signature":"PRIVATE_SIGNATURE",
                                "content":[{"type":"reasoning_text","text":"PRIVATE_RAW"}]}}),
                        json!({"type":"response_item","payload":{"type":"reasoning",
                                "summary":[],"encrypted_content":"PRIVATE_ENCRYPTED_ONLY"}}),
                        json!({"type":"event_msg","payload":{"type":"agent_message","phase":"commentary","message":"After"}}),
                        json!({"type":"response_item","payload":{"type":"function_call","arguments":"PRIVATE_ARGS"}}),
                        json!({"type":"response_item","payload":{"type":"function_call_output","output":"PRIVATE_OUTPUT"}}),
                        json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"output_text","text":"PRIVATE_USER"}]}}),
                    ] {
                        writeln!(file, "{record}").unwrap();
                    }
                    write!(
                        file,
                        "{}",
                        codex_message(
                            None,
                            "commentary",
                            json!([
                                {"type":"output_text","text":"After"}
                            ])
                        )
                    )
                    .unwrap();
                let result = read_progress(
                    provider,
                    "selection",
                    "conversation",
                    Some(file.path()),
                    None,
                    true,
                    ProgressContent {
                        commentary,
                        reasoning,
                        tool_calls: false,
                        separate_responses: false,
                        edits: false,
                    },
                )
                .unwrap();
                let expected = match (commentary, reasoning) {
                    (true, true) => "\n\nBefore\n\n> Consider\n\nAfter",
                    (true, false) => "\n\nBefore\n\nAfter",
                    (false, true) => "\n\n> Consider",
                    (false, false) => "",
                };
                // Adjacent OMP text blocks retain their existing concatenation
                // when the intervening reasoning block is disabled.

                assert_eq!(
                    result.text, expected,
                    "{provider}: {commentary}/{reasoning}"
                );
                let enabled = read_progress(
                    provider,
                    "selection",
                    "conversation",
                    Some(file.path()),
                    Some(&result.cursor),
                    false,
                    ProgressContent::default(),
                )
                .unwrap();
                assert!(enabled.text.is_empty());
                assert_eq!(enabled.cursor, result.cursor);
                write!(
                        file,
                        "{}",
                        codex_message(
                            None,
                            "final_answer",
                            json!([
                                {"type":"output_text","text":"PRIVATE_FINAL"}
                            ])
                        )
                    )
                    .unwrap();
                    writeln!(file, "{}", json!({"type":"response_item","payload":{
                            "type":"reasoning","summary":[{"type":"summary_text","text":"PRIVATE_STRAY"}]
                        }})).unwrap();
                    let closed = read_progress(
                        provider,
                        "selection",
                        "conversation",
                        Some(file.path()),
                        Some(&enabled.cursor),
                        false,
                        ProgressContent::default(),
                    )
                    .unwrap();
                    assert!(closed.text.is_empty());
                    assert!(decode_progress_cursor(&closed.cursor).unwrap().closed);
            }
        }

}

    fn filters_non_final_and_private_content() {
    let dir = tempdir();
    let mut codex = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    write!(codex, "{}", codex_header("codex-filter", dir.path())).unwrap();
    let base = read(
        "codex",
        "codex-filter",
        "conversation",
        Some(codex.path()),
        None,
    )
    .unwrap();
    writeln!(codex, "{}", json!({"type":"event_msg","payload":{"type":"agent_message","message":"\tyes\n","phase":"final_answer"}})).unwrap();
    write!(
        codex,
        "\n{}\n",
        codex_message(
            Some("reasoning"),
            "commentary",
            json!([{"type":"output_text","text":"no"}])
        )
    )
    .unwrap();
    writeln!(codex, "{}", json!({"type":"response_item","payload":{"type":"message","role":"user","phase":"final_answer","content":[{"type":"output_text","text":"PRIVATE_USER"}]}})).unwrap();
    writeln!(codex, "{}", json!({"type":"response_item","payload":{"type":"function_call_output","output":"PRIVATE_TOOL"}})).unwrap();
    write!(
        codex,
        "{}",
        codex_message(
            Some("final"),
            "final_answer",
            json!([{"type":"reasoning","text":"no"},{"type":"output_text","text":"\tyes\n"}])
        )
    )
    .unwrap();
    let result = read(
        "codex",
        "codex-filter",
        "conversation",
        Some(codex.path()),
        Some(&base.cursor),
    )
    .unwrap();
    assert_eq!(result.messages.len(), 1);
    assert_eq!(result.messages[0].id, "final");
    assert_eq!(result.messages[0].text, "\tyes\n");
    assert!(result.messages[0].images.is_empty());
    assert!(result.messages[0].image_refs.is_empty());
}

    fn history_names_a_prompt_by_the_row_the_log_would_have_of_it() {
    use vendetta_harness::{testing::log_of, wire::{LogSaid, row_source}};
    let dir = tempdir();
    let mut codex = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    write!(codex, "{}", codex_header("codex-rows", dir.path())).unwrap();
    for text in ["Go on", "Go on", "Then stop"] {
        let said = json!({"type":"user_message","message":text});
        writeln!(codex, "{}", json!({"type":"event_msg","payload":said})).unwrap();
    }
    let log = log_of(&crate::Codex, "codex-rows", codex.path()).unwrap();
    let rows = log.records.iter().filter_map(|record| match &record.said {
        LogSaid::Prompt { text, .. } => {
            Some((text.clone(), row_source(&record.source, record.part)))
        }
        _ => None,
    });
    let rows: Vec<_> = rows.collect();
    let history = history("codex", "codex-rows", Some(codex.path()), 10, false).unwrap().unwrap();
    let named = history.into_iter().map(|entry| (entry.text, entry.source.unwrap()));
    assert_eq!((named.collect::<Vec<_>>(), rows.len()), (rows, 3));
}

    // A made-up chat with every form a rollout of Codex 0.180 says something in.
    fn the_log_has_each_thing_said_once_and_in_order() {
        use vendetta_harness::{testing::log_of, wire::{Asks, DecidedBy, LogSaid, Noted}};
        let dir = tempdir();
        let mut codex = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(codex, "{}", codex_header("codex-log", dir.path())).unwrap();
        let picture = "data:image/png;base64,cGljdHVyZQ==";
        let event = |payload: Value| json!({"type":"event_msg","payload":payload});
        let item = |payload: Value| json!({"type":"response_item","payload":payload});
        let user = |content: Value| item(json!({"type":"message","role":"user","content":content}));
        let input = |text: &str| json!({"type":"input_text","text":text});
        let prompt = |name: Option<&str>, content: Value| {
            let mut said = json!({"type":"UserMessage","id":"item","content":content});
            if let Some(name) = name {
                said["client_id"] = name.into();
            }
            event(json!({"type":"item_completed","item":said}))
        };
        let text = |text: &str| json!([{"type":"text","text":text,"text_elements":[]}]);
        let reply = |id: &str, text: &str| {
            let content = json!([{"type":"output_text","text":text}]);
            [
                event(json!({"type":"item_completed","item":{"type":"AgentMessage","id":id,"content":content}})),
                item(json!({"type":"message","id":id,"role":"assistant","phase":"final_answer","content":content})),
            ]
        };
        let call = |id: &str, name: &str, arguments: Value| {
            item(json!({"type":"function_call","call_id":id,"name":name,"arguments":arguments.to_string()}))
        };
        let output = |id: &str, output: Value| {
            item(json!({"type":"function_call_output","call_id":id,"output":output}))
        };
        let question = json!({"questions":[{"id":"way","header":"Way","question":"Which way?","options":[
            {"label":"Left","description":"by the river"},{"label":"Right","description":""}]}]});
        let refused = "exec_command failed: CreateProcess { message: \"Rejected(\\\"rejected by user\\\")\" }";
        let rejected_words = "Chunk ID: 1\nOutput:\nRejected(\"rejected by user\")";
        let mut records = vec![
            user(json!([input("<environment_context>\n</environment_context>")])),
            event(json!({"type":"task_started","turn_id":"one"})),
            user(json!([input("same")])),
            prompt(Some("first"), text("same")),
        ];
        records.extend(reply("msg-1", "Done"));
        records.extend([
            user(json!([input("same")])),
            prompt(Some("second"), text("same")),
            user(json!([input("same")])),
            prompt(None, text("same")),
            // Of a chat that goes on in the older form, as one resumed or forked does.
            user(json!([input("older")])),
            event(json!({"type":"user_message","client_id":"older-name","message":"older"})),
            // The owner's words, though they begin as context does.
            user(json!([input("<div>hi</div> does not render, fix it")])),
            prompt(Some("tag"), text("<div>hi</div> does not render, fix it")),
            user(json!([input("<div>hi</div> does not render, fix it")])),
            prompt(None, text("<div>hi</div> does not render, fix it")),
            user(json!([input("<3 thanks")])),
            prompt(Some("heart"), text("<3 thanks")),
            user(json!([input("<3 thanks")])),
            event(json!({"type":"user_message","message":"<3 thanks"})),
            // One given as it is, and one of the owner's computer, which its event names by a path.
            user(json!([input("look"), {"type":"input_image","image_url":picture},
                {"type":"input_image","image_url":picture}])),
            prompt(None, json!([{"type":"text","text":"look"}, {"type":"image","image_url":picture},
                {"type":"local_image","path":"/etc/hosts"}])),
            user(json!([{"type":"input_image","image_url":picture}])),
            event(json!({"type":"user_message","message":"","images":[picture],"local_images":[]})),
            // The record before is not its own: no picture is better than another's.
            event(json!({"type":"user_message","message":"lost","images":[],"local_images":["/a.png"]})),
            call("ask", "request_user_input", question),
            output("ask", json!("{\"answers\":{\"way\":{\"answers\":[\"Left\"]}}}")),
            call("unanswered", "request_user_input", json!({"questions":[]})),
            output("unanswered", json!("cancelled")),
            call("no", "exec_command", json!({"cmd":"touch made"})),
            output("no", json!([{"type":"input_text","text":refused}])),
            call("yes", "exec_command", json!({"cmd":"cat log"})),
            output("yes", json!(rejected_words)),
            user(json!([input("<user_shell_command>\n<command>\necho hi\n</command>\n<result>\nhi\n</result>\n</user_shell_command>")])),
            json!({"type":"compacted","payload":{"message":"what was said"}}),
            event(json!({"type":"context_compacted"})),
            event(json!({"type":"turn_aborted","reason":"interrupted"})),
        ]);
        records.extend(reply("msg-2", "After"));
        for record in &records {
            writeln!(codex, "{record}").unwrap();
        }
        let log = log_of(&crate::Codex, "codex-log", codex.path()).unwrap();
        let said = log.records.iter().map(|record| match &record.said {
            LogSaid::Prompt { text, images, command, name, .. } => format!(
                "{} {text} {}{}",
                if *command { "command" } else { "prompt" },
                images.len(),
                name.as_ref().map(|name| format!(" {name}")).unwrap_or_default(),
            ),
            LogSaid::Reply { text, .. } => format!("reply {} {text}", record.source),
            LogSaid::Call { asks: Some(Asks::Question), asked, .. } => {
                format!("question {} {}", record.source, asked.as_deref().unwrap_or("-"))
            }
            LogSaid::Call { .. } => format!("call {}", record.source),
            LogSaid::Result { call, failed, answer, decided } => format!(
                "end {call} {failed} {} {}",
                answer.as_deref().unwrap_or("-"),
                match decided {
                    Some(decided) => {
                        assert_eq!((decided.allowed, decided.by), (false, DecidedBy::Owner));
                        "declined"
                    }
                    None => "-",
                }
            ),
            LogSaid::Notice { what, .. } => match what {
                Noted::Woken => "woken".into(),
                Noted::Interrupted => "interrupted".into(),
                what => panic!("{what:?}"),
            },
            LogSaid::Thinking { .. } => "thinking".into(),
        });
        assert_eq!(said.collect::<Vec<_>>(), [
            "woken",
            "prompt same 0 first",
            "reply msg-1 Done",
            "prompt same 0 second",
            "prompt same 0",
            "prompt older 0 older-name",
            "prompt <div>hi</div> does not render, fix it 0 tag",
            "prompt <div>hi</div> does not render, fix it 0",
            "prompt <3 thanks 0 heart",
            "prompt <3 thanks 0",
            "prompt look 2",
            "prompt  1",
            "prompt lost 0",
            "question ask **Which way?**\n\n- Left: by the river\n- Right",
            "end ask false Left -",
            "question unanswered -",
            "end unanswered false - -",
            "call no",
            "end no true - declined",
            "call yes",
            "end yes false - -",
            "command !echo hi 0",
            "interrupted",
            "reply msg-2 After",
        ]);
        let sources: Vec<_> = log.records.iter()
            .filter(|record| !matches!(record.said, LogSaid::Result { .. }))
            .map(|record| (&record.source, record.part))
            .collect();
        let once: std::collections::HashSet<_> = sources.iter().collect();
        assert_eq!(once.len(), sources.len(), "{sources:?}");
    }

    fn the_pictures_of_a_prompt_are_found_however_long_the_record_before_it_is() {
        use vendetta_harness::{testing::log_of, wire::LogSaid};
        let dir = tempdir();
        for length in [60_000, 65_536, 700_000] {
            let mut codex = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
            write!(codex, "{}", codex_header("codex-picture", dir.path())).unwrap();
            let data = "QUJD".repeat(length / 4);
            let sent = json!([{"type":"input_image","image_url":format!("data:image/png;base64,{data}")}]);
            let message = json!({"type":"message","role":"user","content":sent});
            writeln!(codex, "{}", json!({"type":"response_item","payload":message})).unwrap();
            let said = json!({"type":"user_message","message":"look","local_images":["/a.png"]});
            writeln!(codex, "{}", json!({"type":"event_msg","payload":said})).unwrap();
            let log = log_of(&crate::Codex, "codex-picture", codex.path()).unwrap();
            let [record] = &log.records[..] else { panic!("{:?}", log.records.len()) };
            let LogSaid::Prompt { images, .. } = &record.said else { panic!() };
            assert!(images.len() == 1 && images[0].data == data, "{length}");
        }
    }

    fn the_files_of_a_conversation_are_its_rollout_and_its_sub_agents() {
        use vendetta_harness::wire::SessionRef;
        let dir = tempdir();
        let ids: Vec<String> = (0..6).map(|n| format!("01a2b9be-d18d-71a1-bf96-00000000000{n}")).collect();
        let write = |day: &str, id: &str, parent: Option<&str>| {
            let folder = dir.path().join("sessions").join(day);
            fs::create_dir_all(&folder).unwrap();
            let path = folder.join(format!("rollout-{}T03-40-01-{id}.jsonl", day.replace('/', "-")));
            let source = match parent {
                Some(parent) => json!({"subagent":{"thread_spawn":{"parent_thread_id":parent}}}),
                None => json!("cli"),
            };
            let header = json!({"type":"session_meta","payload":{"id":id,"cwd":dir.path(),"source":source}});
            fs::write(&path, format!("{header}\n")).unwrap();
            path
        };
        let own = write("2026/10/13", &ids[0], None);
        write("2026/10/13", &ids[1], Some(&ids[0]));
        write("2026/11/01", &ids[2], Some(&ids[1]));
        write("2026/11/01", &ids[3], None);
        write("2026/11/01", &ids[4], Some(&ids[3]));
        // Found also by one that comes later, in a day that was looked through before.
        let late = write("2026/11/01", "01a2b9be-d18d-71a1-bf96-000000000009", None);
        // Begun before it: no sub-agent of its.
        write("2026/09/30", &ids[5], Some(&ids[0]));
        let session = SessionRef { session_id: ids[0].clone(), hint: Some(own) };
        let found = harness().session_files(&session).unwrap().unwrap();
        let names: Vec<_> = found.files.iter().map(|file| file.name.as_str()).collect();
        let name = |day: &str, id: &str| {
            format!("sessions/{day}/rollout-{}T03-40-01-{id}.jsonl", day.replace('/', "-"))
        };
        let before = [
            name("2026/10/13", &ids[0]),
            name("2026/10/13", &ids[1]),
            name("2026/11/01", &ids[2]),
        ];
        assert_eq!(names, before);
        // Its folders are remembered only once they are older than their clock's tick.
        let day = late.parent().unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        fs::File::open(day).unwrap().set_modified(old).unwrap();
        assert_eq!(harness().session_files(&session).unwrap().unwrap().files.len(), 3);
        write("2026/11/01", "01a2b9be-d18d-71a1-bf96-000000000008", Some(&ids[2]));
        assert_eq!(harness().session_files(&session).unwrap().unwrap().files.len(), 4);
    }

    fn only_what_is_known_to_be_nobodys_words_leaves_a_chat_deleted() {
        use vendetta_harness::wire::SaidSince;
        let dir = tempdir();
        let event = |payload: Value| json!({"type":"event_msg","payload":payload});
        let item = |payload: Value| json!({"type":"response_item","payload":payload});
        let user = |text: &str| {
            item(json!({"type":"message","role":"user","content":[{"type":"input_text","text":text}]}))
        };
        let output = |output: Value| {
            item(json!({"type":"function_call_output","call_id":"c","output":output}))
        };
        let told = |record: Value| {
            let mut codex = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
            write!(codex, "{}", codex_header("codex-quiet", dir.path())).unwrap();
            let mut record = record;
            record["timestamp"] = "2026-10-13T17:31:26.830Z".into();
            writeln!(codex, "{record}").unwrap();
            let since = SaidSince {
                session_id: "codex-quiet".into(),
                path: codex.path().to_owned(),
                at_ms: 1,
            };
            harness().said_since(&since).ok()
        };
        for quiet in [
            event(json!({"type":"token_count"})),
            event(json!({"type":"task_complete"})),
            json!({"type":"compacted","payload":{}}),
            user("<environment_context>\n</environment_context>"),
            user("# AGENTS.md instructions for /project"),
            output(json!("Process exited with code 0")),
            output(json!([{"type":"input_text","text":"text"}])),
            item(json!({"type":"message","role":"assistant","phase":"final_answer","content":[]})),
        ] {
            assert_eq!(told(quiet.clone()), Some(false), "{quiet}");
        }
        for said in [
            event(json!({"type":"user_message","message":"Go on"})),
            output(json!("{\"answers\":{\"way\":{\"answers\":[\"Left\"]}}}")),
            user("<user_shell_command>\n<command>\nls\n</command>\n</user_shell_command>"),
        ] {
            assert_eq!(told(said.clone()), Some(true), "{said}");
        }
        for unknown in [
            user("Go on"),
            event(json!({"type":"something_new"})),
            item(json!({"type":"agent_message","content":[]})),
            output(json!("{\"answers\":{}}")),
        ] {
            assert_eq!(told(unknown.clone()), None, "{unknown}");
        }
    }

    fn history_carries_readable_thinking_only_when_asked() {
    let dir = tempdir();
    let shown = |entries: &[HistoryEntry]| {
        entries
            .iter()
            .map(|entry| (entry.response, entry.thinking, entry.text.clone()))
            .collect::<Vec<_>>()
    };

    let mut codex = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    write!(codex, "{}", codex_header("codex-thinking", dir.path())).unwrap();
    for record in [
        json!({"type":"event_msg","payload":{"type":"user_message","message":"Fix it"}}),
        json!({"type":"event_msg","payload":{"type":"agent_reasoning","text":"Consider"}}),
        json!({"type":"response_item","payload":{"type":"reasoning",
                "summary":[{"type":"summary_text","text":"Consider"},{"type":"text","text":"PRIVATE_OTHER"}],
                "encrypted_content":"PRIVATE_ENCRYPTED","signature":"PRIVATE_SIGNATURE",
                "content":[{"type":"reasoning_text","text":"PRIVATE_RAW"}]}}),
        json!({"type":"response_item","payload":{"type":"reasoning",
                "summary":[],"encrypted_content":"PRIVATE_ENCRYPTED_ONLY"}}),
    ] {
        writeln!(codex, "{record}").unwrap();
    }
    write!(
        codex,
        "{}",
        codex_message(
            Some("final"),
            "final_answer",
            json!([{"type":"output_text","text":"Fixed"}])
        )
    )
    .unwrap();
    let entries = history_of(
        "codex",
        "codex-thinking",
        Some(codex.path()),
        10,
        HistoryContent {
            responses: true,
            reasoning: true,
            hidden: false,
        },
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        shown(&entries),
        [
            (false, false, "Fix it".into()),
            (true, true, "Consider".into()),
            (false, false, "Fixed".into())
        ]
    );
}

    fn progress_lists_the_sub_agents_codex_spawned_while_they_work() {
    let dir = tempdir();
    let day = dir.path().join("sessions/2026/11/30");
    fs::create_dir_all(&day).unwrap();
    let parent = day.join("rollout-2026-11-30T10-00-00-019ecf73-6db6-7af2-814a-f177779a0aaa.jsonl");
    fs::write(&parent, codex_header("019ecf73-6db6-7af2-814a-f177779a0aaa", dir.path())).unwrap();
    let child_path = |id: &str| day.join(format!("rollout-2026-11-30T10-01-00-{id}.jsonl"));
    let spawn = |id: &str, parent: &str, nickname: &str| json!({"type":"session_meta","payload":{"id":id,
        "timestamp":"2026-11-30T08:01:00.000Z","cwd":"/tmp","source":{"subagent":{"thread_spawn":{
        "parent_thread_id":parent,"depth":1,"agent_nickname":nickname,"agent_role":"explorer"}}}}});
    let child = "019ecfab-a450-7d20-a1c6-bdf90664c001";
    let mut file = fs::File::create(child_path(child)).unwrap();
    for record in [
        spawn(child, "019ecf73-6db6-7af2-814a-f177779a0aaa", "Kuhn"),
        json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"t"}}),
        json!({"type":"turn_context","payload":{"turn_id":"t","model":"gpt-6-codex"}}),
        json!({"type":"event_msg","payload":{"type":"user_message","message":"Review the rounding\nin detail"}}),
        json!({"type":"response_item","payload":{"type":"function_call","call_id":"c1","name":"exec_command","arguments":"{\"cmd\":\"rg roundTotal\"}"}}),
    ] {
        writeln!(file, "{record}").unwrap();
    }
    // Another session's sub-agent, and an ordinary session, are not this one's.
    let other = "019ecfab-a450-7d20-a1c6-bdf90664c002";
    fs::write(child_path(other), format!("{}\n{}\n", spawn(other, "019e0000-0000-0000-0000-000000000000", "Erdos"),
        json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"t"}}))).unwrap();
    fs::write(day.join("rollout-2026-11-30T10-02-00-019ecfab-a450-7d20-a1c6-bdf90664c003.jsonl"),
        codex_header("019ecfab-a450-7d20-a1c6-bdf90664c003", dir.path())).unwrap();
    let progress = || read_progress("codex", "019ecf73-6db6-7af2-814a-f177779a0aaa", "conversation", Some(&parent), None, true,
        ProgressContent::default()).unwrap().subagents;
    let listed = progress();
    assert_eq!(listed.len(), 1, "{listed:?}");
    let subagent = &listed[0];
    assert_eq!(subagent.id, child);
    assert_eq!(subagent.description, "Review the rounding");
    assert_eq!(subagent.name.as_deref(), Some("Kuhn"));
    assert_eq!(subagent.kind.as_deref(), Some("explorer"));
    assert_eq!(subagent.model.as_deref(), Some("gpt-6-codex"));
    assert_eq!(subagent.started_ms, Some(1_796_025_660_000));
    assert_eq!(subagent.tools, [ToolCall { name: "Exec_command".into(), detail: Some("rg roundTotal".into()), done: false }]);
    // Its call answered, the newest stays, done; its turn over, it is gone.
    let mut file = fs::OpenOptions::new().append(true).open(child_path(child)).unwrap();
    writeln!(file, "{}", json!({"type":"response_item","payload":{"type":"function_call_output","call_id":"c1","output":"PRIVATE"}})).unwrap();
    assert!(progress()[0].tools[0].done);
    writeln!(file, "{}", json!({"type":"event_msg","payload":{"type":"task_complete","turn_id":"t"}})).unwrap();
    assert!(progress().is_empty());
}

    fn progress_lists_the_turns_open_tool_calls_or_its_newest_done() {
    let call = |name: &str, detail: &str| ToolCall {
        name: name.into(),
        detail: Some(detail.into()),
        done: false,
    };
    let dir = tempdir();
    let read = |path: &Path, provider: &str, session: &str, cursor: Option<&str>| {
        read_progress(
            provider,
            session,
            "conversation",
            Some(path),
            cursor,
            true,
            ProgressContent::default(),
        )
        .unwrap()
    };


    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    write!(file, "{}", codex_header("open", dir.path())).unwrap();
    for record in [
        json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"turn"}}),
        json!({"type":"response_item","payload":{"type":"function_call","call_id":"c1","name":"shell","arguments":"{\"command\":[\"rg\",\"tool_line\"]}"}}),
        json!({"type":"response_item","payload":{"type":"custom_tool_call","call_id":"c2","name":"apply_patch","input":"*** Begin Patch"}}),
        json!({"type":"response_item","payload":{"type":"function_call_output","call_id":"c1","output":"PRIVATE_OUTPUT"}}),
    ] {
        writeln!(file, "{record}").unwrap();
    }
    assert_eq!(
        read(file.path(), "codex", "open", None).tools,
        [call("Apply_patch", "*** Begin Patch")]
    );
}

    fn progress_tool_calls_are_one_line_summaries_and_never_output() {
    let selected = ProgressContent {
        commentary: true,
        reasoning: false,
        tool_calls: true,
        separate_responses: false,
        edits: false,
    };

    let dir = tempdir();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    write!(file, "{}", codex_header("tools", dir.path())).unwrap();
    for record in [
        json!({"type":"event_msg","payload":{"type":"task_started","turn_id":"turn"}}),
        json!({"type":"response_item","payload":{"type":"function_call","name":"shell","arguments":"{\"command\":[\"rg\",\"tool_line\"]}"}}),
        json!({"type":"response_item","payload":{"type":"function_call_output","output":"PRIVATE_OUTPUT"}}),
        json!({"type":"response_item","payload":{"type":"custom_tool_call","name":"apply_patch","input":"*** Begin Patch\n*** Update File: a.rs"}}),
    ] {
        writeln!(file, "{record}").unwrap();
    }
    let codex = read_progress(
        "codex",
        "tools",
        "conversation",
        Some(file.path()),
        None,
        true,
        selected,
    )
    .unwrap();
    assert_eq!(
        codex.text,
        "\n\n⏺ Shell(rg tool_line)\n\n⏺ Apply_patch(*** Begin Patch)"
    );
    assert!(!codex.text.contains("PRIVATE"));
}

    fn replies_page_follow_growth_and_start_over_when_rewritten() {
    // The worker pages through a rollout over the harness socket, follows
    // it as it grows, and starts over at its end, replaying nothing, once
    // it is rewritten in place.
    const PAGE: usize = vendetta_harness::testing::MAX_MESSAGES;
    let dir = tempdir();
    let path = dir.path().join("rollout-paging.jsonl");
    let started = json!({"type":"event_msg","payload":{"type":"task_started"}});
    let final_ = |index: &str| {
        codex_message(
            Some(&format!("reply-{index}")),
            "final_answer",
            json!([{"type":"output_text","text":format!("Reply {index}")}]),
        )
    };
    let append = |records: &[String]| {
        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        for record in records {
            write!(file, "{record}").unwrap();
        }
    };
    let rewrite = |records: &[String]| fs::write(&path, records.concat()).unwrap();
    let head = || [codex_header("paging", dir.path()), format!("{started}\n")];
    rewrite(&head());
    let at = |cursor: Option<&str>| read("codex", "paging", "c", Some(&path), cursor).unwrap();
    let texts = |read: &ReadResult| {
        read.messages
            .iter()
            .map(|message| message.text.clone())
            .collect::<Vec<_>>()
    };

    let baseline = at(None);
    assert!(baseline.messages.is_empty() && !baseline.cursor.is_empty());
    append(
        &(0..PAGE + 6)
            .map(|index| final_(&index.to_string()))
            .collect::<Vec<_>>(),
    );
    let first = at(Some(&baseline.cursor));
    assert!(first.has_more);
    assert_eq!(
        texts(&first),
        (0..PAGE).map(|i| format!("Reply {i}")).collect::<Vec<_>>()
    );
    let second = at(Some(&first.cursor));
    assert!(!second.has_more);
    assert_eq!(
        texts(&second),
        (PAGE..PAGE + 6)
            .map(|i| format!("Reply {i}"))
            .collect::<Vec<_>>()
    );
    let again = at(Some(&second.cursor));
    assert!(again.messages.is_empty() && !again.reset);

    append(&[final_("new")]);
    let grown = at(Some(&again.cursor));
    assert_eq!(texts(&grown), ["Reply new"]);

    let mut records = head().to_vec();
    records.push(final_("rewritten"));
    rewrite(&records);
    let rewritten = at(Some(&grown.cursor));
    assert!(rewritten.reset && rewritten.messages.is_empty());
    append(&[final_("after")]);
    assert_eq!(texts(&at(Some(&rewritten.cursor))), ["Reply after"]);
}
}

both! {
    fn an_interrupted_or_failed_turn_is_marked_where_hidden_input_is_asked_for() {
        let dir = tempdir();
        let mut codex = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(codex, "{}", codex_header("codex-stopped", dir.path())).unwrap();
        for payload in [
            json!({"type":"user_message","message":"Fix it"}),
            json!({"type":"turn_aborted","reason":"replaced"}),
            json!({"type":"turn_aborted","reason":"interrupted"}),
        ] {
            writeln!(codex, "{}", json!({"type":"event_msg","payload":payload})).unwrap();
        }
        let path = codex.path().to_owned();
        let shown = |hidden| {
            let content = HistoryContent {
                responses: false,
                reasoning: false,
                hidden,
            };
            let entries = history_of("codex", "codex-stopped", Some(&path), 10, content);
            entries
                .unwrap()
                .unwrap()
                .iter()
                .map(|entry| (entry.text.clone(), entry.interrupted, entry.error))
                .collect::<Vec<_>>()
        };
        let prompt = |text: &str| (text.to_owned(), false, false);
        assert_eq!(shown(false), [prompt("Fix it")]);
        let stopped = (String::new(), true, false);
        assert_eq!(shown(true), [prompt("Fix it"), stopped.clone()]);
        for payload in [
            json!({"type":"user_message","message":"Go on"}),
            json!({"type":"error","message":"PRIVATE_LIMIT","codex_error_info":"usage_limit_exceeded"}),
        ] {
            writeln!(codex, "{}", json!({"type":"event_msg","payload":payload})).unwrap();
        }
        assert_eq!(shown(false), [prompt("Fix it"), prompt("Go on")]);
        let failed = (String::new(), false, true);
        assert_eq!(shown(true), [prompt("Fix it"), stopped, prompt("Go on"), failed]);
    }
}

both! {
    fn a_goals_turn_is_its_own_after_a_reply_and_after_an_error() {
        let event = |payload: Value| json!({"type":"event_msg","payload":payload});
        let reply = |text: &str| {
            json!({"type":"response_item","payload":{"type":"message","role":"assistant",
                "phase":"final_answer","id":text,"content":[{"type":"output_text","text":text}]}})
        };
        let goal = "<codex_internal_context source=\"goal\">PRIVATE</codex_internal_context>";
        let failed = event(json!({"type":"error","message":"PRIVATE"}));
        for (ends, shown) in [(reply("Fixed"), "Fixed"), (failed, "")] {
            let dir = tempdir();
            let mut codex = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
            write!(codex, "{}", codex_header("codex-goal", dir.path())).unwrap();
            for record in [
                event(json!({"type":"task_started","turn_id":"t1"})),
                event(json!({"type":"user_message","message":"Fix it"})),
                ends,
                event(json!({"type":"task_complete","turn_id":"t1"})),
                event(json!({"type":"task_started","turn_id":"t2"})),
                json!({"type":"response_item","payload":{"type":"message","role":"user",
                    "content":[{"type":"input_text","text":goal}]}}),
                json!({"type":"response_item","payload":{"type":"function_call","name":"shell",
                    "arguments":"{}","call_id":"c"}}),
                reply("PRIVATE_GOAL"),
            ] {
                writeln!(codex, "{record}").unwrap();
            }
            let content = HistoryContent { responses: false, reasoning: false, hidden: true };
            let entries = history_of("codex", "codex-goal", Some(codex.path()), 10, content);
            let entries = entries.unwrap().unwrap();
            let texts: Vec<_> = entries.iter().map(|entry| entry.text.as_str()).collect();
            assert_eq!(texts, ["Fix it", shown, "", "PRIVATE_GOAL"]);
            assert_eq!(entries[1].error, shown.is_empty());
            assert!(entries[2].owner && entries[2].hidden && !entries[2].error);
        }
    }
}

both! {
    fn a_turn_without_a_prompt_is_hidden_input() {
        let dir = tempdir();
        let mut codex = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(codex, "{}", codex_header("codex-turns", dir.path())).unwrap();
        let event = |payload: Value| json!({"type":"event_msg","payload":payload});
        let opens = |id: &str| event(json!({"type":"task_started","turn_id":id}));
        let reply = |text: &str| {
            json!({"type":"response_item","payload":{"type":"message","role":"assistant",
                "phase":"final_answer","id":text,"content":[{"type":"output_text","text":text}]}})
        };
        let told = |text: &str| {
            json!({"type":"response_item","payload":{"type":"message","role":"user",
                "content":[{"type":"input_text","text":text}]}})
        };
        for record in [
            opens("t1"),
            event(json!({"type":"user_message","message":"Fix it"})),
            reply("Fixed"),
            event(json!({"type":"task_complete","turn_id":"t1"})),
            // A review, or a goal it goes on with.
            opens("t2"),
            reply("PRIVATE_REVIEW"),
            event(json!({"type":"task_complete","turn_id":"t2"})),
            opens("t3"),
            event(json!({"type":"user_message","message":"Go on"})),
            event(json!({"type":"user_message","message":"And this"})),
            event(json!({"type":"task_complete","turn_id":"t3"})),
            opens("t4"),
            told("<environment_context>PRIVATE</environment_context>"),
            event(json!({"type":"user_message","message":"Next"})),
            reply("Done"),
            // A Stop hook's block, a subagent's end, and a goal: it goes on by itself.
            told("<hook_prompt hook_run_id=\"h\">PRIVATE</hook_prompt>"),
            event(json!({"type":"user_message","message":"after a block"})),
            reply("Done"),
            told("<subagent_notification>PRIVATE</subagent_notification>"),
            event(json!({"type":"user_message","message":"after a subagent"})),
            reply("Done"),
            told("<codex_internal_context source=\"goal\">PRIVATE</codex_internal_context>"),
            event(json!({"type":"user_message","message":"after a goal"})),
            reply("Done"),
            told("<hook_prompt hook_run_id=\"h\">PRIVATE</hook_prompt>"),
            event(json!({"type":"task_complete","turn_id":"t4"})),
            event(json!({"type":"user_message","message":"after its end"})),
        ] {
            writeln!(codex, "{record}").unwrap();
        }
        let content = HistoryContent {
            responses: false,
            reasoning: false,
            hidden: true,
        };
        let entries = history_of("codex", "codex-turns", Some(codex.path()), 30, content)
            .unwrap()
            .unwrap();
        let texts: Vec<_> = entries.iter().map(|entry| entry.text.as_str()).collect();
        let after = ["Go on", "And this", "Next"];
        assert_eq!(texts[..4], ["Fix it", "Fixed", "", "PRIVATE_REVIEW"]);
        assert_eq!(texts[4..7], after);
        // The turn it came into ended without a word.
        let joined = entries.iter().filter(|entry| entry.joined);
        let joined: Vec<_> = joined.map(|entry| entry.text.as_str()).collect();
        let on = ["And this", "after a block", "after a subagent", "after a goal"];
        assert_eq!(joined, on);
    }
}
