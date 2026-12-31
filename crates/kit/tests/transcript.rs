//! Replays `fixtures/kit/transcript.json`: the view modes and the folded runs of tool calls.
mod common;

use serde_json::{Value, json};
use vendetta_kit::chat::{self, Chat};
use vendetta_kit::rows::{self, RowsOptions};
use vendetta_kit::transcript::ViewMode;

fn parts(parts: &[vendetta_app_wire::Part]) -> Vec<Value> {
    parts
        .iter()
        .map(|p| {
            let mut v = serde_json::to_value(p).unwrap();
            if let Some(run) = &p.run {
                v["run"]["parts"] =
                    json!(run.parts.iter().map(|t| t.text.clone()).collect::<Vec<_>>());
            }
            if p.edit.is_some() {
                v["edit"] = json!(p.edit.as_ref().map(|e| e.key.clone()));
            }
            v
        })
        .collect()
}

fn engine(messages: &Value) -> Chat {
    let mut chat = Chat::new();
    chat.apply(&json!({
        "type": "snapshot", "epoch": "e", "seq": 1, "device": "d", "groups": [], "topics": [], "root_read": "0", "queues": [],
        "features": {"personal_hub": false, "narration": false, "narration_rewrite": false, "voice_max_seconds": 900},
        "messages": messages,
    }));
    chat
}

fn options_of(case: &Value, rows: usize) -> RowsOptions {
    RowsOptions {
        rows,
        show_thinking: case["thinking"].as_bool().unwrap_or(false),
        show_tool_calls: true,
        show_live_diffs: true,
        running: case["running"].as_bool().unwrap_or(false),
        mode: ViewMode::parse(case["mode"].as_str().unwrap()),
    }
}

#[test]
fn modes_show_and_fold_as_listed() {
    for case in common::kit("transcript")["cases"].as_array().unwrap() {
        let chat = engine(&case["messages"]);
        let list = chat.list(&chat::key(None));
        let drawn = rows::chat_rows(list, &options_of(case, 60));
        let shown: Vec<Value> = drawn
            .shown
            .iter()
            .map(|m| json!({"id": m.id, "text": m.text, "parts": parts(&m.parts)}))
            .collect();
        assert_eq!(json!(shown), case["expected"], "{}", case["name"]);
    }
}

/// A running turn's last thought stays open while the tool call after it is hidden, in the
/// count as in the rows.
#[test]
fn what_is_counted_is_what_is_drawn_whatever_hides() {
    let messages = json!([
        {"id": "1", "from": "owner", "ts": 1, "kind": "text", "format": "plain", "text": "Go", "rev": 1},
        {"id": "2", "from": "agent", "ts": 2, "kind": "text", "format": "progress", "text": "", "rev": 1,
            "responses": ["First thought", "Second thought", "\u{1f527} Bash: cargo test"], "thinking": [0, 1]},
    ]);
    let chat = engine(&messages);
    let list = chat.list(&chat::key(None));
    let mut folded = Vec::new();
    for mode in ["reply", "normal", "all"] {
        for bits in 0..16u32 {
            let options = RowsOptions {
                rows: 60,
                show_thinking: bits & 1 != 0,
                show_tool_calls: bits & 2 != 0,
                show_live_diffs: bits & 4 != 0,
                running: bits & 8 != 0,
                mode: ViewMode::parse(mode),
            };
            let drawn = rows::chat_rows(list, &options);
            assert_eq!(
                rows::row_count(list, 0, &options),
                drawn.rows.len(),
                "{options:?}"
            );
            if options.running && mode == "normal" && options.show_thinking {
                folded.push((options.show_tool_calls, drawn.rows.len()));
            }
        }
    }
    folded.sort();
    folded.dedup();
    // The owner's message, the first thought's run, and the thought at hand.
    assert!(folded.contains(&(false, 3)), "{folded:?}");
}

#[test]
fn a_runs_line_counts_its_work() {
    use vendetta_app_wire::{ToolRun, WorkCount, WorkKind};
    let run = ToolRun {
        label: "Worked 9m".into(),
        spoken: String::new(),
        work: vec![
            WorkCount {
                kind: WorkKind::Read,
                count: 6,
            },
            WorkCount {
                kind: WorkKind::Edit,
                count: 1,
            },
        ],
        seconds: Some(540),
        added: 14,
        removed: 2,
        working: false,
        parts: Vec::new(),
    };
    assert_eq!(
        vendetta_kit::transcript::line(&run),
        "Worked 9m · 6 reads · 1 edit · +14 −2"
    );
    let plain = ToolRun {
        added: 0,
        removed: 0,
        work: Vec::new(),
        ..run
    };
    assert_eq!(vendetta_kit::transcript::line(&plain), "Worked 9m");
}

