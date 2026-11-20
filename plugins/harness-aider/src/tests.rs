use super::*;
use serde_json::json;
use std::{fs, os::unix::fs::PermissionsExt};
use vendetta_provider::conformance;

fn status(event: &str, value: &Value) -> (State, String, Activity) {
    let status = Aider.hook_status(event, value).unwrap();
    (status.state, status.detail, status.activity)
}

#[test]
fn it_conforms() {
    conformance::run(
        &Aider,
        &conformance::Fixtures {
            agents: &[
                ("aider", b"aider\0"),
                ("python3.13", b"python3\0-m\0aider\0"),
                ("python3", b"python3\0/home/me/.local/bin/aider\0"),
                ("python3", b"python3\0/home/me/.local/bin/vendetta-aider\0"),
                (
                    "python3",
                    b"python3\0-I\0-B\0/home/me/.local/bin/vendetta-aider\0",
                ),
            ],
            not_agents: &[
                ("python3", b"python3\0-c\0aider\0"),
                ("python3", b"python3\0-c\0vendetta-aider\0"),
                ("python3", b"python3\0/tmp/tool.py\0vendetta-aider\0"),
                ("python3", b"python3\0/tmp/vendetta-aider.py\0"),
                ("python3", b"python3\0-I\0-c\0vendetta-aider\0"),
                ("python3", b"python3\0-B\0-m\0vendetta-aider\0"),
                ("node", b"node\0/opt/aider\0"),
                ("bash", b"bash\0aider\0"),
            ],
            hook_events: &[
                ("SessionStart", json!({}), Some(State::Unknown)),
                ("UserPromptSubmit", json!({}), Some(State::Running)),
                ("PermissionRequest", json!({}), Some(State::Approval)),
                ("InputReady", json!({"completed": true}), Some(State::Input)),
                ("Future", json!({}), Some(State::Unknown)),
            ],
            pane_titles: &[("  A task  ", Some("Named"), "app", "/w/app", "A task")],
        },
    );
}

#[test]
fn only_the_opt_in_python_launcher_records_hooks() {
    let detect = Aider.declaration().detect;
    let records = |name: &str, command: &[u8]| {
        detect::identifies(&detect, name, command) && Aider.records_hooks(name, command)
    };
    assert!(records(
        "python3.13",
        b"python3.13\0/home/me/.local/bin/vendetta-aider\0--model\0example\0"
    ));
    assert!(records(
        "python3",
        b"python3\0-B\0-I\0/home/me/.local/bin/vendetta-aider\0"
    ));
    for (name, command) in [
        ("aider", b"aider\0".as_slice()),
        ("python3", b"python3\0-m\0aider\0".as_slice()),
        ("python3", b"python3\0/usr/bin/aider\0".as_slice()),
        ("python3", b"python3\0-c\0vendetta-aider\0".as_slice()),
        (
            "python3",
            b"python3\0/tmp/tool.py\0vendetta-aider\0".as_slice(),
        ),
        ("python3", b"python3\0-B\0-c\0vendetta-aider\0".as_slice()),
        ("python3", b"python3\0-I\0-m\0vendetta-aider\0".as_slice()),
        ("node", b"node\0/tmp/vendetta-aider\0".as_slice()),
    ] {
        assert!(
            !records(name, command),
            "{}",
            String::from_utf8_lossy(command)
        );
    }
}

#[test]
fn its_identity_is_the_process_never_a_resume_id() {
    assert!(Aider.hook_session_id(""));
    assert!(!Aider.hook_session_id("invented-session"));
}

#[test]
fn it_becomes_writable_only_at_an_explicit_normal_prompt() {
    let value = json!({"session_id":"","completed":false,"prompt":"private sentinel"});
    for (event, expected_state, expected_activity) in [
        ("SessionStart", State::Unknown, Activity::Detected),
        ("InputReady", State::Input, Activity::Started),
        ("UserPromptSubmit", State::Running, Activity::Working),
        ("BeforeModel", State::Running, Activity::Working),
        ("PermissionRequest", State::Approval, Activity::Approval),
        ("PermissionResolved", State::Running, Activity::Working),
        ("SessionEnd", State::Unknown, Activity::Stopped),
    ] {
        let (state, detail, activity) = status(event, &value);
        assert_eq!((state, activity), (expected_state, expected_activity));
        assert!(!detail.contains("private sentinel"));
    }
    let (state, _, activity) = status("InputReady", &json!({"completed":true}));
    assert_eq!((state, activity), (State::Input, Activity::Completed));
    for completed in [json!(null), json!("true")] {
        assert_eq!(
            status("InputReady", &json!({"completed":completed})).0,
            State::Unknown
        );
    }
}

#[test]
fn install_writes_the_executable_launcher_once() {
    let home = tempfile::tempdir().unwrap();
    let install = || {
        let executable = Path::new("/unused/vendetta-harness-aider");
        vendetta_provider::install::install("Aider", None, Some(launcher(home.path())), executable)
            .unwrap()
    };
    install();
    let path = home.path().join(".local/bin/vendetta-aider");
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        include_str!("../integrations/vendetta-aider")
    );
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o755
    );
    install();
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
}
