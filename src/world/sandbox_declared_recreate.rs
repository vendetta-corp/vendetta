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

const TIMERS: [(&str, &str); 5] = [
    ("VENDETTA_TEST_PROJECT_READ_MS", "100"),
    ("VENDETTA_TEST_FAST_RESTARTS", "1"),
    ("VENDETTA_TEST_AGENT_SCAN_MS", "100"),
    ("VENDETTA_TEST_LINK_REFRESH_MS", "100"),
    ("VENDETTA_TEST_SANDBOX_GONE_MS", "300"),
];

/// The owner trusts the sandbox's project file in `folder`, once the host read it.
fn trust(host: &Host, folder: &str) {
    let owner = host.worker.owner();
    let mut hash = Value::Null;
    wait("the sandbox's project file", || {
        let files = host.worker.call("project_files", json!({})).unwrap();
        hash = files["files"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|file| file["folder"] == folder)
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
}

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
    let host = Host::start_with("host", &[NAME], "", &TIMERS);
    host.create(NAME);
    super::commit(&host.repos[NAME], "vendetta.toml", FILE);
    let inside = host.inside(NAME);
    let folder = inside.run(|| vendetta_instance::var("VENDETTA_PROJECT_DIR").unwrap());
    let history = inside.run(vendetta_agents::agents::history::directory);
    trust(&host, &folder);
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

    // Any agent may quit one, in whatever call: these hear it and run on.
    let bystander = host.worker.start_agent(&host.worker.dir, "bystander");
    for agent in &before {
        let key = &agent["conversation_key"];
        let quit = json!({"agent": key, "prompt": "/exit", "wait_ms": 10_000});
        let quit = host.worker.as_agent(&bystander, "deliver_first", quit);
        let quit = quit.unwrap();
        assert_eq!(quit["outcome"], "sent", "{quit}");
        let picture = json!({"id": key, "text": "/exit",
            "images": [{"mime_type": "image/png", "data": PNG}]});
        let quit = host.worker.as_agent(&bystander, "send_image", picture);
        let quit = quit.unwrap();
        assert_eq!(quit["submitted"], true, "{quit}");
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
    // The folder changed, so no listing of it before is reused.
    let touched = history.join("touched");
    std::fs::write(&touched, "").unwrap();
    std::fs::remove_file(&touched).unwrap();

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

    // While the host waits for a harness enabled just now, a close waits too.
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
        .as_agent(&bystander, "close_agent", json!({"id": helper}))
        .unwrap();
    assert_eq!(closed["terminated"], true, "{closed}");
    wait("the helper an agent closed is paused", || {
        states(&host, &folder).contains(&("helper".to_owned(), "paused".to_owned()))
    });
    wait("an agent resumes it", || {
        host.worker
            .as_agent(&bystander, "resume_agent", json!({"id": helper}))
            .is_ok()
    });
    wait("the resumed helper reads running", || {
        states(&host, &folder).contains(&("helper".to_owned(), "running".to_owned()))
    });
}

/// Its worker restarted alone and lists it no more, as while it does not reach the
/// agent's terminal: no exit, so the host starts nothing and calls nothing failed.
#[test]
fn a_declared_agent_its_sandbox_does_not_list_for_a_while_runs_on() {
    let host = Host::start_with("host", &[NAME], "", &TIMERS);
    host.create(NAME);
    let file = "[agents.lead]\nname = \"Lead\"\nprovider = \"fixture\"\n";
    super::commit(&host.repos[NAME], "vendetta.toml", file);
    let folder = host
        .inside(NAME)
        .run(|| vendetta_instance::var("VENDETTA_PROJECT_DIR").unwrap());
    trust(&host, &folder);
    let is = |state: &str| states(&host, &folder) == [("lead".to_owned(), state.to_owned())];
    let mut before = Value::Null;
    wait("it runs", || {
        before = declared(&host, "lead").unwrap_or(Value::Null);
        // Noted with its conversation, by which it is looked for.
        let files = host.worker.call("project_files", json!({})).unwrap();
        let mut files = files["files"].as_array().unwrap().iter();
        let noted = files.any(|file| {
            file["folder"] == folder.as_str()
                && file["agents"][0]["conversation_key"] == before["conversation_key"]
        });
        !before.is_null() && noted && is("running")
    });
    let watch = |ms: u64| {
        let until = std::time::Instant::now() + std::time::Duration::from_millis(ms);
        while std::time::Instant::now() < until {
            assert!(
                !is("failed"),
                "{:?}",
                host.worker.call("project_files", json!({}))
            );
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    };

    let container = format!("{}{NAME}", super::sandbox::PREFIX);
    let socket = host.boxes.tmux_socket(&container);
    let away = socket.with_extension("away");
    std::fs::rename(&socket, &away).unwrap();
    host.boxes.restart_worker(&container).unwrap();
    wait("the host lists it no more", || {
        declared(&host, "lead").is_none()
    });
    watch(3000);
    std::fs::rename(&away, &socket).unwrap();
    wait("the host lists it again", || {
        declared(&host, "lead").is_some()
    });
    watch(3000);
    assert!(is("running"), "{:?}", states(&host, &folder));
    let after = declared(&host, "lead").unwrap();
    assert_eq!(after["process_key"], before["process_key"]);
}
