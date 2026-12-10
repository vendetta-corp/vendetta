use super::*;

/// What this binary runs as a fixture agent's process; nothing in a test run.
#[test]
fn fixture_agent() {
    agent_main();
}

#[test]
fn a_fixture_agent_is_listed_takes_prompts_and_its_caller_is_no_owner() {
    let world = World::new();
    let project = world.project("alpha");
    let agent = world.spawn(&project, "conv-1");
    let listed = world.listed(&agent).expect("listed");
    let id = listed["id"].as_str().unwrap();
    let sent = world
        .call("send_message", json!({"id": id, "text": "hello"}))
        .unwrap();
    assert_eq!(sent["submitted"], true, "{sent}");
    assert_eq!(agent.received(), ["hello"]);
    let refused = world
        .call_as(
            &agent,
            "keep_agents",
            json!({"agents": [listed["conversation_key"]], "kept": true}),
        )
        .unwrap_err();
    assert!(
        format!("{refused:#}").contains("an agent may not"),
        "{refused:#}"
    );
}
