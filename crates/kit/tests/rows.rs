//! Replays `fixtures/kit/rows.json` and `window.json`: what a chat draws of
//! its messages, as iOS's chat drew it.
use serde_json::{Value, json};
use std::path::Path;
use vendetta_kit::chat::{self, Chat};
use vendetta_kit::models::Message;
use vendetta_kit::rows::{self, RowsOptions};

fn fixture(name: &str) -> Value {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../fixtures/kit/{name}.json"));
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

/// A chat's messages as the engine holds them after a snapshot.
fn held(messages: &Value) -> Vec<Message> {
    let mut chat = Chat::new();
    chat.apply(&json!({
        "type": "snapshot", "epoch": "e", "seq": 1, "device": "d", "groups": [], "topics": [], "root_read": "0", "queues": [],
        "features": {"personal_hub": false, "narration": false, "narration_rewrite": false, "voice_max_seconds": 900},
        "messages": messages,
    }));
    chat.list(&chat::key(None)).to_vec()
}

fn options(case: &Value) -> RowsOptions {
    RowsOptions {
        rows: case["rows"].as_u64().unwrap_or(60) as usize,
        show_thinking: case["showThinking"].as_bool().unwrap(),
        show_tool_calls: case["showToolCalls"].as_bool().unwrap_or(true),
        fold_responses: case["foldResponses"]
            .as_bool()
            .or(case["folding"].as_bool())
            .unwrap(),
        running: case["running"].as_bool().unwrap_or(false),
    }
}

fn view(m: &Message) -> Value {
    json!({
        "id": m.id, "from": m.from, "kind": m.kind, "format": m.format, "ts": m.ts, "text": m.text,
        "step": m.step, "isThinking": m.is_thinking, "interrupted": m.interrupted,
        "isStatus": m.is_status(), "mayBeSpoken": m.may_be_spoken(),
        "blobs": m.blobs.iter().map(|b| b.id.clone()).collect::<Vec<_>>(),
    })
}

fn ids<'a>(list: impl Iterator<Item = &'a Message>) -> Vec<String> {
    list.map(|m| m.id.clone()).collect()
}

#[test]
fn chats_draw_their_rows_as_on_ios() {
    let fixture = fixture("rows");
    let chats: Vec<(String, Vec<Message>)> = fixture["chats"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["name"].as_str().unwrap().to_owned(), held(&c["messages"])))
        .collect();
    let messages = |name: &str| &chats.iter().find(|(n, _)| n == name).unwrap().1;
    let cases = fixture["cases"].as_array().unwrap();
    assert!(cases.len() > 50);
    for case in cases {
        let drawn = rows::chat_rows(messages(case["chat"].as_str().unwrap()), &options(case));
        let mut interrupted = drawn.interrupted.clone();
        interrupted.sort();
        let actual = json!({
            "start": drawn.start, "earlier": drawn.earlier,
            "shown": drawn.shown.iter().map(view).collect::<Vec<_>>(),
            "rows": drawn.rows.iter().map(|r| json!({"id": r.id, "folded": r.folded, "messages": r.messages})).collect::<Vec<_>>(),
            "status": drawn.status.as_ref().map_or(Value::Null, view),
            "threads": drawn.threads.iter().map(|t| json!({
                "id": t.id, "menus": ids(t.menus()), "replies": ids(t.replies()), "ending": t.ending,
                "receipt": t.receipt.as_ref().map(|r| r.id.clone()),
            })).collect::<Vec<_>>(),
            "interrupted": interrupted,
            "working": drawn.working,
        });
        let mut shown = case.clone();
        shown.as_object_mut().unwrap().remove("expected");
        assert_eq!(actual, case["expected"], "{shown}");
    }
    for case in fixture["counts"].as_array().unwrap() {
        let count = rows::row_count(
            messages(case["chat"].as_str().unwrap()),
            case["from"].as_u64().unwrap() as usize,
            &options(case),
        );
        assert_eq!(json!(count), case["count"], "{case}");
    }
}