/// A window of the newest rows never cuts a run, and counts what the chat draws.
#[test]
fn windows_keep_runs_whole_in_every_mode() {
    for case in common::kit("transcript")["windows"].as_array().unwrap() {
        let chat = engine(&case["messages"]);
        let list = chat.list(&chat::key(None));
        for expected in case["expected"].as_array().unwrap() {
            let options = options_of(
                &json!({"mode": expected["mode"], "thinking": expected["thinking"]}),
                expected["rows"].as_u64().unwrap() as usize,
            );
            let start = rows::window_start(list, &options);
            assert_eq!(
                json!(start),
                expected["start"],
                "{} {expected}",
                case["name"]
            );
            let drawn = rows::chat_rows(list, &options);
            assert_eq!(
                drawn.rows.len(),
                expected["drawn"].as_u64().unwrap() as usize,
                "{} {expected}",
                case["name"]
            );
            assert_eq!(
                rows::row_count(list, 0, &options),
                expected["count"].as_u64().unwrap() as usize,
                "{} {expected}",
                case["name"]
            );
        }
    }
}

#[test]
fn a_live_questions_look_numbers_its_options() {
    for case in common::kit("transcript")["questions"].as_array().unwrap() {
        let mut message = json!({
            "id": "1", "from": "agent", "ts": 1, "kind": "text", "format": "question", "text": "Per key or per IP?", "rev": 1,
            "question": case["question"],
        });
        if case["buttons"].as_bool().unwrap_or(true) {
            message["buttons"] = json!([[{"text": "Per key", "data": "q:1:0"}]]);
        }
        let chat = engine(&json!([message]));
        let list = chat.list(&chat::key(None));
        let drawn = rows::chat_rows(list, &options_of(&json!({"mode": "normal"}), 60));
        let looks =
            vendetta_kit::row_look::looks(list, &drawn, vendetta_kit::row_look::day_of(&[0]), None);
        let look = serde_json::to_value(&looks[0]).unwrap();
        assert_eq!(
            look.get("options").unwrap_or(&json!([])),
            &case["options"],
            "{}",
            case["name"]
        );
        assert_eq!(
            look["submitsOnPick"].as_bool().unwrap_or(false),
            case["submitsOnPick"].as_bool().unwrap(),
            "{}",
            case["name"]
        );
    }
}

#[test]
fn an_answer_reads_as_one_line() {
    for case in common::kit("transcript")["receipts"].as_array().unwrap() {
        let answered = serde_json::from_value(case["answered"].clone()).unwrap();
        assert_eq!(
            json!(vendetta_kit::question::receipt(&answered)),
            case["expected"]
        );
    }
}

#[test]
fn a_plan_is_one_bar() {
    for case in common::kit("transcript")["plans"].as_array().unwrap() {
        let plan = serde_json::from_value(case["progress"].clone()).unwrap();
        assert_eq!(
            json!(vendetta_kit::plan_bar::bar(&plan)),
            case["expected"],
            "{}",
            case["name"]
        );
    }
}

#[test]
fn waiting_messages_and_the_queue_are_cards() {
    for case in common::kit("transcript")["queued"].as_array().unwrap() {
        let mut chat = Chat::new();
        let queues = case.get("queue").map(|q| json!([q])).unwrap_or(json!([]));
        let messages: Vec<Value> = case["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| {
                let mut m = m.clone();
                m["topic"] = json!("t");
                m
            })
            .collect();
        chat.apply(&json!({
            "type": "snapshot", "epoch": "e", "seq": 1, "device": "d", "groups": [], "topics": [], "root_read": "0", "queues": queues,
            "features": {"personal_hub": false, "narration": false, "narration_rewrite": false, "voice_max_seconds": 900},
            "messages": messages,
        }));
        let queued = chat.queued(
            Some("t"),
            case["running"].as_bool().unwrap(),
            case["deliversNow"].as_bool().unwrap(),
        );
        assert_eq!(json!(queued), case["expected"], "{}", case["name"]);
    }
}
