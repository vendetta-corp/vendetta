//! A stopped sandbox's conversations, from the host:
//!
//! - they read exited from the host's copy, and a send is refused with
//!   `sandbox_stopped`;
//! - `resume_agent` starts the sandbox and resumes one there;
//! - `vendetta agent send` to one resumes it inside, then sends once;
//! - `delete_history` takes the plan as `plan_history_deletion` gave it,
//!   and the entry is never listed again;
//! - `delete_agent` of one still running is in the host's journal of deletions too;
//! - launches a sandbox cannot take are refused with their reason;
//! - a create naming no harness is judged by those its image had when it
//!   last ran (#490), before it starts.

use super::sandbox::Host;
use super::wait;
use serde_json::{Value, json};
use vendetta_people::people::sandboxes::cli::Command;

const NAME: &str = "demo";

/// The sandbox's history entry of `conversation`, as the host lists it.
fn entry(host: &Host, conversation: &Value) -> Option<Value> {
    let history = host.worker.call("list_history", json!({})).unwrap();
    history["entries"]
        .as_array()?
        .iter()
        .find(|entry| !entry["sandbox"].is_null() && entry["conversation_key"] == *conversation)
        .cloned()
}

fn stop(host: &Host) {
    host.sandbox(Command::Stop {
        name: NAME.into(),
        person: None,
    })
    .unwrap();
    host.wait_state(NAME, "stopped");
}

