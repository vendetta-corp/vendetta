//! A sandbox project's declared agents, stopped with their sandbox and quiet
//! past the week its history lists (or pushed out of its newest journals),
//! resume on their own conversations once an update recreates the sandbox:
//! the host asks the sandbox for each conversation by its key, never judging
//! one gone from a listing that no longer holds it.

use super::create_photos::PNG;
use super::sandbox::Host;
use super::wait;
use serde_json::{Value, json};
use vendetta_people::people::sandboxes::cli::{Command, Of};

const NAME: &str = "firm";

const FILE: &str = r#"
[agents.lead]
name = "Lead"
provider = "fixture"
manager = true
brief = "LEAD BRIEF"

[agents.helper]
name = "Helper"
provider = "fixture"
manager = "lead"
brief = "HELPER BRIEF"
"#;

/// Each declared agent's state, as the host's project files give it.
fn states(host: &Host, folder: &str) -> Vec<(String, String)> {
    let files = host.worker.call("project_files", json!({})).unwrap();
    let mut states: Vec<(String, String)> = files["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|file| file["folder"] == folder)
        .flat_map(|file| file["agents"].as_array().cloned().unwrap_or_default())
        .map(|agent| {
            (
                agent["id"].as_str().unwrap_or_default().to_owned(),
                agent["state"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect();
    states.sort();
    states
}

/// The sandbox's live agent declared as `id`.
fn declared(host: &Host, id: &str) -> Option<Value> {
    host.agents(NAME)
        .into_iter()
        .find(|agent| agent["declared"]["id"] == id && agent["session_id"] != "")
}

#[test]
fn declared_agents_resume_their_conversations_after_a_quiet_sandbox_is_recreated() {
    let host = Host::start_with(
        "host",
        &[NAME],
        "",
        &[
            ("VENDETTA_TEST_PROJECT_READ_MS", "100"),
            ("VENDETTA_TEST_FAST_RESTARTS", "1"),
            ("VENDETTA_TEST_AGENT_SCAN_MS", "100"),
            ("VENDETTA_TEST_LINK_REFRESH_MS", "100"),
            ("VENDETTA_TEST_SANDBOX_GONE_MS", "300"),
        ],
    );
    host.create(NAME);
    super::commit(&host.repos[NAME], "vendetta.toml", FILE);
    let inside = host.inside(NAME);
    let folder = inside.run(|| vendetta_instance::var("VENDETTA_PROJECT_DIR").unwrap());
    let history = inside.run(vendetta_agents::agents::history::directory);
    let owner = host.worker.owner();
    let mut hash = Value::Null;
    wait("the sandbox's project file", || {
        let files = host.worker.call("project_files", json!({})).unwrap();
        hash = files["files"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|file| file["folder"] == folder.as_str())
            .map(|file| file["hash"].clone())
            .unwrap_or(Value::Null);
        !hash.is_null()
    });
    host.worker
        .as_agent(
            &owner,
            "trust_project",
            json!({"folder": folder, "trusted": true, "hash": hash}),
        )
        .unwrap();
    let mut before = Vec::new();
    wait("both declared agents briefed, with conversations", || {
        before = ["helper", "lead"]
            .iter()
            .filter_map(|id| declared(&host, id))
            .collect();
        before.len() == 2
            && before.iter().all(|agent| {
                let typed = host.home(NAME).join(format!(
                    ".local/state/world/input-{}.log",
                    agent["sandbox"]["pid"]
                ));
                std::fs::read_to_string(typed).is_ok_and(|typed| typed.contains("BRIEF"))
            })
    });

    // Only the owner quits one, in whatever call.
    let bystander = host.worker.start_agent(&host.worker.dir, "bystander");
    for agent in &before {
        for key in ["conversation_key", "process_key"] {
            let quit = json!({"agent": agent[key], "prompt": "/exit", "wait_ms": 10});
            let quit = host.worker.as_agent(&bystander, "deliver_first", quit);
            let quit = quit.unwrap();
            assert_eq!(quit["outcome"], "refused", "{quit}");
            let why = quit["reason"].as_str().unwrap();
            assert!(why.starts_with("declared: "), "{quit}");
        }
        let picture = json!({"id": agent["conversation_key"], "text": "/exit",
            "images": [{"mime_type": "image/png", "data": PNG}]});
        let quit = host.worker.as_agent(&bystander, "send_image", picture);
        let quit = quit.unwrap();
        assert_eq!(quit["rejected"], true, "{quit}");
        let why = quit["reason"].as_str().unwrap();
        assert!(why.starts_with("declared: "), "{quit}");
        let typed = host.home(NAME).join(format!(
            ".local/state/world/input-{}.log",
            agent["sandbox"]["pid"]
        ));
        let typed = std::fs::read_to_string(typed).unwrap();
        assert!(!typed.contains("/exit"), "{typed}");
    }

    host.sandbox(Command::Stop {
        name: NAME.into(),
        of: Of::default(),
    })
    .unwrap();
    host.wait_state(NAME, "stopped");
    // A quiet week: every journal of the sandbox's history is older than
    // its listing reads, as one pushed out by newer agents' journals is.
    let week = std::time::SystemTime::now() - std::time::Duration::from_secs(8 * 24 * 60 * 60);
    for file in std::fs::read_dir(&history).unwrap().flatten() {
        std::fs::File::options()
            .write(true)
            .open(file.path())
            .unwrap()
            .set_modified(week)
            .unwrap();
    }

    // An update recreates it; the host's reconciler resumes each.
    host.sandbox(Command::Recreate {
        name: NAME.into(),
        stop: false,
        of: Of::default(),
    })
    .unwrap();
    host.wait_state(NAME, "running");
    wait("both resumed on their own conversations", || {
        let states = states(&host, &folder);
        assert!(
            states.iter().all(|(_, state)| !state.starts_with("failed")),
            "a declared agent's conversation was judged gone: {states:?}"
        );
        before.iter().all(|agent| {
            declared(&host, agent["declared"]["id"].as_str().unwrap()).is_some_and(|now| {
                now["conversation_key"] == agent["conversation_key"]
                    && now["process_key"] != agent["process_key"]
            })
        })
    });
    wait("both read running", || {
        states(&host, &folder)
            == [
                ("helper".to_owned(), "running".to_owned()),
                ("lead".to_owned(), "running".to_owned()),
            ]
    });
    assert_eq!(host.agents(NAME).len(), 2, "{:?}", host.agents(NAME));

    // While the host waits for a harness enabled just now, the owner's close waits too.
    let asks = host.worker.owner();
    host.worker.run(|| {
        use vendetta_agents::agents::harness_plugins::{await_declared, configure, undeclared};
        let kept = vendetta_protocol_rt::state_directory().join("harnesses");
        configure(&kept, &["harness-late".to_owned()], &[]);
        await_declared(std::time::Instant::now() + std::time::Duration::from_millis(1500));
        assert!(undeclared());
    });
    let helper = declared(&host, "helper").unwrap()["conversation_key"].clone();
    let closed = host
        .worker
        .as_agent(&asks, "close_agent", json!({"id": helper}))
        .unwrap();
    assert_eq!(closed["terminated"], true, "{closed}");
    wait("the helper the owner closed is paused", || {
        states(&host, &folder).contains(&("helper".to_owned(), "paused".to_owned()))
    });
}
