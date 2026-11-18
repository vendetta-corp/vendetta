use super::*;
use crate::agents::prompts::{Origin, OriginKind};
use crate::agents::providers::claude::parse_final as parse_claude;
use base64::engine::general_purpose::STANDARD;
use serde_json::json;
use std::io::Write;
use vendetta_protocol::MessageImage;
use vendetta_provider::MAX_IMAGE_BYTES;
use vendetta_provider_omp::{read_blob as read_omp_blob, read_image as read_omp_image};

const CLAUDE_SESSION: &str = "977e0895-9d0d-429f-976b-2241cf573f0a";

// Shape captured from Claude Code 2.1.226's isolated native JSONL probe.
fn claude_record(cwd: &Path, id: &str, role: &str, stop: &str, content: Value) -> Value {
    json!({
        "parentUuid": "1bbdaa26-3210-458a-957e-5b0f01dc5790",
        "isSidechain": false, "type": role, "uuid": id,
        "timestamp": "2026-10-13T17:31:26.830Z",
        "cwd": cwd, "sessionId": CLAUDE_SESSION, "version": "2.1.226",
        "message": {"id": "msg_probe", "type": "message", "role": role,
            "content": content, "stop_reason": stop}
    })
}

fn claude_file(dir: &Path) -> (PathBuf, File) {
    let path = dir.join(format!("{CLAUDE_SESSION}.jsonl"));
    let mut file = File::create(&path).unwrap();
    writeln!(
        file,
        "{}",
        json!({"type":"queue-operation","operation":"enqueue",
            "sessionId":CLAUDE_SESSION,"content":"PRIVATE_INPUT"})
    )
    .unwrap();
    writeln!(
        file,
        "{}",
        claude_record(dir, "user-initial", "user", "", json!("PRIVATE_INPUT"))
    )
    .unwrap();
    (path, file)
}

#[test]
fn history_lists_prompts_and_finals_without_tool_text_or_wrappers() {
    let dir = crate::test_support::tempdir().unwrap();
    let (path, mut file) = claude_file(dir.path());
    let records = [
        claude_record(
            dir.path(),
            "wrapper",
            "user",
            "",
            json!("<command-name>/clear</command-name>"),
        ),
        claude_record(
            dir.path(),
            "tool",
            "assistant",
            "tool_use",
            json!([{"type":"thinking","thinking":"PRIVATE_STEP_REASONING"},{"type":"text","text":"Checking first"},
                    {"type":"tool_use","id":"t","name":"Bash","input":{"command":"PRIVATE_TOOL"}}]),
        ),
        claude_record(
            dir.path(),
            "result",
            "user",
            "",
            json!([{"type":"tool_result","tool_use_id":"t","content":"PRIVATE_RESULT"}]),
        ),
        claude_record(
            dir.path(),
            "final",
            "assistant",
            "end_turn",
            json!([{"type":"thinking","thinking":"PRIVATE_REASONING"},{"type":"text","text":"Done **here**"}]),
        ),
        claude_record(
            dir.path(),
            "next",
            "user",
            "",
            json!([{"type":"text","text":"  Ship it  "}]),
        ),
    ];
    for record in &records {
        writeln!(file, "{record}").unwrap();
    }
    let entries = history("claude", CLAUDE_SESSION, Some(&path), 10, false)
        .unwrap()
        .unwrap();
    let shown: Vec<_> = entries
        .iter()
        .map(|entry| (entry.owner, entry.text.as_str()))
        .collect();
    assert_eq!(
        shown,
        [
            (true, "PRIVATE_INPUT"),
            (false, "Done **here**"),
            (true, "Ship it")
        ]
    );
    assert_eq!(entries[1].ts_ms, 1_791_912_686_830);
    let again = history("claude", CLAUDE_SESSION, Some(&path), 10, false)
        .unwrap()
        .unwrap();
    assert_eq!(again, entries);
    let newest = history("claude", CLAUDE_SESSION, Some(&path), 2, false)
        .unwrap()
        .unwrap();
    assert_eq!(newest, entries[1..]);
    assert!(history("aider", "x", None, 10, false).unwrap().is_none());
    let full = history("claude", CLAUDE_SESSION, Some(&path), 10, true)
        .unwrap()
        .unwrap();
    let shown: Vec<_> = full
        .iter()
        .map(|entry| (entry.owner, entry.response, entry.text.as_str()))
        .collect();
    assert_eq!(
        shown,
        [
            (true, false, "PRIVATE_INPUT"),
            (false, true, "Checking first"),
            (false, false, "Done **here**"),
            (true, false, "Ship it")
        ],
        "responses between steps, never reasoning or tools"
    );
    let peeked = peek("claude", CLAUDE_SESSION, Some(&path), None)
        .unwrap()
        .unwrap();
    assert_eq!(peeked.messages, full[1..], "the newest three");
    // The cached transcript is the hint, and unchanged it is not reread.
    let mut stale = peeked.clone();
    stale.messages.clear();
    let reused = peek("claude", CLAUDE_SESSION, None, Some(&stale))
        .unwrap()
        .unwrap();
    assert!(reused.messages.is_empty());
    writeln!(
        file,
        "{}",
        claude_record(
            dir.path(),
            "shipped",
            "assistant",
            "end_turn",
            json!([{"type":"text","text":"Shipped"}]),
        )
    )
    .unwrap();
    let changed = peek("claude", CLAUDE_SESSION, None, Some(&stale))
        .unwrap()
        .unwrap();
    assert_eq!(changed.messages.last().unwrap().text, "Shipped");
    assert!(peek("aider", "x", None, None).unwrap().is_none());
}

#[test]
fn team_updates_carry_the_workers_origin_whether_sent_idle_or_mid_turn() {
    let dir = crate::test_support::tempdir().unwrap();
    let (path, mut file) = claude_file(dir.path());
    let update = format!(
        "{}\n- \"web\" (claude, vendetta, k) finished its turn.",
        crate::agents::relay::notice::<()>(&[], false).trim_end()
    );
    let steered =
        |text: &str| format!("The user sent a new message while you were working:\n{text}");
    let records = [
        // Sent while the manager was idle: a prompt of its own.
        claude_record(dir.path(), "idle", "user", "", json!(update)),
        // Sent while it was busy: held, then joined to the next tool result.
        claude_record(
            dir.path(),
            "busy",
            "user",
            "",
            json!([{"type":"tool_result","tool_use_id":"t","content":"PRIVATE_RESULT"},
                   {"type":"text","text":steered(&update)},
                   {"type":"text","text":steered("Also the logs")},
                   {"type":"text","text":steered("<cross-session-message>x</cross-session-message>")}]),
        ),
        claude_record(
            dir.path(),
            "run",
            "user",
            "",
            json!(vendetta_protocol::schedule_run::mark("hub-1", "Remind me")),
        ),
        // The owner quoting an update is still the owner's.
        claude_record(
            dir.path(),
            "quote",
            "user",
            "",
            json!(format!("Why? {update}")),
        ),
    ];
    for record in &records {
        writeln!(file, "{record}").unwrap();
    }
    let entries = history("claude", CLAUDE_SESSION, Some(&path), 10, false)
        .unwrap()
        .unwrap();
    let team = Some(Origin::of(OriginKind::Worker, Some("Team update".into())));
    let shown: Vec<_> = entries
        .iter()
        .map(|entry| (entry.owner, entry.text.as_str(), entry.origin.clone()))
        .collect();
    let quoted = format!("Why? {update}");
    assert_eq!(
        shown,
        [
            (true, "PRIVATE_INPUT", None),
            (true, update.as_str(), team.clone()),
            (true, update.as_str(), team.clone()),
            (true, "Also the logs", None),
            (
                true,
                "[vendetta-schedule hub-1]\nRemind me",
                Some(Origin::of(OriginKind::Schedule, Some("hub-1".into())))
            ),
            (true, quoted.as_str(), None),
        ]
    );
    // Each steered prompt has a key of its own, stable across reads.
    let keys: std::collections::HashSet<_> = entries.iter().map(|entry| entry.key).collect();
    assert_eq!(keys.len(), entries.len());
    assert_eq!(
        history("claude", CLAUDE_SESSION, Some(&path), 10, false)
            .unwrap()
            .unwrap(),
        entries
    );
    let wire = serde_json::to_value(&entries[1]).unwrap();
    assert_eq!(
        wire["origin"],
        json!({"kind":"worker","name":"Team update"})
    );
    assert!(
        serde_json::to_value(&entries[0])
            .unwrap()
            .get("origin")
            .is_none()
    );
}

#[test]
fn a_long_final_reply_keeps_the_anchor_of_all_its_text() {
    let dir = crate::test_support::tempdir().unwrap();
    let (path, mut file) = claude_file(dir.path());
    let long = "x".repeat(MAX_HISTORY_TEXT_BYTES + 100);
    let record = claude_record(
        dir.path(),
        "final",
        "assistant",
        "end_turn",
        json!([{"type":"text","text":long}]),
    );
    writeln!(file, "{record}").unwrap();
    let entries = history("claude", CLAUDE_SESSION, Some(&path), 10, false)
        .unwrap()
        .unwrap();
    let reply = entries.last().unwrap();
    assert!(reply.text.ends_with('…') && reply.text.len() < long.len());
    assert_eq!(
        reply.anchor.as_deref(),
        Some(vendetta_protocol::reference::reply_anchor(&long).as_str())
    );
    assert!(
        entries[0].owner && entries[0].anchor.is_none(),
        "prompts have none"
    );
}

