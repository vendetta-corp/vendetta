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
            // Follows a call of an earlier turn.
            notification("late", Some("toolu_job")),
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
                "hidden",
                "Late.",
                "hidden",
            ]
        );
    }
}

both! {
    fn a_task_notification_after_a_slash_command_is_hidden_input() {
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
        // After the file's own first prompt: the command, then the notification, each a turn
        // of its own.
        assert_eq!(
            order[1..],
            [
                "prompt start the job",
                "Started.",
                "hidden",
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
        assert!(open.input.starts_with("cargo test\n--locked\n\n{") && open.input.contains("\"description\": \"Run\""), "{}", open.input);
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
        assert!(grep.input.contains("\"[1, 2]\""), "{}", grep.input);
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

    fn a_rewritten_transcript_goes_on_where_it_was_read_and_its_finals_stay_readable() {
        let dir = tempdir();
        let (path, mut file) = claude_file(dir.path());
        let record = |id: &str, text: &str| {
            claude_record(
                dir.path(),
                id,
                "assistant",
                "end_turn",
                json!([{"type":"text","text":text}]),
            )
        };
        let base = read("claude", CLAUDE_SESSION, "c", Some(&path), None).unwrap();
        writeln!(file, "{}", record("final", "answer")).unwrap();
        let reply = read(
            "claude",
            CLAUDE_SESSION,
            "c",
            Some(&path),
            Some(&base.cursor),
        )
        .unwrap();
        let reference = reply.messages[0].final_reference.as_ref().unwrap();
        // Idle, Claude writes records with no id of their own.
        for idle in ["last-prompt", "mode", "queue-operation"] {
            writeln!(file, "{}", json!({"type":idle,"sessionId":CLAUDE_SESSION})).unwrap();
        }
        let idle = read(
            "claude",
            CLAUDE_SESSION,
            "c",
            Some(&path),
            Some(&kept_cursor(&reply.cursor)),
        )
        .unwrap();
        assert!(!idle.reset && idle.messages.is_empty());
        let idle = read(
            "claude",
            CLAUDE_SESSION,
            "c",
            Some(&path),
            Some(&reply.cursor),
        )
        .unwrap();
        // A copy put in its place is the same transcript.
        let replacement = dir.path().join("replacement");
        fs::copy(&path, &replacement).unwrap();
        fs::rename(&replacement, &path).unwrap();
        let same = read(
            "claude",
            CLAUDE_SESSION,
            "c",
            Some(&path),
            Some(&idle.cursor),
        )
        .unwrap();
        assert!(!same.reset && same.messages.is_empty());
        assert_eq!(read_final(&kept_reference(reference)).unwrap(), "answer");
        // Claude removed an earlier message: what follows it moved back.
        let whole = fs::read_to_string(&path).unwrap();
        let (_, kept) = whole.split_once('\n').unwrap();
        fs::write(&path, format!("{kept}{}\n", record("next", "more"))).unwrap();
        let next = read(
            "claude",
            CLAUDE_SESSION,
            "c",
            Some(&path),
            Some(&same.cursor),
        )
        .unwrap();
        assert!(!next.reset);
        assert_eq!(next.messages[0].text, "more");
        assert_eq!(read_final(reference).unwrap(), "answer");
        // The message itself changed: the reference and the cursor name nothing.
        fs::write(&path, kept.replace("answer", "edited")).unwrap();
        assert!(read_final(reference).is_err());
        let reset = read(
            "claude",
            CLAUDE_SESSION,
            "c",
            Some(&path),
            Some(&reply.cursor),
        )
        .unwrap();
        assert!(reset.reset && reset.messages.is_empty());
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
