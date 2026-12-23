//! A sandbox's link when its reporter or container misbehaves:
//!
//! - a frozen reporter never slows the host's listings, and its link is
//!   replaced;
//! - a paused sandbox refuses calls about its agents up front with
//!   `sandbox_unreachable`, and the caller's connection stays;
//! - a reporter that ends is restarted, and only the new one runs; one slow to
//!   start holds up no call;
//! - a message or a launch whose link is cut runs once, whether or not it
//!   had arrived and its caller is still there, and any other command ends
//!   with its link;
//! - one that no link brings back in time is uncertain, sooner for the chooser,
//!   and never holds up the project files' loop past its heartbeat.

use super::sandbox::{At, Host, PREFIX};
use super::wait;
use serde_json::{Value, json};

const NAME: &str = "demo";

fn state(host: &Host) -> Value {
    host.worker.call("list_sandboxes", json!({})).unwrap()["sandboxes"][0].clone()
}

#[test]
fn a_frozen_paused_or_ended_reporter_never_stalls_the_host_and_its_link_comes_back() {
    let host = Host::start_with(
        "host",
        &[NAME],
        "",
        &[
            ("VENDETTA_TEST_LINK_REFRESH_MS", "200"),
            ("VENDETTA_TEST_LINK_SILENCE_MS", "1000"),
        ],
    );
    host.create(NAME);
    let container = format!("{PREFIX}{NAME}");
    host.worker
        .call(
            "create_agent",
            json!({"project": NAME, "provider": "fixture", "cwd": host.repos[NAME]}),
        )
        .unwrap();
    let mut agent = Value::Null;
    wait("the sandbox agent idle", || {
        agent = host
            .agents(NAME)
            .into_iter()
            .find(|agent| agent["state"] == "idle")
            .unwrap_or(Value::Null);
        !agent.is_null()
    });

    // A frozen reporter never slows the host's listings; the link is replaced.
    host.boxes.freeze(&container, true);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let started = std::time::Instant::now();
        host.worker.call("list_agents", json!({})).unwrap();
        host.worker.call("list_history", json!({})).unwrap();
        assert!(
            started.elapsed() < std::time::Duration::from_secs(3),
            "a frozen sandbox slowed the host's listings"
        );
        let (running, frozen) = host.boxes.reporter_count(&container);
        if running > frozen && state(&host)["state"] == "running" {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the frozen link was never replaced"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    host.boxes.freeze(&container, false);

    // A paused sandbox refuses its agents' calls up front.
    host.boxes.pause(&container, true);
    wait("the sandbox to read paused", || {
        state(&host)["error"]
            .as_str()
            .is_some_and(|error| error.contains("paused"))
    });
    let owner = host.worker.owner();
    for (method, params, as_owner) in [
        (
            "focus_sandbox_agent",
            json!({"process_key": agent["process_key"]}),
            true,
        ),
        (
            "send_message",
            json!({"id": agent["id"], "text": "x"}),
            false,
        ),
    ] {
        let started = std::time::Instant::now();
        let refused = if as_owner {
            host.worker.as_agent(&owner, method, params)
        } else {
            host.worker.call(method, params)
        };
        let refused = format!("{:#}", refused.unwrap_err());
        assert!(
            refused.starts_with("sandbox_unreachable") && refused.contains("paused"),
            "{method}: {refused}"
        );
        assert!(
            started.elapsed() < std::time::Duration::from_secs(3),
            "{method} waited on a paused sandbox"
        );
    }
    assert!(!state(&host).is_null(), "the connection survives a refusal");
    host.boxes.pause(&container, false);
    wait("running after unpause", || {
        state(&host)["state"] == "running"
    });

    // A reporter that ends is restarted; only the new one runs.
    host.boxes.end_reporters(&container);
    let back = || {
        wait("the link back, with exactly one reporter", || {
            state(&host)["state"] == "running"
                && !host.agents(NAME).is_empty()
                && host.boxes.reporter_count(&container) == (1, 0)
        })
    };
    back();

    // One slow to start holds up nothing that asks for the link meanwhile.
    host.boxes.slow_reporters(&container, true);
    host.boxes.end_reporters(&container);
    wait("the link down", || state(&host)["state"] == "unreachable");
    let started = std::time::Instant::now();
    let message = json!({"id": agent["id"], "text": "x"});
    let refused = host.worker.call("send_message", message).unwrap_err();
    assert!(
        format!("{refused:#}").starts_with("sandbox_unreachable"),
        "{refused:#}"
    );
    assert!(
        started.elapsed() < std::time::Duration::from_secs(3),
        "a call waited for a reporter to start"
    );
    host.boxes.slow_reporters(&container, false);
    back();
}

#[test]
fn a_command_whose_link_is_cut_runs_once_and_answers_its_caller() {
    let host = Host::start_with(
        "host",
        &[NAME],
        "",
        &[
            ("VENDETTA_TEST_LINK_REFRESH_MS", "200"),
            ("VENDETTA_TEST_CHOOSER_LINKLESS_MS", "300"),
        ],
    );
    host.create(NAME);
    let container = format!("{PREFIX}{NAME}");
    let owner = host.worker.owner();
    // `method`, its link cut at each of `cuts` in turn before it is answered.
    let cut = |cuts: &[At], method: &'static str, params: Value| {
        for at in cuts {
            host.boxes.cut(&container, method, *at);
        }
        let answer = host.worker.as_agent(&owner, method, params);
        let answer = answer.unwrap_or_else(|error| panic!("{method} cut at {cuts:?}: {error:#}"));
        assert_eq!(host.boxes.cuts_left(&container), 0, "{method} at {cuts:?}");
        answer
    };

    // Two launches, each cut once: two agents.
    let mut idle = Vec::new();
    for at in [At::Request, At::Answer] {
        let made = cut(
            &[at],
            "create_agent",
            json!({"project": NAME, "provider": "fixture", "cwd": host.repos[NAME]}),
        );
        assert_eq!(made["sandbox"]["name"], NAME, "{made}");
        let count = idle.len() + 1;
        wait("the launched agent idle", || {
            idle = host.agents(NAME);
            idle.retain(|agent| agent["state"] == "idle" && agent["session_id"] != "");
            idle.len() == count
        });
        assert_eq!(host.agents(NAME).len(), count, "{:?}", host.agents(NAME));
    }

    // Prompts, each with none to three cuts, before or after it ran.
    let prompted = &idle[0]["conversation_key"];
    for round in 0..16_usize {
        let cuts: Vec<At> = (0..round % 4)
            .map(|cut| [At::Request, At::Answer][(round >> (2 + cut)) & 1])
            .collect();
        let sent = cut(
            &cuts,
            "send_message",
            json!({"id": prompted, "text": format!("prompt {round}.")}),
        );
        assert_ne!(sent["rejected"], true, "{sent}");
    }
    let log = host.home(NAME).join(format!(
        ".local/state/world/input-{}.log",
        idle[0]["sandbox"]["pid"]
    ));
    let mut typed = String::new();
    wait("the last prompt", || {
        typed = std::fs::read_to_string(&log).unwrap_or_default();
        typed.contains("prompt 15.")
    });
    for round in 0..16 {
        let prompt = format!("prompt {round}.");
        assert_eq!(typed.matches(&prompt).count(), 1, "{prompt} in {typed}");
    }

    // Its caller goes, as a chooser that is quit does, while a message waits
    // for a link: it is sent all the same.
    let caller = host.worker.owner();
    host.boxes.cut(&container, "send_message", At::Good);
    let params = json!({"id": prompted, "text": "caller gone."});
    host.worker.ask_as(&caller, "send_message", params);
    wait("the message cut", || host.boxes.cuts_left(&container) == 0);
    caller.kill();
    wait("its caller gone", || !caller.alive_as_started());
    host.boxes.relink(&container);
    wait("the message whose caller is gone", || {
        typed = std::fs::read_to_string(&log).unwrap_or_default();
        typed.contains("caller gone.")
    });

    // The chooser's open box holds its keys: its call gives up sooner.
    let chooser = host.worker.run(|| {
        let socket = vendetta_protocol_rt::socket_path().unwrap();
        vendetta_protocol_rt::Client::connect(&socket, "chooser").unwrap()
    });
    let listed = chooser.call("list_agents", json!({})).unwrap();
    let agents = listed["agents"].as_array().unwrap();
    let agent = agents.iter().find(|a| a["conversation_key"] == *prompted);
    let params = json!({"id": agent.unwrap()["id"], "text": "from the chooser."});
    host.boxes.cut(&container, "send_message", At::Good);
    let asked = std::time::Instant::now();
    let error = chooser.call("send_message", params).unwrap_err();
    assert!(vendetta_protocol_rt::uncertain(&error), "{error:#}");
    assert!(asked.elapsed() < std::time::Duration::from_secs(15));
    host.boxes.relink(&container);
    wait("the link back", || state(&host)["state"] == "running");

    // A close ends with its link, though it ran.
    let other = &idle[1]["conversation_key"];
    host.boxes.cut(&container, "close_agent", At::Answer);
    let closed = host
        .worker
        .as_agent(&owner, "close_agent", json!({"id": other}));
    // Its caller's own words, not an answer of the worker's.
    let error = closed.unwrap_err().to_string();
    assert!(error.starts_with("Control request close_agent "), "{error}");
    wait(
        "the other agent alone",
        || matches!(&host.agents(NAME)[..], [left] if left["conversation_key"] == *prompted),
    );
    typed = std::fs::read_to_string(&log).unwrap();
    assert_eq!(typed.matches("caller gone.").count(), 1, "{typed}");
    assert_eq!(typed.matches("from the chooser.").count(), 0, "{typed}");
}

