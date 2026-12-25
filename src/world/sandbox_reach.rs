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

/// The host composes what a sandbox's agents are told.
const HOST_ANSWERS: &str = "agent_instructions";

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
    let sandboxes = |method: &&str| !FILES.contains(method) && *method != HOST_ANSWERS;
    for (method, names, asker) in of_agents().filter(|(method, ..)| sandboxes(method)) {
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
