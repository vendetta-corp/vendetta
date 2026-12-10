//! A scheduled run checked through the worker's control handles (`scheduling::dispatch`).

use serde_json::json;
use vendetta_scheduler::Schedule;

#[test]
fn wrong_saved_header_is_rejected_before_tmux_creation() {
    vendetta_layers_testing::serve();
    crate::control::methods::install_handles();
    let directory = vendetta_layers_testing::tempdir().unwrap();
    let saved = directory.path().join("saved.jsonl");
    std::fs::write(
        &saved,
        format!(
            "{}\n",
            json!({
                "type": "session", "id": "other-session", "cwd": directory.path(),
            })
        ),
    )
    .unwrap();
    let schedule: Schedule = serde_json::from_value(json!({
        "id": "test", "cron": "* * * * *", "enabled": true,
        "provider": "fixture", "session_id": "expected-session",
        "session_file": saved, "cwd": directory.path(),
        "tmux_session": "isolated-test", "prompt": "never delivered",
    }))
    .unwrap();
    let socket = directory.path().join("absent.sock");
    let host = vendetta_agents::terminals::terminal::at(&socket);
    let error = vendetta_projects::scheduling::dispatch::dispatch(&host, &schedule).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Transcript header does not match"),
        "{error:#}"
    );
    assert!(!socket.exists());
    std::fs::remove_file(saved).unwrap();
    let error = vendetta_projects::scheduling::dispatch::dispatch(&host, &schedule).unwrap_err();
    assert!(error.to_string().contains("Transcript file is unavailable"));
    assert!(!socket.exists());
}