#[test]
fn history_carries_readable_thinking_only_when_asked() {
    let dir = crate::test_support::tempdir().unwrap();
    let (path, mut file) = claude_file(dir.path());
    for record in [
        claude_record(
            dir.path(),
            "think",
            "assistant",
            "tool_use",
            json!([{"type":"thinking","thinking":" Plan it ","signature":"PRIVATE_SIGNATURE"}]),
        ),
        claude_record(
            dir.path(),
            "step",
            "assistant",
            "tool_use",
            json!([{"type":"redacted_thinking","data":"PRIVATE_REDACTED"},
                    {"type":"thinking","thinking":"","signature":"PRIVATE_EMPTY"},
                    {"type":"text","text":"Checking"},
                    {"type":"tool_use","id":"t","name":"Bash","input":{"command":"PRIVATE_TOOL"}}]),
        ),
        claude_record(
            dir.path(),
            "result",
            "user",
            "",
            json!([{"type":"tool_result","tool_use_id":"t","content":"PRIVATE_RESULT"}]),
        ),
        claude_record(
            dir.path(),
            "final",
            "assistant",
            "end_turn",
            json!([{"type":"thinking","thinking":"Wrap up"},{"type":"thinking","thinking":"Say it"},
                    {"type":"text","text":"Done"}]),
        ),
    ] {
        writeln!(file, "{record}").unwrap();
    }
    let read = |limit, reasoning| {
        history_of(
            "claude",
            CLAUDE_SESSION,
            Some(&path),
            limit,
            HistoryContent {
                responses: true,
                reasoning,
            },
        )
        .unwrap()
        .unwrap()
    };
    let shown = |entries: &[HistoryEntry]| {
        entries
            .iter()
            .map(|entry| (entry.response, entry.thinking, entry.text.clone()))
            .collect::<Vec<_>>()
    };
    let without = read(10, false);
    assert_eq!(
        shown(&without),
        [
            (false, false, "PRIVATE_INPUT".into()),
            (true, false, "Checking".into()),
            (false, false, "Done".into())
        ]
    );
    let with = read(10, true);
    assert_eq!(
        shown(&with),
        [
            (false, false, "PRIVATE_INPUT".into()),
            (true, true, "Plan it".into()),
            (true, false, "Checking".into()),
            (true, true, "Wrap up".into()),
            (true, true, "Say it".into()),
            (false, false, "Done".into())
        ]
    );
    assert!(
        with.iter()
            .all(|entry| !entry.text.contains("PRIVATE_") || entry.text == "PRIVATE_INPUT")
    );
    // Other entries keep their keys; a record's thinking keys sort before it.
    assert_eq!(with[2], without[1]);
    assert_eq!(with[5], without[2]);
    assert_eq!(with[3].key, with[5].key.wrapping_sub(2));
    assert_eq!(with[4].key, with[5].key.wrapping_sub(1));
    assert_eq!(read(3, true), with[3..], "thinking counts toward the limit");
    let value = serde_json::to_value(&with[1]).unwrap();
    assert_eq!(value["thinking"], true);
    assert!(
        serde_json::to_value(&with[2])
            .unwrap()
            .get("thinking")
            .is_none()
    );
    // The overview's peek shows no thinking.
    let peeked = peek("claude", CLAUDE_SESSION, Some(&path), None)
        .unwrap()
        .unwrap();
    assert!(peeked.messages.iter().all(|entry| !entry.thinking));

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

#[test]
fn codex_history_uses_the_prompt_event_once() {
    let dir = crate::test_support::tempdir().unwrap();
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
    let entries = history("codex", "hist", Some(file.path()), 10, false)
        .unwrap()
        .unwrap();
    let shown: Vec<_> = entries
        .iter()
        .map(|entry| (entry.owner, entry.text.as_str()))
        .collect();
    assert_eq!(shown, [(true, "Fix it"), (false, "Fixed")]);
}

#[test]
fn claude_native_finals_fragment_reference_and_resume_without_replay() {
    let dir = crate::test_support::tempdir().unwrap();
    let (path, mut file) = claude_file(dir.path());
    let old = claude_record(
        dir.path(),
        "old",
        "assistant",
        "end_turn",
        json!([{"type":"text","text":"historical"}]),
    );
    writeln!(file, "{old}").unwrap();
    let base = read("claude", CLAUDE_SESSION, "conversation", Some(&path), None).unwrap();
    assert!(base.supported && base.messages.is_empty());
    let text = format!(
        "**Markdown**\n{}\n[photo](https://example.com/image.png)",
        "界".repeat(MAX_TEXT_BYTES / 2)
    );
    let record = claude_record(
        dir.path(),
        "b98bc46e-7b95-44bf-b6d5-ee20249f3066",
        "assistant",
        "end_turn",
        json!([
            {"type":"thinking","thinking":"PRIVATE_REASONING"},
            {"type":"text","text":text}
        ]),
    );
    writeln!(file, "{record}").unwrap();
    let first = read(
        "claude",
        CLAUDE_SESSION,
        "conversation",
        Some(&path),
        Some(&base.cursor),
    )
    .unwrap();
    assert!(first.has_more);
    assert!(first.messages[0].final_reference.is_none());
    assert!(first.messages[0].image_refs.is_empty());
    let last = read(
        "claude",
        CLAUDE_SESSION,
        "conversation",
        Some(&path),
        Some(&first.cursor),
    )
    .unwrap();
    assert_eq!(
        format!("{}{}", first.messages[0].text, last.messages[0].text),
        text
    );
    assert_ne!(first.messages[0].id, last.messages[0].id);
    let reference = last.messages[0].final_reference.as_ref().unwrap();
    assert_eq!(read_final(reference).unwrap(), text);
    let resumed = read(
        "claude",
        CLAUDE_SESSION,
        "conversation",
        Some(&path),
        Some(&last.cursor),
    )
    .unwrap();
    assert!(resumed.messages.is_empty());
    writeln!(file, "{record}").unwrap();
    let duplicate = read(
        "claude",
        CLAUDE_SESSION,
        "conversation",
        Some(&path),
        Some(&resumed.cursor),
    )
    .unwrap();
    assert!(duplicate.messages.is_empty());
    let mut changed = record;
    changed["message"]["content"] = json!([{"type":"text","text":"changed"}]);
    writeln!(file, "{changed}").unwrap();
    assert!(
        read(
            "claude",
            CLAUDE_SESSION,
            "conversation",
            Some(&path),
            Some(&duplicate.cursor)
        )
        .is_err()
    );
    assert!(
        read(
            "claude",
            CLAUDE_SESSION,
            "different",
            Some(&path),
            Some(&last.cursor)
        )
        .is_err()
    );
}

#[test]
fn claude_transient_errors_are_hidden_only_when_continued() {
    let dir = crate::test_support::tempdir().unwrap();
    let (path, mut file) = claude_file(dir.path());
    let error = |id: &str, fresh: bool| {
        let mut record = claude_record(
            dir.path(),
            id,
            "assistant",
            "stop_sequence",
            json!([{"type":"text","text":format!("API Error: {id}")}]),
        );
        record["isApiErrorMessage"] = json!(true);
        record["error"] = json!("server_error");
        record["message"]["model"] = json!("<synthetic>");
        if fresh {
            record["timestamp"] = json!(chrono::Utc::now().to_rfc3339());
        }
        record
    };
    let continuation = |id: &str| {
        let mut record = claude_record(dir.path(), id, "user", "", json!("Continue"));
        record["origin"] = json!({"kind":"plugin","name":"vendetta"});
        record
    };
    let answer = |id: &str| {
        claude_record(
            dir.path(),
            id,
            "assistant",
            "end_turn",
            json!([{"type":"text","text":id}]),
        )
    };
    let turn_end = json!({"type":"system","subtype":"turn_duration","sessionId":CLAUDE_SESSION});
    // The continued turn stays open for progress until its answer.
    assert!(matches!(
        providers::turn_event(Provider::Claude, &error("e0", false), 0),
        providers::TurnEvent::None
    ));
    let base = read("claude", CLAUDE_SESSION, "conversation", Some(&path), None).unwrap();
    let mut cursor = base.cursor;
    let mut texts = |records: Vec<Value>| {
        for record in records {
            writeln!(file, "{record}").unwrap();
        }
        let result = read(
            "claude",
            CLAUDE_SESSION,
            "conversation",
            Some(&path),
            Some(&cursor),
        )
        .unwrap();
        cursor = result.cursor;
        result
            .messages
            .into_iter()
            .map(|message| message.text)
            .collect::<Vec<_>>()
    };
    // A fresh error waits for its continuation, then stays hidden.
    assert!(texts(vec![error("e1", true), turn_end.clone()]).is_empty());
    assert!(texts(vec![continuation("c1")]).is_empty());
    assert_eq!(texts(vec![answer("done")]), ["done"]);
    // An error nothing continued is shown: the owner went on, or the wait ran out.
    let prompt = claude_record(dir.path(), "owner", "user", "", json!("again"));
    assert_eq!(texts(vec![error("e2", true), prompt]), ["API Error: e2"]);
    assert_eq!(texts(vec![error("e3", false)]), ["API Error: e3"]);

    let history = history("claude", CLAUDE_SESSION, Some(&path), 50, false)
        .unwrap()
        .unwrap();
    let texts = history
        .iter()
        .map(|entry| entry.text.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        texts,
        [
            "PRIVATE_INPUT",
            "done",
            "API Error: e2",
            "again",
            "API Error: e3"
        ]
    );
}

#[test]
fn claude_filters_private_records_and_accepts_only_native_final_images() {
    let dir = crate::test_support::tempdir().unwrap();
    let (path, mut file) = claude_file(dir.path());
    let base = read("claude", CLAUDE_SESSION, "c", Some(&path), None).unwrap();
    for stop in ["tool_use", "", "error", "pause_turn"] {
        let record = claude_record(
            dir.path(),
            &format!("intermediate-{stop}"),
            "assistant",
            stop,
            json!([{"type":"text","text":"PRIVATE_INTERMEDIATE"},
                    {"type":"tool_use","input":{"secret":"PRIVATE_TOOL"}}]),
        );
        writeln!(file, "{record}").unwrap();
    }
    let mut side = claude_record(
        dir.path(),
        "side",
        "assistant",
        "end_turn",
        json!([{"type":"text","text":"PRIVATE_SIDECHAIN"}]),
    );
    side["isSidechain"] = json!(true);
    writeln!(file, "{side}").unwrap();
    writeln!(
        file,
        "{}",
        claude_record(
            dir.path(),
            "tool-result",
            "user",
            "",
            json!([{"type":"tool_result","content":[{"type":"image",
                "source":{"type":"base64","media_type":"image/png","data":"invalid"}}]}])
        )
    )
    .unwrap();
    for stop in ["end_turn", "stop_sequence", "max_tokens"] {
        writeln!(
            file,
            "{}",
            claude_record(
                dir.path(),
                stop,
                "assistant",
                stop,
                json!([{"type":"text","text":stop},{"type":"image",
                    "source":{"type":"base64","media_type":"image/png","data":PNG}}])
            )
        )
        .unwrap();
    }
    let result = read(
        "claude",
        CLAUDE_SESSION,
        "c",
        Some(&path),
        Some(&base.cursor),
    )
    .unwrap();
    assert_eq!(result.messages.len(), 3);
    for message in &result.messages {
        assert!(!message.text.contains("PRIVATE"));
        assert_eq!(message.images.len(), 1);
        assert_eq!(message.images[0].data, PNG);
    }
    let mut foreign = claude_record(
        dir.path(),
        "foreign",
        "assistant",
        "end_turn",
        json!([{"type":"text","text":"PRIVATE_FOREIGN"}]),
    );
    foreign["sessionId"] = json!("00000000-0000-0000-0000-000000000000");
    writeln!(file, "{foreign}").unwrap();
    assert!(
        read(
            "claude",
            CLAUDE_SESSION,
            "c",
            Some(&path),
            Some(&result.cursor)
        )
        .is_err()
    );
    let invalid = claude_record(
        dir.path(),
        "bad-image",
        "assistant",
        "end_turn",
        json!([{"type":"image","source":{"type":"url","url":"https://example.com/private"}}]),
    );
    assert!(parse_claude(&invalid, MAX_TEXT_BYTES).is_err());
    assert!(parse_claude(&invalid, 0).unwrap().is_some());
}

#[test]
fn claude_tool_previews_exclude_user_images_text_and_final_references() {
    let dir = crate::test_support::tempdir().unwrap();
    let (path, mut file) = claude_file(dir.path());
    let base = read("claude", CLAUDE_SESSION, "c", Some(&path), None).unwrap();
    let image = json!({"type":"image","source":{"type":"base64",
            "media_type":"image/png","data":STANDARD.encode(b"owned-preview")}});
    let tool = claude_record(
        dir.path(),
        "preview",
        "user",
        "",
        json!([
            {"type":"text","text":"PRIVATE_USER_TEXT"},
            image.clone(),
            {"type":"tool_result","tool_use_id":"toolu_preview","content":[
                {"type":"text","text":"PRIVATE_TOOL_TEXT ![private](/tmp/private.png)"},
                image.clone()
            ]}
        ]),
    );
    for field in ["isSidechain", "isMeta", "isCompactSummary"] {
        let mut excluded = tool.clone();
        excluded[field] = json!(true);
        writeln!(file, "{excluded}").unwrap();
    }
    let user = claude_record(dir.path(), "attachment", "user", "", json!([image]));
    writeln!(file, "{user}").unwrap();
    writeln!(file, "{tool}").unwrap();
    let final_reply = claude_record(
        dir.path(),
        "final",
        "assistant",
        "end_turn",
        json!([{"type":"text","text":"Final answer"}]),
    );
    writeln!(file, "{final_reply}").unwrap();
    let result = read(
        "claude",
        CLAUDE_SESSION,
        "c",
        Some(&path),
        Some(&base.cursor),
    )
    .unwrap();
    assert_eq!(result.messages.len(), 2);
    let preview = &result.messages[0];
    assert_eq!(preview.id, "preview");
    assert!(preview.text.is_empty() && preview.image_refs.is_empty());
    assert!(preview.final_reference.is_none());
    assert_eq!(preview.images.len(), 1);
    assert_eq!(
        STANDARD.decode(&preview.images[0].data).unwrap(),
        b"owned-preview"
    );
    assert_eq!(result.messages[1].text, "Final answer");
    assert!(result.messages[1].final_reference.is_some());
    assert!(
        read(
            "claude",
            CLAUDE_SESSION,
            "c",
            Some(&path),
            Some(&result.cursor)
        )
        .unwrap()
        .messages
        .is_empty()
    );

    let mut invalid = tool;
    invalid["uuid"] = json!("invalid-preview");
    invalid["message"]["content"][2]["content"][1]["source"]["data"] = json!("invalid base64");
    writeln!(file, "{invalid}").unwrap();
    assert!(
        read(
            "claude",
            CLAUDE_SESSION,
            "c",
            Some(&path),
            Some(&result.cursor)
        )
        .is_err()
    );
}

#[test]
fn claude_deferred_baseline_requires_fresh_real_root_user() {
    let dir = crate::test_support::tempdir().unwrap();
    let path = dir.path().join(format!("{CLAUDE_SESSION}.jsonl"));
    let initial = read("claude", CLAUDE_SESSION, "c", Some(&path), None).unwrap();
    assert!(initial.supported && initial.messages.is_empty() && !initial.reset);
    assert!(initial.path.is_none());
    let base = initial.cursor;
    let since = decode_cursor(&base)
        .unwrap()
        .awaiting_user_since_ms
        .unwrap();
    assert!(
        read("claude", CLAUDE_SESSION, "c", Some(&path), Some(&base))
            .unwrap()
            .messages
            .is_empty()
    );
    let mut file = File::create(&path).unwrap();
    let mut old = claude_record(dir.path(), "old-user", "user", "", json!("private"));
    old["timestamp"] = json!(
        chrono::DateTime::from_timestamp_millis(since - 1)
            .unwrap()
            .to_rfc3339()
    );
    writeln!(file, "{old}").unwrap();
    writeln!(
        file,
        "{}",
        claude_record(
            dir.path(),
            "old-reply",
            "assistant",
            "end_turn",
            json!([{"type":"text","text":"old"}])
        )
    )
    .unwrap();
    let waiting = read("claude", CLAUDE_SESSION, "c", Some(&path), Some(&base)).unwrap();
    assert!(waiting.messages.is_empty());
    let mut user = old;
    user["uuid"] = json!("new-user");
    user["timestamp"] = json!(
        chrono::DateTime::from_timestamp_millis(since + 1)
            .unwrap()
            .to_rfc3339()
    );
    user["message"]["content"] = json!([{"type":"tool_result","content":"PRIVATE"}]);
    writeln!(file, "{user}").unwrap();
    writeln!(
        file,
        "{}",
        claude_record(
            dir.path(),
            "tool-reply",
            "assistant",
            "end_turn",
            json!([{"type":"text","text":"not authorized"}])
        )
    )
    .unwrap();
    user["uuid"] = json!("real-user");
    user["message"]["content"] = json!("new private input");
    writeln!(file, "{user}").unwrap();
    writeln!(
        file,
        "{}",
        claude_record(
            dir.path(),
            "new-reply",
            "assistant",
            "end_turn",
            json!([{"type":"text","text":"new"}])
        )
    )
    .unwrap();
    let reply = read(
        "claude",
        CLAUDE_SESSION,
        "c",
        Some(&path),
        Some(&waiting.cursor),
    )
    .unwrap();
    assert_eq!(reply.messages.len(), 1);
    assert_eq!(reply.messages[0].text, "new");
}

#[test]
fn claude_progress_is_opt_in_and_tracks_real_user_and_final_boundaries() {
    for commentary in [false, true] {
        for reasoning in [false, true] {
            let dir = crate::test_support::tempdir().unwrap();
            let (path, mut file) = claude_file(dir.path());
            let selected = ProgressContent {
                commentary,
                reasoning,
                tool_calls: false,
                separate_responses: false,
            };
            let base = read_progress(
                "claude",
                CLAUDE_SESSION,
                "c",
                Some(&path),
                None,
                false,
                selected,
            )
            .unwrap();
            assert!(base.text.is_empty());
            writeln!(
                file,
                "{}",
                claude_record(
                    dir.path(),
                    "step",
                    "assistant",
                    "tool_use",
                    json!([{"type":"thinking","thinking":"selected reasoning"},
                        {"type":"text","text":"selected commentary"},
                        {"type":"tool_use","input":{"secret":"PRIVATE_TOOL"}}])
                )
            )
            .unwrap();
            writeln!(
                file,
                "{}",
                claude_record(
                    dir.path(),
                    "tool",
                    "user",
                    "",
                    json!([{"type":"tool_result","content":"PRIVATE_TOOL_RESULT"}])
                )
            )
            .unwrap();
            let delta = read_progress(
                "claude",
                CLAUDE_SESSION,
                "c",
                Some(&path),
                Some(&base.cursor),
                false,
                selected,
            )
            .unwrap();
            assert_eq!(delta.text.contains("selected commentary"), commentary);
            assert_eq!(delta.text.contains("> selected reasoning"), reasoning);
            assert!(!delta.text.contains("PRIVATE"));
            assert_eq!(base.turn_id, delta.turn_id);
            writeln!(
                file,
                "{}",
                claude_record(
                    dir.path(),
                    "done",
                    "assistant",
                    "end_turn",
                    json!([{"type":"text","text":"final, not commentary"}])
                )
            )
            .unwrap();
            writeln!(
                file,
                "{}",
                claude_record(
                    dir.path(),
                    "stray",
                    "assistant",
                    "tool_use",
                    json!([{"type":"text","text":"stray"}])
                )
            )
            .unwrap();
            let closed = read_progress(
                "claude",
                CLAUDE_SESSION,
                "c",
                Some(&path),
                Some(&delta.cursor),
                false,
                selected,
            )
            .unwrap();
            assert!(closed.text.is_empty());
            writeln!(
                file,
                "{}",
                claude_record(dir.path(), "next", "user", "", json!("PRIVATE"))
            )
            .unwrap();
            let next = read_progress(
                "claude",
                CLAUDE_SESSION,
                "c",
                Some(&path),
                Some(&closed.cursor),
                false,
                selected,
            )
            .unwrap();
            assert_ne!(next.turn_id, closed.turn_id);
        }
    }
}

#[test]
fn claude_replacement_resets_and_invalidates_exact_final_reference() {
    let dir = crate::test_support::tempdir().unwrap();
    let (path, mut file) = claude_file(dir.path());
    let base = read("claude", CLAUDE_SESSION, "c", Some(&path), None).unwrap();
    writeln!(
        file,
        "{}",
        claude_record(
            dir.path(),
            "final",
            "assistant",
            "end_turn",
            json!([{"type":"text","text":"answer"}])
        )
    )
    .unwrap();
    let reply = read(
        "claude",
        CLAUDE_SESSION,
        "c",
        Some(&path),
        Some(&base.cursor),
    )
    .unwrap();
    let replacement = dir.path().join("replacement");
    fs::copy(&path, &replacement).unwrap();
    fs::rename(&replacement, &path).unwrap();
    let reset = read(
        "claude",
        CLAUDE_SESSION,
        "c",
        Some(&path),
        Some(&reply.cursor),
    )
    .unwrap();
    assert!(reset.reset && reset.messages.is_empty());
    assert!(read_final(reply.messages[0].final_reference.as_ref().unwrap()).is_err());
    let resumed = read(
        "claude",
        CLAUDE_SESSION,
        "c",
        Some(&path),
        Some(&reset.cursor),
    )
    .unwrap();
    assert!(!resumed.reset && resumed.messages.is_empty());
}

#[test]
fn claude_large_history_is_incremental_and_reread_is_exact() {
    let dir = crate::test_support::tempdir().unwrap();
    let (path, mut file) = claude_file(dir.path());
    let padding = json!({"type":"queue-operation","sessionId":CLAUDE_SESSION,
            "content":"x".repeat(1024 * 1024)})
    .to_string();
    for _ in 0..17 {
        writeln!(file, "{padding}").unwrap();
    }
    let base = read("claude", CLAUDE_SESSION, "c", Some(&path), None).unwrap();
    assert!(base.messages.is_empty());
    writeln!(
        file,
        "{}",
        claude_record(
            dir.path(),
            "large-history-final",
            "assistant",
            "end_turn",
            json!([{"type":"text","text":"new final"}])
        )
    )
    .unwrap();
    let reply = read(
        "claude",
        CLAUDE_SESSION,
        "c",
        Some(&path),
        Some(&base.cursor),
    )
    .unwrap();
    assert_eq!(reply.messages.len(), 1);
    assert_eq!(
        read_final(reply.messages[0].final_reference.as_ref().unwrap()).unwrap(),
        "new final"
    );
    let resumed = read(
        "claude",
        CLAUDE_SESSION,
        "c",
        Some(&path),
        Some(&reply.cursor),
    )
    .unwrap();
    assert!(resumed.messages.is_empty());
}

#[test]
fn reminder_input_correlation_survives_baseline_and_resets_on_next_user() {
    let dir = crate::test_support::tempdir().unwrap();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    writeln!(
        file,
        "{}{}",
        omp_header("hub-correlation", dir.path()),
        json!({"type":"message","message":{"role":"user","content":[
            {"type":"text","text":"[vendetta-schedule owned-key]\nRead current task"}
        ]}})
    )
    .unwrap();
    let base = read(
        "omp",
        "hub-correlation",
        "hub-conversation",
        Some(file.path()),
        None,
    )
    .unwrap();
    write!(
        file,
        "{}",
        omp_message(
            Some("reminder"),
            "stop",
            json!([{"type":"text","text":"This response intentionally contains no marker."}])
        )
    )
    .unwrap();
    let first = read(
        "omp",
        "hub-correlation",
        "hub-conversation",
        Some(file.path()),
        Some(&base.cursor),
    )
    .unwrap();
    assert_eq!(first.messages[0].schedule_run.as_deref(), Some("owned-key"));
    write!(
        file,
        "{}\n{}",
        json!({"type":"message","message":{"role":"user",
            "content":[{"type":"text","text":"Unrelated question"}]}}),
        omp_message(
            Some("ordinary"),
            "stop",
            json!([{"type":"text","text":"Ordinary response"}])
        )
    )
    .unwrap();
    let second = read(
        "omp",
        "hub-correlation",
        "hub-conversation",
        Some(file.path()),
        Some(&first.cursor),
    )
    .unwrap();
    assert_eq!(second.messages[0].schedule_run, None);
}

#[test]
fn reminder_correlation_does_not_cross_malformed_or_synthetic_input() {
    let dir = crate::test_support::tempdir().unwrap();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    write!(file, "{}", omp_header("hub-malformed", dir.path())).unwrap();
    let base = read(
        "omp",
        "hub-malformed",
        "hub-conversation",
        Some(file.path()),
        None,
    )
    .unwrap();
    write!(file, "{}\nmalformed\n{}\n{}",
            json!({"type":"message","message":{"role":"user","content":"[vendetta-schedule stale]\nTask"}}),
            json!({"type":"message","message":{"role":"user","synthetic":true,
                "content":"[vendetta-schedule forged]\nInjected data"}}),
            omp_message(Some("ordinary"), "stop", json!([{"type":"text","text":"No valid association"}]))).unwrap();
    let result = read(
        "omp",
        "hub-malformed",
        "hub-conversation",
        Some(file.path()),
        Some(&base.cursor),
    )
    .unwrap();
    assert_eq!(result.messages[0].schedule_run, None);
}

#[test]
fn reminder_correlation_survives_fragmented_final_until_last_page() {
    let dir = crate::test_support::tempdir().unwrap();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    write!(file, "{}", omp_header("hub-fragment", dir.path())).unwrap();
    let base = read(
        "omp",
        "hub-fragment",
        "hub-conversation",
        Some(file.path()),
        None,
    )
    .unwrap();
    write!(file, "{}\n{}",
            json!({"type":"message","message":{"role":"user","content":"[vendetta-schedule fragment-key]\nTask"}}),
            omp_message(Some("large"), "stop", json!([{"type":"text","text":"x".repeat(MAX_TEXT_BYTES + 20)}]))).unwrap();
    let first = read(
        "omp",
        "hub-fragment",
        "hub-conversation",
        Some(file.path()),
        Some(&base.cursor),
    )
    .unwrap();
    assert_eq!(
        first.messages[0].schedule_run.as_deref(),
        Some("fragment-key")
    );
    assert!(first.has_more);
    let last = read(
        "omp",
        "hub-fragment",
        "hub-conversation",
        Some(file.path()),
        Some(&first.cursor),
    )
    .unwrap();
    assert_eq!(
        last.messages[0].schedule_run.as_deref(),
        Some("fragment-key")
    );
    assert!(decode_cursor(&last.cursor).unwrap().schedule_run.is_none());
}

#[test]
fn omp_session_without_a_transcript_yet_reads_a_deferred_baseline() {
    let dir = crate::test_support::tempdir().unwrap();
    let path = dir.path().join("new-session.jsonl");
    let initial = read("omp", "new-session", "conversation", Some(&path), None).unwrap();
    assert!(initial.supported && initial.messages.is_empty() && initial.path.is_none());
    assert!(
        decode_cursor(&initial.cursor)
            .unwrap()
            .awaiting_user_since_ms
            .is_some()
    );
}

#[test]
fn deferred_input_baseline_exports_only_replies_after_a_new_real_user() {
    let dir = crate::test_support::tempdir().unwrap();
    let path = dir.path().join("new-session.jsonl");
    let cursor = prepare_input("omp", "new-session", "conversation", Some(&path)).unwrap();
    let since = decode_cursor(&cursor)
        .unwrap()
        .awaiting_user_since_ms
        .unwrap();
    let waiting = read(
        "omp",
        "new-session",
        "conversation",
        Some(&path),
        Some(&cursor),
    )
    .unwrap();
    assert_eq!(waiting.cursor, cursor);
    assert!(waiting.messages.is_empty());
    let user = |millis, synthetic| {
        json!({
            "type": "message",
            "timestamp": chrono::DateTime::from_timestamp_millis(millis).unwrap().to_rfc3339(),
            "message": {"role":"user", "synthetic":synthetic, "content":"PRIVATE_INPUT"}
        })
    };
    let mut file = File::create(&path).unwrap();
    write!(
        file,
        "{}{}\n{}{}\n{}",
        omp_header("new-session", dir.path()),
        user(since - 1, false),
        omp_message(
            Some("old"),
            "stop",
            json!([{"type":"text","text":"old private reply"}])
        ),
        user(since + 1, true),
        omp_message(
            Some("synthetic"),
            "stop",
            json!([{"type":"text","text":"synthetic reply"}])
        ),
    )
    .unwrap();
    let history = read(
        "omp",
        "new-session",
        "conversation",
        Some(&path),
        Some(&waiting.cursor),
    )
    .unwrap();
    assert!(history.messages.is_empty());
    assert_eq!(
        decode_cursor(&history.cursor)
            .unwrap()
            .awaiting_user_since_ms,
        Some(since)
    );
    write!(
        file,
        "{}\n{}",
        user(since + 2, false),
        omp_message(
            Some("fresh"),
            "stop",
            json!([{"type":"text","text":"fresh reply"}])
        ),
    )
    .unwrap();
    let fresh = read(
        "omp",
        "new-session",
        "conversation",
        Some(&path),
        Some(&history.cursor),
    )
    .unwrap();
    assert_eq!(
        fresh
            .messages
            .iter()
            .map(|message| message.text.as_str())
            .collect::<Vec<_>>(),
        ["fresh reply"]
    );
    assert!(
        decode_cursor(&fresh.cursor)
            .unwrap()
            .awaiting_user_since_ms
            .is_none()
    );
    assert_eq!(
        read_final(fresh.messages[0].final_reference.as_ref().unwrap()).unwrap(),
        "fresh reply"
    );
    assert!(
        read(
            "omp",
            "new-session",
            "conversation",
            Some(&path),
            Some(&fresh.cursor)
        )
        .unwrap()
        .messages
        .is_empty()
    );
}

#[test]
fn deferred_input_baseline_never_accepts_a_different_or_invalid_transcript() {
    let dir = crate::test_support::tempdir().unwrap();
    let path = dir.path().join("new-session.jsonl");
    let cursor = prepare_input("omp", "new-session", "conversation", Some(&path)).unwrap();
    fs::write(&path, omp_header("other-session", dir.path())).unwrap();
    assert!(
        read(
            "omp",
            "new-session",
            "conversation",
            Some(&path),
            Some(&cursor)
        )
        .is_err()
    );
    assert!(prepare_input("omp", "new-session", "conversation", Some(&path)).is_err());
    fs::write(&path, b"{invalid\n").unwrap();
    assert!(prepare_input("omp", "new-session", "conversation", Some(&path)).is_err());
}

fn omp_header(id: &str, cwd: &Path) -> String {
    format!("{}\n", json!({"type":"session","id":id,"cwd":cwd}))
}

fn omp_message(id: Option<&str>, stop: &str, content: Value) -> String {
    let mut value = json!({
        "type":"message",
        "message":{"role":"assistant","stopReason":stop,"content":content},
    });
    if let Some(id) = id {
        value["id"] = json!(id);
    }
    format!("{value}\n")
}

fn omp_tool_result(id: &str, content: Value) -> String {
    format!(
        "{}\n",
        json!({
            "type":"message",
            "id":id,
            "message":{"role":"toolResult","toolName":"read","content":content}
        })
    )
}

#[test]
fn final_reference_multipart_restart_and_exact_identity() {
    let dir = crate::test_support::tempdir().unwrap();
    for provider in ["omp", "codex"] {
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        let header = if provider == "omp" {
            omp_header("final-reference", dir.path())
        } else {
            codex_header("final-reference", dir.path())
        };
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
        let record = if provider == "omp" {
            omp_message(
                Some("full-final"),
                "stop",
                json!([
                    {"type":"thinking","thinking":"PRIVATE_REASONING"},
                    {"type":"text","text":text}
                ]),
            )
        } else {
            codex_message(
                Some("full-final"),
                "final_answer",
                json!([
                    {"type":"reasoning","text":"PRIVATE_REASONING"},
                    {"type":"output_text","text":text}
                ]),
            )
        };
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
}

#[test]
fn final_reference_omp_rewrite_and_missing_image_blob() {
    let dir = crate::test_support::tempdir().unwrap();
    let path = dir.path().join("session.jsonl");
    let header = omp_header("rewrite-final", dir.path());
    fs::write(&path, &header).unwrap();
    let base = read("omp", "rewrite-final", "conversation", Some(&path), None).unwrap();
    let record = omp_message(
        Some("exact"),
        "stop",
        json!([{"type":"text","text":"Full final"}]),
    );
    fs::write(&path, format!("{header}{record}")).unwrap();
    let delivered = read(
        "omp",
        "rewrite-final",
        "conversation",
        Some(&path),
        Some(&base.cursor),
    )
    .unwrap();
    let mut reference = delivered.messages[0].final_reference.clone().unwrap();
    let replacement = dir.path().join("replacement");
    fs::write(&replacement, format!("{header}{}{record}", progress_user())).unwrap();
    fs::rename(&replacement, &path).unwrap();
    assert_eq!(read_final(&reference).unwrap(), "Full final");
    fs::write(&path, format!("{header}{record}{record}")).unwrap();
    assert!(read_final(&reference).is_err());
    // Deliberately unavailable image data must not be opened by text-only
    // rereads, even when the exact final has an explicit image block.
    let with_image = omp_message(
        Some("exact"),
        "stop",
        json!([
            {"type":"text","text":"Full final"},
            {"type":"image","mimeType":"image/png","data":"blob:missing"}
        ]),
    );
    reference.digest = record_digest(&reference, with_image.as_bytes());
    fs::write(&path, format!("{header}{with_image}")).unwrap();
    assert_eq!(read_final(&reference).unwrap(), "Full final");
    fs::write(
        &path,
        format!("{}{with_image}", omp_header("wrong", dir.path())),
    )
    .unwrap();
    assert!(read_final(&reference).is_err());
}

#[test]
fn final_reference_large_transcript_and_newer_partial_append() {
    let dir = crate::test_support::tempdir().unwrap();
    for provider in ["omp", "codex"] {
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        let header = if provider == "omp" {
            omp_header("large-final", dir.path())
        } else {
            codex_header("large-final", dir.path())
        };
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
        let record = if provider == "omp" {
            omp_message(
                Some("target"),
                "stop",
                json!([{"type":"text","text":"Exact full final"}]),
            )
        } else {
            codex_message(
                Some("target"),
                "final_answer",
                json!([{"type":"output_text","text":"Exact full final"}]),
            )
        };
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
        if provider == "omp" {
            let replacement = dir.path().join("large-replacement");
            fs::write(
                &replacement,
                format!(
                    "{header}{padding}{}{record}{{\"type\":\"unfinished",
                    progress_user()
                ),
            )
            .unwrap();
            fs::rename(&replacement, file.path()).unwrap();
            assert_eq!(read_final(reference).unwrap(), "Exact full final");
            fs::write(file.path(), format!("{header}{padding}{record}{record}")).unwrap();
            assert!(read_final(reference).is_err());
        }
    }
}

#[test]
fn final_reference_rejects_oversized_full_text_without_partial_reference() {
    let dir = crate::test_support::tempdir().unwrap();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    write!(file, "{}", omp_header("too-long", dir.path())).unwrap();
    let mut cursor = read("omp", "too-long", "conversation", Some(file.path()), None)
        .unwrap()
        .cursor;
    let text = "x".repeat(MAX_FINAL_TEXT_BYTES + 1);
    write!(
        file,
        "{}",
        omp_message(
            Some("oversized"),
            "stop",
            json!([{"type":"text","text":text}])
        )
    )
    .unwrap();
    let mut delivered = String::new();
    loop {
        let result = read(
            "omp",
            "too-long",
            "conversation",
            Some(file.path()),
            Some(&cursor),
        )
        .unwrap();
        for message in result.messages {
            if result.has_more {
                assert!(message.final_reference.is_none());
            } else {
                let reference = message.final_reference.as_ref().unwrap();
                assert!(read_final(reference).is_err());
            }
            delivered.push_str(&message.text);
        }
        cursor = result.cursor;
        if !result.has_more {
            break;
        }
    }
    assert_eq!(delivered, text);
}

fn progress_user() -> String {
    format!(
        "{}\n",
        json!({"type":"message","message":{"role":"user","content":"PRIVATE_PROMPT"}})
    )
}

fn progress_comment(text: &str) -> String {
    omp_message(
        None,
        "toolUse",
        json!([
            {"type":"thinking","thinking":"PRIVATE_REASONING"},
            {"type":"text","text":text},
            {"type":"toolCall","arguments":{"text":"PRIVATE_ARGUMENTS"}}
        ]),
    )
}

#[test]
fn progress_content_selection_preserves_order_and_excludes_private_payloads() {
    for provider in ["omp", "codex"] {
        for commentary in [false, true] {
            for reasoning in [false, true] {
                let dir = crate::test_support::tempdir().unwrap();
                let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
                if provider == "omp" {
                    write!(
                        file,
                        "{}{}",
                        omp_header("selection", dir.path()),
                        progress_user()
                    )
                    .unwrap();
                    write!(file, "{}", omp_message(None, "toolUse", json!([
                            {"type":"text","text":"Before"},
                            {"type":"thinking","thinking":"Consider","signature":"PRIVATE_SIGNATURE"},
                            {"type":"redacted_thinking","data":"PRIVATE_REDACTED"},
                            {"type":"encrypted_thinking","thinking":"PRIVATE_ENCRYPTED"},
                            {"type":"text","text":"After"},
                            {"type":"toolCall","arguments":{"thinking":"PRIVATE_ARGS"}}
                        ]))).unwrap();
                    write!(
                        file,
                        "{}",
                        omp_tool_result(
                            "tool",
                            json!([
                                {"type":"thinking","thinking":"PRIVATE_OUTPUT"}
                            ])
                        )
                    )
                    .unwrap();
                } else {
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
                }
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
                let expected = if provider == "omp" && commentary && !reasoning {
                    "\n\nBeforeAfter"
                } else {
                    expected
                };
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
                if provider == "codex" {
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
    }
}

#[test]
fn progress_omp_completed_reasoning_precedes_close_without_final_text_or_strays() {
    for stop in ["stop", "length"] {
        let dir = crate::test_support::tempdir().unwrap();
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        write!(
            file,
            "{}{}",
            omp_header("completed", dir.path()),
            progress_user()
        )
        .unwrap();
        let base = read_progress(
            "omp",
            "completed",
            "conversation",
            Some(file.path()),
            None,
            false,
            ProgressContent::default(),
        )
        .unwrap();
        for rejected in ["error", "aborted"] {
            write!(
                file,
                "{}",
                omp_message(
                    None,
                    rejected,
                    json!([
                        {"type":"thinking","thinking":"PRIVATE_FAILED"},
                        {"type":"text","text":"PRIVATE_FAILED"}
                    ])
                )
            )
            .unwrap();
        }
        write!(
            file,
            "{}",
            omp_message(
                None,
                stop,
                json!([
                    {"type":"thinking","thinking":"Completed reasoning"},
                    {"type":"text","text":"Separate final"},
                    {"type":"thinking","thinking":"Last reasoning"}
                ])
            )
        )
        .unwrap();
        write!(file, "{}", progress_comment("PRIVATE_STRAY")).unwrap();
        write!(
            file,
            "{}",
            omp_message(
                None,
                stop,
                json!([
                    {"type":"thinking","thinking":"PRIVATE_LATE_FINAL"}
                ])
            )
        )
        .unwrap();
        let result = read_progress(
            "omp",
            "completed",
            "conversation",
            Some(file.path()),
            Some(&base.cursor),
            false,
            ProgressContent::default(),
        )
        .unwrap();
        assert_eq!(result.text, "\n\n> Completed reasoning\n\n> Last reasoning");
        assert!(decode_progress_cursor(&result.cursor).unwrap().closed);
        let recovered = read_progress(
            "omp",
            "completed",
            "conversation",
            Some(file.path()),
            None,
            true,
            ProgressContent::default(),
        )
        .unwrap();
        assert_eq!(recovered.text, result.text);
        write!(file, "{}", progress_user()).unwrap();
        write!(file, "{}", progress_comment("Next turn")).unwrap();
        let next = read_progress(
            "omp",
            "completed",
            "conversation",
            Some(file.path()),
            Some(&result.cursor),
            false,
            ProgressContent::default(),
        )
        .unwrap();
        assert_eq!(next.text, "\n\n> PRIVATE_REASONING\n\nNext turn");
        assert_ne!(next.turn_id, result.turn_id);
    }
}

#[test]
fn progress_tool_calls_are_one_line_summaries_and_never_output() {
    let selected = ProgressContent {
        commentary: true,
        reasoning: false,
        tool_calls: true,
        separate_responses: false,
    };
    let dir = crate::test_support::tempdir().unwrap();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    write!(
        file,
        "{}{}",
        omp_header("tools", dir.path()),
        progress_user()
    )
    .unwrap();
    write!(file, "{}", omp_message(None, "toolUse", json!([
            {"type":"text","text":"Checking"},
            {"type":"toolCall","id":"a","name":"bash","arguments":{"command":"cargo test\n--locked"}},
            {"type":"toolCall","id":"b","name":"read","intent":"Reading the router","arguments":{"path":"src/router.rs"}}
        ]))).unwrap();
    write!(
        file,
        "{}",
        omp_tool_result("a", json!([{"type":"text","text":"PRIVATE_OUTPUT"}]))
    )
    .unwrap();
    let omp = read_progress(
        "omp",
        "tools",
        "conversation",
        Some(file.path()),
        None,
        true,
        selected,
    )
    .unwrap();
    assert_eq!(
        omp.text,
        "\n\nChecking\n\n⏺ Bash(cargo test)\n\n⏺ Read(Reading the router)"
    );
    let hidden = read_progress(
        "omp",
        "tools",
        "conversation",
        Some(file.path()),
        None,
        true,
        ProgressContent::default(),
    )
    .unwrap();
    assert_eq!(hidden.text, "\n\nChecking", "off by default");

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

#[test]
fn progress_lists_the_turns_open_tool_calls_or_its_newest_done() {
    let call = |name: &str, detail: &str| ToolCall {
        name: name.into(),
        detail: Some(detail.into()),
        done: false,
    };
    let done = |name: &str, detail: &str| ToolCall {
        done: true,
        ..call(name, detail)
    };
    let dir = crate::test_support::tempdir().unwrap();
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
    write!(
        file,
        "{}{}",
        omp_header("open", dir.path()),
        progress_user()
    )
    .unwrap();
    write!(file, "{}", omp_message(None, "toolUse", json!([
            {"type":"toolCall","id":"a","name":"bash","arguments":{"command":"cargo test"}},
            {"type":"toolCall","id":"b","name":"read","intent":"Reading the router","arguments":{"path":"src/router.rs"}}
        ]))).unwrap();
    let first = read(file.path(), "omp", "open", None);
    assert_eq!(
        first.tools,
        [
            call("Bash", "cargo test"),
            call("Read", "Reading the router")
        ],
        "whatever content is picked"
    );
    let mut answer: Value = serde_json::from_str(&omp_tool_result(
        "r",
        json!([{"type":"text","text":"PRIVATE_OUTPUT"}]),
    ))
    .unwrap();
    answer["message"]["toolCallId"] = json!("a");
    writeln!(file, "{answer}").unwrap();
    let next = read(file.path(), "omp", "open", Some(&first.cursor));
    assert_eq!(next.tools, [call("Read", "Reading the router")]);
    let still = read(file.path(), "omp", "open", Some(&next.cursor));
    assert_eq!(still.tools, next.tools, "an unchanged poll keeps them");
    answer["message"]["toolCallId"] = json!("b");
    writeln!(file, "{answer}").unwrap();
    let thinking = read(file.path(), "omp", "open", Some(&still.cursor));
    assert_eq!(
        thinking.tools,
        [done("Read", "Reading the router")],
        "with none open, the newest stays until the next"
    );
    let still = read(file.path(), "omp", "open", Some(&thinking.cursor));
    assert_eq!(still.tools, thinking.tools);
    write!(
        file,
        "{}",
        omp_message(None, "stop", json!([{"type":"text","text":"Done"}]))
    )
    .unwrap();
    assert!(
        read(file.path(), "omp", "open", Some(&still.cursor))
            .tools
            .is_empty(),
        "the turn ended"
    );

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

    let claude = crate::test_support::tempdir().unwrap();
    let (path, mut file) = claude_file(claude.path());
    let base = read(&path, "claude", CLAUDE_SESSION, None);
    assert!(base.tools.is_empty());
    writeln!(file, "{}", claude_record(claude.path(), "step", "assistant", "tool_use",
            json!([{"type":"tool_use","id":"toolu_1","name":"Bash","input":{"command":"cargo build"}}]))).unwrap();
    let running = read(&path, "claude", CLAUDE_SESSION, Some(&base.cursor));
    assert_eq!(running.tools, [call("Bash", "cargo build")]);
    writeln!(
        file,
        "{}",
        claude_record(
            claude.path(),
            "tool",
            "user",
            "",
            json!([{"type":"tool_result","tool_use_id":"toolu_1","content":"PRIVATE_OUTPUT"}])
        )
    )
    .unwrap();
    assert_eq!(
        read(&path, "claude", CLAUDE_SESSION, Some(&running.cursor)).tools,
        [done("Bash", "cargo build")]
    );
}

#[test]
fn subagents_calls_join_the_agents_own_newest_last() {
    let call = |name: &str, done: bool| ToolCall {
        name: name.into(),
        detail: Some("x".into()),
        done,
    };
    let done = |name: &str, _: &str| call(name, true);
    let calls = |names: &[&str]| {
        names
            .iter()
            .map(|name| call(name, false))
            .collect::<Vec<_>>()
    };
    // Open calls: the agent's, then its subagents', the newest four.
    assert_eq!(
        with_subagent_tools(calls(&["Agent"]), calls(&["Bash", "Read"])),
        calls(&["Agent", "Bash", "Read"])
    );
    assert_eq!(
        with_subagent_tools(calls(&["A", "B"]), calls(&["C", "D", "E"])),
        calls(&["B", "C", "D", "E"])
    );
    // An open call outranks any done one.
    assert_eq!(
        with_subagent_tools(vec![done("Edit", "x")], calls(&["Bash"])),
        calls(&["Bash"])
    );
    assert_eq!(
        with_subagent_tools(calls(&["Bash"]), vec![done("Read", "x")]),
        calls(&["Bash"])
    );
    // With none open, the agent's own last call, else a subagent's.
    assert_eq!(
        with_subagent_tools(vec![done("Edit", "x")], vec![done("Read", "x")]),
        [done("Edit", "x")]
    );
    assert_eq!(
        with_subagent_tools(Vec::new(), vec![done("Read", "x")]),
        [done("Read", "x")]
    );
    assert!(with_subagent_tools(Vec::new(), Vec::new()).is_empty());
}

#[test]
fn progress_marks_each_separate_response_when_asked() {
    let dir = crate::test_support::tempdir().unwrap();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    write!(
        file,
        "{}{}",
        omp_header("separate", dir.path()),
        progress_user()
    )
    .unwrap();
    for text in ["First look", "Then a fix\n\nwith two paragraphs"] {
        write!(
            file,
            "{}",
            omp_message(
                None,
                "toolUse",
                json!([
                    {"type":"text","text":text},
                    {"type":"toolCall","id":"a","name":"bash","arguments":{"command":"ls"}}
                ])
            )
        )
        .unwrap();
    }
    let read = |separate_responses| {
        read_progress(
            "omp",
            "separate",
            "conversation",
            Some(file.path()),
            None,
            true,
            ProgressContent {
                separate_responses,
                ..ProgressContent::default()
            },
        )
        .unwrap()
        .text
    };
    assert_eq!(
        read(true),
        "\n\n\u{2029}First look\n\n\u{2029}Then a fix\n\nwith two paragraphs"
    );
    assert_eq!(
        read(false),
        "\n\nFirst look\n\nThen a fix\n\nwith two paragraphs"
    );
}

#[test]
fn separated_progress_marks_each_thinking_block_as_its_own_response() {
    let dir = crate::test_support::tempdir().unwrap();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    write!(
        file,
        "{}{}",
        omp_header("thinking", dir.path()),
        progress_user()
    )
    .unwrap();
    write!(
            file,
            "{}",
            omp_message(
                None,
                "toolUse",
                json!([
                    {"type":"thinking","thinking":"Weigh it\n\n> carefully\u{FDD0}","signature":"PRIVATE_SIGNATURE"},
                    {"type":"redacted_thinking","data":"PRIVATE_REDACTED"},
                    {"type":"encrypted_thinking","thinking":"PRIVATE_ENCRYPTED"},
                    {"type":"text","text":"Looking\u{FDD0} now"},
                    {"type":"thinking","thinking":"Then this"},
                    {"type":"toolCall","id":"a","name":"bash","arguments":{"command":"ls \u{FDD0}x"}}
                ])
            )
        )
        .unwrap();
    let read = |separate_responses, reasoning| {
        read_progress(
            "omp",
            "thinking",
            "conversation",
            Some(file.path()),
            None,
            true,
            ProgressContent {
                commentary: true,
                reasoning,
                tool_calls: true,
                separate_responses,
            },
        )
        .unwrap()
        .text
    };
    assert_eq!(
        read(true, true),
        "\n\n\u{2029}\u{FDD0}Weigh it\n\n> carefully\u{2029}\n\n\u{2029}Looking now\n\n\u{2029}\u{FDD0}Then this\u{2029}\n\n⏺ Bash(ls x)"
    );
    assert_eq!(read(true, false), "\n\n\u{2029}Looking now\n\n⏺ Bash(ls x)");
    // Without separate responses, reasoning stays quoted as before.
    assert_eq!(
        read(false, true),
        "\n\n> Weigh it\n> \n> > carefully\n\nLooking now\n\n> Then this\n\n⏺ Bash(ls x)"
    );
    for text in [read(true, true), read(false, true)] {
        assert!(!text.contains("PRIVATE"), "{text:?}");
    }
}

#[test]
fn progress_disabled_content_consumes_records_before_enabling() {
    let dir = crate::test_support::tempdir().unwrap();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    write!(
        file,
        "{}{}",
        omp_header("disabled", dir.path()),
        progress_user()
    )
    .unwrap();
    let disabled = ProgressContent {
        commentary: false,
        reasoning: false,
        tool_calls: false,
        separate_responses: false,
    };
    let base = read_progress(
        "omp",
        "disabled",
        "conversation",
        Some(file.path()),
        None,
        false,
        disabled,
    )
    .unwrap();
    write!(file, "{}", progress_comment("Skipped commentary")).unwrap();
    let consumed = read_progress(
        "omp",
        "disabled",
        "conversation",
        Some(file.path()),
        Some(&base.cursor),
        false,
        disabled,
    )
    .unwrap();
    assert!(consumed.text.is_empty());
    assert!(
        decode_progress_cursor(&consumed.cursor).unwrap().offset
            > decode_progress_cursor(&base.cursor).unwrap().offset
    );
    write!(
        file,
        "{}",
        omp_message(
            None,
            "toolUse",
            json!([
                {"type":"thinking","thinking":"New reasoning"},
                {"type":"text","text":"New commentary"}
            ])
        )
    )
    .unwrap();
    let enabled = read_progress(
        "omp",
        "disabled",
        "conversation",
        Some(file.path()),
        Some(&consumed.cursor),
        false,
        ProgressContent::default(),
    )
    .unwrap();
    assert_eq!(enabled.text, "\n\n> New reasoning\n\nNew commentary");
}

#[test]
fn progress_quotes_all_reasoning_lines_without_absorbing_commentary() {
    let mut text = String::new();
    append_progress_reasoning(&mut text, "First line\n\n**Second paragraph**\n");
    append_progress_suffix(&mut text, "\n\nVisible commentary");
    assert_eq!(
        text,
        "\n\n> First line\n> \n> **Second paragraph**\n> \n\nVisible commentary"
    );
}

#[test]
fn progress_quote_tail_stays_bounded_with_unicode_and_many_lines() {
    for part in [
        format!("{}newest", "界".repeat(MAX_PROGRESS_TEXT_BYTES)),
        format!("{}newest", "界\n".repeat(MAX_PROGRESS_TEXT_BYTES)),
    ] {
        let mut text = String::from("Earlier commentary");
        append_progress_reasoning(&mut text, &part);
        assert!(text.starts_with("\n\n> "));
        assert!(text.ends_with("newest"));
        assert!(text.len() <= MAX_PROGRESS_TEXT_BYTES);
        assert!(!text.contains("Earlier"));
        for line in text.trim_start_matches('\n').split('\n') {
            assert!(line.starts_with("> "));
        }
    }
}

#[test]
fn progress_omp_replacement_header_alone_never_proves_continuity() {
    let dir = crate::test_support::tempdir().unwrap();
    let path = dir.path().join("session.jsonl");
    let header = omp_header("header-only", dir.path());
    fs::write(&path, &header).unwrap();
    let progress = read_progress(
        "omp",
        "header-only",
        "conversation",
        Some(&path),
        None,
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
        },
    )
    .unwrap();
    let finals = read("omp", "header-only", "conversation", Some(&path), None).unwrap();
    let replacement = dir.path().join("replacement");
    fs::write(
        &replacement,
        format!(
            "{header}{}{}{}",
            progress_user(),
            progress_comment("Do not replay"),
            omp_message(
                Some("old-final"),
                "stop",
                json!([{"type":"text","text":"Do not replay"}])
            ),
        ),
    )
    .unwrap();
    fs::rename(replacement, &path).unwrap();
    let next = read_progress(
        "omp",
        "header-only",
        "conversation",
        Some(&path),
        Some(&progress.cursor),
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
        },
    )
    .unwrap();
    let reply = read(
        "omp",
        "header-only",
        "conversation",
        Some(&path),
        Some(&finals.cursor),
    )
    .unwrap();
    assert!(next.reset && next.text.is_empty());
    assert!(reply.reset && reply.messages.is_empty());
}

#[test]
fn progress_omp_rewrite_requires_unique_consumed_record_continuity() {
    for ambiguous in [false, true] {
        let dir = crate::test_support::tempdir().unwrap();
        let path = dir.path().join("session.jsonl");
        let header = omp_header("rewrite", dir.path());
        let first = omp_message(
            Some("known-record"),
            "toolUse",
            json!([{"type":"text","text":"First update"}]),
        );
        fs::write(&path, format!("{header}{}{first}", progress_user())).unwrap();
        let progress = read_progress(
            "omp",
            "rewrite",
            "conversation",
            Some(&path),
            None,
            true,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        let finals = read("omp", "rewrite", "conversation", Some(&path), None).unwrap();
        let replacement = dir.path().join("replacement");
        fs::write(
            &replacement,
            format!(
                "{header}{{\"type\":\"custom\",\"id\":\"metadata\"}}\n{}{first}{}{}{}",
                progress_user(),
                if ambiguous { first.as_str() } else { "" },
                progress_comment("Later update"),
                omp_message(
                    Some("new-final"),
                    "stop",
                    json!([{"type":"text","text":"Separate final"}])
                ),
            ),
        )
        .unwrap();
        fs::rename(replacement, &path).unwrap();
        let next = read_progress(
            "omp",
            "rewrite",
            "conversation",
            Some(&path),
            Some(&progress.cursor),
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .unwrap();
        let reply = read(
            "omp",
            "rewrite",
            "conversation",
            Some(&path),
            Some(&finals.cursor),
        )
        .unwrap();
        if ambiguous {
            assert!(next.reset && next.text.is_empty());
            assert!(reply.reset && reply.messages.is_empty());
        } else {
            assert!(!next.reset);
            assert_eq!(next.text, "\n\nLater update");
            assert_eq!(next.turn_id, progress.turn_id);
            assert!(!reply.reset);
            assert_eq!(
                reply
                    .messages
                    .iter()
                    .map(|message| message.text.as_str())
                    .collect::<Vec<_>>(),
                ["Separate final"]
            );
            let unchanged = read(
                "omp",
                "rewrite",
                "conversation",
                Some(&path),
                Some(&reply.cursor),
            )
            .unwrap();
            assert!(unchanged.messages.is_empty());
        }
    }
}

#[test]
fn progress_new_run_recovers_latest_commentary_from_late_transcript() {
    let dir = crate::test_support::tempdir().unwrap();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    write!(
        file,
        "{}{}{}{}{}{}",
        omp_header("late-progress", dir.path()),
        progress_user(),
        progress_comment("Earlier turn"),
        omp_message(
            None,
            "stop",
            json!([{"type":"text","text":"Earlier final"}])
        ),
        progress_user(),
        progress_comment("Current visible update"),
    )
    .unwrap();
    let baseline = read_progress(
        "omp",
        "late-progress",
        "conversation",
        Some(file.path()),
        None,
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
        },
    )
    .unwrap();
    assert!(baseline.text.is_empty());
    let current = read_progress(
        "omp",
        "late-progress",
        "conversation",
        Some(file.path()),
        None,
        true,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
        },
    )
    .unwrap();
    assert_eq!(current.text, "\n\nCurrent visible update");
    write!(file, "{}", progress_comment("Next visible update")).unwrap();
    let next = read_progress(
        "omp",
        "late-progress",
        "conversation",
        Some(file.path()),
        Some(&current.cursor),
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
        },
    )
    .unwrap();
    assert_eq!(next.text, "\n\nNext visible update");
}

#[test]
fn progress_continues_through_omp_tool_only_steps_without_exporting_payloads() {
    let dir = crate::test_support::tempdir().unwrap();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    write!(
        file,
        "{}{}",
        omp_header("tool-progress", dir.path()),
        progress_user()
    )
    .unwrap();
    let base = read_progress(
        "omp",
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
        },
    )
    .unwrap();
    write!(file, "{}", progress_comment("First commentary")).unwrap();
    let first = read_progress(
        "omp",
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
        },
    )
    .unwrap();
    assert_eq!(first.text, "\n\nFirst commentary");
    for (name, failed) in [("read", false), ("write", true)] {
        write!(file, "{}", omp_message(None, "toolUse", json!([
                {"type":"thinking","thinking":"PRIVATE_REASONING"},
                {"type":"toolCall","id":"call","name":name,"arguments":{"path":"PRIVATE_ARGUMENT"}},
            ]))).unwrap();
        writeln!(
            file,
            "{}",
            json!({"type":"message","message":{
                "role":"toolResult","toolName":name,"toolCallId":"call","isError":failed,
                "content":[{"type":"text","text":"PRIVATE_OUTPUT"}],
            }})
        )
        .unwrap();
    }
    let tools = read_progress(
        "omp",
        "tool-progress",
        "conversation",
        Some(file.path()),
        Some(&first.cursor),
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
        },
    )
    .unwrap();
    assert!(tools.text.is_empty());
    assert_eq!(tools.turn_id, first.turn_id);
    write!(file, "{}", progress_comment("Continued commentary")).unwrap();
    let continued = read_progress(
        "omp",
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
        },
    )
    .unwrap();
    assert_eq!(continued.text, "\n\nContinued commentary");
    write!(
        file,
        "{}",
        omp_message(
            None,
            "stop",
            json!([{"type":"text","text":"Separate final"}])
        )
    )
    .unwrap();
    let final_update = read_progress(
        "omp",
        "tool-progress",
        "conversation",
        Some(file.path()),
        Some(&continued.cursor),
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
        },
    )
    .unwrap();
    assert!(final_update.text.is_empty());
    let decoded =
        |cursor: &str| String::from_utf8(URL_SAFE_NO_PAD.decode(cursor).unwrap()).unwrap();
    // Mid-turn the cursor holds only the newest call's summary, as `tools` shows it.
    let mid = decoded(&tools.cursor);
    assert!(!mid.contains("PRIVATE_REASONING") && !mid.contains("PRIVATE_OUTPUT"));
    assert!(tools.tools.len() == 1 && tools.tools[0].done);
    assert!(!decoded(&final_update.cursor).contains("PRIVATE"));
}

