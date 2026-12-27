//! Replays `fixtures/kit/live.json`: which live activity contents pass, and
//! how updates merge.
mod common;

use serde_json::Value;
use vendetta_kit::live::{self, Content, Update};

fn fixture() -> Value {
    common::kit("live")
}

#[test]
fn contents_pass_or_fail_as_listed() {
    let fixture = fixture();
    let now = fixture["now_ms"].as_i64().unwrap();
    for case in fixture["valid"].as_array().unwrap() {
        let content: Content = serde_json::from_value(case["content"].clone()).unwrap();
        live::validate(&content, now).unwrap_or_else(|error| panic!("{}: {error}", case["name"]));
        assert_eq!(
            serde_json::to_value(&content).unwrap(),
            case["content"],
            "{}",
            case["name"]
        );
    }
    for case in fixture["invalid"].as_array().unwrap() {
        let refused = serde_json::from_value::<Content>(case["content"].clone())
            .map_err(|error| error.to_string())
            .and_then(|content| live::validate(&content, now));
        assert!(refused.is_err(), "{} passed", case["name"]);
    }
}

#[test]
fn updates_merge_as_listed() {
    for case in fixture()["merges"].as_array().unwrap() {
        let base: Content = serde_json::from_value(case["base"].clone()).unwrap();
        let update: Update = serde_json::from_value(case["update"].clone()).unwrap();
        assert_eq!(
            serde_json::to_value(live::merge(&base, &update)).unwrap(),
            case["result"]
        );
    }
}

#[test]
fn content_keys_are_single_words() {
    // The widget decodes with plain Codable: no key strategy, no CodingKeys.
    fn walk(value: &Value) {
        match value {
            Value::Object(map) => map.iter().for_each(|(key, value)| {
                assert!(key.bytes().all(|b| b.is_ascii_lowercase()), "{key}");
                walk(value);
            }),
            Value::Array(list) => list.iter().for_each(walk),
            _ => {}
        }
    }
    fixture()["valid"]
        .as_array()
        .unwrap()
        .iter()
        .for_each(|case| walk(&case["content"]));
}

#[test]
fn usage_is_the_weekly_window_then_five_hours_as_listed() {
    for case in fixture()["usage"].as_array().unwrap() {
        let limits: Vec<live::Limit> = serde_json::from_value(case["limits"].clone()).unwrap();
        let usage = live::usage(case["provider"].as_str().unwrap(), &limits);
        assert_eq!(
            serde_json::to_value(usage).unwrap(),
            case["usage"],
            "{}",
            case["name"]
        );
    }
}

#[test]
fn usage_bands_turn_at_eighty_and_ninety_five() {
    let bands: Vec<usize> = [0, 79, 80, 94, 95, 100]
        .into_iter()
        .map(live::usage_band)
        .collect();
    assert_eq!(bands, [0, 0, 1, 1, 2, 2]);
}

#[test]
fn a_context_window_says_how_full_it_is_from_the_start() {
    use vendetta_kit::live::{context_figure, context_label};
    assert_eq!(context_figure(0), "0%");
    assert_eq!(context_figure(42), "42%");
    assert_eq!(context_label(42), "42% of the context used");
    assert_eq!(context_figure(130), "100%");
    assert_eq!(context_label(130), "100% of the context used");
}
