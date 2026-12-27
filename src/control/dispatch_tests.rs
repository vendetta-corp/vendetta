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

/// The scheduler runs on while the config changes: a run launches with the
/// harness settings of its own time.
#[test]
fn a_run_reads_the_harness_settings_anew() {
    vendetta_layers_testing::serve();
    crate::control::methods::install_handles();
    let directory = vendetta_layers_testing::tempdir().unwrap();
    let config = directory.path().join("config.toml");
    let schedule: Schedule = serde_json::from_value(json!({
        "id": "test", "cron": "* * * * *", "enabled": true,
        "provider": "fixture", "session_id": "expected-session",
        "session_file": directory.path().join("gone.jsonl"), "cwd": directory.path(),
        "tmux_session": "isolated-test", "prompt": "never delivered",
    }))
    .unwrap();
    let host = vendetta_agents::terminals::terminal::at(&directory.path().join("absent.sock"));
    vendetta_base::config::set_running(Some(config.clone()));
    // What the next run launches with, once one ran with `text` as the config.
    let after = |text: &str| {
        std::fs::write(&config, text).unwrap();
        vendetta_projects::scheduling::dispatch::dispatch(&host, &schedule).unwrap_err();
        let policy = vendetta_agents::agents::harnesses::policy("fixture").unwrap();
        (policy.arguments, policy.environment)
    };
    let given = after("[harnesses.fixture]\nargs = ['--given']\nenv = { A = '1' }\n");
    assert_eq!(given, (vec!["--given".into()], vec!["A=1".into()]));
    // One that doesn't read changes nothing.
    assert_eq!(after("[harnesses.fixture\n"), given);
    assert_eq!(after(""), (Vec::new(), Vec::new()));
    vendetta_base::config::set_running(None);
}
