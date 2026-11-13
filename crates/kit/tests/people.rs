//! Replays `fixtures/kit/providers.json`, `sharing.json`, and
//! `fixtures/machine-names.json`: what the iOS kit (and the worker, for
//! machine names) did before they called this crate.
use muxscope_kit::names;
use muxscope_kit::providers::{self, EntryIn, Flow, FlowIn};
use serde_json::{Value, json};
use std::path::Path;

fn fixture(path: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures")
        .join(path);
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

fn strs(value: &Value) -> Vec<&str> {
    value
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

#[test]
fn providers_read_as_on_ios() {
    let cases = fixture("kit/providers.json");
    for case in cases["providers"].as_array().unwrap() {
        let p = &case["provider"];
        let state = &p["state"];
        let (status, account, detail) = (
            state["status"].as_str().unwrap(),
            state["account"].as_str(),
            state["detail"].as_str(),
        );
        assert_eq!(
            providers::status_line(status, account, detail),
            case["status_line"],
            "{p}"
        );
        let name = p["name"].as_str().unwrap();
        assert_eq!(
            providers::person_line(name, status, account, detail),
            case["person_line"],
            "{p}"
        );
        let flow = (status == "connecting")
            .then(|| state.get("flow"))
            .flatten()
            .map(|f| {
                providers::flow(&FlowIn {
                    kind: f["kind"].as_str().unwrap(),
                    code: f["code"].as_str(),
                    url: f["url"].as_str(),
                    expires_ms: f["expires_ms"].as_i64(),
                    label: f["label"].as_str(),
                    placeholder: f["placeholder"].as_str(),
                    help_url: f["help_url"].as_str(),
                })
            });
        let (flow_json, expires) = match &flow {
            None => (Value::Null, None),
            Some(Flow::DeviceCode {
                code,
                url,
                expires_ms,
            }) => (
                json!({"kind": "device_code", "code": code, "url": url, "expires_ms": expires_ms}),
                *expires_ms,
            ),
            Some(Flow::OpenUrl { url, expires_ms }) => (
                json!({"kind": "open_url", "url": url, "expires_ms": expires_ms}),
                *expires_ms,
            ),
            Some(Flow::Secret {
                label,
                placeholder,
                help_url,
            }) => (
                json!({"kind": "secret", "label": label, "placeholder": placeholder, "help_url": help_url}),
                None,
            ),
            Some(Flow::Unknown) => (json!({"kind": "unknown"}), None),
        };
        assert_eq!(flow_json, case["flow"], "{p}");
        let expiry = providers::expiry(expires, case["now_ms"].as_f64().unwrap());
        assert_eq!(expiry.as_deref(), case["expiry"].as_str(), "{p}");
        let actions = strs(&p["actions"]);
        let origin = p["origin"].as_str().unwrap();
        assert_eq!(
            providers::buttons(origin, &actions, flow.is_some()),
            strs(&case["buttons"]),
            "{p}"
        );
        assert_eq!(
            providers::switch_on(&actions, status),
            case["switch_on"].as_bool(),
            "{p}"
        );
        let offers: Vec<(&str, Option<&str>)> = p["offers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|o| (o["kind"].as_str().unwrap(), o["label"].as_str()))
            .collect();
        assert_eq!(
            providers::project_source(status, name, &offers),
            case["project_source"].as_str(),
            "{p}"
        );
    }
    for case in cases["entries"].as_array().unwrap() {
        let e = &case["entry"];
        let (status, actions) = (e["status"].as_str().unwrap(), strs(&e["actions"]));
        assert_eq!(
            providers::entry_status(status),
            case["status"].as_str(),
            "{e}"
        );
        assert_eq!(
            providers::entry_detail(status, e["detail"].as_str()),
            case["detail"].as_str(),
            "{e}"
        );
        assert_eq!(
            providers::entry_switch(&actions, e["everyone"] == true),
            case["switch_on"].as_bool(),
            "{e}"
        );
        assert_eq!(
            providers::entry_everyone(&actions),
            case["everyone_on"].as_bool(),
            "{e}"
        );
    }
    let rows: Vec<&Value> = cases["rows"].as_array().unwrap().iter().collect();
    let actions: Vec<Vec<&str>> = rows.iter().map(|r| strs(&r["actions"])).collect();
    let entries: Vec<EntryIn> = rows
        .iter()
        .zip(&actions)
        .map(|(r, actions)| EntryIn {
            title: r["title"].as_str().unwrap(),
            subtitle: r["subtitle"].as_str(),
            detail: r["detail"].as_str(),
            status: r["status"].as_str().unwrap(),
            actions,
            everyone: r["everyone"] == true,
        })
        .collect();
    for case in cases["groups"].as_array().unwrap() {
        let groups: Vec<Value> = providers::entry_groups(&entries, case["query"].as_str().unwrap())
            .into_iter()
            .map(|(title, ids)| json!({"title": title, "ids": ids.iter().map(|i| &rows[*i]["id"]).collect::<Vec<_>>()}))
            .collect();
        assert_eq!(Value::from(groups), case["groups"], "{case}");
    }
    for case in cases["reloads"].as_array().unwrap() {
        assert_eq!(
            providers::reload_summary(&strs(&case["states"])),
            case["summary"]
        );
    }
}

#[test]
fn names_follow_ios_and_the_worker() {
    let cases = fixture("kit/sharing.json");
    for case in cases["display_names"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        assert_eq!(
            names::display_name_problem(name),
            case["problem"].as_str(),
            "{name:?}"
        );
    }
    for case in cases["instance_names"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        assert_eq!(
            names::instance_name_problem(name),
            case["problem"].as_str(),
            "{name:?}"
        );
    }
    for case in cases["clones"].as_array().unwrap() {
        assert_eq!(
            names::clone_name(case["url"].as_str().unwrap()),
            case["name"],
            "{case}"
        );
    }
    for case in cases["shared"].as_array().unwrap() {
        assert_eq!(
            names::shared_with(&strs(&case["names"])).as_deref(),
            case["label"].as_str(),
            "{case}"
        );
    }
    for case in fixture("machine-names.json").as_array().unwrap() {
        let typed = case["typed"].as_str().unwrap();
        assert_eq!(
            names::machine_name(typed).as_deref(),
            case["name"].as_str(),
            "{typed:?}"
        );
    }
}