#[test]
fn progress_codex_excludes_function_activity_arguments_and_output() {
    let dir = crate::test_support::tempdir().unwrap();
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
        },
    )
    .unwrap();
    assert!(unchanged.text.is_empty());
}

#[test]
fn progress_omp_exports_only_proven_commentary_and_keeps_finals_independent() {
    let dir = crate::test_support::tempdir().unwrap();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    write!(
        file,
        "{}{}",
        omp_header("progress", dir.path()),
        progress_user()
    )
    .unwrap();
    let base = read_progress(
        "omp",
        "progress",
        "conversation",
        Some(file.path()),
        None,
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
        },
    )
    .unwrap();
    let final_base = read("omp", "progress", "conversation", Some(file.path()), None).unwrap();
    for role in ["toolResult", "developer", "bashExecution"] {
        writeln!(file, "{}", json!({"type":"message","message":{"role":role,"stopReason":"toolUse","content":[{"type":"text","text":"PRIVATE_ROLE"}]}})).unwrap();
    }
    for stop in ["error", "aborted", "unknown"] {
        write!(
            file,
            "{}",
            omp_message(None, stop, json!([{"type":"text","text":"PRIVATE_STOP"}]))
        )
        .unwrap();
    }
    write!(file, "{}", progress_comment("Visible update")).unwrap();
    writeln!(file, "{}", json!({"type":"message","message":{"role":"assistant","content":[
            {"type":"text","text":"Tool-bearing update"}, {"type":"toolCall","arguments":{"text":"PRIVATE_ARGUMENTS"}}
        ]}})).unwrap();
    write!(
        file,
        "{}",
        omp_message(
            None,
            "length",
            json!([
                {"type":"text","text":"Separate final"},
                {"type":"toolCall","arguments":{"text":"PRIVATE_FINAL_TOOL"}}
            ])
        )
    )
    .unwrap();
    let result = read_progress(
        "omp",
        "progress",
        "conversation",
        Some(file.path()),
        Some(&base.cursor),
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
        },
    )
    .unwrap();
    assert_eq!(result.text, "\n\nVisible update\n\nTool-bearing update");
    assert_eq!(result.turn_id, base.turn_id);
    let decoded = String::from_utf8(URL_SAFE_NO_PAD.decode(&result.cursor).unwrap()).unwrap();
    assert!(!decoded.contains("PRIVATE"));
    assert!(!decoded.contains("Visible update"));
    let finals = read(
        "omp",
        "progress",
        "conversation",
        Some(file.path()),
        Some(&final_base.cursor),
    )
    .unwrap();
    assert_eq!(
        finals
            .messages
            .iter()
            .map(|message| message.text.as_str())
            .collect::<Vec<_>>(),
        ["Separate final"]
    );
    let again = read_progress(
        "omp",
        "progress",
        "conversation",
        Some(file.path()),
        Some(&result.cursor),
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
        },
    )
    .unwrap();
    assert!(again.text.is_empty());
    assert_eq!(again.cursor, result.cursor);
}

