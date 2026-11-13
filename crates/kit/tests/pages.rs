//! Replays `fixtures/kit/pages.json`: what a page's viewer shows of the agent's
//! replies to a message sent from it, as the iOS kit read them.
use muxscope_kit::models::Format;
use muxscope_kit::pages::{self, PageReply, ReplyFacts};
use serde_json::{Value, json};
use std::path::Path;

#[test]
fn page_replies_read_as_on_ios() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/kit/pages.json");
    let cases: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    for case in cases.as_array().unwrap() {
        let replies = case["replies"].as_array().unwrap();
        let read: Vec<(bool, Format, Vec<String>, Vec<u32>)> = replies
            .iter()
            .map(|r| {
                (
                    r["skip"].as_bool().unwrap(),
                    serde_json::from_value(r["format"].clone()).unwrap(),
                    serde_json::from_value(r["responses"].clone()).unwrap(),
                    serde_json::from_value(r["thinking"].clone()).unwrap(),
                )
            })
            .collect();
        let facts: Vec<ReplyFacts> = read
            .iter()
            .map(|(skip, format, responses, thinking)| ReplyFacts {
                skip: *skip,
                format: *format,
                responses,
                thinking,
            })
            .collect();
        let got = match pages::page_reply(&facts) {
            PageReply::Waiting => json!({"kind": "waiting"}),
            PageReply::Working(line) => json!({"kind": "working", "line": line}),
            PageReply::Question(index) => json!({"kind": "question", "index": index}),
            PageReply::Reply(index) => json!({"kind": "reply", "index": index}),
        };
        assert_eq!(got, case["reply"], "{case}");
    }
    assert_eq!(pages::waiting_text(Some("sending"), None), "Sending…");
    assert_eq!(pages::waiting_text(Some("failed"), None), "Not sent");
    assert_eq!(
        pages::waiting_text(Some("rejected"), None),
        "The agent didn't take it"
    );
    assert_eq!(pages::waiting_text(Some("rejected"), Some("busy")), "busy");
    assert_eq!(
        pages::waiting_text(Some("accepted"), None),
        "Waiting for the agent…"
    );
}
