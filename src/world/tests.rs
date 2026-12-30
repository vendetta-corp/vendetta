//! Integration tests using the in-process worker and fixture agent world.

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
    /// What a wait that gave up last saw, shown as its test fails.
    struct Seen(Value);
    impl Drop for Seen {
        fn drop(&mut self) {
            if std::thread::panicking() {
                eprintln!("listed: {:#}", self.0);
            }
        }
    }
    let mut pid = None;
    let mut seen = Seen(Value::Null);
    wait("the created agent runs", || {
        seen.0 = world.call("list_agents", json!({})).unwrap();
        pid = seen.0["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|agent| agent["pane"] == created["pane"] && agent["session_id"] != "")
            .and_then(|agent| agent["pid"].as_u64());
        pid.is_some()
    });
    pid.unwrap() as u32
}

/// A fixture still starts once a build has replaced this binary's file, as
/// one in the same target folder does while tests run: a test run from a
/// copy whose file is then replaced launches its agent.
#[test]
fn a_fixture_starts_after_a_build_replaced_this_binary() {
    let dir = vendetta_layers_testing::tempdir().unwrap();
    // Named as cargo names it: a test executable.
    let own = std::env::current_exe().unwrap();
    let copy = dir.path().join(own.file_name().unwrap());
    let fresh = dir.path().join("new");
    std::fs::copy(&own, &copy).unwrap();
    std::fs::copy(&copy, &fresh).unwrap();
    let output = std::fs::File::create(dir.path().join("output")).unwrap();
    let mut child = std::process::Command::new(&copy)
        .args([
            "--exact",
            "world::tests::the_worker_launches_fixture_agents_in_its_tmux_server",
        ])
        .stdin(std::process::Stdio::null())
        .stdout(output.try_clone().unwrap())
        .stderr(output)
        .spawn()
        .unwrap();
    // The build's new file in its place: the running one's is gone.
    std::fs::rename(&fresh, &copy).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            break child.wait().unwrap();
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    assert!(
        status.success(),
        "{}",
        std::fs::read_to_string(dir.path().join("output")).unwrap_or_default()
    );
}

/// A running turn's jobs are counted, a server's too, without the turn reading as one that waits on
/// them; and read by the owner, by the ids its status names now.
#[test]
fn a_running_agents_background_jobs_are_counted_and_read() {
    let world = World::new();
    let agent = world.spawn(&world.project("work"), "jobs");
    world.status(
        &agent,
        json!({"state": "running", "background": [
            {"id": "one", "kind": "shell"},
            {"id": "two", "kind": "shell", "serving": true},
            {"id": "three", "kind": "subagent"}]}),
    );
    wait("the jobs are listed", || {
        world.listed(&agent).unwrap()["running_jobs"] == 2
    });
    let listed = world.listed(&agent).unwrap();
    assert_eq!(listed["state"], "running");
    assert!(listed.get("background").is_none_or(Value::is_null));
    let read = |job: &str| {
        world
            .call(
                "read_agent_jobs",
                json!({"conversation_key": agent.key(), "job": job}),
            )
            .unwrap()
    };
    let told = read("one");
    let kinds = told["jobs"].as_array().unwrap().iter();
    let kinds: Vec<_> = kinds.map(|job| (&job["id"], &job["kind"])).collect();
    assert_eq!(
        json!(kinds),
        json!([["one", "command"], ["two", "server"], ["three", "subagent"]])
    );
    // Its harness has no words for them, and says so.
    assert_eq!(told["untold"], true);
    // A job it doesn't have is no error: it ended.
    assert!(read("gone").get("open").is_none_or(Value::is_null));
    // Only a server left after its turn: nothing it waits on.
    world.status(
        &agent,
        json!({"state": "idle", "background": [{"id": "two", "kind": "shell", "serving": true}]}),
    );
    wait("the server alone is listed", || {
        world.listed(&agent).unwrap()["running_jobs"] == 1
    });
    let listed = world.listed(&agent).unwrap();
    assert_eq!(listed["state"], "idle", "{listed}");
    assert!(listed.get("background").is_none_or(Value::is_null));
}
