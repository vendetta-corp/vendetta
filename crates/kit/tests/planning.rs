//! Replays `fixtures/kit/files.json` and `schedules.json`: project files,
//! schedules, their runs, tasks, instants, and names as the iOS kit read and
//! worded them.
use serde_json::{Value, json};
use std::path::Path;
use vendetta_app_wire::{Harness, ProjectFile};
use vendetta_kit::{clock, files, schedules, tasks, words};

fn harnesses(fixture: &Value) -> Vec<Harness> {
    serde_json::from_value(fixture["harnesses"].clone()).unwrap()
}

fn fixture(name: &str) -> Value {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../fixtures/kit/{name}.json"));
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

#[test]
fn project_files_read_as_on_ios() {
    let fixture = fixture("files");
    let harnesses = harnesses(&fixture);
    for case in fixture["files"].as_array().unwrap() {
        let file: ProjectFile = serde_json::from_value(case["file"].clone()).unwrap();
        let view = files::view(&harnesses, &file);
        let got = json!({
            "stateLine": view.state_line, "stateLabel": view.state_label, "note": view.note,
            "need": view.need.map(|need| format!("{need:?}").to_lowercase()),
            "tag": view.need.map(files::Need::tag), "spoken": view.need.map(files::Need::spoken),
            "canTrust": view.can_trust, "canUntrust": view.can_untrust, "needsOwner": view.needs_owner,
            "trustSummary": view.trust_summary,
            "agents": view.agents.iter().map(|a| json!({"title": a.title, "label": a.label, "detail": a.detail, "setup": a.setup, "run": a.run, "startable": a.startable})).collect::<Vec<_>>(),
            "schedules": view.schedules.iter().map(|s| json!({"run": s.run, "when": s.when, "target": s.target})).collect::<Vec<_>>(),
            "pending": view.pending.iter().map(|p| json!({"key": p.key, "label": p.label, "run": p.run, "summary": p.summary})).collect::<Vec<_>>(),
        });
        for (key, value) in got.as_object().unwrap() {
            assert_eq!(value, &case[key], "{key} of {}", case["file"]);
        }
    }
    for case in fixture["crons"].as_array().unwrap() {
        assert_eq!(
            files::cron_words(case["cron"].as_str().unwrap()),
            case["words"],
            "{case}"
        );
    }
    for case in fixture["declared"].as_array().unwrap() {
        let line = files::declared_line(
            case["paused"].as_bool().unwrap(),
            case["idle_stopped"].as_bool().unwrap(),
            case["failed"].as_str(),
        );
        assert_eq!(json!(line), case["line"], "{case}");
    }
}

#[test]
fn schedules_and_runs_read_as_on_ios() {
    let fixture = fixture("schedules");
    let (_, list) = schedules::status(&json!({"running": true, "schedules": fixture["records"]}));
    assert_eq!(list.len(), fixture["schedules"].as_array().unwrap().len());
    for (got, want) in list.iter().zip(fixture["schedules"].as_array().unwrap()) {
        let mut got = serde_json::to_value(got).unwrap();
        got["targetLabel"] = json!(schedules::target_label(got["target"].as_str().unwrap()));
        got["lastLabel"] = json!(got["lastStatus"].as_str().map(schedules::run_label));
        got.as_object_mut().unwrap().remove("lastStatus");
        assert_eq!(&got, want);
    }
    let runs = schedules::runs(&fixture["history"]);
    let runs: Vec<Value> = runs
        .iter()
        .map(|run| {
            let mut value = serde_json::to_value(run).unwrap();
            let object = value.as_object_mut().unwrap();
            object.remove("status");
            object.remove("replacedCause");
            value
        })
        .collect();
    assert_eq!(Value::from(runs), fixture["runs"]);
    for case in fixture["targets"].as_array().unwrap() {
        let target = case["target"].as_str().unwrap();
        assert_eq!(schedules::target_label(target), case["label"]);
        assert_eq!(
            json!(schedules::target_providers(&harnesses(&fixture), target)),
            case["providers"]
        );
    }
}

#[test]
fn tasks_instants_and_names_as_on_ios() {
    let fixture = fixture("schedules");
    let tasks_case = &fixture["tasks"];
    let keys = tasks_case["keys"].as_array().unwrap();
    let list: Vec<tasks::TaskKey> = keys
        .iter()
        .map(|k| tasks::TaskKey {
            overdue: k["overdue"].as_bool().unwrap(),
            due_ms: k["dueMs"].as_i64(),
            priority: k["priority"].as_str().unwrap(),
            title: k["title"].as_str().unwrap(),
        })
        .collect();
    let ordered: Vec<&Value> = tasks::order(&list)
        .into_iter()
        .map(|i| &keys[i]["id"])
        .collect();
    assert_eq!(json!(ordered), tasks_case["ordered"]);
    for k in keys {
        assert_eq!(
            tasks::status_label(k["status"].as_str().unwrap()),
            k["statusLabel"]
        );
        assert_eq!(
            tasks::priority_label(k["priority"].as_str().unwrap()),
            k["priorityLabel"]
        );
    }
    for case in fixture["instants"].as_array().unwrap() {
        let ms = clock::parse(case["text"].as_str().unwrap());
        assert_eq!(json!(ms), case["ms"], "{case}");
        assert_eq!(json!(ms.map(clock::stamp)), case["stamp"], "{case}");
    }
    for case in fixture["providers"].as_array().unwrap() {
        assert_eq!(
            words::provider_name(&harnesses(&fixture), case["provider"].as_str().unwrap()),
            case["name"]
        );
    }
    for case in fixture["plans"].as_array().unwrap() {
        assert_eq!(
            words::plan_name(case["plan"].as_str().unwrap()),
            case["name"],
            "{case}"
        );
    }
}
