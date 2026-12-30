//! What Claude's transcripts read as: replies, history, progress, finals,
//! and images, the private parts never.

use super::support::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::Write,
    path::Path,
};
use vendetta_harness::{
    Plugin,
    wire::{HistoryContent, HistoryEntry},
};
use vendetta_protocol::ProgressContent;

// The bounds the served reader keeps, as these tests reach them.
const MAX_TEXT_BYTES: usize = 256 * 1024;
const MAX_HISTORY_TEXT_BYTES: usize = 32 * 1024;
const PNG: &str =
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII=";

both! {
    fn history_shows_a_slash_command_only_as_a_hidden_entry_when_asked() {
        let dir = tempdir();
        let (path, mut file) = claude_file(dir.path());
        let records = [
            claude_record(
                dir.path(),
                "command",
                "user",
                "",
                json!("<command-message>review</command-message>\n<command-name>/review</command-name>\n<command-args>the diff</command-args>"),
            ),
            claude_record(
                dir.path(),
                "stdout",
                "user",
                "",
                json!("<local-command-stdout>PRIVATE_COMMAND_OUTPUT</local-command-stdout>"),
            ),
        ];
        for record in &records {
            writeln!(file, "{record}").unwrap();
        }
        // What the apps read: no entry for it.
        let shown = history("claude", CLAUDE_SESSION, Some(&path), 10, false)
            .unwrap()
            .unwrap();
        assert!(shown.iter().all(|entry| !entry.hidden && !entry.text.contains("review")));
        let with_hidden = history_of(
            "claude",
            CLAUDE_SESSION,
            Some(&path),
            10,
            HistoryContent {
                responses: false,
                reasoning: false,
                hidden: true,
            },
        )
        .unwrap()
        .unwrap();
        let hidden: Vec<_> = with_hidden.iter().filter(|entry| entry.hidden).collect();
        assert_eq!(hidden.len(), 1, "{with_hidden:?}");
        assert!(hidden[0].owner && hidden[0].text.is_empty());
        assert_eq!(with_hidden.len(), shown.len() + 1);
    }
}

/// The page before a time, and the entry a reply read live is: the chat apps' history has no
/// other way to it.
#[test]
fn a_page_ends_at_a_time_and_a_reply_names_its_entry() {
    let dir = tempdir();
    let (path, mut file) = claude_file(dir.path());
    let cursor = {
        let base = read("claude", CLAUDE_SESSION, "conversation", Some(&path), None);
        base.unwrap().cursor
    };
    for at in 0..6 {
        let text = json!([{"type": "text", "text": format!("Reply {at}")}]);
        let mut record = claude_record(dir.path(), &at.to_string(), "assistant", "end_turn", text);
        record["timestamp"] = json!(format!("2026-10-13T18:00:0{at}.000Z"));
        writeln!(file, "{record}").unwrap();
    }
    let all = history("claude", CLAUDE_SESSION, Some(&path), 6, false);
    let all = all.unwrap().unwrap();
    let live = read(
        "claude",
        CLAUDE_SESSION,
        "conversation",
        Some(&path),
        Some(&cursor),
    );
    let live = live.unwrap().messages;
    let records = live.iter().map(|message| message.record.as_ref().unwrap());
    let named: Vec<_> = records.map(|record| (record.ts_ms, record.key)).collect();
    let entries: Vec<_> = all.iter().map(|entry| (entry.ts_ms, entry.key)).collect();
    assert_eq!(named, entries);

    let page = vendetta_harness::testing::history_before(
        harness(),
        CLAUDE_SESSION,
        Some(&path),
        2,
        all[3].ts_ms,
    );
    let texts: Vec<_> = page.unwrap().unwrap().into_iter().map(|e| e.text).collect();
    assert_eq!(texts, ["Reply 2", "Reply 3"]);
}

both! {
    fn a_task_notification_is_hidden_input_unless_it_follows_a_call_of_the_same_turn() {
        let dir = tempdir();
        let (path, mut file) = claude_file(dir.path());
        let notification = |id: &str, call: Option<&str>| {
            let call = call.map_or(String::new(), |call| {
                format!("<tool-use-id>{call}</tool-use-id>\n")
            });
            claude_record(
                dir.path(),
                id,
                "user",
                "",
                json!(format!(
                    "<task-notification>\n<task-id>b1</task-id>\n{call}<status>completed</status>\n<summary>PRIVATE_TASK_SUMMARY</summary>\n</task-notification>"
                )),
            )
        };
        let reply = |id: &str, text: &str| {
            claude_record(
                dir.path(),
                id,
                "assistant",
                "end_turn",
                json!([{"type": "text", "text": text}]),
            )
        };
        let records = [
            claude_record(dir.path(), "first", "user", "", json!("start the job")),
            claude_record(
                dir.path(),
                "call",
                "assistant",
                "tool_use",
                json!([{"type": "tool_use", "id": "toolu_job", "name": "Bash",
                        "input": {"command": "job", "run_in_background": true}}]),
            ),
            reply("started", "Started."),
            // Follows a call of the turn it ends: the same turn.
            notification("done", Some("toolu_job")),
            reply("done-reply", "The job finished."),
            // Follows a call this transcript doesn't show.
            notification("elsewhere", Some("toolu_elsewhere")),
            reply("elsewhere-reply", "Another job finished."),
            claude_record(dir.path(), "second", "user", "", json!("next")),
            // Follows a call of an earlier turn, before any work on the prompt.
            notification("late", Some("toolu_job")),
            reply("next-reply", "Next."),
            // And after it.
            notification("later", Some("toolu_job")),
            reply("late-reply", "Late."),
            // Names no call.
            notification("event", None),
        ];
        for record in &records {
            writeln!(file, "{record}").unwrap();
        }
        let shown = history("claude", CLAUDE_SESSION, Some(&path), 20, false)
            .unwrap()
            .unwrap();
        assert!(
            shown
                .iter()
                .all(|entry| !entry.hidden && !entry.text.contains("PRIVATE_TASK_SUMMARY"))
        );
        let with_hidden = history_of(
            "claude",
            CLAUDE_SESSION,
            Some(&path),
            20,
            HistoryContent {
                responses: false,
                reasoning: false,
                hidden: true,
            },
        )
        .unwrap()
        .unwrap();
        let order: Vec<_> = with_hidden
            .iter()
            .map(|entry| match (entry.owner, entry.hidden) {
                (true, true) => "hidden".to_owned(),
                (true, false) => format!("prompt {}", entry.text),
                (false, _) => entry.text.clone(),
            })
            .collect();
        // After the file's own first prompt.
        assert_eq!(
            order[1..],
            [
                "prompt start the job",
                "Started.",
                "The job finished.",
                "hidden",
                "Another job finished.",
                "prompt next",
                "Next.",
                "hidden",
                "Late.",
                "hidden",
            ]
        );
    }
}

both! {
    fn an_interrupt_is_marked_where_hidden_input_is_asked_for_and_typed_words_are_not() {
        const LINE: &str = "[Request interrupted by user for tool use]";
        let dir = tempdir();
        let (path, mut file) = claude_file(dir.path());
        for (id, content) in [
            ("typed", json!(LINE)),
            ("written", json!([{"type": "text", "text": LINE}])),
        ] {
            writeln!(file, "{}", claude_record(dir.path(), id, "user", "", content)).unwrap();
        }
        let shown = |hidden| {
            let content = HistoryContent {
                responses: false,
                reasoning: false,
                hidden,
            };
            let entries = history_of("claude", CLAUDE_SESSION, Some(&path), 20, content);
            // After the file's own first prompt.
            entries.unwrap().unwrap()[1..]
                .iter()
                .map(|entry| (entry.text.clone(), entry.interrupted))
                .collect::<Vec<_>>()
        };
        let line = (LINE.to_owned(), false);
        assert_eq!(shown(false), [line.clone(), line.clone()]);
        assert_eq!(shown(true), [line, (String::new(), true)]);
    }
}

both! {
    fn a_task_notification_after_a_slash_command_joins_its_turn() {
        let dir = tempdir();
        let (path, mut file) = claude_file(dir.path());
        let records = [
            claude_record(dir.path(), "first", "user", "", json!("start the job")),
            claude_record(
                dir.path(),
                "call",
                "assistant",
                "tool_use",
                json!([{"type": "tool_use", "id": "toolu_job", "name": "Bash",
                        "input": {"command": "job", "run_in_background": true}}]),
            ),
            claude_record(
                dir.path(),
                "started",
                "assistant",
                "end_turn",
                json!([{"type": "text", "text": "Started."}]),
            ),
            claude_record(
                dir.path(),
                "command",
                "user",
                "",
                json!("<command-message>review</command-message>\n<command-name>/review</command-name>\n<command-args></command-args>"),
            ),
            claude_record(
                dir.path(),
                "done",
                "user",
                "",
                json!("<task-notification>\n<task-id>b1</task-id>\n<tool-use-id>toolu_job</tool-use-id>\n<status>completed</status>\n</task-notification>"),
            ),
            claude_record(
                dir.path(),
                "done-reply",
                "assistant",
                "end_turn",
                json!([{"type": "text", "text": "The job finished."}]),
            ),
        ];
        for record in &records {
            writeln!(file, "{record}").unwrap();
        }
        let entries = history_of(
            "claude",
            CLAUDE_SESSION,
            Some(&path),
            20,
            HistoryContent {
                responses: false,
                reasoning: false,
                hidden: true,
            },
        )
        .unwrap()
        .unwrap();
        let order: Vec<_> = entries
            .iter()
            .map(|entry| match (entry.owner, entry.hidden) {
                (true, true) => "hidden".to_owned(),
                (true, false) => format!("prompt {}", entry.text),
                (false, _) => entry.text.clone(),
            })
            .collect();
        // After the file's own first prompt: the job's reply is to the command, which nothing
        // was done for yet, and not to the first prompt.
        assert_eq!(
            order[1..],
            [
                "prompt start the job",
                "Started.",
                "hidden",
                "The job finished.",
            ]
        );
    }
}

