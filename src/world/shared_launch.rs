//! Who takes the launch settings a coordinator shares (`[[shared]]`
//! `harnesses.ID.args` and `env`): the owner's joined worker launches with
//! them once the owner confirmed them there; its sandbox's agents and a person's worker never do, so neither's
//! approvals change with the owner's flags.

use super::coordinator::Coordinator;
use super::people::{person, registry};
use super::sandbox::Host;
use super::wait;
use serde_json::{Value, json};
use vendetta_agents::agents::harnesses::{Launch, LaunchPolicy};
use vendetta_base::settings::shared::Layers;

const NAME: &str = "demo";
const FLAG: &str = "--shared-flag";

/// What `worker` launches the fixture harness with, as its config loads now.
fn policy(worker: &super::worker::Worker) -> LaunchPolicy {
    worker.run(|| {
        vendetta_base::config::Config::load(Some(worker.config().to_owned()))
            .unwrap()
            .harnesses
            .policy("fixture")
            .unwrap()
    })
}

#[test]
fn shared_launch_settings_reach_the_owners_worker_but_no_sandbox_or_person() {
    let coordinator = Coordinator::start(
        "coordinator",
        &format!(
            "[[shared]]\nsettings.harnesses.fixture.args = [{FLAG:?}]\n\
             settings.harnesses.fixture.env.SHARED_SWITCH = '1'\n"
        ),
    );
    let host = Host::start_with(
        "host",
        &[NAME],
        "[people]\nmaster = false\n",
        &[
            ("VENDETTA_TEST_LINK_REFRESH_MS", "300"),
            ("VENDETTA_TEST_COORDINATOR_POLL_MS", "100"),
        ],
    );
    host.worker.join(&coordinator, "box").unwrap();
    let state = || host.worker.call("owner_agents", json!({})).unwrap();
    wait("the shared settings wait for the owner", || {
        state()["launch"].is_object()
    });
    let waiting = state();
    let changes = waiting["launch"]["changes"].to_string();
    assert!(
        changes.contains(FLAG) && changes.contains("SHARED_SWITCH=1"),
        "{changes}"
    );
    let before = policy(&host.worker);
    assert!(before.arguments.is_empty(), "{before:?}");
    assert!(before.environment.is_empty(), "{before:?}");
    // The list alone confirms the list alone; other settings than those that
    // wait, nothing.
    let owner = host.worker.owner();
    let confirm = |launch: Value| {
        host.worker.as_agent(
            &owner,
            "owner_agents_confirm",
            json!({"agents_may": [], "launch": launch}),
        )
    };
    assert!(confirm(Value::Null).unwrap()["launch"].is_object());
    assert!(confirm(json!("another")).is_err());
    assert!(policy(&host.worker).arguments.is_empty());
    let confirmed = confirm(waiting["launch"]["hash"].clone()).unwrap();
    assert!(confirmed["launch"].is_null(), "{confirmed}");
    assert_eq!(policy(&host.worker).arguments, [FLAG]);
    assert_eq!(policy(&host.worker).environment, ["SHARED_SWITCH=1"]);

    // An agent the host starts in its sandbox.
    host.create(NAME);
    host.worker
        .call(
            "create_agent",
            json!({"project": NAME, "provider": "fixture", "cwd": host.repos[NAME]}),
        )
        .unwrap();
    wait("the sandbox agent idle", || {
        host.agents(NAME)
            .iter()
            .any(|agent| agent["state"] == "idle")
    });
    let inside = host.inside(NAME);
    // Its launcher notes each start's arguments, one a line.
    let noted: Vec<String> = std::fs::read_dir(inside.state().with_file_name("world"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            let name = path.file_name().unwrap().to_string_lossy();
            name.starts_with("args-")
        })
        .map(|path| std::fs::read_to_string(path).unwrap())
        .collect();
    assert!(!noted.is_empty());
    for arguments in &noted {
        assert!(
            !arguments.lines().any(|line| line == FLAG),
            "the sandbox agent took the owner's flag: {arguments}"
        );
    }
    let taken = policy(&inside);
    assert!(!taken.arguments.contains(&FLAG.to_owned()), "{taken:?}");
    assert!(taken.environment.is_empty(), "{taken:?}");

    // A person's worker on the same computer, even with the layer's file
    // beside its config: it has joined no coordinator.
    registry(&host.worker.state(), &[("ana", "Ana")]);
    let ana = person(&host.worker, "ana", |_, _| String::new());
    let shared =
        std::fs::read_to_string(vendetta_protocol::config::shared_path(host.worker.config()))
            .unwrap();
    assert!(shared.contains(FLAG), "{shared}");
    std::fs::write(vendetta_protocol::config::shared_path(ana.config()), shared).unwrap();
    assert!(Layers::read(ana.config()).unwrap().shared.is_none());
    let theirs = policy(&ana);
    assert!(theirs.arguments.is_empty(), "{theirs:?}");
    assert!(theirs.environment.is_empty(), "{theirs:?}");
    // Nor do they start one outside a sandbox.
    let started: anyhow::Result<Value> = ana.call(
        "create_agent",
        json!({"provider": "fixture", "cwd": host.repos[NAME]}),
    );
    assert!(started.is_err(), "{started:?}");
}