const FILE: &str = r#"
[agents.helper]
name = "Helper"
provider = "fixture"
brief = "HELPER BRIEF"
"#;

#[test]
fn a_declared_agents_uncertain_start_and_stop_are_the_owners_to_settle() {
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
            // A loop quiet for this long ends this process, as a worker's does.
            ("VENDETTA_TEST_PROJECT_FILES_HUNG_MS", "16000"),
        ],
    );
    host.create(NAME);
    super::commit(&host.repos[NAME], "vendetta.toml", FILE);
    let container = format!("{PREFIX}{NAME}");
    let folder = host
        .inside(NAME)
        .run(|| vendetta_instance::var("VENDETTA_PROJECT_DIR").unwrap());
    let owner = host.worker.owner();
    let as_owner = |method: &str, params: Value| host.worker.as_agent(&owner, method, params);
    let file = || {
        let files = host.worker.call("project_files", json!({})).unwrap();
        files["files"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|file| file["folder"] == folder.as_str())
            .cloned()
            .unwrap_or(Value::Null)
    };
    let helper = || file()["agents"][0].clone();
    wait("the sandbox's project file", || !file()["hash"].is_null());

    // Its launch is lost with a host that does not come back: the loop that
    // asked goes on before it counts as hung, and leaves the start to the owner.
    host.boxes.cut(&container, "create_agent", At::Good);
    let trust = json!({"folder": folder, "trusted": true, "hash": file()["hash"]});
    as_owner("trust_project", trust).unwrap();
    wait("the launch cut", || host.boxes.cuts_left(&container) == 0);
    wait("the start uncertain", || {
        helper()["reason"]
            .as_str()
            .is_some_and(|reason| reason.starts_with("start_uncertain"))
    });
    host.boxes.relink(&container);
    wait("the link back", || state(&host)["state"] == "running");
    assert!(host.agents(NAME).is_empty(), "{:?}", host.agents(NAME));
    let started = json!({"folder": folder, "id": "helper"});
    as_owner("start_declared", started).unwrap();
    let mut running = Value::Null;
    wait("the helper running", || {
        running = host.agents(NAME).pop().unwrap_or(Value::Null);
        helper()["state"] == "running" && running["session_id"].is_string()
    });

    // The owner's stop is lost with its sandbox: whether or not it ran, the
    // agent is not started again against it.
    host.boxes.cut(&container, "close_agent", At::Good);
    let closing = as_owner("close_agent", json!({"id": running["conversation_key"]}));
    assert!(closing.is_err(), "its outcome is unknown");
    host.sandbox(vendetta_people::people::sandboxes::cli::Command::Stop {
        name: NAME.into(),
        person: None,
    })
    .unwrap();
    host.boxes.relink(&container);
    host.sandbox(vendetta_people::people::sandboxes::cli::Command::Start {
        name: NAME.into(),
        person: None,
    })
    .unwrap();
    host.wait_state(NAME, "running");
    // Restarts are fast here: one not paused would have started by now.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while std::time::Instant::now() < deadline {
        assert_eq!(helper()["state"], "paused", "{}", helper());
        assert!(host.agents(NAME).is_empty(), "{:?}", host.agents(NAME));
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}
