//! Every call the table says is an agent's (`vendetta_protocol::reach`), made
//! about an agent of a sandbox that does not run: each is the sandbox's to
//! answer, so its refusal is about the sandbox, never of an agent the host
//! does not know. What only the owner asks is refused to an agent first.

use super::worker::{Worker, folders};
use serde_json::{Value, json};
use vendetta_protocol::reach::{Asker, of_agents};

/// These take a handle alone, and a sandbox that does not run lists none: only
/// who may ask is checked.
const FILES: &[&str] = &[
    "read_agent_file",
    "read_agent_file_image",
    "read_agent_page",
    "send_image",
    "stage_agent_file",
];

/// Whether the refusal is of a sandbox that does not run. `sandbox_unsupported`
/// is a call no sandbox takes, which none of these is.
fn unreached(said: &str) -> bool {
    said.contains("sandbox_unavailable") || said.contains("sandbox_unreachable")
}

#[test]
fn every_call_about_a_sandboxes_agent_is_its_sandboxes() {
    let (temp, instance) = folders("host");
    let dir = temp.path().to_path_buf();
    instance.run(|| {
        let state = vendetta_protocol_rt::state_directory();
        std::fs::create_dir_all(&state).unwrap();
        super::private(&state);
        vendetta_people::people::sandboxes::projects::update(&state, |projects| {
            *projects = serde_json::from_value(json!({
                "demo": {"repo": dir.join("demo"), "origin": "existing", "created_ms": 0}
            }))?;
            Ok(())
        })
        .unwrap();
    });
    let worker = Worker::start_in(instance, &dir, Some(temp), "", None).unwrap();
    let (owner, caller) = (worker.owner(), worker.start_agent(&dir, "caller"));
    let key = vendetta_protocol::sandbox_key(
        "demo",
        &vendetta_protocol::conversation_key("inside", "claude", 7, "11", "session"),
    )
    .unwrap();

    for (method, _, asker) in of_agents().filter(|(method, ..)| FILES.contains(method)) {
        if asker == Asker::Owner {
            let refused = worker
                .as_agent(&caller, method, json!({"id": "any"}))
                .expect_err(method)
                .to_string();
            assert!(refused.contains("owner_only"), "{method}: {refused}");
        }
    }
    for (method, names, asker) in of_agents().filter(|(method, ..)| !FILES.contains(method)) {
        let mut args = json!({});
        for name in names {
            args[*name] = match *name {
                "agents" => json!([key]),
                _ => json!(key),
            };
        }
        // Named by its conversation, where a handle or that names it.
        if args.as_object_mut().unwrap().remove("id").is_some() {
            args["conversation_key"] = json!(key);
        }
        let refused = |agent, args: Value| {
            worker
                .as_agent(agent, method, args)
                .expect_err(method)
                .to_string()
        };
        if asker == Asker::Owner {
            let said = refused(&caller, args.clone());
            assert!(said.contains("owner_only"), "{method}: {said}");
        }
        let said = refused(&owner, args);
        assert!(unreached(&said), "{method}: {said}");
    }

    // A list of the host's own agents and a sandbox's: each side does its part.
    let own = vendetta_protocol::process_key(
        vendetta_ui_common::process::boot_id(),
        vendetta_layers_testing::fixture::ID,
        caller.pid,
        &caller.start,
    );
    let said = worker
        .as_agent(
            &owner,
            "keep_agents",
            json!({"agents": [own, key], "kept": true}),
        )
        .unwrap_err()
        .to_string();
    assert!(said.contains("Refused on demo: "), "{said}");
    assert!(unreached(&said), "{said}");
    assert!(said.ends_with(". Changed on this host"), "{said}");
}

/// What a sandbox's agent is told, by either of its keys: the host's workflows
/// with the role the agent took inside, as the agent itself reads it.
#[test]
fn a_sandbox_agents_instructions_are_read_on_its_host_by_key() {
    use super::sandbox::Host;
    let rules = tempfile::tempdir().unwrap();
    for (name, text) in [
        (
            "vendetta-workflow.toml",
            "vendetta_workflow = 1\nname = \"rules\"\nversion = \"1.0.0\"\n\n\
             [instructions]\nagent = \"agent.md\"\n\n\
             [roles.reviewer]\nbase = \"agent\"\ninstructions = \"reviewer.md\"\n",
        ),
        ("agent.md", "AGENT RULES\n"),
        ("reviewer.md", "REVIEWER RULES\n"),
    ] {
        std::fs::write(rules.path().join(name), text).unwrap();
    }
    let toml = format!("[workflows.rules]\npath = {:?}\n", rules.path());
    let host = Host::start("host", &["demo"], &toml);
    host.create("demo");
    let inside = host.inside("demo");
    let clone = inside.run(|| vendetta_instance::var("VENDETTA_PROJECT_DIR").unwrap());
    let agent = inside.start_agent(std::path::Path::new(&clone), "reviewer");
    let mut seen = Value::Null;
    super::wait("the host lists the sandbox's agent", || {
        let mut agents = host.agents("demo").into_iter();
        seen = agents
            .find(|agent| agent["session_id"] != "")
            .unwrap_or(Value::Null);
        !seen.is_null()
    });
    let conversation = seen["conversation_key"].as_str().unwrap();
    let (_, own) = vendetta_protocol::sandbox_identity(conversation).unwrap();
    inside
        .run(|| vendetta_projects::workflows::assigned::set(own, "reviewer"))
        .unwrap();

    let told = inside
        .as_agent(&agent, "agent_instructions", json!({}))
        .unwrap();
    let text = told["text"].as_str().unwrap();
    assert!(
        text.contains("AGENT RULES") && text.contains("REVIEWER RULES"),
        "{told}"
    );
    let owner = host.worker.owner();
    for key in [&seen["conversation_key"], &seen["process_key"]] {
        let read = host
            .worker
            .as_agent(&owner, "agent_instructions", json!({"key": key}))
            .unwrap();
        assert_eq!(read["key"], conversation, "{read}");
        for field in ["text", "digest", "role", "roles", "project"] {
            assert_eq!(read[field], told[field], "{field}: {read}");
        }
    }
    let other = host.worker.start_agent(&host.worker.dir, "other");
    let refused = host
        .worker
        .as_agent(&other, "agent_instructions", json!({"key": conversation}))
        .unwrap_err()
        .to_string();
    assert!(refused.contains("owner_only"), "{refused}");
}