#[test]
fn progress_baseline_does_not_replay_partial_records_and_new_partials_wait() {
    let dir = crate::test_support::tempdir().unwrap();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    let historical = progress_comment("Historical partial");
    write!(
        file,
        "{}{}{}",
        omp_header("partial-progress", dir.path()),
        progress_user(),
        &historical[..historical.len() - 1]
    )
    .unwrap();
    let base = read_progress(
        "omp",
        "partial-progress",
        "conversation",
        Some(file.path()),
        None,
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
        },
    )
    .unwrap();
    assert!(base.text.is_empty());
    assert!(base.turn_id.is_some());
    writeln!(file).unwrap();
    let committed = read_progress(
        "omp",
        "partial-progress",
        "conversation",
        Some(file.path()),
        Some(&base.cursor),
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
        },
    )
    .unwrap();
    assert!(committed.text.is_empty());
    let record = progress_comment("New complete commentary");
    write!(file, "{}", &record[..record.len() - 1]).unwrap();
    let pending = read_progress(
        "omp",
        "partial-progress",
        "conversation",
        Some(file.path()),
        Some(&committed.cursor),
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
        },
    )
    .unwrap();
    assert!(pending.text.is_empty());
    assert_eq!(pending.cursor, committed.cursor);
    writeln!(file).unwrap();
    let ready = read_progress(
        "omp",
        "partial-progress",
        "conversation",
        Some(file.path()),
        Some(&pending.cursor),
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
        },
    )
    .unwrap();
    assert_eq!(ready.text, "\n\nNew complete commentary");
}