both! {
    fn history_lists_prompts_and_finals_without_tool_text_or_wrappers() {
        let dir = tempdir();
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
        let peeked = peek("claude", CLAUDE_SESSION, Some(&path))
            .unwrap()
            .unwrap();
        assert_eq!(peeked.messages, full[1..], "the newest three");
        // A reply written since is the newest.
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
        let changed = peek("claude", CLAUDE_SESSION, Some(&path))
            .unwrap()
            .unwrap();
        assert_eq!(changed.messages.last().unwrap().text, "Shipped");
    }

    fn a_long_final_reply_keeps_the_anchor_of_all_its_text() {
        let dir = tempdir();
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

    // A client reads a mark in a response as a tool line's key: only Vendetta places them.
    fn history_keeps_the_words_an_agent_wrote_around_a_key_mark() {
        let dir = tempdir();
        let (path, mut file) = claude_file(dir.path());
        let step = claude_record(
            dir.path(),
            "step",
            "assistant",
            "tool_use",
            json!([{"type":"thinking","thinking":"Weigh \u{FDD1}kthis\u{FDD1}"},{"type":"text","text":"Mark \u{FDD1}kwords\u{FDD1}"},
                    {"type":"tool_use","id":"t","name":"Bash","input":{"command":"ls"}}]),
        );
        writeln!(file, "{step}").unwrap();
        let content = HistoryContent {
            responses: true,
            reasoning: true,
            hidden: false,
        };
        let entries = history_of("claude", CLAUDE_SESSION, Some(&path), 10, content)
            .unwrap()
            .unwrap();
        let texts: Vec<_> = entries
            .iter()
            .filter(|entry| entry.response)
            .map(|entry| entry.text.as_str())
            .collect();
        assert_eq!(texts, ["Weigh kthis", "Mark kwords"]);
    }

    fn history_carries_readable_thinking_only_when_asked() {
        let dir = tempdir();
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
                    hidden: false,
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
        let peeked = peek("claude", CLAUDE_SESSION, Some(&path))
            .unwrap()
            .unwrap();
        assert!(peeked.messages.iter().all(|entry| !entry.thinking));
    }

    fn claude_native_finals_fragment_reference_and_resume_without_replay() {
        let dir = tempdir();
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

    fn claude_transient_errors_are_hidden_only_when_continued() {
        let dir = tempdir();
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
            crate::Claude.turn_event(&error("e0", false), 0),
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

    fn claude_finals_sent_back_are_hidden_and_others_wait_for_the_turn_end() {
        let dir = tempdir();
        let (path, mut file) = claude_file(dir.path());
        let answer = |id: &str, text: &str, fresh: bool| {
            let mut record = claude_record(
                dir.path(),
                id,
                "assistant",
                "end_turn",
                json!([{"type":"text","text":text}]),
            );
            if fresh {
                record["timestamp"] = json!(chrono::Utc::now().to_rfc3339());
            }
            record
        };
        let sent_back = |id: &str, notice: &str| {
            let mut record = claude_record(
                dir.path(),
                id,
                "user",
                "",
                json!(format!("Stop hook feedback:\n{notice}\n- the details")),
            );
            record["isMeta"] = json!(true);
            record
        };
        let snapshot = json!({"type":"attachment","sessionId":CLAUDE_SESSION,"attachment":{"type":"prompt_snapshot"}});
        let ended = json!({"type":"system","subtype":"turn_duration","sessionId":CLAUDE_SESSION});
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
        // A fresh final waits for the Stop hooks: one sent back stays hidden,
        // for links or for uncommitted edits alike.
        let bad = "See [it](vendetta://conversation/00).";
        assert!(texts(vec![answer("a1", bad, true), snapshot.clone()]).is_empty());
        assert!(texts(vec![sent_back("s1", vendetta_harness::native::LINKS_NOTICE)]).is_empty());
        assert!(texts(vec![answer("a2", "Done, uncommitted.", true)]).is_empty());
        assert!(texts(vec![sent_back("s2", vendetta_harness::native::COMMIT_NOTICE)]).is_empty());
        assert_eq!(
            texts(vec![answer("a3", "Committed.", true), ended.clone()]),
            ["Committed."]
        );
        // The turn's end, the owner's next prompt, or the wait run out shows one.
        let prompt = claude_record(dir.path(), "owner", "user", "", json!("again"));
        assert_eq!(texts(vec![answer("a4", bad, true), prompt]), [bad]);
        assert_eq!(texts(vec![answer("a5", bad, false)]), [bad]);
        assert!(texts(vec![answer("a6", "plain", true)]).is_empty());
        assert_eq!(texts(vec![ended]), ["plain"]);
        let history = history("claude", CLAUDE_SESSION, Some(&path), 50, false)
            .unwrap()
            .unwrap();
        assert!(!history.iter().any(|entry| entry.text.contains("Stop hook")));
        assert!(!history.iter().any(|entry| entry.text == "Done, uncommitted."));
        assert_eq!(
            history.iter().filter(|entry| entry.text == bad).count(),
            2,
            "the one sent back is not history"
        );
    }

    fn claude_filters_private_records_and_accepts_only_native_final_images() {
        let dir = tempdir();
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
        // An image it cannot attach is said, never refusing the reply.
        let read = crate::parse_final(&invalid, MAX_TEXT_BYTES).unwrap().unwrap();
        assert!(read.images.is_empty());
        assert_eq!(read.text, "_1 image not attached: could not be read._");
        assert!(crate::parse_final(&invalid, 0).unwrap().is_some());
        let png = json!({"type":"image","source":{"type":"base64","media_type":"image/png","data":PNG}});
        let mut blocks = vec![json!({"type":"text","text":"Shots:"})];
        blocks.extend(std::iter::repeat_n(png, 12));
        blocks.push(json!({"type":"image","source":{"type":"base64","media_type":"image/gif","data":PNG}}));
        let many = claude_record(dir.path(), "many", "assistant", "end_turn", json!(blocks));
        let read = crate::parse_final(&many, MAX_TEXT_BYTES).unwrap().unwrap();
        assert_eq!(read.images.len(), 10);
        assert_eq!(
            read.text,
            "Shots:\n\n_3 images not attached: 2 past the ten a reply attaches, 1 could not be read._"
        );
    }

    fn claude_tool_previews_exclude_user_images_text_and_final_references() {
        let dir = tempdir();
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
        // A tool image that cannot be read is said in its place; the tool's text stays out.
        let said = read(
            "claude",
            CLAUDE_SESSION,
            "c",
            Some(&path),
            Some(&result.cursor),
        )
        .unwrap();
        assert_eq!(said.messages.len(), 1);
        assert!(said.messages[0].images.is_empty());
        assert_eq!(
            said.messages[0].text,
            "_1 image not attached: could not be read._"
        );
    }

    fn claude_deferred_baseline_requires_fresh_real_root_user() {
        let dir = tempdir();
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

    fn a_read_since_a_time_gets_the_first_reply_after_it_and_none_before() {
        let dir = tempdir();
        let path = dir.path().join(format!("{CLAUDE_SESSION}.jsonl"));
        let since = 1_795_888_444_910;
        let at = |ms: i64| json!(chrono::DateTime::from_timestamp_millis(ms).unwrap().to_rfc3339());
        let mut file = File::create(&path).unwrap();
        // A turn of the conversation before its process started, as a resumed one has.
        let mut old = claude_record(dir.path(), "old-user", "user", "", json!("before"));
        old["timestamp"] = at(since - 60_000);
        let mut reply = claude_record(dir.path(), "old-reply", "assistant", "end_turn",
                                      json!([{"type":"text","text":"old"}]));
        reply["timestamp"] = at(since - 59_000);
        writeln!(file, "{old}\n{reply}").unwrap();
        // The first message after it, and its reply, both written before anyone read.
        let mut first = old.clone();
        first["uuid"] = json!("first-user");
        first["timestamp"] = at(since + 4_000);
        first["message"]["content"] = json!("first message");
        let mut answer = claude_record(dir.path(), "first-reply", "assistant", "end_turn",
                                       json!([{"type":"text","text":"first reply"}]));
        answer["timestamp"] = at(since + 4_400);
        writeln!(file, "{first}\n{answer}").unwrap();
        drop(file);
        // At the end, as a chat the router made baselines, it is gone.
        let end = read("claude", CLAUDE_SESSION, "c", Some(&path), None).unwrap();
        let after = read("claude", CLAUDE_SESSION, "c", Some(&path), Some(&end.cursor)).unwrap();
        assert!(after.messages.is_empty());
        // From the process's start it comes, once, and the older turn never.
        let cursor = read_since(CLAUDE_SESSION, "c", Some(&path), since);
        let got = read("claude", CLAUDE_SESSION, "c", Some(&path), Some(&cursor)).unwrap();
        assert_eq!(got.messages.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["first reply"]);
        let again = read("claude", CLAUDE_SESSION, "c", Some(&path), Some(&got.cursor)).unwrap();
        assert!(again.messages.is_empty());
    }

    fn claude_background_jobs_are_told_in_words_with_the_open_ones_output() {
        let dir = tempdir();
        let (path, mut file) = claude_file(dir.path());
        let tasks = own_tasks(dir.path(), &path);
        let started = |call: &str, result: Value| {
            let mut record = claude_record(dir.path(), call, "user", "", json!([
                {"type":"tool_result","tool_use_id":call,"content":"started"}
            ]));
            record["toolUseResult"] = result;
            record["timestamp"] = json!("2026-01-02T03:04:05.000Z");
            record
        };
        let command = format!("npm run build\n{}", "x".repeat(20_000));
        writeln!(file, "{}", claude_record(dir.path(), "a1", "assistant", "tool_use", json!([
            {"type":"tool_use","id":"toolu_a","name":"Bash","input":{"command":command,"description":"Build the site","run_in_background":true}},
            {"type":"tool_use","id":"toolu_b","name":"Bash","input":{"command":"sleep 5 &&\n  echo made","run_in_background":true}},
            {"type":"tool_use","id":"toolu_c","name":"Monitor","input":{"command":"tail -f made.log","description":"Watch the log","timeout_ms":60000}}
        ]))).unwrap();
        writeln!(file, "{}", started("toolu_a", json!({"backgroundTaskId":"ba","backgroundOutputPath":tasks.join("ba.output")}))).unwrap();
        writeln!(file, "{}", started("toolu_b", json!({"backgroundTaskId":"bb","backgroundOutputPath":tasks.join("bb.output")}))).unwrap();
        writeln!(file, "{}", started("toolu_c", json!({"taskId":"mc","timeoutMs":60000,"persistent":false}))).unwrap();
        fs::write(tasks.join("ba.output"), "10%\r\u{1b}[32m100%\u{1b}[0m\nbuilt\n").unwrap();
        // A link, as Claude's are for subagents, is never read.
        fs::write(dir.path().join("private"), "private").unwrap();
        std::os::unix::fs::symlink(dir.path().join("private"), tasks.join("bb.output")).unwrap();

        let told = jobs(CLAUDE_SESSION, Some(&path), &["ba", "bb", "mc", "zz"], Some("ba"), None).unwrap();
        let titles: Vec<_> = told.jobs.iter().map(|job| (job.id.as_str(), job.title.as_deref(), job.ended)).collect();
        assert_eq!(titles, [
            ("ba", Some("Build the site"), false),
            ("bb", Some("sleep 5 && echo made"), false),
            ("mc", Some("Watch the log"), false),
            ("zz", None, false),
        ]);
        assert_eq!(told.jobs[0].started_ms, Some(1_767_323_045_000));
        assert_eq!(told.jobs[3].started_ms, None);
        let open = told.open.unwrap();
        assert_eq!((open.output.as_deref(), open.output_truncated), (Some("100%\nbuilt"), false));
        assert!(open.command_truncated && open.command.unwrap().starts_with("npm run build\nxxx"));
        let linked = jobs(CLAUDE_SESSION, Some(&path), &["bb"], Some("bb"), None).unwrap().open.unwrap();
        assert_eq!((linked.command.as_deref(), linked.output), (Some("sleep 5 &&\n  echo made"), None));
        // Only one of the jobs asked about is opened.
        assert_eq!(jobs(CLAUDE_SESSION, Some(&path), &["bb"], Some("ba"), None).unwrap().open, None);

        // What is written later is read too: an end, and a job not told of before.
        writeln!(file, "{}", claude_record(dir.path(), "u9", "user", "", json!(
            "<task-notification>\n<task-id>ba</task-id>\n<tool-use-id>toolu_a</tool-use-id>\n<status>completed</status>\n</task-notification>"
        ))).unwrap();
        writeln!(file, "{}", claude_record(dir.path(), "a2", "assistant", "tool_use", json!([
            {"type":"tool_use","id":"toolu_z","name":"Bash","input":{"command":"make","run_in_background":true}}
        ]))).unwrap();
        writeln!(file, "{}", started("toolu_z", json!({"backgroundTaskId":"zz"}))).unwrap();
        let told = jobs(CLAUDE_SESSION, Some(&path), &["ba", "zz"], None, None).unwrap();
        assert!(told.jobs[0].ended);
        assert_eq!((told.jobs[1].title.as_deref(), told.jobs[1].ended), (Some("make"), false));
    }

    fn claude_a_job_ended_once_its_process_or_its_agent_is_gone() {
        let dir = tempdir();
        let (path, mut file) = claude_file(dir.path());
        let tasks = own_tasks(dir.path(), &path);
        let mut start = |id: &str, at: String, result: Value| {
            let mut record = claude_record(dir.path(), id, "user", "", json!([
                {"type":"tool_result","tool_use_id":id,"content":"started"}
            ]));
            record["toolUseResult"] = result;
            record["timestamp"] = json!(at);
            writeln!(file, "{record}").unwrap();
        };
        let now = || chrono::Utc::now().to_rfc3339();
        let output = tasks.join("ba.output");
        let mut child = std::process::Command::new("sleep")
            .arg("60")
            .stdout(fs::File::create(&output).unwrap())
            .spawn()
            .unwrap();
        start("ba", now(), json!({"backgroundTaskId":"ba","backgroundOutputPath":output}));
        start("mc", now(), json!({"taskId":"mc","timeoutMs":60000,"persistent":false}));
        start("mo", "2026-01-02T03:04:05.000Z".into(), json!({"taskId":"mo","timeoutMs":60000,"persistent":false}));
        let ended = |id: &str, pid| {
            let told = jobs(CLAUDE_SESSION, Some(&path), &[id], Some(id), pid).unwrap();
            assert_eq!(told.jobs[0].ended, told.open.as_ref().unwrap().ended);
            told.jobs[0].ended
        };
        let agent = Some(std::process::id());
        assert!(!ended("ba", agent) && !ended("mc", agent));
        // An earlier process of the agent started it, and took it along.
        assert!(ended("mo", agent));
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(ended("ba", agent));
        // A watcher has no process to go by, and an agent that is gone none at all.
        assert!(!ended("mc", agent) && !ended("ba", None) && !ended("mo", None));
    }

    fn claude_a_watchers_output_is_found_in_its_sessions_own_folder_alone() {
        let dir = tempdir();
        let (path, mut file) = claude_file(dir.path());
        let tasks = own_tasks(dir.path(), &path);
        let result = |id: &str, result: Value| {
            let mut record = claude_record(dir.path(), id, "user", "", json!([
                {"type":"tool_result","tool_use_id":id,"content":"started"}
            ]));
            record["toolUseResult"] = result;
            record
        };
        let watcher = result("mc", json!({"taskId":"mc","timeoutMs":60000,"persistent":false}));
        writeln!(file, "{watcher}").unwrap();
        fs::write(tasks.join("mc.output"), "seen\n").unwrap();
        let output = |id: &str| {
            jobs(CLAUDE_SESSION, Some(&path), &[id], Some(id), None).unwrap().open.unwrap().output
        };
        assert_eq!(output("mc"), None);
        // Another job of the session names the folder; one elsewhere doesn't.
        let elsewhere = dir.path().join("elsewhere/tasks");
        fs::create_dir_all(&elsewhere).unwrap();
        for id in ["mc", "bb"] {
            fs::write(elsewhere.join(format!("{id}.output")), "private").unwrap();
        }
        writeln!(file, "{}", result("ba", json!({"backgroundTaskId":"ba","backgroundOutputPath":tasks.join("ba.output")}))).unwrap();
        writeln!(file, "{}", result("bb", json!({"backgroundTaskId":"bb","backgroundOutputPath":elsewhere.join("bb.output")}))).unwrap();
        assert_eq!(output("mc").as_deref(), Some("seen"));
        assert_eq!(output("bb"), None);

        // With none named, by the agent's environment, else Claude's default.
        use crate::Claude;
        use vendetta_harness::{JobAt, Plugin};
        let files = |environment: &[String]| {
            let job = JobAt { id: "mc", started: &watcher, transcript: &path, named: None, environment };
            Claude.job_output(&job).unwrap().files
        };
        assert_eq!(files(&[format!("CLAUDE_CODE_TMPDIR={}", dir.path().display())]), [tasks.join("mc.output")]);
        assert!(files(&["TMPDIR=/elsewhere".into()])[0].starts_with(format!("/tmp/claude-{}", vendetta_protocol_rt::process::uid())));
        let ended = |text: &str| claude_record(dir.path(), "n", "user", "", json!(text));
        let own = format!("<task-notification>\n<task-id>x</task-id>\n<output-file>{}</output-file>\n", tasks.join("x.output").display());
        assert!(Claude.names_job_output(&ended(&own), &path));
        assert!(!Claude.names_job_output(&ended(&own.replace("<task-id>", "<summary>")), &path));
    }

    fn claude_tool_calls_are_read_in_full_by_their_keys() {
        use vendetta_protocol::relayed::ToolStatus;
        let dir = tempdir();
        let (path, mut file) = claude_file(dir.path());
        let key = |id: &str| vendetta_harness::edits::key_of(id);
        writeln!(file, "{}", claude_record(dir.path(), "a1", "assistant", "tool_use", json!([
            {"type":"tool_use","id":"toolu_a","name":"Bash","input":{"command":"cargo test\n--locked","description":"Run"}},
            {"type":"tool_use","id":"toolu_b","name":"Read","input":{"file_path":"/x/a.rs"}},
            {"type":"tool_use","id":"toolu_c","name":"Grep","input":{"pattern":"[1, 2]"}}
        ]))).unwrap();
        // Still running: no result yet.
        let open = tool_detail("claude", CLAUDE_SESSION, Some(&path), &key("toolu_a")).unwrap().unwrap();
        assert_eq!((open.name.as_str(), open.status), ("Bash", ToolStatus::Running));
        let shown: Vec<_> = open.input.iter().map(|field| (field.label.as_str(), field.text.as_str())).collect();
        assert_eq!(shown, [("description", "Run"), ("command", "cargo test\n--locked")]);
        let output: String = (0..60).map(|n| format!("line {n}\n")).collect();
        writeln!(file, "{}", claude_record(dir.path(), "u1", "user", "", json!([
            {"type":"tool_result","tool_use_id":"toolu_a","content":output},
            {"type":"tool_result","tool_use_id":"toolu_b","is_error":true,"content":[{"type":"text","text":"No such file"}]}
        ]))).unwrap();
        let done = tool_detail("claude", CLAUDE_SESSION, Some(&path), &key("toolu_a")).unwrap().unwrap();
        assert_eq!(done.status, ToolStatus::Ok);
        let shown = done.output.unwrap();
        assert!(done.output_truncated && shown.starts_with("line 20") && shown.ends_with("line 59"), "{shown}");
        let failed = tool_detail("claude", CLAUDE_SESSION, Some(&path), &key("toolu_b")).unwrap().unwrap();
        assert_eq!((failed.status, failed.output.as_deref()), (ToolStatus::Failed, Some("No such file")));
        // Text that looks like JSON stays text.
        let grep = tool_detail("claude", CLAUDE_SESSION, Some(&path), &key("toolu_c")).unwrap().unwrap();
        assert!(grep.input.iter().any(|field| field.text == "[1, 2]"), "{:?}", grep.input);
        assert_eq!(grep.status, ToolStatus::Running);
    }

    fn claude_progress_is_opt_in_and_tracks_real_user_and_final_boundaries() {
        for commentary in [false, true] {
            for reasoning in [false, true] {
                let dir = tempdir();
                let (path, mut file) = claude_file(dir.path());
                let selected = ProgressContent {
                    commentary,
                    reasoning,
                    tool_calls: false,
                    separate_responses: false,
                    edits: false,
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

    fn claude_replacement_resets_and_invalidates_exact_final_reference() {
        let dir = tempdir();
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

    fn claude_large_history_is_incremental_and_reread_is_exact() {
        let dir = tempdir();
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
    fn progress_lists_the_turns_open_tool_calls_or_its_newest_done() {
        let call = |name: &str, detail: &str| vendetta_harness::wire::ToolCall {
            name: name.into(),
            detail: Some(detail.into()),
            done: false,
        };
        let done = |name: &str, detail: &str| vendetta_harness::wire::ToolCall {
            done: true,
            ..call(name, detail)
        };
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

        let claude = tempdir();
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
}

both! {
    fn claudes_own_words_for_a_failed_request_are_marked_as_an_error() {
        let dir = tempdir();
        let (path, mut file) = claude_file(dir.path());
        let base = read("claude", CLAUDE_SESSION, "conversation", Some(&path), None).unwrap();
        const FILLER: &str = "No response requested.";
        let errors = ["rate_limit", "authentication_failed", "server_error", FILLER];
        for name in errors.into_iter().chain(["answer"]) {
            let text = json!([{"type": "text", "text": name}]);
            let mut record = claude_record(dir.path(), name, "assistant", "stop_sequence", text);
            if name == FILLER {
                // For a turn that broke off, once the session goes on.
                record["message"]["model"] = json!("<synthetic>");
            } else if name != "answer" {
                record["isApiErrorMessage"] = json!(true);
                record["error"] = json!(name);
            }
            record["timestamp"] = json!("2026-12-14T14:00:00Z");
            writeln!(file, "{record}").unwrap();
        }
        let got = read("claude", CLAUDE_SESSION, "conversation", Some(&path), Some(&base.cursor));
        let messages = got.unwrap().messages;
        let expected: Vec<_> = errors
            .iter()
            .map(|name| ((*name).to_owned(), true))
            .chain([("answer".to_owned(), false)])
            .collect();
        let marked: Vec<_> = messages.iter().map(|m| (m.text.clone(), m.error)).collect();
        assert_eq!(marked, expected);
        let content = HistoryContent {
            responses: false,
            reasoning: false,
            hidden: false,
        };
        let entries = history_of("claude", CLAUDE_SESSION, Some(&path), 5, content)
            .unwrap()
            .unwrap();
        let shown: Vec<_> = entries.iter().map(|e| (e.text.clone(), e.error)).collect();
        assert_eq!(shown, expected);
        // A reply is found in the history by the record its reference names.
        let record = |m: &vendetta_harness::wire::Message| {
            m.final_reference.as_ref().map(|reference| reference.record_id.clone())
        };
        let records: Vec<_> = messages.iter().map(record).collect();
        assert!(records.iter().all(Option::is_some));
        assert_eq!(entries.iter().map(|e| e.record.clone()).collect::<Vec<_>>(), records);
    }
}

both! {
    fn what_claude_is_told_between_turns_is_hidden_input_once_it_works_on_it() {
        let dir = tempdir();
        let (path, mut file) = claude_file(dir.path());
        let said = |id: &str, text: &str, more: &[&str]| {
            let mut record = claude_record(dir.path(), id, "user", "", json!(text));
            for field in more {
                record[*field] = json!(true);
            }
            record
        };
        let reply = |id: &str| {
            let text = json!([{"type": "text", "text": id}]);
            claude_record(dir.path(), id, "assistant", "end_turn", text)
        };
        let step = |id: &str| {
            let call = json!([{"type": "tool_use", "id": id, "name": "Bash", "input": {}}]);
            claude_record(dir.path(), id, "assistant", "tool_use", call)
        };
        let task = "<task-notification>\n<tool-use-id>older</tool-use-id>\n</task-notification>";
        let records = [
            said("one", "one", &[]),
            step("s1"),
            // While at work: the same turn.
            said("told", "PRIVATE_NOTE", &["isMeta"]),
            said("task", task, &[]),
            reply("first"),
            // A Stop hook's block: the turn goes on.
            said("hook", "Stop hook feedback:\nPRIVATE_HOOK", &["isMeta"]),
            reply("second"),
            // Another session's message.
            said("peer", "PRIVATE_PEER", &["isMeta"]),
            step("s2"),
            reply("to the peer"),
            // Context of the prompt that follows.
            said("context", "PRIVATE_CONTEXT", &["isMeta"]),
            said("two", "two", &[]),
            reply("third"),
            said("summary", "PRIVATE_SUMMARY", &["isCompactSummary"]),
            reply("after a compaction"),
            said("last", "PRIVATE_LAST", &["isMeta"]),
        ];
        for record in &records {
            writeln!(file, "{record}").unwrap();
        }
        let content = HistoryContent {
            responses: false,
            reasoning: false,
            hidden: true,
        };
        let entries = history_of("claude", CLAUDE_SESSION, Some(&path), 20, content)
            .unwrap()
            .unwrap();
        let texts: Vec<_> = entries[1..].iter().map(|entry| entry.text.as_str()).collect();
        let expected = [
            "one", "first", "second", "", "to the peer", "two", "third", "", "after a compaction",
        ];
        assert_eq!(texts, expected);
    }
}

both! {
    fn a_prompt_joins_a_turn_not_over_and_none_that_a_command_or_a_turn_without_words_left() {
        let dir = tempdir();
        let (path, mut file) = claude_file(dir.path());
        let user = |text: &str| claude_record(dir.path(), text, "user", "", json!(text));
        let reply = |stop: &str, content| claude_record(dir.path(), "reply", "assistant", stop, content);
        let call = json!([{"type": "tool_use", "id": "t", "name": "Bash", "input": {}}]);
        for record in [
            reply("end_turn", json!([{"type": "text", "text": "Hello."}])),
            // Claude carries it out itself.
            user("<command-name>/model</command-name>\n<command-message>model</command-message>"),
            user("after a command"),
            reply("tool_use", call.clone()),
            user("at work"),
            reply("tool_use", call),
            json!({"type":"system","subtype":"turn_duration","sessionId":CLAUDE_SESSION}),
            user("after a turn without words"),
            // One that prompts the agent.
            user("<command-message>review</command-message>\n<command-name>/review</command-name>"),
            user("after a command at work"),
        ] {
            writeln!(file, "{record}").unwrap();
        }
        let of = |hidden: bool| {
            let content = HistoryContent { responses: false, reasoning: false, hidden };
            let entries = history_of("claude", CLAUDE_SESSION, Some(&path), 20, content);
            let entries = entries.unwrap().unwrap().into_iter();
            entries.filter(|entry| entry.joined).map(|entry| entry.text).collect::<Vec<_>>()
        };
        assert_eq!(of(true), ["at work", "after a command at work"]);
        assert!(of(false).is_empty());
    }
}

both! {
    fn a_prompt_after_what_claude_goes_on_with_joins_it_and_one_after_context_does_not() {
        type Told<'a> = dyn Fn(&Path) -> Vec<Value> + 'a;
        let user = |cwd: &Path, text: &str| claude_record(cwd, "told", "user", "", json!(text));
        let meta = |cwd: &Path, text: &str| {
            let mut record = user(cwd, text);
            record["isMeta"] = json!(true);
            record
        };
        // As the mod gives it, not in the owner's name.
        let mods = |mut record: Value| {
            record["origin"] = json!({"kind": "plugin", "name": "vendetta"});
            record
        };
        // The prompts that joined, of the records after a prompt's step and final.
        let joined = |then: &Told| {
            let dir = tempdir();
            let (path, mut file) = claude_file(dir.path());
            let call = json!([{"type": "tool_use", "id": "own", "name": "Bash", "input": {}}]);
            let done = |id: &str| {
                let text = json!([{"type": "text", "text": "Done"}]);
                claude_record(dir.path(), id, "assistant", "end_turn", text)
            };
            let mut records = vec![
                done("before"),
                user(dir.path(), "one"),
                claude_record(dir.path(), "step", "assistant", "tool_use", call),
                done("done"),
            ];
            records.extend(then(dir.path()));
            records.push(user(dir.path(), "two"));
            for record in records {
                writeln!(file, "{record}").unwrap();
            }
            let content = HistoryContent { responses: false, reasoning: false, hidden: true };
            let entries = history_of("claude", CLAUDE_SESSION, Some(&path), 20, content);
            let entries = entries.unwrap().unwrap().into_iter();
            entries.filter(|entry| entry.joined).map(|entry| entry.text).collect::<Vec<_>>()
        };
        let task = |cwd: &Path, call: &str| {
            let id = format!("<tool-use-id>{call}</tool-use-id>");
            user(cwd, &format!("<task-notification>\n{id}\n</task-notification>"))
        };
        let error = |cwd: &Path| {
            let text = json!([{"type": "text", "text": "API Error"}]);
            let mut record = claude_record(cwd, "failed", "assistant", "stop_sequence", text);
            record["isApiErrorMessage"] = json!(true);
            record["error"] = json!("overloaded");
            record
        };
        let turn_end =
            || json!({"type":"system","subtype":"turn_duration","sessionId":CLAUDE_SESSION});
        let goes_on: [(&str, &Told); 7] = [
            ("its own job", &|cwd| vec![task(cwd, "own")]),
            // The end of the turn before may be recorded late.
            ("its own job, then the turn's end", &|cwd| vec![task(cwd, "own"), turn_end()]),
            ("another job", &|cwd| vec![task(cwd, "older")]),
            ("a Stop hook's block", &|cwd| vec![meta(cwd, "Stop hook feedback:\nPRIVATE")]),
            ("the mod's continuation", &|cwd| vec![error(cwd), mods(user(cwd, "Go on"))]),
            ("the mod's continuation past a reply", &|cwd| vec![mods(user(cwd, "Go on"))]),
            ("another session's message", &|cwd| vec![meta(cwd, "PRIVATE_PEER")]),
        ];
        for (what, records) in goes_on {
            assert_eq!(joined(records), ["two"], "{what}");
        }
        const NOTE: &str = "<system-reminder>PRIVATE</system-reminder>";
        const CAVEAT: &str = "<local-command-caveat>PRIVATE</local-command-caveat>";
        const COMMAND: &str = "<command-name>/model</command-name>\n<command-message>model</command-message>";
        let context: [(&str, &Told); 6] = [
            ("a note", &|cwd| vec![meta(cwd, NOTE)]),
            ("the mod's note", &|cwd| vec![mods(meta(cwd, NOTE))]),
            ("a command", &|cwd| vec![meta(cwd, CAVEAT), user(cwd, COMMAND)]),
            ("a command the mod passed on", &|cwd| {
                vec![mods(meta(cwd, CAVEAT)), mods(user(cwd, COMMAND))]
            }),
            ("a compaction's summary", &|cwd| {
                let mut record = user(cwd, "PRIVATE_SUMMARY");
                record["isCompactSummary"] = json!(true);
                vec![record]
            }),
            ("a skill's text", &|cwd| {
                let mut record = meta(cwd, "");
                record["message"]["content"] = json!([{"type": "text", "text": "PRIVATE"}]);
                vec![record]
            }),
        ];
        for (what, records) in context {
            assert!(joined(records).is_empty(), "{what}");
        }
    }
}

both! {
    fn a_turn_is_over_only_where_nothing_after_its_end_goes_on() {
        type Told<'a> = dyn Fn(&Path) -> Vec<Value> + 'a;
        // Five seconds into the minute, when what an earlier process ran is gone.
        const STARTED: i64 = 1_798_279_205_000;
        let at = |mut record: Value, second: u32| {
            record["timestamp"] = json!(format!("2026-12-26T10:00:{second:02}.000Z"));
            record
        };
        let user = |cwd: &Path, text: &str| claude_record(cwd, "told", "user", "", json!(text));
        let meta = |cwd: &Path, text: &str| {
            let mut record = user(cwd, text);
            record["isMeta"] = json!(true);
            record
        };
        let call = |cwd: &Path| {
            let call = json!([{"type": "tool_use", "id": "own", "name": "Bash", "input": {}}]);
            claude_record(cwd, "step", "assistant", "tool_use", call)
        };
        let done = |cwd: &Path| {
            let text = json!([{"type": "text", "text": "Done"}]);
            claude_record(cwd, "done", "assistant", "end_turn", text)
        };
        let task = |cwd: &Path| {
            user(cwd, "<task-notification>\n<tool-use-id>own</tool-use-id>\n</task-notification>")
        };
        let hook = |cwd: &Path| meta(cwd, "Stop hook feedback:\nPRIVATE");
        let over_from = |from: u32, work: &[&str], then: &Told| {
            let dir = tempdir();
            let (path, mut file) = claude_file(dir.path());
            let mut second = from;
            for record in then(dir.path()) {
                second += 1;
                writeln!(file, "{}", at(record, second)).unwrap();
            }
            let session = vendetta_harness::wire::SessionRef {
                session_id: CLAUDE_SESSION.into(),
                hint: Some(path.clone()),
            };
            let work = work.iter().map(|id| (*id).to_owned()).collect();
            let session = vendetta_harness::wire::TurnOverRead {
                session,
                work,
                started_ms: Some(STARTED),
            };
            let over = harness().turn_over(&session).unwrap();
            // While a record is being written, nothing is certain.
            write!(file, "{{\"type\":").unwrap();
            assert_eq!(harness().turn_over(&session).unwrap(), None);
            over.map(|at| at / 1000 % 60)
        };
        let over_with = |work: &[&str], then: &Told| over_from(10, work, then);
        let over = |then: &Told| over_with(&[], then);
        let stopped = |cwd: &Path| {
            let text = json!([{"type": "text", "text": "[Request interrupted by user]"}]);
            claude_record(cwd, "stop", "user", "", text)
        };
        let ended: [(&str, i64, &Told); 4] = [
            ("answered", 12, &|cwd| vec![call(cwd), done(cwd)]),
            ("stopped", 12, &|cwd| vec![call(cwd), stopped(cwd)]),
            ("woken and answered", 14, &|cwd| vec![done(cwd), task(cwd), call(cwd), done(cwd)]),
            ("answered, then a note", 12, &|cwd| {
                vec![done(cwd), meta(cwd, "<system-reminder>PRIVATE</system-reminder>")]
            }),
        ];
        for (what, second, records) in ended {
            assert_eq!(over(records), Some(second), "{what}");
        }
        let open: [(&str, &Told); 8] = [
            ("never prompted", &|_| Vec::new()),
            ("prompted", &|cwd| vec![done(cwd), user(cwd, "go")]),
            ("in a call", &|cwd| vec![user(cwd, "go"), call(cwd)]),
            ("woken by its task", &|cwd| vec![done(cwd), task(cwd)]),
            ("woken by its task, in a call", &|cwd| vec![done(cwd), task(cwd), call(cwd)]),
            ("sent on by a Stop hook", &|cwd| vec![done(cwd), hook(cwd)]),
            ("sent on by a Stop hook, in a call", &|cwd| vec![done(cwd), hook(cwd), call(cwd)]),
            ("another session's message", &|cwd| vec![done(cwd), meta(cwd, "PRIVATE_PEER")]),
        ];
        for (what, records) in open {
            assert_eq!(over(records), None, "{what}");
        }

        // Work the session's status last named: over once it ended, and a turn since.
        let told = |status: &str| {
            format!("<task-notification>\n<task-id>sub</task-id>\n{status}\n</task-notification>")
        };
        let ends = |cwd: &Path| user(cwd, &told("<status>completed</status>"));
        let within = |cwd: &Path| {
            let mut record = user(cwd, "");
            record["type"] = json!("attachment");
            record.as_object_mut().unwrap().remove("message");
            record["attachment"] =
                json!({"type": "queued_command", "prompt": told("<status>failed</status>")});
            record
        };
        let event = |cwd: &Path| user(cwd, &told("<event>PRIVATE</event>"));
        let resumed = |cwd: &Path| {
            let result = json!([{"type": "tool_result", "tool_use_id": "own",
                "content": "Resuming agent sub"}]);
            claude_record(cwd, "resumed", "user", "", result)
        };
        let works: [(&str, bool, &Told); 6] = [
            ("not told of", false, &|cwd| vec![done(cwd)]),
            ("ended, no turn since", false, &|cwd| vec![done(cwd), ends(cwd)]),
            ("ended, then answered", true, &|cwd| vec![done(cwd), ends(cwd), done(cwd)]),
            ("ended within a turn", true, &|cwd| vec![call(cwd), within(cwd), done(cwd)]),
            ("an event of it", false, &|cwd| vec![done(cwd), event(cwd), done(cwd)]),
            ("resumed since", false, &|cwd| {
                vec![done(cwd), ends(cwd), call(cwd), resumed(cwd), done(cwd)]
            }),
        ];
        for (what, is_over, records) in works {
            assert_eq!(over_with(&["sub"], records).is_some(), is_over, "{what}");
            assert_eq!(over_with(&["sub", "other"], records), None, "{what}, with another");
        }

        // Work no status named, as the transcript alone shows it started.
        let asks = |cwd: &Path| {
            let call = json!([{"type": "tool_use", "id": "own", "name": "Agent",
                "input": {"run_in_background": true}}]);
            claude_record(cwd, "asks", "assistant", "tool_use", call)
        };
        let result = |cwd: &Path, result: Value| {
            let content = json!([{"type": "tool_result", "tool_use_id": "own", "content": "PRIVATE",
                "is_error": result.is_string()}]);
            let mut record = claude_record(cwd, "result", "user", "", content);
            record["toolUseResult"] = result;
            record
        };
        let expired = "<event>[Monitor expired after 30m with no events delivered.]</event>";
        for started in [
            json!({"status": "async_launched", "isAsync": true, "agentId": "sub"}),
            json!({"status": "async_launched", "taskId": "sub", "runId": "run"}),
            json!({"status": "remote_launched", "taskId": "sub"}),
            json!({"stdout": "", "backgroundTaskId": "sub"}),
            json!({"taskId": "sub", "timeoutMs": 1000, "persistent": false}),
            json!({"success": true, "resumedAgentId": "sub"}),
            json!({"subscription": {"taskId": "sub"}}),
        ] {
            let starts = |cwd: &Path| vec![asks(cwd), result(cwd, started.clone()), done(cwd)];
            let then = |last: &dyn Fn(&Path) -> Value| {
                over(&|cwd| [starts(cwd), vec![last(cwd), done(cwd)]].concat()).is_some()
            };
            assert_eq!(over(&starts), None, "{started}");
            assert!(then(&ends), "{started}");
            assert!(then(&within), "{started}");
            assert!(then(&|cwd| user(cwd, &told(expired))), "{started}");
            assert!(then(&|cwd| result(cwd, json!({"task_id": "sub", "task_type": "local_bash"}))));
            assert!(!then(&event), "{started}");
            assert_eq!(over(&|cwd| [starts(cwd), vec![ends(cwd)]].concat()), None, "{started}");
            let again = |cwd: &Path| [starts(cwd), vec![ends(cwd), done(cwd)], starts(cwd)].concat();
            assert_eq!(over(&again), None, "{started}, again");
            // By a process before this one.
            assert!(over_from(0, &[], &|cwd| [starts(cwd), vec![done(cwd); 3]].concat()).is_some());
        }
        for (answered, is_over) in [
            (json!({"status": "teammate_spawned", "agent_id": "sub"}), false),
            (json!({"status": "other_launched"}), false),
            (json!({"something": "new"}), false),
            (json!({"status": "completed", "agentId": "sub"}), true),
            (json!("Error: refused"), true),
        ] {
            let records = |cwd: &Path| {
                vec![asks(cwd), result(cwd, answered.clone()), done(cwd), ends(cwd), done(cwd)]
            };
            assert_eq!(over(&records).is_some(), is_over, "{answered}");
        }
        // A long call to an MCP server, moved there by Claude, says so in words alone.
        let said = |text: &str, call: Value| {
            let text = text.to_owned();
            move |cwd: &Path| {
                let mut record = result(cwd, call.clone());
                record["message"]["content"][0]["content"] = json!([{"type": "text", "text": text}]);
                record
            }
        };
        let blocks = json!([{"type": "text", "text": "PRIVATE"}]);
        for text in [
            "MCP tool \"PRIVATE\" was moved to the background as task sub. You can keep working",
            "MCP tool \"PRIVATE\" has run for 120s. It was moved to the background as task sub. Reply to that message now",
            "This call did not run. The same call is still running in the background as task sub.",
        ] {
            for shape in [blocks.clone(), json!("PRIVATE"), json!({"content": blocks})] {
                let moved = said(text, shape);
                assert_eq!(over(&|cwd| vec![call(cwd), moved(cwd), done(cwd)]), None, "{text}");
                let ended = |cwd: &Path| vec![call(cwd), moved(cwd), done(cwd), ends(cwd), done(cwd)];
                assert!(over(&ended).is_some(), "{text}");
            }
        }
        let unread = said("MCP tool \"PRIVATE\" was moved to the background as task . Reply", blocks.clone());
        let ended = |cwd: &Path| vec![call(cwd), unread(cwd), done(cwd), ends(cwd), done(cwd)];
        assert_eq!(over(&ended), None);
        // Those a script left there: which, nothing here follows.
        let left = "MCP calls that moved to the background and keep running: PRIVATE (task_id \"sub\")";
        for text in [left.to_owned(), format!("PRIVATE\n<log>[stderr] {left}")] {
            let scripts = said(&text, json!({"stdout": "PRIVATE"}));
            let ended = |cwd: &Path| vec![call(cwd), scripts(cwd), done(cwd), ends(cwd), done(cwd)];
            assert_eq!(over(&ended), None, "{text}");
        }
        // The same words quoted, printed by a command or reported by a subagent moved nothing.
        let moved = "MCP tool \"PRIVATE\" was moved to the background as task sub.";
        let quoted = format!("The log says: {moved} And: {left}");
        let printed = json!({"stdout": "PRIVATE", "isImage": false});
        let reported = json!({"status": "completed", "agentId": "own", "content": blocks});
        for (text, shape) in [
            (quoted.as_str(), blocks.clone()),
            (quoted.as_str(), reported.clone()),
            (left, reported),
            (moved, printed.clone()),
            (left, printed),
        ] {
            let nothing = said(text, shape);
            assert!(over(&|cwd| vec![call(cwd), nothing(cwd), done(cwd)]).is_some(), "{text}");
        }
        // Its todo list counts tasks too.
        let todo = |cwd: &Path| {
            vec![call(cwd), result(cwd, json!({"taskId": "1", "updatedFields": []})), done(cwd)]
        };
        assert!(over(&todo).is_some());
        // Started before the part of the file that is read first.
        let long = |cwd: &Path| {
            let filler = json!([{"type": "tool_result", "tool_use_id": "own",
                "content": "x".repeat(5 * 1024 * 1024)}]);
            vec![
                asks(cwd),
                result(cwd, json!({"backgroundTaskId": "sub"})),
                claude_record(cwd, "long", "user", "", filler),
                done(cwd),
                done(cwd),
            ]
        };
        assert_eq!(over(&long), None);
        // More written than is read, by this process, and by one before it.
        let longer = |cwd: &Path| {
            let filler = json!([{"type": "tool_result", "tool_use_id": "own",
                "content": "x".repeat(33 * 1024 * 1024)}]);
            let filler = claude_record(cwd, "long", "user", "", filler);
            [vec![filler], vec![done(cwd); 9]].concat()
        };
        assert_eq!(over(&longer), None);
        assert!(over_from(0, &[], &longer).is_some());
    }
}

both! {
    fn an_error_a_command_the_mod_passed_on_follows_is_shown() {
        let dir = tempdir();
        let (path, mut file) = claude_file(dir.path());
        let text = json!([{"type": "text", "text": "API Error"}]);
        let mut error = claude_record(dir.path(), "e", "assistant", "stop_sequence", text);
        error["isApiErrorMessage"] = json!(true);
        error["error"] = json!("overloaded");
        let mods = |text: &str, meta: bool| {
            let mut record = claude_record(dir.path(), "told", "user", "", json!(text));
            record["origin"] = json!({"kind": "plugin", "name": "vendetta"});
            record["isMeta"] = json!(meta);
            record
        };
        for record in [
            error,
            mods("<local-command-caveat>PRIVATE</local-command-caveat>", true),
            mods("<command-name>/model</command-name>\n<command-message>model</command-message>", false),
        ] {
            writeln!(file, "{record}").unwrap();
        }
        let content = HistoryContent { responses: false, reasoning: false, hidden: false };
        let entries = history_of("claude", CLAUDE_SESSION, Some(&path), 20, content);
        let last = entries.unwrap().unwrap().pop().unwrap();
        assert_eq!((last.text.as_str(), last.error), ("API Error", true));
    }
}

both! {
    fn a_conversation_from_another_computer_brings_only_what_is_its_own() {
        use vendetta_harness::wire::SessionPlaced;
        let dir = tempdir();
        let (path, _) = claude_file(dir.path());
        let said = fs::read_to_string(&path).unwrap();
        fs::remove_file(&path).unwrap();
        let config = dir.path().join("config");
        // SAFETY: nextest runs each test in a process of its own, and this one has started no thread
        // yet. It is where they are put: never the owner's own folder.
        unsafe { std::env::set_var("CLAUDE_CONFIG_DIR", &config) };
        let name = |name: &str| name.replace("ID", CLAUDE_SESSION);
        let write = |path: &Path, text: &str| {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        let (own, shared) = (dir.path().join("own"), dir.path().join("shared"));
        let its = [
            "projects/-there/ID.jsonl",
            "projects/-there/ID/tool-results/one.txt",
            "file-history/ID/0a@v1",
            "plans/its-plan.md",
            "projects/-there/ID/subagents/ID.jsonl",
        ].map(name);
        for name in &its {
            write(&own.join(name), &said);
        }
        // What another computer's copy may name besides: none of it is this conversation's.
        let not_its = [
            "settings.json",
            "projects/-there/other.jsonl",
            "projects/-there/memory/MEMORY.md",
            "projects/-there/other/tool-results/one.txt",
            "skills/ID/SKILL.md",
            "plans/deep/ID.md",
        ].map(name);
        for name in &not_its {
            write(&own.join(name), "not its own");
        }
        write(&shared.join("MEMORY.md"), "remembered there");
        // A plan of this name is another conversation's here.
        write(&config.join("plans/its-plan.md"), "of here");

        let placed = SessionPlaced {
            session_id: CLAUDE_SESSION.into(),
            own: own.clone(),
            shared: Some(shared.clone()),
            project: "/here".into(),
            state: None,
        };
        let place = || harness().place_session(&placed);
        let transcript = config.join(&its[0]);
        let read = |name: &str| fs::read_to_string(config.join(name)).unwrap();
        // One that was ended halfway left some of what is remembered: that is not all.
        write(&config.join("projects/-here/.memory.moving/half.md"), "half");
        for _ in 0..2 {
            assert_eq!(place().unwrap(), transcript);
            assert_eq!(read(&its[4]), said);
            assert!(!config.join("projects/-here/memory/half.md").exists());
            for name in &its[..3] {
                assert_eq!(read(name), said, "{name}");
            }
            assert_eq!(read("plans/its-plan.md"), "of here");
            assert_eq!(read("projects/-here/memory/MEMORY.md"), "remembered there");
            for name in &not_its {
                assert!(!config.join(name).exists(), "{name}");
            }
        }

        // What this computer remembers of the project stays, and so do words its copy lacks.
        write(&config.join("projects/-here/memory/MEMORY.md"), "remembered here");
        let longer = format!("{said}{{\"type\":\"system\"}}\n");
        fs::write(&transcript, &longer).unwrap();
        for name in &its[1..3] {
            write(&config.join(name), "newer here");
        }
        let refused = place().unwrap_err().to_string();
        assert!(refused.contains("newer_here: "), "{refused}");
        for name in &its[1..3] {
            assert_eq!(read(name), "newer here", "{name}");
        }
        assert_eq!(read(&its[0]), longer);
        // The way back: it went on there, from all of this.
        fs::write(own.join(&its[0]), format!("{longer}{{\"type\":\"system\"}}\n")).unwrap();
        place().unwrap();
        assert!(read(&its[0]).len() > longer.len());
        assert_eq!(read("plans/its-plan.md"), "of here");
        // Once what it said here speaks of the plan, that is its own, changed there since.
        let planned = format!("{longer}{{\"type\":\"system\",\"slug\":\"its-plan\"}}\n");
        fs::write(&transcript, &planned).unwrap();
        fs::write(own.join(&its[0]), &planned).unwrap();
        fs::write(own.join("plans/its-plan.md"), "changed there").unwrap();
        place().unwrap();
        assert_eq!(read("plans/its-plan.md"), "changed there");
        assert_eq!(read("projects/-here/memory/MEMORY.md"), "remembered here");
        assert!(!fs::read_dir(transcript.parent().unwrap()).unwrap().flatten()
            .any(|file| file.file_name().to_string_lossy().ends_with(".moving")));

        // One without its transcript is nothing to go on with.
        fs::remove_file(own.join(&its[0])).unwrap();
        assert!(place().is_err());
    }
}

both! {
    fn a_conversation_s_files_are_its_own_and_no_link() {
        use vendetta_harness::wire::SessionRef;
        let dir = tempdir();
        let config = dir.path().join("config");
        let project = config.join("projects/-project");
        fs::create_dir_all(&project).unwrap();
        let (path, _) = claude_file(dir.path());
        let transcript = project.join(format!("{CLAUDE_SESSION}.jsonl"));
        fs::rename(&path, &transcript).unwrap();
        let mut said = fs::File::options().append(true).open(&transcript).unwrap();
        writeln!(said, "{}", json!({"type": "system", "slug": "its-plan"})).unwrap();
        let own = |name: &str| name.replace("ID", CLAUDE_SESSION);
        let mut names = vec![own("projects/-project/ID.jsonl")];
        for name in [
            "projects/-project/ID/subagents/agent-1.jsonl",
            "projects/-project/ID/subagents/agent-1.meta.json",
            "projects/-project/ID/tool-results/one.txt",
            "file-history/ID/0a@v1",
            "tasks/ID/1.json",
            "uploads/ID/photo.png",
            "plans/its-plan.md",
        ] {
            names.push(own(name));
        }
        for name in names.iter().skip(1).cloned().chain([
            own("projects/-project/memory/MEMORY.md"),
            own("session-env/ID/hook.sh"),
            own("file-history/other/0a@v1"),
            own("plans/another.md"),
        ]) {
            let path = config.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "x").unwrap();
        }
        let elsewhere = dir.path().join("secret");
        fs::write(&elsewhere, "x").unwrap();
        let link = project.join(CLAUDE_SESSION).join("tool-results/link.txt");
        std::os::unix::fs::symlink(&elsewhere, link).unwrap();

        let session = SessionRef { session_id: CLAUDE_SESSION.into(), hint: Some(transcript) };
        let listed = || {
            let found = harness().session_files(&session).unwrap().unwrap();
            assert_eq!(found.files[0].name, own("projects/-project/ID.jsonl"));
            let mut names: Vec<String> = found.files.into_iter().map(|file| file.name).collect();
            names.sort();
            (names, found.left_out)
        };
        names.sort();
        assert_eq!(listed(), (names.clone(), 0));

        // A folder that cannot be read is left out alone, and counted.
        use std::os::unix::fs::PermissionsExt;
        let closed = config.join(own("file-history/ID"));
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
        // Not so for root.
        let left_out = u64::from(fs::read_dir(&closed).is_err());
        let found = listed();
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o700)).unwrap();
        names.retain(|name| left_out == 0 || !name.starts_with("file-history"));
        assert_eq!(found, (names, left_out));

        // The memory is the project's, whichever of its folders the conversation ran in.
        use vendetta_harness::wire::ProjectRef;
        let shared = |project: &str| {
            let transcript = config.join(own("projects/-elsewhere/ID.jsonl"));
            let project = ProjectRef { transcript, project: project.into() };
            harness().project_files(&project).unwrap()
        };
        let memory = shared("/project").unwrap();
        assert_eq!(memory.folder, config.join("projects/-project/memory"));
        assert_eq!(memory.files.files[0].name, "MEMORY.md");
        assert_eq!((memory.files.files.len(), memory.files.left_out), (1, 0));
        assert_eq!(shared("/another"), None);
        fs::create_dir(config.join("projects/-led")).unwrap();
        std::os::unix::fs::symlink(&memory.folder, config.join("projects/-led/memory")).unwrap();
        assert_eq!(shared("/led"), None);
    }

    fn the_log_reads_a_transcript_in_whole_lines_and_from_the_start_once_it_was_replaced() {
        use vendetta_harness::wire::{Asks, LogRead, LogSaid, Noted, SessionRef};
        let dir = tempdir();
        let (path, mut file) = claude_file(dir.path());
        let read = |offset, mark| {
            let session = SessionRef { session_id: CLAUDE_SESSION.into(), hint: Some(path.clone()) };
            harness().log_part(&LogRead { session, offset, mark }).unwrap().unwrap()
        };
        let long = "x".repeat(100_000);
        for record in [
            claude_record(dir.path(), "plan", "assistant", "tool_use",
                json!([{"type":"tool_use","id":"plan-call","name":"ExitPlanMode","input":{"plan": long}}])),
            claude_record(dir.path(), "stop", "user", "",
                json!([{"type":"text","text":"[Request interrupted by user]"}])),
        ] {
            writeln!(file, "{record}").unwrap();
        }
        let whole = std::fs::metadata(&path).unwrap().len();
        let last = claude_record(dir.path(), "final", "assistant", "end_turn",
            json!([{"type":"text","text":"Done"}])).to_string();
        file.write_all(&last.as_bytes()[..40]).unwrap();

        // The line still being written waits.
        let first = read(0, 0);
        assert_eq!((first.from, first.to, first.more), (0, whole, false));
        let [prompt, call, stop] = &first.records[..] else {
            panic!("{} records", first.records.len());
        };
        assert!(matches!(&prompt.said, LogSaid::Prompt { text, command: false, .. } if text == "PRIVATE_INPUT"));
        assert_eq!((call.source.as_str(), call.part), ("plan-call", 0));
        assert!(matches!(&call.said, LogSaid::Call { asks: Some(Asks::Approval), input: Value::String(begins), .. }
            if begins.len() < 70_000 && begins.ends_with('…')));
        assert!(matches!(stop.said, LogSaid::Notice { what: Noted::Interrupted, .. }));

        file.write_all(&last.as_bytes()[40..]).unwrap();
        file.write_all(b"\n").unwrap();
        let next = read(first.to, first.mark);
        assert_eq!((next.from, next.records.len()), (whole, 1));
        assert!(matches!(&next.records[0].said, LogSaid::Reply { text, interim: false, .. } if text == "Done"));
        // Another file by the same name, as long: what was there before is not there now.
        assert_eq!(read(first.to, first.mark ^ 1).from, 0);
        assert_eq!(read(u64::MAX, 0).from, 0);
        // What an earlier reader read, which knew fewer forms, is read again.
        assert_eq!(read(first.to, first.mark.wrapping_sub(1)).from, 0);
    }
}

both! {
    fn every_form_has_its_words_in_the_log_and_the_owners_in_history_too() {
        use vendetta_harness::wire::{HistoryRead, LogRead, LogSaid, Noted, SessionRef, row_source};
        let steered = |text: &str| json!([
            {"type": "tool_result", "tool_use_id": "t", "content": "ok"},
            {"type": "text", "text": format!("The user sent a new message while you were working:\n{text}")},
        ]);
        let queued = |prompt: Value, origin: Value| json!({"type": "attachment", "message": null,
            "attachment": {"type": "queued_command", "commandMode": "prompt", "prompt": prompt, "origin": origin}});
        let user = |content: Value| json!({"message": {"role": "user", "content": content}});
        let with = |mut record: Value, more: Value| {
            record.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            record
        };
        let picture = json!({"type": "image", "source":
            {"type": "base64", "media_type": "image/png", "data": "iVBORw0KGgo="}});
        let human = json!({"kind": "human"});
        // P: a prompt, with how many pictures, p: one history leaves out, G: given by the Mod;
        // T: told; ?: an unknown form; -: nothing.
        let cases = [
            ("typed while it worked", queued(json!("words"), human.clone()), "P0 words"),
            ("with a picture", queued(json!([{"type": "text", "text": "words"}, picture]), human.clone()), "P1 words"),
            ("another session's, then", queued(json!("words"), json!({"kind": "peer"})), "T words"),
            ("the owner's through Vendetta, then", queued(json!("words"), json!({"kind": "plugin", "name": "vendetta", "asUser": true})), "GP0 words"),
            ("the owner's through Vendetta with a tag", with(user(json!("<div>words")), json!({"origin": {"kind": "plugin", "name": "vendetta", "asUser": true}})), "GP0 <div>words"),
            ("the owner's through Vendetta in a turn", user(steered("<div>words\n")), "GP0 <div>words"),
            ("Vendetta's own, then", queued(json!("words"), json!({"kind": "plugin", "name": "vendetta"})), "T words"),
            ("Vendetta's own with a tag", with(user(json!("<div>words")), json!({"origin": {"kind": "plugin", "name": "vendetta"}})), "T <div>words"),
            ("nobody named, then", queued(json!("words"), json!(null)), "P0 words"),
            ("a picture alone, then", queued(json!([picture]), human.clone()), "P1 "),
            ("another plugin's, then", queued(json!("words"), json!({"kind": "plugin", "name": "other"})), "T words"),
            ("a channel's, then", queued(json!("words"), json!({"kind": "channel"})), "T words"),
            ("a channel's tag", with(user(json!("<channel>words")), json!({"origin": {"kind": "channel"}})), "T <channel>words"),
            ("a task's end, then", queued(json!("words"), json!({"kind": "task-notification"})), "-"),
            ("a tag of a task's end", with(user(json!("<div>words")), json!({"origin": {"kind": "task-notification"}})), "-"),
            ("a reminder, then", queued(json!("<system-reminder>words"), human.clone()), "-"),
            ("Claude's own, then", with(queued(json!("words"), human.clone()), json!({"isMeta": true})), "-"),
            ("a subagent's report", queued(json!("words"), json!({"kind": "peer", "handback": true})), "-"),
            ("pasted", user(json!("<pasted_content id=\"1\">words")), "P0 <pasted_content id=\"1\">words"),
            ("pasted, with a reminder", user(json!([{"type": "text", "text": "<pasted_content>words\n<system-reminder>x</system-reminder>"},
                {"type": "text", "text": "<system-reminder>x</system-reminder>"}])), "P0 <pasted_content>words"),
            ("any other tag", user(json!([{"type": "text", "text": "<div> words"}])), "p0 <div> words"),
            ("any other tag of the owner's", with(user(json!("<div>words")), json!({"origin": human})), "P0 <div>words"),
            ("another tag, then", queued(json!("<div>words"), json!(null)), "p0 <div>words"),
            ("pasted, then", queued(json!("<pasted_content>words"), json!(null)), "P0 <pasted_content>words"),
            ("another session's, plain", with(user(json!("words")), json!({"origin": {"kind": "peer"}})), "T words"),
            ("pasted in a turn", user(steered("<pasted_content>words")), "P0 <pasted_content>words"),
            ("another tag in a turn", user(steered("<div>words")), "p0 <div>words"),
            ("another session's in a turn", user(steered("<agent-message from=\"a\">words")), "T <agent-message from=\"a\">words"),
            ("pasted, with two reminders, in a turn", user(steered("<pasted_content>words\n<system-reminder>x</system-reminder>\n<system-reminder>y</system-reminder>")), "P0 <pasted_content>words"),
            ("another session's beside pasted", user(json!([
                {"type": "tool_result", "tool_use_id": "t", "content": "ok"},
                {"type": "text", "text": "The user sent a new message while you were working:\n<agent-message>theirs"},
                {"type": "text", "text": "The user sent a new message while you were working:\n<pasted_content>words"}])), "T <agent-message>theirs + P0 <pasted_content>words"),
            ("given with a tag beside pasted and another tag", user(json!([
                {"type": "tool_result", "tool_use_id": "t", "content": "ok"},
                {"type": "text", "text": "The user sent a new message while you were working:\n<div>given\n"},
                {"type": "text", "text": "The user sent a new message while you were working:\n<div>unknown"},
                {"type": "text", "text": "The user sent a new message while you were working:\n<pasted_content>words"}])),
                "GP0 <div>given + P0 <pasted_content>words + p0 <div>unknown"),
            ("a task's end in a turn", user(steered("<task-notification>words")), "-"),
            ("Claude's own", user(json!("<local-command-stdout>words")), "-"),
            ("a new kind of block", user(json!([{"type": "voice", "words": "words"}])), "?"),
            ("a new text beside a result", user(json!([
                {"type": "tool_result", "tool_use_id": "t", "content": "ok"},
                {"type": "text", "text": "words"}])), "?"),
            ("a new kind of record", json!({"type": "spoken", "origin": human, "words": "words"}), "?"),
            ("a new kind of attachment", json!({"type": "attachment", "message": null,
                "attachment": {"type": "spoken", "origin": {"kind": "human"}}}), "?"),
            ("an attachment nobody sent", json!({"type": "attachment", "message": null,
                "attachment": {"type": "todo_reminder", "content": []}}), "-"),
        ];
        for (what, more, expected) in cases {
            let dir = tempdir();
            let (path, mut file) = claude_file(dir.path());
            let offset = std::fs::metadata(&path).unwrap().len();
            let mut record = claude_record(dir.path(), "said", "user", "", json!(""));
            record.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            writeln!(file, "{record}").unwrap();
            let session = SessionRef { session_id: CLAUDE_SESSION.into(), hint: Some(path) };
            let read = HistoryRead { session: session.clone(), limit: 60, content: Default::default(), started_ms: None, before_ms: None };
            let history = harness().history(&read).unwrap().unwrap();
            let prompts: Vec<_> = history.iter().filter(|entry| entry.owner).map(|entry| entry.text.as_str()).collect();
            let shown = expected.split(" + ").filter_map(|one| one.trim_start_matches('G').strip_prefix('P'));
            let shown = shown.map(|one| &one[2..]).filter(|text| !text.is_empty());
            assert_eq!(prompts[1..], Vec::from_iter(shown), "{what}, in history");
            let part = harness().log_part(&LogRead { session, offset: 0, mark: 0 }).unwrap().unwrap();
            assert_eq!((part.from, part.to > offset), (0, true));
            // History names each by the row the log has of it.
            let rows = part.records.iter().filter_map(|record| match &record.said {
                LogSaid::Prompt { text, unshown: false, .. } if !text.is_empty() => {
                    Some((text.as_str(), row_source(&record.source, record.part)))
                }
                _ => None,
            });
            let named = history.iter().filter(|entry| entry.owner && !entry.hidden);
            let named = named.map(|entry| (entry.text.as_str(), entry.source.clone().unwrap()));
            assert_eq!(Vec::from_iter(named), Vec::from_iter(rows), "{what}, by its row");
            let said = part.records.iter().filter(|record| record.source == "said");
            let said: Vec<_> = said.filter_map(|record| match &record.said {
                LogSaid::Prompt { text, images, command: false, unshown, given, .. } => Some(format!(
                    "{}{}{} {text}",
                    if *given { "G" } else { "" },
                    if *unshown { "p" } else { "P" },
                    images.len()
                )),
                LogSaid::Notice { what: Noted::Told, text } => Some(format!("T {text}")),
                LogSaid::Notice { what: Noted::UnknownForm, .. } => Some("?".into()),
                LogSaid::Result { .. } => None,
                _ => Some("another".into()),
            }).collect();
            assert_eq!(said.join(" + "), expected.trim_start_matches('-'), "{what}");
        }
    }
}

/// The log keeps what the owner answered, not the words Claude tells its model.
#[test]
fn a_questions_answer_is_logged_in_the_owners_words() {
    use vendetta_harness::wire::{LogRead, LogSaid, SessionRef};
    let told = "Your questions have been answered. You can now continue.";
    let asked = json!([{"question": "Which color?"}, {"question": "How many?"}]);
    let none = json!(null);
    let one = json!({"Which color?": {"notes": "A dark one"}});
    let blank = json!({"Which color?": {"notes": " "}, "How many?": {"preview": "2"}});
    let red = json!({"Which color?": "Red"});
    let both = json!({"How many?": "Two", "Which color?": "Red"});
    for (questions, answers, notes, expected) in [
        (&asked, red.clone(), &none, "Red"),
        (&asked, red.clone(), &one, "Red\nA dark one"),
        (&asked, red.clone(), &blank, "Red"),
        (
            &asked,
            both.clone(),
            &one,
            "Which color? Red\nA dark one\nHow many? Two",
        ),
        (&asked, both, &none, "Which color? Red\nHow many? Two"),
        (&json!([]), red, &none, told),
        (&asked, json!({"Which color?": ["Red"]}), &none, told),
    ] {
        let dir = tempdir();
        let (path, mut file) = claude_file(dir.path());
        let content = json!([{"type": "tool_result", "tool_use_id": "ask", "content": told}]);
        let mut record = claude_record(dir.path(), "answer", "user", "", content);
        record["toolUseResult"] = json!({"questions": questions, "answers": answers});
        if !notes.is_null() {
            record["toolUseResult"]["annotations"] = notes.clone();
        }
        writeln!(file, "{record}").unwrap();
        let session = SessionRef {
            session_id: CLAUDE_SESSION.into(),
            hint: Some(path),
        };
        let part = harness()
            .log_part(&LogRead {
                session,
                offset: 0,
                mark: 0,
            })
            .unwrap()
            .unwrap();
        let answer = part
            .records
            .into_iter()
            .find_map(|record| match record.said {
                LogSaid::Result { answer, .. } => answer,
                _ => None,
            });
        assert_eq!(answer.as_deref(), Some(expected), "{answers}");
    }
}

/// What a running turn shows, and the reply that ends it, name the very rows the message log keeps
/// of them, with the rows' own time: the two readers count a record's parts alike.
#[test]
fn what_is_shown_live_names_its_row_in_the_log() {
    use vendetta_harness::wire::{LogRead, LogSaid, SessionRef, row_source};
    let dir = tempdir();
    let (path, mut file) = claude_file(dir.path());
    let mark = vendetta_protocol::SOURCE_MARK;
    let content = ProgressContent {
        separate_responses: true,
        tool_calls: true,
        edits: true,
        ..ProgressContent::default()
    };
    let progress = |content| {
        let hint = Some(path.as_path());
        read_progress("claude", CLAUDE_SESSION, "chat", hint, None, true, content).unwrap()
    };
    let hint = Some(path.as_path());
    let start = read("claude", CLAUDE_SESSION, "chat", hint, None).unwrap();
    let mut second = 0;
    let mut write = |id: &str, stop: &str, content| {
        let mut record = claude_record(dir.path(), id, "assistant", stop, content);
        second += 1;
        record["timestamp"] = json!(format!("2026-10-13T18:00:0{second}.000Z"));
        writeln!(file, "{record}").unwrap();
    };
    let thinking = |text: String| json!({"type": "thinking", "thinking": text});
    let thoughts = [
        " ".into(),
        "First thought".into(),
        format!("Second {mark}thought"),
    ];
    write("thinking", "tool_use", json!(thoughts.map(thinking)));
    let both = json!([
        {"type": "thinking", "thinking": "Before the words"},
        {"type": "text", "text": "Same words"},
        {"type": "tool_use", "id": "toolu_1", "name": "Bash", "input": {"command": "ls"}},
    ]);
    write("both", "tool_use", both);
    write(
        "again",
        "tool_use",
        json!([{"type": "text", "text": "Same words"}]),
    );
    let live = progress(content);
    assert!(!live.text.contains(mark));
    let words = |piece: &vendetta_protocol::Piece| {
        let words = live.text[piece.at..].split('\u{2029}').next().unwrap();
        words.split("\n\n").next().unwrap().to_owned()
    };
    let live_rows = live.pieces.iter();
    let mut shown: Vec<_> = live_rows
        .map(|piece| (piece.source.clone(), piece.ts_ms, words(piece)))
        .collect();
    // Every other reader asks without the edits, and is told no names.
    let plain = ProgressContent {
        edits: false,
        ..content
    };
    assert!(progress(plain).pieces.is_empty());

    write("end", "end_turn", json!([{"type": "text", "text": "Done"}]));
    let end = read("claude", CLAUDE_SESSION, "chat", hint, Some(&start.cursor)).unwrap();
    let end = end.messages.last().unwrap();
    let record = end.record.clone().unwrap();
    shown.push((record.source.unwrap(), record.ts_ms, end.text.clone()));

    let session = SessionRef {
        session_id: CLAUDE_SESSION.into(),
        hint: Some(path.clone()),
    };
    let log = LogRead {
        session,
        offset: 0,
        mark: 0,
    };
    let log = harness().log_part(&log).unwrap().unwrap();
    let rows: Vec<_> = (log.records.into_iter())
        .filter_map(|row| match row.said {
            LogSaid::Thinking { text } | LogSaid::Reply { text, .. } => {
                Some((row_source(&row.source, row.part), row.ts_ms, text))
            }
            _ => None,
        })
        .collect();
    assert_eq!(shown, rows);
    assert_eq!(rows.len(), 6);
}

#[test]
fn headless_sdk_prompts_carry_given_id_and_synthetic_stop_hook_sends_back() {
    use crate::Claude;
    let dir = tempdir();
    let uuid = "2b6cf5a6-c0e4-47d4-982e-1d7e64ad2116";
    let plain = "2b6cf5a6c0e447d4982e1d7e64ad2116";

    // A headless SDK user prompt has promptSource: "sdk" and no origin.
    let mut sdk_user = claude_record(dir.path(), uuid, "user", "", json!("<div>hello"));
    sdk_user["promptSource"] = json!("sdk");
    assert!(Claude.is_given(&sdk_user));
    assert_eq!(Claude.given_name(&sdk_user).as_deref(), Some(plain));
    assert!(Claude.other_forms(&sdk_user).is_empty());

    // A headless queued prompt carries attachment.source_uuid and no origin.
    let queued = json!({
        "type": "attachment",
        "isSidechain": false,
        "sessionId": CLAUDE_SESSION,
        "entrypoint": "sdk-cli",
        "uuid": "row-1",
        "message": null,
        "attachment": {
            "type": "queued_command",
            "commandMode": "prompt",
            "prompt": "<div>queued",
            "source_uuid": uuid,
        }
    });
    assert!(Claude.is_given(&queued));
    assert_eq!(Claude.given_name(&queued).as_deref(), Some(plain));
    assert_eq!(
        Claude.other_forms(&queued),
        vec![vendetta_harness::OtherForm::Prompt {
            text: "<div>queued".into(),
            images: Vec::new(),
            shown: true,
        }]
    );

    // A headless Stop hook block carries isSynthetic: true and an array content block.
    let synthetic_stop = json!({
        "type": "user",
        "isSidechain": false,
        "sessionId": CLAUDE_SESSION,
        "uuid": "row-2",
        "isSynthetic": true,
        "message": {
            "role": "user",
            "content": [{"type": "text", "text": format!("Stop hook feedback:\n{}\n- dead", vendetta_harness::native::LINKS_NOTICE)}]
        }
    });
    assert!(Claude.is_links_continuation(&synthetic_stop));
    assert!(!Claude.is_user_input(&synthetic_stop));
}

/// Only of a Claude without a terminal: any other's rows keep the ids the log has them by.
#[test]
fn a_joined_message_goes_by_the_id_it_was_given_under() {
    let mut row = json!({"type": "attachment", "uuid": "own", "entrypoint": "sdk-cli",
        "isSidechain": false, "sessionId": "s",
        "attachment": {"type": "queued_command", "commandMode": "prompt", "prompt": "hi", "source_uuid": "given"}});
    // Its keeper alone gives it prompts, so the log ties one whose id nobody says any more.
    let mut first = json!({"type": "user", "uuid": "own", "entrypoint": "sdk-cli",
        "promptSource": "sdk", "isSidechain": false, "sessionId": "s",
        "message": {"role": "user", "content": "hi"}});
    assert_eq!(crate::Claude.record_id(&row), Some("given"));
    assert!(crate::Claude.is_given(&row) && crate::Claude.is_given(&first));
    let mut told = first.clone();
    told["origin"] = json!({"kind": "task-notification"});
    assert!(!crate::Claude.is_given(&told));
    for own in [
        "<command-name>/model</command-name>",
        "[Request interrupted by user]",
    ] {
        told = first.clone();
        told["promptSource"] = Value::Null;
        told["message"]["content"] = json!(own);
        assert!(!crate::Claude.is_given(&told), "{own}");
    }
    row["entrypoint"] = json!("cli");
    first["entrypoint"] = json!("cli");
    first["promptSource"] = Value::Null;
    assert_eq!(crate::Claude.record_id(&row), Some("own"));
    assert!(!crate::Claude.is_given(&row) && !crate::Claude.is_given(&first));
}

#[test]
fn headless_continuation_is_hidden_like_mods_and_empty_source_uuid_falls_back() {
    let cont = json!({
        "type": "user",
        "uuid": "c1",
        "entrypoint": "sdk-cli",
        "promptSource": "sdk",
        "isSidechain": false,
        "sessionId": "s",
        "message": {"role": "user", "content": vendetta_keeper::again::CONTINUE}
    });
    assert!(crate::Claude.is_continuation(&cont));
    assert!(!crate::Claude.is_user_input(&cont));
    assert!(!crate::Claude.is_given(&cont));

    let empty_source = json!({
        "type": "attachment",
        "uuid": "own",
        "entrypoint": "sdk-cli",
        "isSidechain": false,
        "sessionId": "s",
        "attachment": {"type": "queued_command", "source_uuid": ""}
    });
    assert_eq!(crate::Claude.record_id(&empty_source), Some("own"));
    assert!(!crate::Claude.is_given(&empty_source));

    let synthetic_stop = json!({
        "type": "user",
        "uuid": "s1",
        "isSidechain": false,
        "sessionId": "s",
        "isSynthetic": true,
        "message": {"role": "user", "content": [{"type": "text", "text": "Stop hook feedback: fix links"}]}
    });
    assert!(crate::quiet::quiet(&synthetic_stop));
}