#[test]
fn a_stopped_sandboxs_conversations_read_exited_and_resume_inside() {
    let host = Host::start_with(
        "host",
        &[NAME],
        "",
        &[("VENDETTA_TEST_LINK_REFRESH_MS", "200")],
    );
    host.create(NAME);
    let typed = |pid: &Value| {
        std::fs::read_to_string(
            host.home(NAME)
                .join(format!(".local/state/world/input-{pid}.log")),
        )
        .unwrap_or_default()
    };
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
            .find(|agent| agent["state"] == "idle" && agent["session_id"] != "")
            .unwrap_or(Value::Null);
        !agent.is_null()
    });
    let conversation = agent["conversation_key"].clone();

    stop(&host);
    assert!(host.agents(NAME).is_empty(), "{:?}", host.agents(NAME));
    let stats = host.worker.call("sandbox_stats", json!({})).unwrap();
    let stopped = &stats["sandboxes"][0];
    assert!(
        stopped["state"] == "stopped" && stopped.get("cpu").is_none(),
        "{stopped}"
    );
    let mut exited = Value::Null;
    wait("the stopped conversation in the history", || {
        exited = entry(&host, &conversation).unwrap_or(Value::Null);
        !exited.is_null()
    });
    assert!(
        exited["exited"] == true
            && exited["sandbox"]["state"] == "stopped"
            && exited["detail"] == "",
        "{exited}"
    );
    let refused = host
        .worker
        .call("send_message", json!({"id": agent["id"], "text": "x"}))
        .unwrap_err();
    assert!(
        format!("{refused:#}").starts_with("sandbox_stopped"),
        "{refused:#}"
    );

    // Resuming it starts the sandbox.
    let resumed = host
        .worker
        .call("resume_agent", json!({"id": exited["id"]}))
        .unwrap();
    assert!(
        resumed["sandbox"]["name"] == NAME && resumed["process_key"].is_string(),
        "{resumed}"
    );
    wait("the resumed agent idle", || {
        host.agents(NAME).iter().any(|listed| {
            listed["process_key"] == resumed["process_key"]
                && ["idle", "input"].contains(&listed["state"].as_str().unwrap_or(""))
        })
    });

    // `vendetta agent send` to it, stopped again, resumes it inside and sends once.
    stop(&host);
    wait("the conversation exited again", || {
        entry(&host, &conversation).is_some_and(|entry| entry["exited"] == true)
    });
    let key = conversation.as_str().unwrap().to_owned();
    let cli = <crate::Cli as clap::Parser>::try_parse_from([
        "vendetta",
        "agent",
        "send",
        &key,
        "cli resumed send",
    ])
    .unwrap();
    host.worker
        .run(|| match cli.command {
            Some(crate::Action::Agent { command }) => {
                vendetta_agents::agents::agent_cli::command(*command)
            }
            _ => unreachable!(),
        })
        .unwrap();
    let mut again = Value::Null;
    wait("the CLI prompt in the resumed conversation", || {
        again = host
            .agents(NAME)
            .into_iter()
            .find(|listed| listed["conversation_key"] == conversation)
            .unwrap_or(Value::Null);
        !again.is_null() && typed(&again["sandbox"]["pid"]).contains("cli resumed send")
    });
    assert_ne!(again["process_key"], resumed["process_key"]);
    assert_eq!(
        typed(&again["sandbox"]["pid"])
            .matches("cli resumed send")
            .count(),
        1
    );

    // Closed, its entry is deleted by the plan made for it, for good.
    host.worker
        .call("close_agent", json!({"id": again["id"]}))
        .unwrap();
    let mut closed = Value::Null;
    wait("the closed conversation", || {
        closed = entry(&host, &conversation)
            .filter(|entry| entry["exited"] == true)
            .unwrap_or(Value::Null);
        !closed.is_null()
    });
    let owner = host.worker.owner();
    let plan = host
        .worker
        .as_agent(
            &owner,
            "plan_history_deletion",
            json!({"id": closed["conversation_key"]}),
        )
        .unwrap();
    assert!(
        plan["plan"]["sandbox"] == NAME && plan["conversation_key"] == conversation,
        "{plan}"
    );
    host.worker
        .as_agent(&owner, "delete_history", json!({"plan": plan["plan"]}))
        .unwrap();
    // A running sandbox's history is its own: deleted there, it never comes
    // back in the link's rereads, three of them at least.
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(700);
    while std::time::Instant::now() < deadline {
        assert!(
            entry(&host, &conversation).is_none(),
            "the deleted entry is listed again"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }

    // `delete_agent`, as the apps and a manager delete one: the host's journal
    // says so, where its chats and plugins read it.
    host.worker
        .call(
            "create_agent",
            json!({"project": NAME, "provider": "fixture", "cwd": host.repos[NAME]}),
        )
        .unwrap();
    let mut next = Value::Null;
    wait("a second agent idle", || {
        next = host
            .agents(NAME)
            .into_iter()
            .find(|agent| agent["state"] == "idle" && agent["session_id"] != "")
            .unwrap_or(Value::Null);
        !next.is_null()
    });
    let deleted = host
        .worker
        .as_agent(
            &owner,
            "delete_agent",
            json!({"agent": next["conversation_key"]}),
        )
        .unwrap();
    assert_eq!(deleted["deleted"], true, "{deleted}");
    use vendetta_agents::agents::lifecycle;
    let journal = host
        .worker
        .run(|| lifecycle::list(&lifecycle::directory()))
        .unwrap();
    let request = journal
        .iter()
        .find(|request| next["conversation_key"] == request.conversation_key.as_str())
        .expect("a request for the sandbox agent");
    assert!(
        next["process_key"] == request.process_key.as_str()
            && request.state != lifecycle::State::Prepared,
        "{request:?}"
    );

    // Launches a sandbox cannot take.
    let refused = host
        .worker
        .call(
            "create_agent",
            json!({"project": NAME, "provider": "fixture", "placement": "terminal"}),
        )
        .unwrap_err();
    assert!(
        format!("{refused:#}").starts_with("sandbox_unsupported"),
        "{refused:#}"
    );
    let clone = host
        .inside(NAME)
        .run(|| vendetta_instance::var("VENDETTA_PROJECT_DIR").unwrap());
    let refused = host
        .worker
        .call(
            "create_agent",
            json!({"project": "elsewhere", "provider": "fixture", "cwd": clone}),
        )
        .unwrap_err();
    assert!(
        format!("{refused:#}").contains("sandbox_unsupported"),
        "{refused:#}"
    );
}

