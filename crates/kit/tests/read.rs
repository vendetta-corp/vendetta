//! Replays `fixtures/kit/read.json`: which chats Mark as Read and Mark all as read cover.
use serde_json::Value;
use std::path::Path;
use vendetta_kit::models::AgentState;
use vendetta_kit::tree::{self, TreeTopic};

fn strs(value: &Value) -> Vec<&str> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect()
}

#[test]
fn mark_as_read_covers_each_target_recursively() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/kit/read.json");
    let fixture: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let groups: Vec<(&str, &str)> = fixture["groups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| (g[0].as_str().unwrap(), g[1].as_str().unwrap()))
        .collect();
    let topics: Vec<TreeTopic> = fixture["topics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| TreeTopic {
            id: t["id"].as_str().unwrap(),
            title: t["title"].as_str().unwrap(),
            state: AgentState::parse(t["state"].as_str().unwrap()),
            group: t["group"].as_str(),
            master: t["master"].as_bool().unwrap(),
            managers: strs(&t["managers"]),
            activity: t["activity"].as_i64().unwrap(),
            declared: false,
            start: false,
            unread: false,
            place: "",
        })
        .collect();
    let cases = fixture["cases"].as_array().unwrap();
    assert!(!cases.is_empty());
    for case in cases {
        let covered: Vec<&str> = tree::read_covers(
            &topics,
            &groups,
            &strs(&case["chats"]),
            &strs(&case["projects"]),
        )
        .into_iter()
        .map(|i| topics[i].id)
        .collect();
        assert_eq!(covered, strs(&case["covers"]), "{}", case["name"]);
    }
    let all: Vec<&str> = tree::read_all(&topics, &groups)
        .into_iter()
        .map(|i| topics[i].id)
        .collect();
    assert_eq!(all, strs(&fixture["all"]["covers"]), "mark all as read");
}
