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

#[test]
fn the_worker_launches_fixture_agents_in_its_tmux_server() {
    let world = World::with_tmux();
    let project = world.project("beta");
    let created = world
        .call(
            "create_agent",
            json!({"provider": "fixture", "cwd": project, "project": "beta"}),
        )
        .unwrap();
    eprintln!("{created:#}");
    let pid = wait_for_pid(&world, &created);
    let agent = world.agent_at(pid);
    let listed = world.listed(&agent).unwrap();
    assert_eq!(listed["session_id"], format!("fixture-{pid}"));
    eprintln!("{listed:#}");
}

/// The pid of the agent a `create_agent` receipt names.
pub(super) fn wait_for_pid(world: &World, created: &Value) -> u32 {
    let mut pid = None;
    wait("the created agent runs", || {
        pid = world.call("list_agents", json!({})).unwrap()["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|agent| agent["pane"] == created["pane"] && agent["session_id"] != "")
            .and_then(|agent| agent["pid"].as_u64());
        pid.is_some()
    });
    pid.unwrap() as u32
}
