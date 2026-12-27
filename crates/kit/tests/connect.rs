//! Replays `fixtures/kit/connect.json`: which endpoint an app connects to,
//! its paired server or a worker directly, step by step on a scripted clock.
use serde_json::Value;
use std::path::Path;
use vendetta_kit::connect::{Endpoints, Timers, Worker};

#[test]
fn endpoints_follow_the_fixture() {
    let path = Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
        .join("../../fixtures/kit/connect.json");
    let fixture: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let timers: Timers = serde_json::from_value(fixture["timers"].clone()).unwrap();
    let coordinator = fixture["coordinator"].as_str().unwrap();
    let cases = fixture["cases"].as_array().unwrap();
    assert!(!cases.is_empty());
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let workers: Vec<Worker> =
            serde_json::from_value(case.get("workers").unwrap_or(&fixture["workers"]).clone())
                .unwrap();
        let mut endpoints = Endpoints::new(coordinator, timers);
        endpoints.workers(workers);
        for (index, step) in case["steps"].as_array().unwrap().iter().enumerate() {
            let at = step["at"].as_i64().unwrap();
            let expect = &step["expect"];
            let what = format!("{name}, step {index}");
            match step["do"].as_str().unwrap() {
                "target" => {
                    let target = endpoints.target(at);
                    assert_eq!(target.url, expect["url"].as_str().unwrap(), "{what}");
                    assert_eq!(
                        target.worker.map(|worker| worker.name),
                        expect["worker"].as_str().map(str::to_owned),
                        "{what}"
                    );
                    assert_eq!(target.fresh, expect["fresh"].as_bool().unwrap(), "{what}");
                }
                "answered" => endpoints.answered(at),
                "failed" => endpoints.failed(at),
                "retry" => assert_eq!(
                    endpoints.retry_due(at).as_deref(),
                    expect.as_str(),
                    "{what}"
                ),
                "back" => endpoints.coordinator_answered(),
                "alive" => endpoints.alive(at),
                "resumed" => endpoints.resumed(at),
                "workers" => {
                    endpoints.workers(serde_json::from_value(step["workers"].clone()).unwrap())
                }
                "unreachable" => assert_eq!(
                    endpoints.worker_unreachable(step["worker"].as_str()),
                    expect.as_bool().unwrap(),
                    "{what}"
                ),
                "serving" => endpoints.serving(step["worker"].as_str()),
                "note" => assert_eq!(
                    endpoints.unreachable_note(step["name"].as_str().unwrap()),
                    expect.as_str().unwrap(),
                    "{what}"
                ),
                "coordinator" => {
                    assert_eq!(endpoints.has_workers(), expect.as_bool().unwrap(), "{what}")
                }
                "direct" => assert_eq!(
                    endpoints.direct().map(|worker| worker.name).as_deref(),
                    expect.as_str(),
                    "{what}"
                ),
                "reload" => {
                    let saved = endpoints.save();
                    endpoints = Endpoints::new(coordinator, timers);
                    assert!(endpoints.load(&saved), "{what}");
                    assert!(
                        !Endpoints::new("wss://other/v1", timers).load(&saved),
                        "{what}"
                    );
                }
                other => panic!("{what}: unknown step {other}"),
            }
        }
    }
}
