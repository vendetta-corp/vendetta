//! `create_agent` whose caller ends while the new agent still starts, as a
//! `vendetta agent create` interrupted does (#803): the agent gets its first
//! message once all the same, from who asked for it, or its chat says it was
//! not sent; and it is recorded as held from the launch on.

use super::*;

const PROMPT: &str = "INTERRUPTED FIRST MESSAGE 4c1d";
const CREATE: &str = "create_agent";

/// The processes started as fixture agents.
fn launched(world: &World) -> Vec<u32> {
    std::fs::read_dir(world.dir.path())
        .unwrap()
        .flatten()
        .filter_map(|entry| {
            entry
                .file_name()
                .to_str()?
                .strip_prefix("args-")?
                .parse()
                .ok()
        })
        .collect()
}

/// `caller` creates an agent in `work` over the worker's socket, from its own
/// process, and ends once that agent's process runs: its pid.
fn interrupted(world: &World, caller: &Agent, work: &Path, extra: Value) -> u32 {
    let mut params = json!({"provider": "fixture", "cwd": work, "project": "work"});
    params
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    let before = launched(world);
    let request = world.dir.path().join(format!("call-{}", caller.pid));
    let partial = request.with_extension("tmp");
    std::fs::write(
        &partial,
        json!({"method": CREATE, "params": params}).to_string(),
    )
    .unwrap();
    std::fs::rename(partial, request).unwrap();
    let mut pid = None;
    wait("the new agent's process", || {
        pid = launched(world)
            .into_iter()
            .find(|pid| !before.contains(pid));
        pid.is_some()
    });
    caller.kill();
    wait("the caller ends", || !caller.alive_as_started());
    pid.unwrap()
}

/// What `held.json` records.
fn held(world: &World) -> Value {
    std::fs::read(world.state().join("held.json"))
        .map_or(json!([]), |raw| serde_json::from_slice(&raw).unwrap())
}

/// The worker's own notes.
fn notes() -> Vec<String> {
    let notes = serde_json::to_value(vendetta_agents::agents::annotations::notes()).unwrap();
    notes["notes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|note| note.get("plugin").is_none())
        .map(|note| note["text"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn an_agent_gets_its_first_message_after_its_creator_ended() {
    let world = World::with_tmux();
    let client = world.events(&[]);
    let work = world.project("work");
    let caller = world.start("work", "caller", &work, "caller");
    // Agents launched from here on stay starting: no status record.
    let starting = world.dir.path().join("starting");
    std::fs::write(&starting, "").unwrap();
    let pid = interrupted(&world, &caller, &work, json!({"prompt": PROMPT}));
    std::fs::remove_file(starting).unwrap();
    let agent = world.agent_at(pid);
    wait("its first message", || !agent.received().is_empty());
    wait("nothing is held any more", || held(&world) == json!([]));
    let received = agent.received();
    assert_eq!(received.len(), 1, "sent once: {received:?}");
    assert_eq!(received[0].matches(PROMPT).count(), 1, "{received:?}");
    assert_eq!(notes(), [""; 0]);
    // As sent by the agent that asked for it.
    let prompts = client.call("prompts", json!({})).unwrap();
    let origin = &prompts["prompts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|prompt| prompt["conversation_key"] == agent.key())
        .unwrap_or_else(|| panic!("{prompts}"))["origin"];
    assert_eq!(origin["kind"], "agent", "{prompts}");
    assert_eq!(origin["conversation_key"], caller.key(), "{prompts}");
}

#[test]
fn a_chat_says_what_was_not_sent_after_the_creator_ended() {
    let world = World::with_tmux();
    let _server = world.events(&[]);
    let work = world.project("work");
    let callers = ["first", "second"].map(|name| world.start("work", name, &work, name));
    std::fs::write(world.dir.path().join("starting"), "").unwrap();
    let cases = [
        (
            json!({"prompt": PROMPT}),
            "prompt",
            "Its first message was not sent: The agent exited before it took input",
        ),
        (
            json!({"manager": true, "task": PROMPT}),
            "brief",
            "Its brief was not sent: The manager exited before it took input",
        ),
    ];
    for (caller, (extra, kind, note)) in callers.iter().zip(cases) {
        let pid = interrupted(&world, caller, &work, extra);
        // Recorded while the create would still wait, for a worker that ends now.
        wait("the hold", || held(&world)[0]["kind"] == kind);
        assert!(!held(&world).to_string().contains(PROMPT));
        // SAFETY: a signal to the exact process this test's worker started.
        unsafe { libc::kill(pid as i32, libc::SIGKILL) };
        wait(note, || notes().iter().any(|text| text == note));
        wait("the hold ends", || held(&world) == json!([]));
    }
    assert_eq!(notes().len(), 2, "{:?}", notes());
}
