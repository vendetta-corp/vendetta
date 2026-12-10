//! A format-2 workflow's agents and schedules (once `tests/workflow_agents.py`):
//! its declared agent starts in a trusted project it applies in, as
//! `NAME.ID`, with its brief and named role, and in none untrusted; a
//! trigger naming `workflow:NAME/ID`, as the webhooks plugin sends, runs its
//! trigger-only schedule once, to that agent, with the trigger's data, in a
//! quiet turn. Which events a hook takes is the plugin's own unit test.

use super::*;

const MANIFEST: &str = r#"vendetta_workflow = 2
name = "run"
version = "1.0.0"

[instructions]
all = "all.md"

[agents.general]
name = "General"
provider = "fixture"
manager = true
brief = "GENERAL BRIEF"
role = "lead"

[roles.lead]
base = "manager"
instructions = "lead.md"

[schedules.review]
agent = "general"
quiet = true
prompt = "REVIEW THE PULL REQUEST"
"#;

#[test]
fn a_workflows_agent_starts_where_trusted_and_its_schedule_runs_on_a_trigger() {
    // SAFETY: set before the world starts any thread of this test process.
    unsafe {
        std::env::set_var("VENDETTA_TEST_PROJECT_READ_MS", "100");
        std::env::set_var("VENDETTA_TEST_FAST_RESTARTS", "1");
        std::env::set_var("VENDETTA_TEST_AGENT_SCAN_MS", "100");
    }
    let world = World::with_tmux();
    let flow = world.dir.path().join("run");
    std::fs::create_dir_all(&flow).unwrap();
    std::fs::write(flow.join("vendetta-workflow.toml"), MANIFEST).unwrap();
    std::fs::write(flow.join("all.md"), "RUN RULES\n").unwrap();
    std::fs::write(flow.join("lead.md"), "LEAD RULES\n").unwrap();
    world.configure(&format!(
        "[master.start]\n[harnesses]\ndefault = \"fixture\"\n[workflows.run]\npath = {flow:?}\n"
    ));
    let mut folders = std::collections::HashMap::new();
    for name in ["shop", "lab"] {
        let repo = world.repo(name);
        commit(&repo, "vendetta.toml", &format!("project = \"{name}\"\n"));
        let at = repo.to_str().unwrap();
        world
            .tmux_command(&["new-session", "-d", "-s", name, "-c", at, "sleep 600"])
            .unwrap();
        folders.insert(name, at.to_owned());
    }
    let (shop, lab) = (folders["shop"].clone(), folders["lab"].clone());
    world.reconcile();
    let files = || -> std::collections::HashMap<String, Value> {
        world.call("project_files", json!({})).unwrap()["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|file| (file["folder"].as_str().unwrap().to_owned(), file.clone()))
            .collect()
    };
    let general = || -> Option<Value> {
        world.call("list_agents", json!({})).unwrap()["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|agent| agent["declared"]["id"] == "run.general")
            .cloned()
    };
    let review = || -> Vec<Value> {
        world.call("list_schedules", json!({})).unwrap()["schedules"]
            .as_array()
            .unwrap()
            .iter()
            .map(|record| record["schedule"].clone())
            .filter(|schedule| schedule["source"]["id"] == "run.review")
            .collect()
    };

    wait("the project files", || {
        let all = files();
        all.contains_key(&shop) && all.contains_key(&lab)
    });
    let found = files();
    assert_eq!(found[&shop]["state"], "untrusted", "{}", found[&shop]);
    assert_eq!(found[&shop]["agents"], json!([]), "{}", found[&shop]);
    world
        .call(
            "trust_project",
            json!({"folder": shop, "trusted": true, "hash": found[&shop]["hash"]}),
        )
        .unwrap();
    wait("the workflow's agent runs in the trusted project", || {
        files()[&shop]["agents"].as_array().is_some_and(|agents| {
            agents.len() == 1 && agents[0]["id"] == "run.general" && agents[0]["state"] == "running"
        })
    });
    wait("the workflow's agent is listed", || {
        general().is_some_and(|agent| agent["session_id"] != "")
    });
    let listed = general().unwrap();
    assert_eq!(listed["title"], "General", "{listed}");
    assert_eq!(listed["cwd"], shop.as_str(), "{listed}");
    let lead = world.agent_at(listed["pid"].as_u64().unwrap() as u32);
    wait("the brief", || lead.typed().contains("GENERAL BRIEF"));
    let mine = world
        .call("agent_instructions", json!({"key": lead.key()}))
        .unwrap();
    assert_eq!(mine["role"], "lead", "{mine}");
    assert!(
        mine["roles"]
            .as_array()
            .unwrap()
            .contains(&json!("manager")),
        "{mine}"
    );
    let text = mine["text"].as_str().unwrap();
    assert!(
        text.contains("LEAD RULES") && text.contains("RUN RULES"),
        "{mine}"
    );
    let schedules: std::collections::HashMap<String, Value> = files()[&shop]["schedules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|schedule| {
            (
                schedule["id"].as_str().unwrap().to_owned(),
                schedule.clone(),
            )
        })
        .collect();
    assert_eq!(
        schedules["run.review"]["agent"], "run.general",
        "{schedules:?}"
    );
    assert!(
        schedules["run.review"].get("cron").is_none(),
        "{schedules:?}"
    );
    let lab_file = &files()[&lab];
    assert_eq!(lab_file["state"], "untrusted", "{lab_file}");
    assert_eq!(lab_file["agents"], json!([]), "{lab_file}");
    assert!(
        !world.call("list_agents", json!({})).unwrap()["agents"]
            .as_array()
            .unwrap()
            .iter()
            .any(|agent| agent["cwd"] == lab.as_str())
    );
    let synced = review();
    assert_eq!(synced.len(), 1, "{synced:?}");
    assert_eq!(synced[0]["source"]["folder"], shop.as_str(), "{synced:?}");

    // The webhooks plugin's trigger.
    assert_eq!(general().unwrap()["quiet"], false);
    let body = r#"{"action": "opened", "number": 42, "marker": "owned body 7a1c"}"#;
    let refused = world
        .call(
            "trigger_schedule",
            json!({"id": "workflow:run/review", "source": "webhook", "name": "review",
                   "run": "r-1", "data": body}),
        )
        .unwrap_err();
    assert!(
        format!("{refused:#}").contains("only available to plugins"),
        "{refused:#}"
    );
    world
        .call_as_plugin(
            "trigger_schedule",
            json!({"id": "workflow:run/review", "source": "webhook", "name": "review",
                   "run": "r-1", "data": body}),
        )
        .unwrap();
    wait("the trigger prompts the workflow's agent", || {
        let typed = lead.typed();
        typed.contains("REVIEW THE PULL REQUEST") && typed.contains(body)
    });
    let id = synced[0]["id"].as_str().unwrap();
    let runs = || -> Vec<Value> {
        world.call("schedule_history", json!({"id": id})).unwrap()["history"]
            .as_array()
            .unwrap()
            .clone()
            .into_iter()
            .filter(|run| run["occurrence"].as_str().unwrap().starts_with("webhook:"))
            .collect()
    };
    wait("the run finishes", || {
        runs().iter().any(|run| {
            run["occurrence"].as_str().unwrap().contains("r-1") && run["finished_ms"].is_number()
        })
    });
    assert_eq!(lead.typed().matches("REVIEW THE PULL REQUEST").count(), 1);
    assert_eq!(runs().len(), 1);
    assert_eq!(
        general().unwrap()["quiet"],
        true,
        "the quiet run alerts the owner"
    );
}
