//! A link made before its agent has a session: it opens that agent's
//! conversation once it has one, over a worker restart and past its exit, and
//! never another conversation.

use super::worker::Worker;
use super::*;
use vendetta_protocol::reference::{conversation_hash, link};

/// The link of the agent `pid` while it has no session, as `list_agents` has it.
fn early_link(worker: &Worker, pid: u32) -> String {
    let mut early = None;
    wait("the agent listed without a session", || {
        early = listed(worker, pid).filter(|agent| agent["session_id"] == "");
        early.is_some()
    });
    let early = early.unwrap();
    assert_eq!(early["conversation_key"], early["process_key"], "{early}");
    link(
        &conversation_hash(early["conversation_key"].as_str().unwrap()),
        None,
    )
}

fn listed(worker: &Worker, pid: u32) -> Option<Value> {
    worker.call("list_agents", json!({})).unwrap()["agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|agent| agent["pid"] == pid)
        .cloned()
}

/// Whether the worker says `link` opens a conversation.
fn opens(worker: &Worker, link: &str) -> bool {
    worker.call("check_links", json!({ "text": link })).unwrap()["unresolved"]
        .as_array()
        .unwrap()
        .is_empty()
}

fn named(worker: &Worker, pid: u32, session: &str) {
    wait("the agent named its session", || {
        listed(worker, pid).is_some_and(|agent| agent["session_id"] == session)
    });
}

#[test]
fn a_link_made_before_the_session_opens_after_it_a_restart_and_the_exit() {
    let worker = Worker::start("late-session", "");
    let starting = worker.agents_dir().join("starting");
    private(&worker.agents_dir());
    std::fs::write(&starting, "").unwrap();
    let pid = worker.start_unnamed_agent(&worker.dir, "late");
    let early = early_link(&worker, pid);
    assert!(opens(&worker, &early), "before its session");

    std::fs::remove_file(&starting).unwrap();
    let agent = worker.agent_at(pid);
    named(&worker, pid, "late");
    assert!(opens(&worker, &early), "once it has its session");

    let worker = worker.restart(&[]).unwrap();
    named(&worker, pid, "late");
    assert!(opens(&worker, &early), "after a restart");

    agent.kill();
    wait("the agent gone", || listed(&worker, pid).is_none());
    assert!(opens(&worker, &early), "once it exited");
    let worker = worker.restart(&[]).unwrap();
    assert!(opens(&worker, &early), "exited, after a restart");
}

/// Rewrites the status record of the fixture agent `pid`: it goes on in
/// conversation `session`, as after `/clear`.
fn goes_on_in(worker: &Worker, pid: u32, session: &str) {
    let hooks = worker.run(vendetta_agents::agents::hooks::directory);
    let path = hooks.join(format!("{pid}.json"));
    let mut record: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    record["session_id"] = json!(session);
    record["updated_ms"] = json!(chrono::Utc::now().timestamp_millis());
    std::fs::write(path.with_extension("tmp"), record.to_string()).unwrap();
    std::fs::rename(path.with_extension("tmp"), &path).unwrap();
}

#[test]
fn a_link_made_before_the_session_never_opens_the_conversation_after_a_clear() {
    use vendetta_protocol::reference::{names_entry, parse};
    let worker = Worker::start("late-cleared", "");
    let starting = worker.agents_dir().join("starting");
    private(&worker.agents_dir());
    std::fs::write(&starting, "").unwrap();
    let pid = worker.start_unnamed_agent(&worker.dir, "first");
    let early = early_link(&worker, pid);
    std::fs::remove_file(&starting).unwrap();
    let _agent = worker.agent_at(pid);
    named(&worker, pid, "first");
    let hash = parse(&early).unwrap().hash;
    let names = |worker: &Worker| names_entry(&listed(worker, pid).unwrap(), None, &hash);
    assert!(names(&worker));

    goes_on_in(&worker, pid, "second");
    named(&worker, pid, "second");
    assert!(!names(&worker), "the conversation after the /clear");
    let worker = worker.restart(&[]).unwrap();
    named(&worker, pid, "second");
    assert!(!names(&worker), "after a restart");
}

/// The agent gets its first conversation and, after a `/clear`, its second
/// while no worker runs: its hooks leave a record of each, and a link made
/// before names neither once the worker is back.
#[test]
fn a_clear_while_the_worker_is_down_leaves_an_early_link_naming_nothing() {
    let worker = Worker::start("late-down", "");
    let starting = worker.agents_dir().join("starting");
    private(&worker.agents_dir());
    std::fs::write(&starting, "").unwrap();
    let pid = worker.start_unnamed_agent(&worker.dir, "first");
    let early = early_link(&worker, pid);
    assert!(opens(&worker, &early));

    let hooks = worker.run(vendetta_agents::agents::hooks::directory);
    worker.stop_now().unwrap();
    std::fs::remove_file(&starting).unwrap();
    let _agent = worker.agent_at(pid);
    // As a harness's hooks do: a file for each conversation.
    let first = hooks.join(format!("{pid}.json"));
    std::fs::copy(&first, hooks.join(format!("{pid}-first.json"))).unwrap();
    goes_on_in(&worker, pid, "second");

    let worker = worker.restart(&[]).unwrap();
    named(&worker, pid, "second");
    assert!(!opens(&worker, &early));
    let agent = listed(&worker, pid).unwrap();
    assert_eq!(agent["process_key_spent"], true, "{agent}");
}

/// The owner may have the key an agent was listed by before its session: a
/// team takes it for its conversation, and none that came after a `/clear`.
#[test]
fn a_team_takes_the_key_from_before_the_session_for_its_conversation() {
    let worker = Worker::start("late-team", "");
    let lead = worker.start_agent(&worker.dir, "lead");
    let starting = worker.agents_dir().join("starting");
    std::fs::write(&starting, "").unwrap();
    let pid = worker.start_unnamed_agent(&worker.dir, "first");
    early_link(&worker, pid);
    let key = |pid: u32, field: &str| listed(&worker, pid).unwrap()[field].clone();
    let early = key(pid, "process_key");
    std::fs::remove_file(&starting).unwrap();
    let _agent = worker.agent_at(pid);
    named(&worker, pid, "first");
    named(&worker, lead.pid, "lead");

    let (lead, first) = (
        key(lead.pid, "conversation_key"),
        key(pid, "conversation_key"),
    );
    assert_ne!(early, first);
    let team = json!({"manager": lead, "members": [early]});
    let joined = worker.call("assign_agents", team.clone()).unwrap();
    assert_eq!(joined["members"], json!([first]), "{joined}");
    let set = json!({"agent": early, "managers": []});
    let left = worker
        .as_agent(&worker.owner(), "set_managers", set)
        .unwrap();
    assert_eq!((&left["agent"], &left["removed"]), (&first, &json!([lead])));
    let twice = json!({"manager": lead, "members": [early, first]});
    let twice = worker.call("assign_agents", twice).unwrap_err();
    assert!(twice.to_string().contains("named twice"), "{twice:#}");

    goes_on_in(&worker, pid, "second");
    named(&worker, pid, "second");
    // The first is in no listing now; the second is never taken for it.
    let gone = worker.call("assign_agents", team).unwrap_err();
    assert!(gone.to_string().contains("Unknown agent"), "{gone:#}");
}

/// `vendetta agent wait KEY` on `worker`, for up to a second.
fn waits(worker: &Worker, key: &Value) -> anyhow::Result<()> {
    let key = key.as_str().unwrap();
    let words = ["vendetta", "agent", "wait", key, "--timeout", "1"];
    let cli = <crate::Cli as clap::Parser>::try_parse_from(words).unwrap();
    let Some(crate::Action::Agent { command }) = cli.command else {
        unreachable!()
    };
    worker.run(|| vendetta_agents::agents::agent_cli::command(*command))
}

/// The chat runs again before the command looks: its old process is in no
/// listing. After a `/clear` that names the first chat, never the one that runs.
#[test]
fn a_wait_by_the_process_a_chat_had_finds_the_chat_started_again() {
    let worker = Worker::start("waits-again", "");
    let start = |session: &str| {
        let agent = worker.start_agent(&worker.dir, session);
        named(&worker, agent.pid, session);
        agent
    };
    let key = |pid: u32| listed(&worker, pid).unwrap()["process_key"].clone();
    let first = start("first");
    let old = key(first.pid);
    let pid = first.pid;
    first.kill();
    wait("the agent gone", || listed(&worker, pid).is_none());
    let again = start("first");
    assert_ne!(old, key(again.pid));
    waits(&worker, &old).unwrap();

    let left = key(again.pid);
    let pid = again.pid;
    goes_on_in(&worker, pid, "second");
    named(&worker, pid, "second");
    again.kill();
    wait("the agent gone", || listed(&worker, pid).is_none());
    let _second = start("second");
    // Of the first, which exited, or of none once its last records are in.
    let refused = waits(&worker, &left).unwrap_err().to_string();
    let says = ["No live agent", "That agent has exited"];
    assert!(says.iter().any(|says| refused.contains(says)), "{refused}");
}
