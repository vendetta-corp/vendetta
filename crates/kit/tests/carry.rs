//! Replays `fixtures/kit/carry.json`: the open chat and the drafts across a
//! switch of endpoints.
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};
use vendetta_kit::carry::{CarryTopic, carry};

#[test]
fn carry_follows_the_fixture() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/kit/carry.json");
    let fixture: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let cases = fixture["cases"].as_array().unwrap();
    assert!(!cases.is_empty());
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let drafts: BTreeMap<String, String> =
            serde_json::from_value(case["drafts"].clone()).unwrap();
        let before: Vec<CarryTopic> = serde_json::from_value(case["before"].clone()).unwrap();
        let after: Vec<CarryTopic> = serde_json::from_value(case["after"].clone()).unwrap();
        let carried = carry(case["open"].as_str(), &drafts, &before, &after);
        assert_eq!(
            carried.open.as_deref(),
            case["expect"]["open"].as_str(),
            "{name}"
        );
        let expected: BTreeMap<String, String> =
            serde_json::from_value(case["expect"]["drafts"].clone()).unwrap();
        assert_eq!(carried.drafts, expected, "{name}");
    }
}