#[test]
fn progress_user_and_steering_boundaries_drop_previous_reply_text() {
    let dir = crate::test_support::tempdir().unwrap();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    write!(
        file,
        "{}{}",
        omp_header("turns-progress", dir.path()),
        progress_user()
    )
    .unwrap();
    let base = read_progress(
        "omp",
        "turns-progress",
        "conversation",
        Some(file.path()),
        None,
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
        },
    )
    .unwrap();
    write!(
        file,
        "{}{}{}",
        progress_comment("Old turn"),
        progress_user(),
        progress_comment("New turn")
    )
    .unwrap();
    writeln!(file, "{}", json!({"type":"message","message":{"role":"user","steering":true,"content":"PRIVATE_STEER"}})).unwrap();
    write!(file, "{}", progress_comment("Steered reply")).unwrap();
    let result = read_progress(
        "omp",
        "turns-progress",
        "conversation",
        Some(file.path()),
        Some(&base.cursor),
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
        },
    )
    .unwrap();
    assert_ne!(result.turn_id, base.turn_id);
    assert_eq!(result.text, "\n\nSteered reply");
    write!(file, "{}", progress_user()).unwrap();
    let next = read_progress(
        "omp",
        "turns-progress",
        "conversation",
        Some(file.path()),
        Some(&result.cursor),
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
        },
    )
    .unwrap();
    assert_ne!(next.turn_id, result.turn_id);
    assert!(next.text.is_empty());
}

