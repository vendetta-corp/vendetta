//! A sandbox's agents as the host sees them:
//!
//! - one launched in a sandbox project starts inside, listed with `sandbox`
//!   and never as one of the host's own processes;
//! - the sandbox reports its clone's checkout, which the host files on the
//!   sandbox's place, so a launch by the record goes there, and one by a
//!   folder on `host` stays here;
//! - the overview shows it in its project, and `screen` takes its id, as
//!   the dialog reads and answers do while it waits for input;
//! - a schedule in the sandbox project runs a new agent inside, whose exit
//!   reads in both listings at once;
//! - the history names its entries with wrapped keys and their sandbox.

use super::sandbox::{Host, PREFIX};
use super::wait;
use serde_json::{Value, json};

const NAME: &str = "demo";

#[test]
fn a_sandbox_agent_is_listed_filed_and_scheduled_as_the_hosts_view_of_it() {
    let host = Host::start_with(
        "host",
        &[NAME],
        "",
        &[("VENDETTA_TEST_LINK_REFRESH_MS", "300")],
    );
    host.create(NAME);
    let owner = host.worker.owner();
    let as_owner = |method: &str, params: Value| {
        host.worker
            .as_agent(&owner, method, params)
            .unwrap_or_else(|error| panic!("{method}: {error:#}"))
    };
    let clone = host
        .inside(NAME)
        .run(|| vendetta_instance::var("VENDETTA_PROJECT_DIR").unwrap());
    let repo = &host.repos[NAME];

    let receipt = as_owner(
        "create_agent",
        json!({"project": NAME, "provider": "fixture", "cwd": repo}),
    );
    assert_eq!(receipt["sandbox"]["name"], NAME, "{receipt}");
    let mut agent = Value::Null;
    wait("the sandbox agent idle", || {
        agent = host
            .agents(NAME)
            .into_iter()
            .find(|agent| agent["state"] == "idle")
            .unwrap_or(Value::Null);
        !agent.is_null()
    });
    assert_eq!(agent["pid"], 0, "{agent}");
    assert_eq!(agent["pane"], "", "{agent}");
    assert_eq!(agent["sessions"], json!([]), "{agent}");
    assert!(agent["sandbox"]["pid"].as_u64() > Some(0), "{agent}");
    assert!(
        agent["sandbox"]["pane"]
            .as_str()
            .is_some_and(|pane| pane.starts_with('%')),
        "{agent}"
    );
    assert!(
        agent["process_key"]
            .as_str()
            .unwrap()
            .starts_with(&format!("vendetta:machine:v1/{}:{NAME}/", NAME.len())),
        "{agent}"
    );
    assert_eq!(agent["project"], NAME, "{agent}");
    // A link its own sandbox writes names it here, and so does one the host
    // wrote before links read the same everywhere; another names nothing.
    let key = agent["conversation_key"].as_str().unwrap();
    let (_, inside) = vendetta_protocol::sandbox_identity(key).unwrap();
    for (key, broken) in [(inside, 0), (key, 0), ("another", 1)] {
        use vendetta_protocol::reference::{key_hash, link};
        let checked = host
            .worker
            .call("check_links", json!({"text": link(&key_hash(key), None)}))
            .unwrap();
        assert_eq!(
            checked["unresolved"].as_array().unwrap().len(),
            broken,
            "{key}: {checked}"
        );
    }
    // An @mention carries its key as the host or a coordinator names it: the
    // CLI inside takes either, as its own listing's.
    let fleet = vendetta_protocol::worker_key("00112233aabbccdd", key).unwrap();
    for key in [inside, key, &fleet] {
        let command = ["vendetta", "agent", "info", key].map(str::to_owned);
        let ran = host
            .boxes
            .vendetta(Some(&format!("{PREFIX}{NAME}")), &command)
            .unwrap();
        assert_eq!(ran.code, 0, "{key}: {}", ran.stderr);
    }
    // The container's processes never show as the host's own agents.
    let listed = host.worker.call("list_agents", json!({})).unwrap();
    assert!(
        listed["agents"]
            .as_array()
            .unwrap()
            .iter()
            .all(|agent| !agent["sandbox"].is_null()),
        "a container process was listed as a host agent: {listed}"
    );

    // Its clone is the sandbox's own project, filed on the sandbox's place.
    wait("the sandbox agent's project_id", || {
        agent = host
            .agents(NAME)
            .into_iter()
            .find(|listed| listed["process_key"] == agent["process_key"])
            .unwrap_or(Value::Null);
        agent["project_id"].is_string()
    });
    let project_id = agent["project_id"].as_str().unwrap().to_owned();
    assert!(project_id.starts_with(&format!("local:{NAME}:")), "{agent}");
    assert_eq!(
        agent["checkout"],
        json!({"place": NAME, "path": clone}),
        "{agent}"
    );
    let mut record = Value::Null;
    wait("the sandbox's record among the host's projects", || {
        let projects = host.worker.call("list_projects", json!({})).unwrap();
        record = projects["projects"]
            .as_array()
            .unwrap()
            .iter()
            .find(|project| project["id"] == project_id.as_str())
            .cloned()
            .unwrap_or(Value::Null);
        record["checkouts"]
            .as_array()
            .is_some_and(|checkouts| checkouts.iter().any(|c| c["place"] == NAME))
    });
    assert_eq!(record["name"], agent["project"], "{record}");
    assert_eq!(record["default_place"], NAME, "{record}");
    let placed = as_owner(
        "create_agent",
        json!({"provider": "fixture", "project_id": project_id, "check_only": true}),
    );
    assert_eq!(placed["place"], NAME, "{placed}");
    assert_eq!(placed["checkout"], clone.as_str(), "{placed}");
    assert_eq!(placed["sandbox"], NAME, "{placed}");
    // A folder asked for on this host stays here, though the sandbox has the
    // project's name.
    let here = as_owner(
        "create_agent",
        json!({"project": NAME, "provider": "fixture", "cwd": repo, "place": "host",
               "check_only": true}),
    );
    assert_eq!(here["place"], "host", "{here}");
    assert_eq!(here["cwd"], json!(repo), "{here}");
    assert!(here["sandbox"].is_null(), "{here}");

    // The overview shows it in its project; screen takes its id.
    let overview = host.worker.call("overview", json!({})).unwrap();
    let shown: Vec<&Value> = ["attention", "running", "ready"]
        .iter()
        .flat_map(|key| overview[key].as_array().into_iter().flatten())
        .filter(|listed| listed["process_key"] == agent["process_key"])
        .collect();
    assert!(
        shown
            .first()
            .is_some_and(|listed| listed["project"] == NAME),
        "the sandbox agent is not in the overview: {overview}"
    );
    let screen = as_owner("screen", json!({"id": agent["conversation_key"]}));
    assert!(screen["rows"].as_u64() > Some(0), "{screen}");

    // Waiting for input, its dialog is read and answered inside by its id.
    let inside = host.inside(NAME);
    let pid = agent["sandbox"]["pid"].as_u64().unwrap() as u32;
    let reporting = inside.agent_at(pid);
    inside.status(&reporting, json!({"state": "input"}));
    wait("the sandbox agent waiting for input", || {
        host.agents(NAME).iter().any(|listed| {
            listed["process_key"] == agent["process_key"] && listed["state"] == "input"
        })
    });
    let read = as_owner(
        "read_agent_dialog",
        json!({"id": agent["conversation_key"]}),
    );
    assert!(
        read["id"]
            .as_str()
            .is_some_and(|id| id.starts_with("sandbox-")),
        "{read}"
    );
    assert!(read["dialog"].is_null(), "{read}");
    let answered = as_owner(
        "answer_agent_dialog",
        json!({"id": agent["conversation_key"], "dialog_id": "none", "option": 0}),
    );
    assert!(
        answered["id"]
            .as_str()
            .is_some_and(|id| id.starts_with("sandbox-")),
        "{answered}"
    );
    assert_eq!(answered["answered"], false, "{answered}");
    inside.status(&reporting, json!({"state": "idle"}));
    // Its model changes by its conversation, as the app names it, and for the
    // owner only: the sandbox would run a host agent's call as its owner's.
    let choice = json!({"conversation_key": agent["conversation_key"], "model": "opus"});
    let caller = host.worker.start_agent(repo, "host-caller");
    let refused = host
        .worker
        .as_agent(&caller, "set_agent_choice", choice.clone())
        .unwrap_err();
    assert!(
        format!("{refused:#}").starts_with("owner_only:"),
        "{refused:#}"
    );
    drop(caller);
    let changed = as_owner("set_agent_choice", choice);
    assert_eq!(changed["changed"], true, "{changed}");
    assert_eq!(changed["model"], "opus", "{changed}");
    assert!(changed["id"].is_null(), "{changed}");

    // A schedule in the sandbox project runs a new agent inside.
    as_owner(
        "create_schedule",
        json!({"id": "sandbox-run", "on_demand": true, "new": true, "provider": "fixture",
               "cwd": repo, "tmux_session": NAME, "prompt": "scheduled hello"}),
    );
    let ran = as_owner("run_schedule", json!({"id": "sandbox-run"}));
    let status = &ran["outcomes"][0]["status"];
    assert!(
        !status.is_null()
            && !["failed", "blocked_uncertain", "uncertain"].contains(&status.as_str().unwrap()),
        "{ran}"
    );
    let typed = |pid: &Value| {
        std::fs::read_to_string(
            host.home(NAME)
                .join(format!(".local/state/world/input-{pid}.log")),
        )
        .unwrap_or_default()
    };
    let mut scheduled = Value::Null;
    wait("the scheduled prompt in a new sandbox agent", || {
        scheduled = host
            .agents(NAME)
            .into_iter()
            .filter(|listed| listed["process_key"] != agent["process_key"])
            .find(|listed| typed(&listed["sandbox"]["pid"]).contains("scheduled hello"))
            .unwrap_or(Value::Null);
        !scheduled.is_null()
    });
    as_owner("delete_schedule", json!({"id": "sandbox-run"}));
    // It dies, so no hook of its records the end: once list_agents drops
    // it, its history already reads exited.
    super::project_file::kill(&json!({"pid": scheduled["sandbox"]["pid"]}));
    let mut history = Value::Null;
    wait("the killed agent to leave list_agents", || {
        let agents = host.worker.call("list_agents", json!({})).unwrap();
        history = host.worker.call("list_history", json!({})).unwrap();
        !agents["agents"]
            .as_array()
            .unwrap()
            .iter()
            .any(|listed| listed["process_key"] == scheduled["process_key"])
    });
    let entries = history["entries"].as_array().unwrap();
    let stale: Vec<&Value> = entries
        .iter()
        .filter(|entry| entry["process_key"] == scheduled["process_key"] && entry["exited"] != true)
        .collect();
    assert!(stale.is_empty(), "{stale:?}");

    // The sandbox's history entries carry wrapped keys and their sandbox.
    let ours: Vec<&Value> = entries
        .iter()
        .filter(|entry| !entry["sandbox"].is_null())
        .collect();
    assert!(
        !ours.is_empty()
            && ours.iter().all(|entry| {
                entry["process_key"]
                    .as_str()
                    .is_some_and(|key| key.starts_with("vendetta:machine:v1/"))
            }),
        "{ours:?}"
    );
}
