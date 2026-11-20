use super::*;
use crate::agents::prompts::{Origin, OriginKind};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::Value;
use std::fs::{self, File};
use vendetta_harness::Plugin;
use vendetta_protocol::MAX_PROGRESS_TEXT_BYTES;

const MAX_TEXT_BYTES: usize = 256 * 1024;
const MAX_HISTORY_TEXT_BYTES: usize = 32 * 1024;
/// What a cursor holds that these tests look at.
#[derive(serde::Deserialize)]
struct CursorFields {
    #[serde(default)]
    awaiting_user_since_ms: Option<i64>,
}

fn decode_cursor(cursor: &str) -> anyhow::Result<CursorFields> {
    Ok(serde_json::from_slice(&URL_SAFE_NO_PAD.decode(cursor)?)?)
}

use crate::agents::providers::claude::parse_final as parse_claude;
use base64::engine::general_purpose::STANDARD;
use serde_json::json;
use std::io::Write;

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
        vendetta_provider_claude::Claude.turn_event(&error("e0", false), 0),
        vendetta_harness::TurnEvent::None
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

const PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=";

#[test]
fn unsupported_providers_return_an_empty_supported_false_result() {
    let result = read("unknown", "id", "conversation", None, None).unwrap();
    assert!(!result.supported);
    assert!(result.messages.is_empty());
    assert!(result.cursor.is_empty());
}