#[test]
fn the_window_counts_rows_not_messages() {
    let fixture = fixture("window");
    let messages = held(&fixture["messages"]);
    assert_eq!(messages.len(), 63);
    for case in fixture["windows"].as_array().unwrap() {
        let start = rows::chat_rows(&messages, &options(case)).start;
        assert_eq!(json!(start), case["start"], "{case}");
    }
    for case in fixture["counts"].as_array().unwrap() {
        let from = case["from"].as_u64().unwrap() as usize;
        let count = rows::row_count(&messages, from, &options(case));
        assert_eq!(json!(count), case["count"], "{case}");
    }
}

#[test]
fn a_question_thread_ends_at_its_answer() {
    let messages = held(&fixture("rows")["chats"][3]["messages"]);
    let (shown, threads) = rows::question_threads(messages);
    let answered = &threads[0];
    assert_eq!(answered.ending, rows::Ending::Answered);
    assert_eq!(
        answered.receipt.as_ref().map(|r| r.id.as_str()),
        Some("1007")
    );
    assert_eq!(ids(answered.menus()), ["1002", "1005", "1006"]);
    assert_eq!(ids(answered.replies()), ["1003", "1004"]);
    assert!(shown.iter().any(|m| m.id == "1007"));
    assert!(!shown.iter().any(|m| m.id == "1002"));
}

#[test]
fn a_reply_to_the_question_card_itself_folds_into_its_thread() {
    // The app's composer replies to the card: no prompt message between.
    let card = |id: &str, step: u32| {
        json!({"id": id, "kind": "text", "rev": 0, "ts": 1_700_000_000_000_i64 + i64::from(step) * 60_000,
            "from": "agent", "format": "question", "text": "Which?", "buttons": [],
            "question": {"review": false, "prompt": "Which?", "multi": false, "freeform": false,
                "options": [], "actions": [], "extras": [], "submits_on_pick": false,
                "step": step, "steps": 2, "resolved": true}})
    };
    let messages = held(&json!([
        card("1001", 1),
        {"id": "1002", "kind": "text", "rev": 0, "ts": 1_700_000_090_000_i64, "from": "owner",
            "format": "plain", "text": "Yesterday", "reply_to": "1001"},
        card("1003", 2),
        {"id": "1004", "kind": "text", "rev": 0, "ts": 1_700_000_200_000_i64, "from": "owner",
            "format": "plain", "text": "Today", "reply_to": "1003"},
        {"id": "1005", "kind": "text", "rev": 0, "ts": 1_700_000_300_000_i64, "from": "agent",
            "format": "plain", "text": "Answered",
            "answered": {"cancelled": false, "items": [{"question": "Which?", "custom": "Today"}]}},
    ]));
    let (shown, threads) = rows::question_threads(messages);
    // The reply a later page followed joins; one after the last page stays, as
    // trailing replies do.
    assert_eq!(ids(threads[0].run.iter()), ["1001", "1002", "1003"]);
    assert_eq!(ids(shown.iter()), ["1001", "1004", "1005"]);
}

#[test]
fn a_run_is_one_sender_a_few_minutes_apart_on_one_day() {
    let at = |id: &str, from: &str, ts: i64| json!({"id": id, "kind": "text", "rev": 0, "ts": ts, "from": from, "format": "markdown", "text": id});
    let base = 1_700_000_000_000;
    let messages = held(&json!([
        at("a1", "agent", base),
        at("a2", "agent", base + 60_000),
        at("o1", "owner", base + 120_000),
        at("a3", "agent", base + 180_000),
        at("a4", "agent", base + 180_000 + rows::RUN_GAP_MS),
        at("a5", "agent", base + 180_000 + rows::RUN_GAP_MS + 1000),
    ]));
    let by = |id: &str| messages.iter().find(|m| m.id == id).unwrap();
    // Days of an hour, so a5 starts one of its own.
    let day = |ts: i64| (ts - base) / 3_600_000;
    let hour = |ts: i64| (ts - base - 180_000 - rows::RUN_GAP_MS) / 1000;
    assert!(rows::same_run(by("a1"), by("a2"), day));
    assert!(!rows::same_run(by("a2"), by("o1"), day));
    assert!(!rows::same_run(by("o1"), by("a3"), day));
    assert!(!rows::same_run(by("a3"), by("a4"), day));
    assert!(rows::same_run(by("a4"), by("a5"), day));
    assert!(!rows::same_run(by("a4"), by("a5"), hour));
}