#[test]
fn progress_codex_uses_explicit_turns_and_never_reasoning_or_event_duplicates() {
    let dir = crate::test_support::tempdir().unwrap();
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
        },
    )
    .unwrap();
    assert!(finished.text.is_empty());
}

#[test]
fn progress_replacement_truncation_and_session_change_rebaseline_without_replay() {
    let dir = crate::test_support::tempdir().unwrap();
    let path = dir.path().join("progress.jsonl");
    fs::write(
        &path,
        format!(
            "{}{}{}",
            omp_header("reset-progress", dir.path()),
            progress_user(),
            progress_comment("Old historical text")
        ),
    )
    .unwrap();
    let base = read_progress(
        "omp",
        "reset-progress",
        "conversation",
        Some(&path),
        None,
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
        },
    )
    .unwrap();
    fs::write(
        &path,
        format!(
            "{}{}",
            omp_header("reset-progress", dir.path()),
            progress_user()
        ),
    )
    .unwrap();
    let truncated = read_progress(
        "omp",
        "reset-progress",
        "conversation",
        Some(&path),
        Some(&base.cursor),
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
        },
    )
    .unwrap();
    assert!(truncated.reset);
    assert!(truncated.text.is_empty());
    let replacement = dir.path().join("replacement");
    fs::write(
        &replacement,
        format!(
            "{}{}{}",
            omp_header("reset-progress", dir.path()),
            progress_user(),
            progress_comment("Replacement history")
        ),
    )
    .unwrap();
    fs::rename(&replacement, &path).unwrap();
    let replaced = read_progress(
        "omp",
        "reset-progress",
        "conversation",
        Some(&path),
        Some(&truncated.cursor),
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
        },
    )
    .unwrap();
    assert!(replaced.reset);
    assert!(replaced.text.is_empty());
    fs::write(
        &path,
        format!(
            "{}{}{}",
            omp_header("new-session", dir.path()),
            progress_user(),
            progress_comment("New session history")
        ),
    )
    .unwrap();
    let changed = read_progress(
        "omp",
        "new-session",
        "new-conversation",
        Some(&path),
        Some(&replaced.cursor),
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
        },
    )
    .unwrap();
    assert!(changed.reset);
    assert!(changed.text.is_empty());
}

#[test]
fn progress_bounds_unicode_tail_and_fails_closed_without_turn_metadata() {
    let dir = crate::test_support::tempdir().unwrap();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    write!(file, "{}", omp_header("bounded-progress", dir.path())).unwrap();
    let base = read_progress(
        "omp",
        "bounded-progress",
        "conversation",
        Some(file.path()),
        None,
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
        },
    )
    .unwrap();
    write!(file, "{}", progress_comment("No trustworthy turn")).unwrap();
    let unknown = read_progress(
        "omp",
        "bounded-progress",
        "conversation",
        Some(file.path()),
        Some(&base.cursor),
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
        },
    )
    .unwrap();
    assert!(unknown.text.is_empty());
    assert!(unknown.turn_id.is_none());
    write!(
        file,
        "{}{}",
        progress_user(),
        progress_comment(&format!("{}newest", "界".repeat(MAX_PROGRESS_TEXT_BYTES)))
    )
    .unwrap();
    let result = read_progress(
        "omp",
        "bounded-progress",
        "conversation",
        Some(file.path()),
        Some(&unknown.cursor),
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
        },
    )
    .unwrap();
    assert_eq!(
        result.text,
        format!("{}newest", "界".repeat((MAX_PROGRESS_TEXT_BYTES - 6) / 3))
    );
    let unsupported = read_progress(
        "opencode",
        "",
        "",
        None,
        Some("invalid"),
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
        },
    )
    .unwrap();
    assert!(!unsupported.supported);
    assert!(unsupported.text.is_empty());
}

#[test]
fn progress_read_errors_do_not_consume_final_messages() {
    let dir = crate::test_support::tempdir().unwrap();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    write!(file, "{}", omp_header("independent-progress", dir.path())).unwrap();
    let base = read(
        "omp",
        "independent-progress",
        "conversation",
        Some(file.path()),
        None,
    )
    .unwrap();
    write!(
        file,
        "{}",
        omp_message(
            None,
            "stop",
            json!([{"type":"text","text":"Still delivered"}])
        )
    )
    .unwrap();
    assert!(
        read_progress(
            "omp",
            "independent-progress",
            "conversation",
            Some(file.path()),
            Some("invalid"),
            false,
            ProgressContent {
                commentary: true,
                reasoning: false,
                tool_calls: false,
                separate_responses: false,
            },
        )
        .is_err()
    );
    let finals = read(
        "omp",
        "independent-progress",
        "conversation",
        Some(file.path()),
        Some(&base.cursor),
    )
    .unwrap();
    assert_eq!(finals.messages[0].text, "Still delivered");
}

#[test]
fn progress_large_backlog_resets_to_recent_turn_without_replaying() {
    let dir = crate::test_support::tempdir().unwrap();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    write!(
        file,
        "{}{}",
        omp_header("backlog-progress", dir.path()),
        progress_user()
    )
    .unwrap();
    let base = read_progress(
        "omp",
        "backlog-progress",
        "conversation",
        Some(file.path()),
        None,
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
        },
    )
    .unwrap();
    writeln!(file, "{}", json!({"type":"message","message":{"role":"toolResult","content":"x".repeat(MAX_SCAN_BYTES as usize)}})).unwrap();
    write!(
        file,
        "{}{}",
        progress_user(),
        progress_comment("Skipped backlog")
    )
    .unwrap();
    let reset = read_progress(
        "omp",
        "backlog-progress",
        "conversation",
        Some(file.path()),
        Some(&base.cursor),
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
        },
    )
    .unwrap();
    assert!(reset.reset);
    assert!(reset.text.is_empty());
    assert_ne!(reset.turn_id, base.turn_id);
    write!(file, "{}", progress_comment("Newest update")).unwrap();
    let newest = read_progress(
        "omp",
        "backlog-progress",
        "conversation",
        Some(file.path()),
        Some(&reset.cursor),
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
        },
    )
    .unwrap();
    assert_eq!(newest.text, "\n\nNewest update");
    assert!(!newest.reset);
}

#[test]
fn progress_malformed_record_cannot_hide_a_turn_boundary() {
    let dir = crate::test_support::tempdir().unwrap();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    write!(
        file,
        "{}{}",
        omp_header("malformed-progress", dir.path()),
        progress_user()
    )
    .unwrap();
    let base = read_progress(
        "omp",
        "malformed-progress",
        "conversation",
        Some(file.path()),
        None,
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
        },
    )
    .unwrap();
    write!(
        file,
        "{}invalid json\n{}",
        progress_comment("Old text"),
        progress_comment("Ambiguous turn")
    )
    .unwrap();
    let result = read_progress(
        "omp",
        "malformed-progress",
        "conversation",
        Some(file.path()),
        Some(&base.cursor),
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
        },
    )
    .unwrap();
    assert!(result.reset);
    assert!(result.text.is_empty());
    assert!(result.turn_id.is_none());
    write!(
        file,
        "{}{}",
        progress_user(),
        progress_comment("Verified new turn")
    )
    .unwrap();
    let recovered = read_progress(
        "omp",
        "malformed-progress",
        "conversation",
        Some(file.path()),
        Some(&result.cursor),
        false,
        ProgressContent {
            commentary: true,
            reasoning: false,
            tool_calls: false,
            separate_responses: false,
        },
    )
    .unwrap();
    assert_eq!(recovered.text, "\n\nVerified new turn");
}

const PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=";

fn image_block(data: &str) -> Value {
    json!({"type":"image","mimeType":"image/png","data":data})
}

fn managed_image_session() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = crate::test_support::tempdir().unwrap();
    let cwd = dir.path().to_str().unwrap();
    let project = format!(
        "--{}--",
        cwd.trim_start_matches('/').replace(['/', '\\', ':'], "-")
    );
    let session = dir
        .path()
        .join("sessions")
        .join(project)
        .join("time_images.jsonl");
    fs::create_dir_all(session.parent().unwrap()).unwrap();
    let blobs = dir.path().join("blobs");
    fs::create_dir(&blobs).unwrap();
    fs::write(&session, omp_header("images", dir.path())).unwrap();
    (dir, session, blobs)
}

#[test]
fn final_inline_image_only_advances_once_and_private_images_are_never_resolved() {
    let dir = crate::test_support::tempdir().unwrap();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    write!(file, "{}", omp_header("images", dir.path())).unwrap();
    let base = read("omp", "images", "conversation", Some(file.path()), None).unwrap();
    let private = image_block("blob:sha256:../../PRIVATE");
    let private_text = json!({"type":"text","text":"![private](local://../private.png)"});
    for role in ["user", "developer", "bashExecution", "fileMention"] {
        writeln!(file, "{}", json!({"type":"message","message":{"role":role,"stopReason":"stop","content":[private.clone(), private_text.clone()]}})).unwrap();
    }
    for stop in ["toolUse", "error", "aborted"] {
        write!(
            file,
            "{}",
            omp_message(None, stop, json!([private.clone(), private_text.clone()]))
        )
        .unwrap();
    }
    writeln!(file, "{}", json!({"type":"custom","images":[private]})).unwrap();
    write!(
        file,
        "{}",
        omp_message(Some("photo"), "stop", json!([image_block(PNG)]))
    )
    .unwrap();
    let result = read(
        "omp",
        "images",
        "conversation",
        Some(file.path()),
        Some(&base.cursor),
    )
    .unwrap();
    assert_eq!(result.messages.len(), 1);
    assert_eq!(result.messages[0].id, "photo");
    assert!(result.messages[0].text.is_empty());
    assert_eq!(
        result.messages[0].images,
        vec![MessageImage {
            mime_type: "image/png".into(),
            data: PNG.into(),
        }]
    );
    assert!(result.messages[0].image_refs.is_empty());
    assert!(read_final(result.messages[0].final_reference.as_ref().unwrap()).is_err());
    let end = read(
        "omp",
        "images",
        "conversation",
        Some(file.path()),
        Some(&result.cursor),
    )
    .unwrap();
    assert_eq!(end.cursor, result.cursor);
    assert!(end.messages.is_empty());
}

#[test]
fn images_read_back_from_owner_uploads_are_recognized_by_their_call() {
    let dir = crate::test_support::tempdir().unwrap();
    let notifications = dir.path().join("notifications");
    let media = notifications.join("chats-owner.media");
    fs::create_dir_all(&media).unwrap();
    let upload = media.join("image-1.jpg");
    let other = dir.path().join("chart.png");
    fs::write(&upload, b"x").unwrap();
    fs::write(&other, b"x").unwrap();
    let transcript = dir.path().join("t.jsonl");
    let mut text = String::new();
    for (id, file) in [("own", &upload), ("other", &other)] {
        text += &format!(
            "{}\n",
            json!({"type":"assistant","message":{"role":"assistant","content":[
                    {"type":"tool_use","id":id,"name":"Read","input":{"file_path":file}}]}})
        );
    }
    fs::write(&transcript, &text).unwrap();
    let offset = text.len() as u64;
    let result = |id: &str| {
        json!({"type":"user","message":{"role":"user","content":[
                {"type":"tool_result","tool_use_id":id,"content":[{"type":"image"}]}]}})
    };
    let claude = Provider::Claude;
    assert!(reads_owner_upload(
        claude,
        &transcript,
        offset,
        &result("own"),
        &notifications
    ));
    assert!(!reads_owner_upload(
        claude,
        &transcript,
        offset,
        &result("other"),
        &notifications
    ));
    assert!(!reads_owner_upload(
        claude,
        &transcript,
        offset,
        &result("missing"),
        &notifications
    ));
    // A folder that only looks like an upload folder elsewhere is not one.
    assert!(!reads_owner_upload(
        claude,
        &transcript,
        offset,
        &result("own"),
        dir.path()
    ));

    let omp = dir.path().join("omp.jsonl");
    let call = json!({"type":"message","message":{"role":"assistant","content":[
            {"type":"toolCall","id":"c1","name":"read","arguments":{"path":upload}}]}});
    fs::write(&omp, format!("{call}\n")).unwrap();
    let answer =
        json!({"type":"message","message":{"role":"toolResult","toolCallId":"c1","content":[]}});
    let end = fs::metadata(&omp).unwrap().len();
    assert!(reads_owner_upload(
        Provider::Omp,
        &omp,
        end,
        &answer,
        &notifications
    ));
}

