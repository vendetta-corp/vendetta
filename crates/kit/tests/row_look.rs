//! Replays `fixtures/kit/row_look.json`: what each shown message's row shows.
mod common;

use serde_json::{Value, json};
use vendetta_kit::chat::{self, Chat};
use vendetta_kit::row_look;
use vendetta_kit::rows::{self, RowsOptions};

#[test]
fn every_row_looks_as_listed() {
    for case in common::kit("row_look")["cases"].as_array().unwrap() {
        let mut chat = Chat::new();
        chat.apply(&json!({
            "type": "snapshot", "epoch": "e", "seq": 1, "device": "d", "groups": [], "topics": [], "root_read": "0", "queues": [],
            "features": {"personal_hub": false, "narration": false, "narration_rewrite": false, "voice_max_seconds": 900},
            "messages": case["messages"],
        }));
        let list = chat.list(&chat::key(None));
        let options = RowsOptions {
            rows: 60,
            show_thinking: false,
            show_tool_calls: true,
            show_live_diffs: true,
            running: false,
            mode: vendetta_kit::transcript::ViewMode::All,
        };
        let drawn = rows::chat_rows(list, &options);
        let starts: Vec<i64> = serde_json::from_value(case["dayStarts"].clone()).unwrap();
        let day = row_look::day_of(&starts);
        let name = &case["name"];
        assert_eq!(json!(row_look::days(&drawn, &day)), case["days"], "{name}");
        let looks: Vec<Value> = row_look::looks(list, &drawn, &day, None)
            .iter()
            .zip(&drawn.shown)
            .map(|(look, m)| {
                let mut v = serde_json::to_value(look).unwrap();
                v["id"] = json!(m.id);
                v["short"] = json!(look.short.as_ref().map(|s| s.chars().count()));
                v
            })
            .collect();
        assert_eq!(json!(looks), case["looks"], "{name}");
    }
}
