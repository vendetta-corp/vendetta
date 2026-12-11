//! Declared agents that stop while idle (once `tests/project_file_idle.py`,
//! which keeps the CLI and a manager woken by its team's update): an agent
//! whose `vendetta.toml` lets it stop is stopped once idle for its timeout,
//! shown idle-stopped rather than paused, and not restarted; its file
//! schedule and an agent's resume start it again in its own conversation; one
//! the file keeps running never stops; a manager waits while its team works
//! and stops once its team is idle; the owner's close still pauses one.

use super::project_file::{PACING, Shop};
use super::*;
use std::collections::HashMap;

const SOLO: &str = r#"
[defaults]
idle_timeout = "6s"

[agents.solo]
provider = "fixture"
brief = "SOLO BRIEF"

[agents.always]
provider = "fixture"
idle_stop = false

[schedules.ping]
agent = "solo"
prompt = "PING SOLO"
"#;

const TEAM: &str = r#"
[agents.lead]
provider = "fixture"
manager = true
idle_timeout = "6s"
brief = "LEAD BRIEF"

[agents.member]
provider = "fixture"
manager = "lead"
idle_stop = false
brief = "MEMBER BRIEF"
"#;

/// The files' idle timeout, six seconds, in the world's scaled time.
fn timeout() -> std::time::Duration {
    std::time::Duration::from_secs(6).mul_f64(TIME_SCALE)
}

/// The shop with `file` trusted, its agents declared as `ids` listed.
fn trusted(file: &str, ids: &[&str]) -> (Shop, HashMap<String, Value>) {
    let shop = Shop::new(file);
    wait("the project file", || shop.ours()["state"] == "untrusted");
    shop.trust();
    let mut seen = HashMap::new();
    wait("the declared agents start", || {
        for id in ids {
            if !seen.contains_key(*id)
                && let Some(found) = shop.declared(id)
            {
                seen.insert(id.to_string(), found);
            }
        }
        seen.len() == ids.len()
    });
    (shop, seen)
}

#[test]
fn an_idle_agent_its_file_lets_stop_stops_and_its_schedule_or_an_agent_starts_it_again() {
    let (shop, seen) = trusted(SOLO, &["solo", "always"]);
    let (solo, always) = (&seen["solo"], &seen["always"]);
    let key = solo["conversation_key"].as_str().unwrap().to_owned();
    wait("solo's brief", || {
        shop.typed(&solo["pid"]).contains("SOLO BRIEF")
    });
    // Its history entry, kept while it runs, records its stop.
    shop.world.history();
    let since = std::time::Instant::now();

    // Idle for its timeout, it stops: idle-stopped, not paused, not restarted.
    wait("solo stops while idle", || {
        shop.state("solo") == "idle_stopped"
    });
    assert!(shop.declared("solo").is_none(), "solo still runs");
    let reason = shop.states()["solo"]["reason"].clone();
    assert!(
        reason.as_str().unwrap().contains("stopped while idle"),
        "{reason}"
    );
    let entry = shop.world.history().remove(&key).unwrap();
    assert_eq!(entry["declared"]["idle_stopped"], true, "{entry}");
    assert_eq!(entry["declared"]["paused"], false, "{entry}");
    let count = shop.starts().len();
    shop.passes(Some(PACING));
    assert!(
        shop.declared("solo").is_none(),
        "an idle-stopped agent restarted"
    );
    assert_eq!(shop.starts().len(), count);

    // One its file keeps running stays past the timeout.
    wait("past the timeout", || since.elapsed() > timeout() * 2);
    assert_eq!(shop.declared("always").unwrap()["pid"], always["pid"]);

    // Its file schedule starts it again in its own conversation and prompts it.
    let ping = shop.file_schedules()["ping"]["schedule"]["id"].clone();
    shop.world
        .call("run_schedule", json!({"id": ping}))
        .unwrap();
    let woken = shop.wait_declared("solo", "the schedule starts solo", None);
    assert_eq!(woken["conversation_key"], key.as_str(), "{woken}");
    wait("the schedule prompts solo", || {
        shop.typed(&woken["pid"]).contains("PING SOLO")
    });
    let args = &shop.starts()[&(woken["pid"].as_u64().unwrap() as u32)];
    assert!(args.iter().any(|arg| arg == "--resume"), "{args:?}");
    assert!(
        !shop.typed(&woken["pid"]).contains("SOLO BRIEF"),
        "its brief again"
    );
    wait("solo runs", || shop.state("solo") == "running");

    // Idle again it stops again, and an agent may resume it.
    wait("solo stops again", || shop.state("solo") == "idle_stopped");
    let resumed = shop.as_bystander("resume_agent", json!({}), &key).unwrap();
    assert!(resumed["target"].is_string(), "{resumed}");
    let again = shop.wait_declared("solo", "the resume starts solo", None);
    assert_eq!(again["conversation_key"], key.as_str(), "{again}");
    wait("solo runs again", || shop.state("solo") == "running");

    // The owner's close pauses it, and nothing starts it again.
    shop.world
        .call("close_agent", json!({"id": again["id"]}))
        .unwrap();
    wait("closing pauses solo", || shop.state("solo") == "paused");
    shop.passes(Some(PACING));
    assert!(shop.declared("solo").is_none(), "a paused agent restarted");
}

#[test]
fn a_manager_waits_while_its_team_works_and_stops_once_it_is_idle() {
    let shop = Shop::new("");
    std::fs::write(shop.world.dir.path().join("busy"), "LEAD BRIEF").unwrap();
    shop.write(TEAM);
    wait("the project file", || {
        shop.ours()["agents"]
            .as_array()
            .is_some_and(|agents| agents.len() == 2)
    });
    shop.trust();
    let lead = shop.wait_declared("lead", "the lead starts", None);
    let member = shop.wait_declared("member", "the member starts", None);
    wait("the member's brief", || {
        shop.typed(&member["pid"]).contains("MEMBER BRIEF")
    });
    wait("the member joins the lead's team", || {
        shop.declared("member").unwrap()["managers"] == json!([lead["conversation_key"]])
    });
    wait("the lead's brief", || {
        shop.typed(&lead["pid"]).contains("LEAD BRIEF")
    });

    // A member at work keeps its idle manager running past its timeout.
    let pid = |agent: &Value| agent["pid"].as_u64().unwrap() as u32;
    shop.world
        .status_of(pid(&member), json!({"state": "running"}));
    wait("the member runs", || {
        shop.declared("member").unwrap()["state"] == "running"
    });
    shop.world
        .status_of(pid(&lead), json!({"state": "idle", "detail": "Done"}));
    let since = std::time::Instant::now();
    wait("past the lead's timeout", || {
        since.elapsed() > timeout() * 2
    });
    assert_eq!(shop.declared("lead").unwrap()["pid"], lead["pid"]);
    assert_eq!(shop.state("lead"), "running");

    // Its team idle, it stops; its member runs on.
    shop.world
        .status_of(pid(&member), json!({"state": "idle", "detail": "Done"}));
    wait("the idle manager stops", || {
        shop.state("lead") == "idle_stopped"
    });
    assert_eq!(shop.declared("member").unwrap()["pid"], member["pid"]);
}
