//! Replays `fixtures/kit/connect.json`: which workers are out of reach, and why.
use serde_json::Value;
use std::path::Path;
use vendetta_kit::connect::{Endpoints, Worker};

#[test]
fn endpoints_follow_the_fixture() {
    let path = Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
        .join("../../fixtures/kit/connect.json");
    let fixture: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let server = fixture["server"].as_str().unwrap();
    let listed = |value: &Value| -> Vec<Worker> { serde_json::from_value(value.clone()).unwrap() };
    let cases = fixture["cases"].as_array().unwrap();
    assert!(!cases.is_empty());
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let mut endpoints = Endpoints::new(server);
        endpoints.workers(listed(case.get("workers").unwrap_or(&fixture["workers"])));
        for (index, step) in case["steps"].as_array().unwrap().iter().enumerate() {
            let expect = &step["expect"];
            let what = format!("{name}, step {index}");
            match step["do"].as_str().unwrap() {
                "tried" => endpoints.tried(),
                "resumed" => endpoints.resumed(),
                "workers" => endpoints.workers(listed(&step["workers"])),
                "serving" => endpoints.serving(step["worker"].as_str(), None),
                "unreachable" => assert_eq!(
                    endpoints.worker_unreachable(step["worker"].as_str()),
                    expect.as_bool().unwrap(),
                    "{what}"
                ),
                "note" => assert_eq!(
                    endpoints.unreachable_note(step["name"].as_str().unwrap()),
                    expect.as_str().unwrap(),
                    "{what}"
                ),
                "coordinator" => {
                    assert_eq!(endpoints.has_workers(), expect.as_bool().unwrap(), "{what}")
                }
                "reload" => {
                    let saved = endpoints.save();
                    endpoints = Endpoints::new(server);
                    assert!(endpoints.load(&saved), "{what}");
                    assert!(!Endpoints::new("wss://other/v1").load(&saved), "{what}");
                }
                other => panic!("{what}: unknown step {other}"),
            }
        }
    }
}
