//! A plugin prompts an agent in its own name (once `tests/plugin_prompt.py`):
//! the prompt reaches the agent, recorded as the plugin's under the label it
//! gave or, without one, its name; a label of several lines is refused; and a
//! caller that is no supervised plugin cannot call it.

use super::*;
use crate::world::{World, wait};
use vendetta_protocol::Client;

#[test]
fn a_plugins_prompt_reaches_the_agent_under_its_label_or_name() {
    let world = World::new();
    let project = world.project("work");
    let agent = world.spawn(&project, "plugin-prompt");
    let supervision = Supervision::default();
    let server = Server::bind(
        world.dir.path().join("control/test.sock"),
        world.socket.clone(),
        supervision.clone(),
    )
    .unwrap();
    let pid = std::process::id();
    let start = vendetta_agents::agents::discovery::process_start(pid);
    let client = Client::connect(server.path(), "prompter").unwrap();
    let mut listed = None;
    wait("the agent is listed", || {
        listed = client.call("list_agents", json!({})).unwrap()["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["pid"] == agent.pid)
            .cloned();
        listed.is_some()
    });
    let listed = listed.unwrap();
    let (id, key) = (&listed["id"], &listed["conversation_key"]);

    // No supervised plugin: refused.
    let refused = client
        .call("plugin_prompt", json!({"id": id, "text": "x"}))
        .unwrap_err();
    assert!(
        refused.to_string().contains("supervised plugins"),
        "{refused}"
    );

    supervision.trust(
        "prompter",
        vendetta_plugins::Manifest::default(),
        pid,
        start,
    );
    let origins = || -> Vec<Value> {
        client
            .call("prompts", json!({"conversation_key": key}))
            .unwrap()["prompts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|prompt| prompt["origin"].clone())
            .collect()
    };
    client
        .call(
            "plugin_prompt",
            json!({"id": id, "text": "PLUGIN_PROMPT_ONE", "label": "Changes"}),
        )
        .unwrap();
    wait("the prompt reached the agent", || {
        agent.received().contains(&"PLUGIN_PROMPT_ONE".to_owned())
    });
    wait("the prompt is the label's", || {
        origins().contains(&json!({"kind": "plugin", "name": "Changes"}))
    });
    client
        .call(
            "plugin_prompt",
            json!({"id": id, "text": "PLUGIN_PROMPT_TWO"}),
        )
        .unwrap();
    wait("the second prompt reached the agent", || {
        agent.received().contains(&"PLUGIN_PROMPT_TWO".to_owned())
    });
    wait("the prompt is the plugin's", || {
        origins().contains(&json!({"kind": "plugin", "name": "prompter"}))
    });
    let refused = client
        .call(
            "plugin_prompt",
            json!({"id": id, "text": "x", "label": "two\nlines"}),
        )
        .unwrap_err();
    assert!(refused.to_string().contains("label"), "{refused}");
}
