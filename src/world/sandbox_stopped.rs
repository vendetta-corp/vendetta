//! A stopped sandbox's conversations, from the host:
//!
//! - they read exited from the host's copy, and a send is refused with
//!   `sandbox_stopped`;
//! - `resume_agent` starts the sandbox and resumes one there;
//! - `vendetta agent send` to one resumes it inside, then sends once;
//! - `delete_history` takes the plan as `plan_history_deletion` gave it,
//!   and the entry is never listed again;
//! - launches a sandbox cannot take are refused with their reason.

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
                vendetta_agents::agents::agent_cli::command(command)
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