/// A stopped sandbox, whose harnesses are known once it runs, is judged
/// before it starts: a create, or its check, that no harness made for
/// sandboxes may take there is refused and the sandbox stays stopped; a
/// malformed `login` is refused, never ignored.
#[test]
fn a_stopped_sandbox_is_judged_before_it_starts() {
    let host = Host::start_with(
        "host",
        &[NAME],
        "[[placement]]\ndeny = \"*\"\non = { kind = \"sandbox\" }\nreason = \"no sandboxes\"\n",
        &[("VENDETTA_TEST_LINK_REFRESH_MS", "200")],
    );
    host.create(NAME);
    stop(&host);
    for check_only in [true, false] {
        let refused = host
            .worker
            .call(
                "create_agent",
                json!({"project": NAME, "cwd": host.repos[NAME], "check_only": check_only}),
            )
            .unwrap_err();
        let refused = format!("{refused:#}");
        assert!(
            refused.starts_with("harness_denied") && refused.ends_with("no sandboxes"),
            "{refused}"
        );
    }
    let refused = host
        .worker
        .call(
            "create_agent",
            json!({"project": NAME, "cwd": host.repos[NAME], "provider": "fixture",
                "login": {"provider": "nobody"}}),
        )
        .unwrap_err();
    assert!(format!("{refused:#}").starts_with("login"), "{refused:#}");
    let listed = host.worker.call("list_sandboxes", json!({})).unwrap();
    assert_eq!(listed["sandboxes"][0]["state"], "stopped", "{listed}");
}

/// #490: rules deny every harness the image has, and allow another one made
/// for sandboxes that it lacks.
#[test]
fn a_stopped_sandbox_is_judged_by_the_harnesses_it_last_ran_with() {
    let host = Host::start_with(
        "host",
        &[NAME],
        "[harnesses]\ndefault = \"fixture\"\n\
         [[placement]]\ndeny = \"fixture\"\non = { kind = \"sandbox\" }\nreason = \"not in here\"\n",
        &[("VENDETTA_TEST_LINK_REFRESH_MS", "200")],
    );
    let create = |host: &Host| {
        let refused = host
            .worker
            .call(
                "create_agent",
                json!({"project": NAME, "cwd": host.repos[NAME]}),
            )
            .unwrap_err();
        let refused = format!("{refused:#}");
        assert!(
            refused.starts_with("harness_denied") && refused.ends_with("not in here"),
            "{refused}"
        );
    };
    let kept = |host: &Host| -> Value {
        host.worker.run(|| {
            let path = vendetta_protocol_rt::state_directory()
                .join(format!("sandboxes/{NAME}/harnesses.json"));
            std::fs::read(path).map_or(Value::Null, |bytes| serde_json::from_slice(&bytes).unwrap())
        })
    };
    host.create(NAME);
    wait("the host keeps what its image has", || {
        kept(&host)["ids"] == json!(["fixture"])
    });

    // Refused before it starts: its container was never started again.
    stop(&host);
    let starts = host.boxes.starts();
    create(&host);
    assert_eq!(host.boxes.starts(), starts, "a refused create started it");

    // Made again on a new image while idle, nothing in its history changed:
    // what that one has is kept.
    host.sandbox(Command::Start {
        name: NAME.into(),
        person: None,
    })
    .unwrap();
    host.wait_state(NAME, "running");
    let image = host.rebuild_image();
    host.sandbox(Command::Recreate {
        name: NAME.into(),
        stop: true,
        person: None,
    })
    .unwrap();
    wait("the host keeps what its new image has", || {
        kept(&host) == json!({"image": image, "ids": ["fixture"]})
    });
    stop(&host);
    let starts = host.boxes.starts();
    create(&host);
    assert_eq!(host.boxes.starts(), starts, "a refused create started it");

    // Kept of another image, it says nothing of this one: started to see.
    host.worker.run(|| {
        let path = vendetta_protocol_rt::state_directory()
            .join(format!("sandboxes/{NAME}/harnesses.json"));
        let other = json!({"image": "sha256:0", "ids": ["fixture"]});
        std::fs::write(path, other.to_string()).unwrap();
    });
    create(&host);
    assert_eq!(host.boxes.starts(), starts + 1);
    assert_ne!(
        kept(&host)["image"],
        "sha256:0",
        "this image's are kept now"
    );
}
