//! Replays `fixtures/kit/people.json`: jobs, people, machines, shares, and the
//! Claude login as the iOS kit worded them.
use muxscope_kit::{sharing, words};
use serde_json::{Value, json};
use std::path::Path;

fn fixture() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/kit/people.json");
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

fn s(value: &Value) -> &str {
    value.as_str().unwrap_or("")
}

fn strs(value: &Value) -> Vec<&str> {
    value
        .as_array()
        .map(|list| list.iter().map(s).collect())
        .unwrap_or_default()
}

#[test]
fn jobs_read_as_on_ios() {
    for case in fixture()["jobs"].as_array().unwrap() {
        let job = &case["job"];
        assert_eq!(
            sharing::job_title(s(&job["kind"]), s(&job["target"])),
            case["title"],
            "{job}"
        );
        assert_eq!(
            sharing::step_text(job["step_label"].as_str()),
            case["stepText"]
        );
        let steps = strs(&job["steps"]);
        let labels = strs(&job["labels"]);
        let statuses = sharing::job_steps(&steps, job["step"].as_str(), s(&job["state"]));
        let progress: Vec<Value> = statuses
            .iter()
            .enumerate()
            .map(|(i, status)| json!({"title": sharing::step_label(&steps, &labels, i), "status": status.name()}))
            .collect();
        assert_eq!(Value::from(progress), case["progress"], "{job}");
    }
}

#[test]
fn people_and_machines_read_as_on_ios() {
    let fixture = fixture();
    for case in fixture["instances"].as_array().unwrap() {
        let i = &case["instance"];
        let status = sharing::instance_status(
            i["worker_running"].as_bool().unwrap(),
            i["link"] == "linked",
            i["current"].as_bool().unwrap(),
            s(&i["state"]),
        );
        assert_eq!(status, case["status"], "{i}");
    }
    for case in fixture["containers"].as_array().unwrap() {
        let p = &case["project"];
        let state = s(&p["state"]);
        assert_eq!(sharing::container_state_label(state), case["label"]);
        assert_eq!(
            sharing::container_origin_label(s(&p["origin"])),
            case["origin"]
        );
        let (start, stop, fetch) = sharing::machine_offers(state);
        assert_eq!(
            json!([start, stop, fetch]),
            json!([case["start"], case["stop"], case["fetch"]])
        );
        for (name, shown) in case["changes"].as_object().unwrap() {
            let change = (name != "none").then_some(name.as_str());
            assert_eq!(
                sharing::machine_shown_state(state, change),
                shown["state"],
                "{p} {name}"
            );
            let error = sharing::machine_shown_error(state, p["error"].as_str(), change);
            assert_eq!(json!(error), shown["error"], "{p} {name}");
            if let Some(change) = change {
                assert_eq!(
                    json!(sharing::machine_change_settled(change, state)),
                    shown["settled"]
                );
            }
        }
    }
    for case in fixture["failures"].as_array().unwrap() {
        let plain = sharing::plain_job_failure(s(&case["kind"]), s(&case["error"]));
        assert_eq!(plain, case["plain"], "{case}");
    }
    for case in fixture["taken"].as_array().unwrap() {
        let taken = sharing::person_name_taken(s(&case["typed"]), &["ana", "Ána B"]);
        assert_eq!(json!(taken), case["taken"], "{case}");
    }
    for case in fixture["shared"].as_array().unwrap() {
        let linked = case["linked"].as_bool().unwrap();
        assert_eq!(sharing::shared_label("Georgi"), case["label"]);
        assert_eq!(
            json!(sharing::shared_state_note("Georgi", linked)),
            case["note"]
        );
        assert_eq!(
            sharing::shared_accessibility("Georgi", linked),
            case["a11y"]
        );
        assert_eq!(
            json!(sharing::composer_note("Georgi", linked)),
            case["composer"]
        );
        assert_eq!(json!(sharing::allows(Some(linked), "send")), case["drives"]);
        assert_eq!(
            json!(sharing::allows(Some(linked), "stop")),
            case["manages"]
        );
        let peer = if linked { "linked" } else { "unreachable" };
        assert_eq!(sharing::peer_state_label(peer), case["peer"]);
    }
    for case in fixture["confirm"].as_array().unwrap() {
        let (title, message, button) =
            sharing::machine_update_confirm("groceries", case["running"].as_bool().unwrap());
        assert_eq!(
            json!([title, message, button]),
            json!([case["title"], case["message"], case["button"]])
        );
    }
    for case in fixture["folders"].as_array().unwrap() {
        assert_eq!(
            sharing::folder_name(s(&case["path"])),
            case["name"],
            "{case}"
        );
    }
    for case in fixture["addresses"].as_array().unwrap() {
        assert_eq!(
            sharing::address_shown(s(&case["state"]), s(&case["note"])),
            case["shown"]
        );
    }
}

#[test]
fn the_claude_login_reads_as_on_ios() {
    let fixture = fixture();
    let now = 1_700_000_000_000;
    for case in fixture["login"].as_array().unwrap() {
        let report = &case["report"];
        let source = &report["source"];
        let line = (report.is_object()).then(|| {
            sharing::login_source_line(
                &sharing::LoginSource {
                    unavailable: report["plugin"] == "unavailable",
                    present: source["present"].as_bool(),
                    expires_ms: source["expires_ms"].as_i64(),
                    refreshed_ms: source["refreshed_ms"].as_i64(),
                    refresh: source["refresh"].as_str(),
                },
                now,
            )
        });
        assert_eq!(json!(line), case["line"], "{report}");
    }
    for case in fixture["targets"].as_array().unwrap() {
        let person = case["instance"]
            .as_str()
            .map(|name| if name == "ana" { "Ana B" } else { name });
        let title = sharing::login_target_title(s(&case["id"]), person, case["machine"].as_str());
        assert_eq!(title, case["title"]);
        assert_eq!(sharing::login_state_label(s(&case["state"])), case["label"]);
        assert_eq!(
            json!(sharing::login_trouble(s(&case["state"]))),
            case["trouble"]
        );
        let usage = sharing::login_usage(
            case["requests"].as_i64().unwrap(),
            case["input"].as_i64().unwrap(),
            case["output"].as_i64().unwrap(),
        );
        assert_eq!(json!(usage), case["usage"]);
    }
    for case in fixture["tokens"].as_array().unwrap() {
        assert_eq!(
            words::tokens(case["count"].as_i64().unwrap()),
            case["text"],
            "{case}"
        );
    }
    for case in fixture["times"].as_array().unwrap() {
        let delta = case["delta"].as_i64().unwrap();
        assert_eq!(
            words::countdown(now + delta, now),
            case["countdown"],
            "{case}"
        );
        assert_eq!(words::ago(now - delta, now), case["ago"], "{case}");
        assert_eq!(
            words::deletes_in(now + delta, now),
            case["deletes"],
            "{case}"
        );
    }
}
