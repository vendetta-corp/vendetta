//! A live agent's status from the rollout it holds open: written when first
//! watched, followed as the rollout grows, and caught up from its tail by a
//! harness that starts watching it later, as after a worker restart.

use super::support::*;
use serde_json::{Value, json};
use std::{
    io::Write,
    path::Path,
    time::{Duration, Instant},
};
use vendetta_harness::{Harness, served::Served, wire::Watched};

const SESSION: &str = "0193f3c2-7a1e-7c4b-9f00-5e1c2d3a4b5c";

fn event(kind: &str) -> String {
    format!("{}\n", json!({"type":"event_msg","payload":{"type":kind}}))
}

fn append(path: &Path, records: &[String]) {
    let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
    for record in records {
        file.write_all(record.as_bytes()).unwrap();
    }
}

/// The state this process's status record holds now.
fn recorded() -> Option<String> {
    let path =
        vendetta_protocol::state_directory().join(format!("{}-{SESSION}.json", std::process::id()));
    let record: Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    record["state"].as_str().map(str::to_owned)
}

fn wait_for_state(state: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while recorded().as_deref() != Some(state) {
        assert!(
            Instant::now() < deadline,
            "the record did not read {state}: {:?}",
            recorded()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

both! {
    fn a_watched_rollout_writes_its_status_and_a_later_watch_catches_up_from_its_tail() {
    let dir = tempdir();
    let path = dir.path().join(format!("rollout-2026-11-20T10-00-00-{SESSION}.jsonl"));
    std::fs::write(&path, codex_header(SESSION, dir.path())).unwrap();
    append(&path, &[event("task_started")]);
    // This test process is the agent holding its rollout open.
    let _held = std::fs::File::open(&path).unwrap();
    let pid = std::process::id();
    let agent = Watched {
        pid,
        start: vendetta_protocol::process::process_start(pid),
        path: path.clone(),
    };

    harness().watch(std::slice::from_ref(&agent)).unwrap();
    assert_eq!(recorded().as_deref(), Some("running"), "written before watch returns");
    append(&path, &[event("task_complete")]);
    wait_for_state("input");

    // The worker is down while the agent works on and is interrupted.
    harness().watch(&[]).unwrap();
    append(&path, &[event("task_started"), event("turn_aborted")]);
    assert_eq!(recorded().as_deref(), Some("input"), "a record was written while down");
    let restarted = Served::new(&crate::Codex);
    restarted.watch(std::slice::from_ref(&agent)).unwrap();
    assert_eq!(recorded().as_deref(), Some("idle"), "caught up from the tail at once");
    restarted.watch(&[]).unwrap();
}
}
