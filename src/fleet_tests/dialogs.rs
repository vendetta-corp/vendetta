//! Another worker's agent waiting for input, as this worker reads its
//! dialog and answers it through the coordinator: read by its handle, and
//! answered only by the owner, as its own agents' dialogs are.

use super::*;

#[test]
fn another_workers_agent_in_input_has_its_dialog_read_and_answered_only_by_the_owner() {
    let coordinator = Coordinator::start("");
    let (a, b) = (Worker::start("a", ""), Worker::start("b", ""));
    a.join(&coordinator, "a");
    let b_id = b.join(&coordinator, "b");

    let project = b.0.dir.join("b-project");
    std::fs::create_dir_all(project.join(".git")).unwrap();
    let agent = b.0.start_agent(&project, "fleet-dialog");
    b.0.status(&agent, json!({"state": "input"}));
    let seen = wait(
        || "A sees B's agent waiting for input".into(),
        || {
            a.call("list_agents", json!({}))["agents"]
                .as_array()
                .unwrap()
                .iter()
                .find(|listed| {
                    listed["worker"]["id"] == b_id.as_str()
                        && listed["worker"]["pid"] == agent.pid
                        && listed["state"] == "input"
                        && listed["session_id"] != ""
                })
                .cloned()
        },
    );
    // Each of these calls has a connection of its own, which finds the agent
    // by its conversation and knows it by its own handle.
    let id = &seen["conversation_key"];
    let as_listed_on_a = |answer: &Value| {
        let handle = answer["id"].as_str().unwrap_or_default();
        assert!(handle.starts_with("worker-"), "{answer}");
    };

    let read = a.owner("read_agent_dialog", json!({"id": id}));
    as_listed_on_a(&read);
    assert!(read["dialog"].is_null(), "{read}");

    let answer = json!({"id": id, "dialog_id": "none", "option": 0});
    let answered = a.owner("answer_agent_dialog", answer.clone());
    as_listed_on_a(&answered);
    assert_eq!(answered["answered"], false, "{answered}");

    // An agent of A's is refused here, before B runs it as its owner's.
    let caller = a.0.start_agent(&a.0.dir, "a-caller");
    let refused =
        a.0.as_agent(&caller, "answer_agent_dialog", answer)
            .unwrap_err();
    assert!(refused.to_string().contains("owner_only"), "{refused:#}");
}