#[test]
fn tool_images_deliver_once_without_private_text_or_final_references() {
    for use_blob in [false, true] {
        let (_dir, session, blobs) = managed_image_session();
        let mut file = OpenOptions::new().append(true).open(&session).unwrap();
        // Baseline must not resolve or replay historical tool images.
        write!(
            file,
            "{}",
            omp_tool_result("old", json!([image_block("not base64")]))
        )
        .unwrap();
        let base = read("omp", "images", "conversation", Some(&session), None).unwrap();
        assert!(base.messages.is_empty());
        let bytes = STANDARD.decode(PNG).unwrap();
        let hash = format!("{:x}", Sha256::digest(&bytes));
        let data = if use_blob {
            format!("blob:sha256:{hash}")
        } else {
            PNG.into()
        };
        let record = omp_tool_result(
            "preview",
            json!([
                {"type":"text","text":"PRIVATE ![secret](local://../secret.png)"},
                {"type":"toolCall","arguments":{"path":"/private.png","image":image_block("invalid")}},
                {"type":"result","content":[image_block("invalid")]},
                image_block(&data)
            ]),
        );
        let offset = file.metadata().unwrap().len();
        file.write_all(&record.as_bytes()[..record.len() - 1])
            .unwrap();
        let incomplete = read(
            "omp",
            "images",
            "conversation",
            Some(&session),
            Some(&base.cursor),
        )
        .unwrap();
        assert!(incomplete.messages.is_empty());
        assert_eq!(incomplete.cursor, base.cursor);
        file.write_all(b"\n").unwrap();
        if use_blob {
            // Missing blobs fail atomically; the same cursor can retry once
            // the exact content-addressed blob becomes available.
            assert!(
                read(
                    "omp",
                    "images",
                    "conversation",
                    Some(&session),
                    Some(&base.cursor)
                )
                .is_err()
            );
            fs::write(blobs.join(&hash), &bytes).unwrap();
        }
        let result = read(
            "omp",
            "images",
            "conversation",
            Some(&session),
            Some(&base.cursor),
        )
        .unwrap();
        assert_eq!(result.messages.len(), 1);
        let message = &result.messages[0];
        assert_eq!(message.id, "preview");
        assert!(message.text.is_empty());
        assert!(message.image_refs.is_empty());
        assert!(message.final_reference.is_none());
        assert_eq!(
            message.images,
            vec![MessageImage {
                mime_type: "image/png".into(),
                data: PNG.into()
            }]
        );
        let end = read(
            "omp",
            "images",
            "conversation",
            Some(&session),
            Some(&result.cursor),
        )
        .unwrap();
        assert_eq!(end.cursor, result.cursor);
        assert!(end.messages.is_empty());

        // Even a correctly bound, digest-valid reference cannot authorize
        // speaking the private text of a tool result.
        let metadata = file.metadata().unwrap();
        let mut reference = FinalReference {
            provider: "omp".into(),
            session_id: "images".into(),
            conversation: "conversation".into(),
            path: session.clone(),
            record_id: "preview".into(),
            digest: String::new(),
            offset,
            device: metadata.dev(),
            inode: metadata.ino(),
            machine: None,
            peer: None,
        };
        reference.digest = record_digest(&reference, record.as_bytes());
        assert!(read_final(&reference).is_err());
    }
}

#[test]
fn image_attaches_only_to_last_text_fragment_and_reset_never_replays_it() {
    let dir = crate::test_support::tempdir().unwrap();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    let header = omp_header("images", dir.path());
    write!(file, "{header}").unwrap();
    let base = read("omp", "images", "conversation", Some(file.path()), None).unwrap();
    let text = format!(
        "```markdown\n{}\n![example](/private/image.png)\n```\n![real](local://later.png)",
        "界".repeat(MAX_TEXT_BYTES / 3 + 19)
    );
    let record = omp_message(
        Some("reply"),
        "length",
        json!([
            {"type":"text","text":text}, image_block(PNG)
        ]),
    );
    write!(file, "{record}").unwrap();
    let first = read(
        "omp",
        "images",
        "conversation",
        Some(file.path()),
        Some(&base.cursor),
    )
    .unwrap();
    assert!(first.messages[0].images.is_empty());
    assert!(first.messages[0].image_refs.is_empty());
    let second = read(
        "omp",
        "images",
        "conversation",
        Some(file.path()),
        Some(&first.cursor),
    )
    .unwrap();
    assert_eq!(
        format!("{}{}", first.messages[0].text, second.messages[0].text),
        text
    );
    assert_ne!(first.messages[0].id, second.messages[0].id);
    assert_eq!(second.messages[0].images[0].data, PNG);
    assert_eq!(second.messages[0].image_refs, ["local://later.png"]);
    let retry = read(
        "omp",
        "images",
        "conversation",
        Some(file.path()),
        Some(&first.cursor),
    )
    .unwrap();
    assert_eq!(retry.messages, second.messages);
    let end = read(
        "omp",
        "images",
        "conversation",
        Some(file.path()),
        Some(&second.cursor),
    )
    .unwrap();
    assert!(end.messages.is_empty());
    let changed = omp_message(
        Some("new"),
        "stop",
        json!([
            {"type":"text","text":"![replacement](local://replacement.png)"}, image_block(PNG)
        ]),
    );
    fs::write(file.path(), format!("{header}{changed}")).unwrap();
    let reset = read(
        "omp",
        "images",
        "conversation",
        Some(file.path()),
        Some(&first.cursor),
    )
    .unwrap();
    assert!(reset.reset && reset.messages.is_empty());
    let after = read(
        "omp",
        "images",
        "conversation",
        Some(file.path()),
        Some(&reset.cursor),
    )
    .unwrap();
    assert!(after.messages.is_empty());
}

#[test]
fn managed_blob_and_sdk_display_hardlink_resolve_to_inline_bytes() {
    let (_dir, session, blobs) = managed_image_session();
    let base = read("omp", "images", "conversation", Some(&session), None).unwrap();
    let bytes = STANDARD.decode(PNG).unwrap();
    let hash = format!("{:x}", Sha256::digest(&bytes));
    fs::write(blobs.join(&hash), bytes).unwrap();
    fs::hard_link(blobs.join(&hash), blobs.join(format!("{hash}.png"))).unwrap();
    let mut file = OpenOptions::new().append(true).open(&session).unwrap();
    write!(
        file,
        "{}",
        omp_message(
            Some("blob"),
            "stop",
            json!([image_block(&format!("blob:sha256:{hash}"))])
        )
    )
    .unwrap();
    let result = read(
        "omp",
        "images",
        "conversation",
        Some(&session),
        Some(&base.cursor),
    )
    .unwrap();
    assert_eq!(result.messages[0].images[0].data, PNG);
    assert!(
        read(
            "omp",
            "images",
            "conversation",
            Some(&session),
            Some(&result.cursor)
        )
        .unwrap()
        .messages
        .is_empty()
    );
    fs::remove_file(blobs.join(format!("{hash}.png"))).unwrap();
    let single = read(
        "omp",
        "images",
        "conversation",
        Some(&session),
        Some(&base.cursor),
    )
    .unwrap();
    assert_eq!(single.messages, result.messages);
}

#[test]
fn unsafe_or_corrupt_blobs_fail_without_falling_back_to_other_paths() {
    use std::os::unix::fs::symlink;
    let (dir, _session, blobs) = managed_image_session();
    let bytes = STANDARD.decode(PNG).unwrap();
    let hash = format!("{:x}", Sha256::digest(&bytes));
    let path = blobs.join(&hash);
    fs::write(&path, b"corrupt").unwrap();
    assert!(read_omp_blob(&blobs, &hash, "png").is_err());
    fs::write(&path, &bytes).unwrap();
    fs::hard_link(&path, blobs.join("unknown")).unwrap();
    assert!(read_omp_blob(&blobs, &hash, "png").is_err());
    fs::hard_link(&path, blobs.join(format!("{hash}.png"))).unwrap();
    assert!(read_omp_blob(&blobs, &hash, "png").is_err());
    fs::remove_file(blobs.join("unknown")).unwrap();
    assert!(read_omp_blob(&blobs, &hash, "webp").is_err());
    fs::remove_file(blobs.join(format!("{hash}.png"))).unwrap();
    let saved = blobs.join("saved");
    fs::rename(&path, &saved).unwrap();
    symlink(&saved, &path).unwrap();
    assert!(read_omp_blob(&blobs, &hash, "png").is_err());
    fs::remove_file(&path).unwrap();
    fs::rename(&saved, &path).unwrap();
    let alias = dir.path().join("alias");
    symlink(&blobs, &alias).unwrap();
    assert!(read_omp_blob(&alias, &hash, "png").is_err());
    let reference = image_block(&format!("blob:sha256:{hash}"));
    assert!(read_omp_image(&reference, None).is_err());
    assert!(read_omp_image(&image_block("blob:sha256:../../outside"), Some(&blobs)).is_err());
}

#[test]
fn invalid_images_fail_boundedly_and_leave_cursor_recoverable() {
    let dir = crate::test_support::tempdir().unwrap();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    let header = omp_header("images", dir.path());
    write!(file, "{header}").unwrap();
    let base = read("omp", "images", "conversation", Some(file.path()), None).unwrap();
    for content in [
        json!([{"type":"image","mimeType":"image/gif","data":PNG}]),
        json!([image_block("not base64!")]),
        json!([image_block("")]),
        json!(vec![image_block(PNG); MAX_IMAGES + 1]),
        json!([image_block(&STANDARD.encode(vec![0; MAX_IMAGE_BYTES + 1]))]),
    ] {
        for record in [
            omp_message(None, "stop", content.clone()),
            omp_tool_result("invalid-tool-image", content),
        ] {
            fs::write(file.path(), format!("{header}{record}")).unwrap();
            assert!(
                read(
                    "omp",
                    "images",
                    "conversation",
                    Some(file.path()),
                    Some(&base.cursor)
                )
                .is_err()
            );
        }
    }
    fs::write(
        file.path(),
        format!(
            "{header}{}",
            omp_message(Some("fixed"), "stop", json!([image_block(PNG)]))
        ),
    )
    .unwrap();
    let recovered = read(
        "omp",
        "images",
        "conversation",
        Some(file.path()),
        Some(&base.cursor),
    )
    .unwrap();
    assert_eq!(recovered.messages[0].id, "fixed");
    assert_eq!(recovered.messages[0].images[0].data, PNG);
}

#[test]
fn blob_batches_bound_total_payload_and_resume_at_next_whole_message() {
    let (_dir, session, blobs) = managed_image_session();
    let base = read("omp", "images", "conversation", Some(&session), None).unwrap();
    let bytes = vec![0; MAX_IMAGE_BYTES];
    let hash = format!("{:x}", Sha256::digest(&bytes));
    fs::write(blobs.join(&hash), &bytes).unwrap();
    let mut file = OpenOptions::new().append(true).open(&session).unwrap();
    for index in 0..=MAX_IMAGES {
        write!(
            file,
            "{}",
            omp_message(
                Some(&format!("photo-{index}")),
                "stop",
                json!([image_block(&format!("blob:sha256:{hash}"))])
            )
        )
        .unwrap();
    }
    let first = read(
        "omp",
        "images",
        "conversation",
        Some(&session),
        Some(&base.cursor),
    )
    .unwrap();
    let total: usize = first
        .messages
        .iter()
        .flat_map(|message| &message.images)
        .map(|image| image.data.len())
        .sum();
    assert_eq!(total, MAX_BATCH_IMAGE_BYTES);
    assert!(first.has_more);
    let second = read(
        "omp",
        "images",
        "conversation",
        Some(&session),
        Some(&first.cursor),
    )
    .unwrap();
    assert_eq!(second.messages.len(), 1);
    assert_eq!(second.messages[0].id, format!("photo-{MAX_IMAGES}"));
    assert_eq!(
        STANDARD.decode(&second.messages[0].images[0].data).unwrap(),
        bytes
    );
    assert!(!second.has_more);
}

fn codex_header(id: &str, cwd: &Path) -> String {
    format!(
        "{}\n",
        json!({"type":"session_meta","payload":{"id":id,"source":"cli","cwd":cwd}})
    )
}

fn codex_message(id: Option<&str>, phase: &str, content: Value) -> String {
    let mut value = json!({
        "type":"response_item",
        "payload":{"type":"message","role":"assistant","phase":phase,"content":content},
    });
    if let Some(id) = id {
        value["payload"]["id"] = json!(id);
    }
    format!("{value}\n")
}

