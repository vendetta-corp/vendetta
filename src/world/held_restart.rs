//! A worker restart while a new agent's first message or a new manager's
//! brief is held (once `tests/held_restart.py`): `held.json` records each hold
//! by key and kind only, and the next worker's start notes on each
//! conversation that it was not sent, then forgets them (`held.rs` tests that
//! with a worker of its own).

use super::*;

const PROMPT: &str = "HELD FIRST MESSAGE 7f3a";
const TASK: &str = "HELD BRIEF TASK 5e2b";

#[test]
fn held_first_messages_and_briefs_are_noted_after_a_restart() {
    // SAFETY: set before the world starts any thread of this test process.
    unsafe {
        std::env::set_var("VENDETTA_TEST_FIRST_PROMPT_MS", "300");
        std::env::set_var("VENDETTA_TEST_BRIEF_MS", "300");
    }
    let world = World::with_tmux();
    world.configure("[master.start]\n");
    let work = world.project("work");
    let member = world.start("work", "member", &work, "held-member");
    // Agents launched from here on stay starting: no status record.
    std::fs::write(world.dir.path().join("starting"), "").unwrap();
    let held = world.state().join("held.json");
    let holds = || -> Value {
        std::fs::read(&held).map_or(json!([]), |raw| serde_json::from_slice(&raw).unwrap())
    };

    let receipt = world
        .call(
            "create_agent",
            json!({"provider": "fixture", "cwd": work, "project": "work", "prompt": PROMPT}),
        )
        .unwrap();
    let key = receipt["conversation_key"].as_str().unwrap().to_owned();
    wait("the first message's hold", || holds() != json!([]));
    assert_eq!(holds(), json!([{"key": key, "kind": "prompt"}]));

    let lead = world
        .call(
            "create_agent",
            json!({"provider": "fixture", "cwd": work, "project": "work", "manager": true,
                   "members": [member.key()], "task": TASK}),
        )
        .unwrap();
    assert_eq!(lead["manager"], true, "{lead}");
    assert!(lead["briefed"] != true, "{lead}");
    let lead_key = lead["conversation_key"].as_str().unwrap().to_owned();
    wait("the brief's hold", || {
        holds().as_array().unwrap().len() == 2
    });
    assert_eq!(
        holds(),
        json!([{"key": key, "kind": "prompt"}, {"key": lead_key, "kind": "brief"}])
    );
    let raw = std::fs::read_to_string(&held).unwrap();
    assert!(!raw.contains(PROMPT) && !raw.contains(TASK), "{raw}");

    // The next worker's start, here in the first one's process.
    let before = holds();
    vendetta_agents::agents::held::left().note();
    let notes = serde_json::to_value(vendetta_agents::agents::annotations::notes()).unwrap();
    let noted = |conversation: &str| -> Vec<String> {
        notes["notes"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|note| note["conversation_key"] == conversation && note.get("plugin").is_none())
            .map(|note| note["text"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(
        noted(&key),
        [
            "Its first message was not sent: Vendetta restarted while it waited for the \
          agent to take input. Send it again."
        ]
    );
    assert_eq!(
        noted(&lead_key),
        [
            "Its brief was not sent: Vendetta restarted while it waited for the manager to \
          take input. Tell it what to do."
        ]
    );
    // It forgot what it noted: these are the first one's own, still held.
    assert_eq!(holds(), before);
}