#[test]
fn codex_final_references_preserve_whole_markdown_and_skip_private_sources() {
    let dir = crate::test_support::tempdir().unwrap();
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

#[test]
fn partial_json_waits_for_a_complete_newline() {
    let dir = crate::test_support::tempdir().unwrap();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    write!(file, "{}", omp_header("omp-partial", dir.path())).unwrap();
    let baseline = read(
        "omp",
        "omp-partial",
        "conversation",
        Some(file.path()),
        None,
    )
    .unwrap();
    write!(file, "{{\"type\":\"message\",\"message\":").unwrap();
    let pending = read(
        "omp",
        "omp-partial",
        "conversation",
        Some(file.path()),
        Some(&baseline.cursor),
    )
    .unwrap();
    assert!(pending.messages.is_empty());
    assert_eq!(pending.cursor, baseline.cursor);
    assert!(!pending.has_more);
    writeln!(file, "{{\"role\":\"assistant\",\"stopReason\":\"stop\",\"content\":[{{\"type\":\"text\",\"text\":\"done\"}}]}}}}").unwrap();
    let complete = read(
        "omp",
        "omp-partial",
        "conversation",
        Some(file.path()),
        Some(&pending.cursor),
    )
    .unwrap();
    assert_eq!(complete.messages[0].text, "done");
}

#[test]
fn wrong_header_and_cursor_conversation_are_rejected() {
    let dir = crate::test_support::tempdir().unwrap();
    let file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    std::fs::write(file.path(), omp_header("exact", dir.path())).unwrap();
    assert!(read("omp", "different", "conversation", Some(file.path()), None).is_err());
    let baseline = read("omp", "exact", "conversation", Some(file.path()), None).unwrap();
    assert!(
        read(
            "omp",
            "exact",
            "other-conversation",
            Some(file.path()),
            Some(&baseline.cursor)
        )
        .is_err()
    );
    let other = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    std::fs::write(other.path(), omp_header("other-session", dir.path())).unwrap();
    assert!(
        read(
            "omp",
            "other-session",
            "conversation",
            Some(other.path()),
            Some(&baseline.cursor)
        )
        .is_err()
    );
}

#[test]
fn filters_non_final_and_private_content_for_both_providers() {
    let dir = crate::test_support::tempdir().unwrap();
    let mut omp = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    write!(omp, "{}", omp_header("omp-filter", dir.path())).unwrap();
    let base = read("omp", "omp-filter", "conversation", Some(omp.path()), None).unwrap();
    write!(
        omp,
        "{}",
        omp_message(
            Some("tool"),
            "toolUse",
            json!([{"type":"text","text":"no"}])
        )
    )
    .unwrap();
    for stop in ["error", "aborted"] {
        write!(
            omp,
            "{}",
            omp_message(None, stop, json!([{"type":"text","text":"PRIVATE_FAILED"}]))
        )
        .unwrap();
    }
    for role in ["user", "toolResult"] {
        writeln!(omp, "{}", json!({"type":"message","message":{"role":role,"stopReason":"stop","content":[{"type":"text","text":"PRIVATE_ROLE"}]}})).unwrap();
    }
    write!(
        omp,
        "{}",
        omp_message(
            Some("thinking"),
            "stop",
            json!([{"type":"thinking","thinking":"no"}])
        )
    )
    .unwrap();
    write!(omp, "{}", omp_message(Some("final"), "length", json!([{"type":"thinking","thinking":"no"},{"type":"text","text":"    yes\n"},{"type":"toolCall","name":"no"}]))).unwrap();
    let result = read(
        "omp",
        "omp-filter",
        "conversation",
        Some(omp.path()),
        Some(&base.cursor),
    )
    .unwrap();
    assert_eq!(result.messages.len(), 1);
    assert_eq!(result.messages[0].id, "final");
    assert_eq!(result.messages[0].text, "    yes\n");
    assert!(result.messages[0].images.is_empty());
    assert!(result.messages[0].image_refs.is_empty());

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

#[test]
fn oversized_provider_ids_use_bounded_stable_fallbacks() {
    let dir = crate::test_support::tempdir().unwrap();
    let oversized_id = "x".repeat(MAX_MESSAGE_ID_BYTES + 1);
    for provider in ["omp", "codex"] {
        let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        let (header, message) = if provider == "omp" {
            (
                omp_header("ids", dir.path()),
                omp_message(
                    Some(&oversized_id),
                    "stop",
                    json!([{"type":"text","text":"visible"}]),
                ),
            )
        } else {
            (
                codex_header("ids", dir.path()),
                codex_message(
                    Some(&oversized_id),
                    "final_answer",
                    json!([{"type":"output_text","text":"visible"}]),
                ),
            )
        };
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
}

#[test]
fn bounded_continuation_advances_without_replaying_messages() {
    let dir = crate::test_support::tempdir().unwrap();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    write!(file, "{}", omp_header("omp-bounded", dir.path())).unwrap();
    let mut cursor = read(
        "omp",
        "omp-bounded",
        "conversation",
        Some(file.path()),
        None,
    )
    .unwrap()
    .cursor;
    for index in 0..(MAX_MESSAGES + 2) {
        write!(
            file,
            "{}",
            omp_message(
                Some(&format!("m{index}")),
                "stop",
                json!([{ "type":"text", "text":format!("reply-{index}") }])
            )
        )
        .unwrap();
    }
    let first = read(
        "omp",
        "omp-bounded",
        "conversation",
        Some(file.path()),
        Some(&cursor),
    )
    .unwrap();
    assert_eq!(first.messages.len(), MAX_MESSAGES);
    assert!(first.has_more);
    cursor = first.cursor;
    let second = read(
        "omp",
        "omp-bounded",
        "conversation",
        Some(file.path()),
        Some(&cursor),
    )
    .unwrap();
    assert_eq!(second.messages.len(), 2);
    assert_eq!(second.messages[0].text, format!("reply-{MAX_MESSAGES}"));
    assert_eq!(
        second.messages[1].text,
        format!("reply-{}", MAX_MESSAGES + 1)
    );
    assert!(!second.has_more);
}

#[test]
fn truncation_resets_to_current_complete_end_without_replay() {
    let dir = crate::test_support::tempdir().unwrap();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    let header = omp_header("omp-reset", dir.path());
    write!(file, "{}", header).unwrap();
    let baseline = read("omp", "omp-reset", "conversation", Some(file.path()), None).unwrap();
    write!(
        file,
        "{}",
        omp_message(
            Some("old"),
            "stop",
            json!([{ "type":"text", "text":"old" }])
        )
    )
    .unwrap();
    let old = read(
        "omp",
        "omp-reset",
        "conversation",
        Some(file.path()),
        Some(&baseline.cursor),
    )
    .unwrap();
    file.as_file_mut().set_len(header.len() as u64).unwrap();
    let reset = read(
        "omp",
        "omp-reset",
        "conversation",
        Some(file.path()),
        Some(&old.cursor),
    )
    .unwrap();
    assert!(reset.reset);
    assert!(reset.messages.is_empty());
    file.seek(SeekFrom::End(0)).unwrap();
    write!(
        file,
        "{}",
        omp_message(
            Some("new"),
            "stop",
            json!([{ "type":"text", "text":"new" }])
        )
    )
    .unwrap();
    let fresh = read(
        "omp",
        "omp-reset",
        "conversation",
        Some(file.path()),
        Some(&reset.cursor),
    )
    .unwrap();
    assert_eq!(fresh.messages[0].id, "new");
}

#[test]
fn long_unicode_replies_paginate_losslessly_with_stable_distinct_ids() {
    let dir = crate::test_support::tempdir().unwrap();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    write!(file, "{}", omp_header("long", dir.path())).unwrap();
    let base = read("omp", "long", "conversation", Some(file.path()), None).unwrap();
    let text = "界".repeat(MAX_TEXT_BYTES / 3 + 19);
    let oversized_id = "x".repeat(MAX_MESSAGE_ID_BYTES + 1);
    write!(
        file,
        "{}",
        omp_message(
            Some(&oversized_id),
            "stop",
            json!([{"type":"text","text":text}])
        )
    )
    .unwrap();
    let first = read(
        "omp",
        "long",
        "conversation",
        Some(file.path()),
        Some(&base.cursor),
    )
    .unwrap();
    assert!(first.has_more);
    assert!(first.messages[0].id.len() <= MAX_MESSAGE_ID_BYTES);
    assert!(first.messages[0].text.len() <= MAX_TEXT_BYTES);
    let replay = read(
        "omp",
        "long",
        "conversation",
        Some(file.path()),
        Some(&base.cursor),
    )
    .unwrap();
    assert_eq!(first.messages, replay.messages);
    let second = read(
        "omp",
        "long",
        "conversation",
        Some(file.path()),
        Some(&first.cursor),
    )
    .unwrap();
    assert!(!second.has_more);
    assert_ne!(first.messages[0].id, second.messages[0].id);
    assert_eq!(
        format!("{}{}", first.messages[0].text, second.messages[0].text),
        text
    );
    let end = read(
        "omp",
        "long",
        "conversation",
        Some(file.path()),
        Some(&second.cursor),
    )
    .unwrap();
    assert!(end.messages.is_empty());
    assert_eq!(end.cursor, second.cursor);
}

#[test]
fn a_record_larger_than_scan_budget_does_not_stall_following_replies() {
    let dir = crate::test_support::tempdir().unwrap();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    write!(file, "{}", omp_header("large", dir.path())).unwrap();
    let base = read("omp", "large", "conversation", Some(file.path()), None).unwrap();
    writeln!(file, "{}", json!({"type":"message","message":{"role":"user","content":[{"type":"text","text":"x".repeat(MAX_SCAN_BYTES as usize)}]}})).unwrap();
    write!(
        file,
        "{}",
        omp_message(
            Some("after"),
            "stop",
            json!([{"type":"text","text":"visible"}])
        )
    )
    .unwrap();
    let first = read(
        "omp",
        "large",
        "conversation",
        Some(file.path()),
        Some(&base.cursor),
    )
    .unwrap();
    assert!(first.messages.is_empty());
    assert!(first.has_more);
    let second = read(
        "omp",
        "large",
        "conversation",
        Some(file.path()),
        Some(&first.cursor),
    )
    .unwrap();
    assert_eq!(second.messages.len(), 1);
    assert_eq!(second.messages[0].id, "after");
    assert_eq!(second.messages[0].text, "visible");
    assert!(second.messages[0].images.is_empty());
    assert!(second.messages[0].image_refs.is_empty());
    assert!(!second.has_more);
}

#[test]
fn oversized_records_and_cursors_fail_explicitly_without_advancing() {
    let dir = crate::test_support::tempdir().unwrap();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    write!(file, "{}", omp_header("bounds", dir.path())).unwrap();
    let base = read("omp", "bounds", "conversation", Some(file.path()), None).unwrap();
    assert!(
        read(
            "omp",
            "bounds",
            "conversation",
            Some(file.path()),
            Some(&"x".repeat(MAX_CURSOR_BYTES + 1))
        )
        .is_err()
    );
    assert!(
        read(
            "omp",
            "bounds",
            "conversation",
            Some(file.path()),
            Some("invalid")
        )
        .is_err()
    );
    file.write_all(&vec![b'x'; MAX_LINE_BYTES + 1]).unwrap();
    assert!(
        read(
            "omp",
            "bounds",
            "conversation",
            Some(file.path()),
            Some(&base.cursor)
        )
        .is_err()
    );
    file.as_file_mut()
        .set_len(decode_cursor(&base.cursor).unwrap().offset)
        .unwrap();
    file.seek(SeekFrom::End(0)).unwrap();
    write!(
        file,
        "{}",
        omp_message(
            Some("recovered"),
            "stop",
            json!([{"type":"text","text":"visible"}])
        )
    )
    .unwrap();
    let recovered = read(
        "omp",
        "bounds",
        "conversation",
        Some(file.path()),
        Some(&base.cursor),
    )
    .unwrap();
    assert_eq!(recovered.messages[0].text, "visible");
}

#[test]
fn replacement_and_in_place_rewrite_reset_without_replaying_history() {
    let dir = crate::test_support::tempdir().unwrap();
    let path = dir.path().join("exact.jsonl");
    let header = omp_header("reset", dir.path());
    let old = omp_message(Some("old"), "stop", json!([{"type":"text","text":"old"}]));
    std::fs::write(&path, format!("{header}{old}")).unwrap();
    let base = read("omp", "reset", "conversation", Some(&path), None).unwrap();
    let new = omp_message(Some("new"), "stop", json!([{"type":"text","text":"new"}]));
    std::fs::write(&path, format!("{header}{new}")).unwrap();
    let rewritten = read(
        "omp",
        "reset",
        "conversation",
        Some(&path),
        Some(&base.cursor),
    )
    .unwrap();
    assert!(rewritten.reset && rewritten.messages.is_empty());
    let replacement = dir.path().join("replacement.jsonl");
    std::fs::write(&replacement, format!("{header}{old}")).unwrap();
    std::fs::rename(replacement, &path).unwrap();
    let replaced = read(
        "omp",
        "reset",
        "conversation",
        Some(&path),
        Some(&rewritten.cursor),
    )
    .unwrap();
    assert!(replaced.reset && replaced.messages.is_empty());
    std::fs::remove_file(&path).unwrap();
    assert!(
        read(
            "omp",
            "reset",
            "conversation",
            Some(&path),
            Some(&replaced.cursor)
        )
        .is_err()
    );
}

#[test]
fn rewriting_pending_long_reply_never_joins_unrelated_fragments() {
    let dir = crate::test_support::tempdir().unwrap();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    let header = omp_header("parts", dir.path());
    write!(file, "{header}").unwrap();
    let base = read("omp", "parts", "conversation", Some(file.path()), None).unwrap();
    write!(
        file,
        "{}",
        omp_message(
            Some("reply"),
            "stop",
            json!([{"type":"text","text":"a".repeat(MAX_TEXT_BYTES + 10)}])
        )
    )
    .unwrap();
    let first = read(
        "omp",
        "parts",
        "conversation",
        Some(file.path()),
        Some(&base.cursor),
    )
    .unwrap();
    assert!(first.has_more);
    let changed = omp_message(
        Some("reply"),
        "stop",
        json!([{"type":"text","text":"b".repeat(MAX_TEXT_BYTES + 10)}]),
    );
    std::fs::write(file.path(), format!("{header}{changed}")).unwrap();
    let reset = read(
        "omp",
        "parts",
        "conversation",
        Some(file.path()),
        Some(&first.cursor),
    )
    .unwrap();
    assert!(reset.reset && reset.messages.is_empty());
}

#[test]
fn baseline_skips_old_replies_but_retains_an_incomplete_final_record() {
    let dir = crate::test_support::tempdir().unwrap();
    let mut file = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    let old = omp_message(Some("old"), "stop", json!([{"type":"text","text":"old"}]));
    let pending = omp_message(None, "stop", json!([{"type":"text","text":"pending"}]));
    write!(
        file,
        "{}{old}{}",
        omp_header("baseline", dir.path()),
        pending.trim_end()
    )
    .unwrap();
    let base = read("omp", "baseline", "conversation", Some(file.path()), None).unwrap();
    assert!(base.messages.is_empty());
    writeln!(file).unwrap();
    let completed = read(
        "omp",
        "baseline",
        "conversation",
        Some(file.path()),
        Some(&base.cursor),
    )
    .unwrap();
    assert_eq!(completed.messages.len(), 1);
    assert_eq!(completed.messages[0].text, "pending");
    let replay = read(
        "omp",
        "baseline",
        "conversation",
        Some(file.path()),
        Some(&base.cursor),
    )
    .unwrap();
    assert_eq!(replay.messages[0].id, completed.messages[0].id);
}

#[test]
fn unsupported_providers_return_an_empty_supported_false_result() {
    let result = read("unknown", "id", "conversation", None, None).unwrap();
    assert!(!result.supported);
    assert!(result.messages.is_empty());
    assert!(result.cursor.is_empty());
}
