use super::*;
use serde_json::json;
use std::collections::HashMap;
use vendetta_provider::{conformance, hooks::ancestor, install::merge};

fn status(event: &str, value: &Value) -> (State, String, Activity) {
    let status = Gemini.hook_status(event, value).unwrap();
    (status.state, status.detail, status.activity)
}

#[test]
fn it_conforms() {
    conformance::run(
        &Gemini,
        &conformance::Fixtures {
            agents: &[
                ("gemini", b"gemini\0"),
                ("gemini", b"gemini\0browser-relay\0"),
                (
                    "node",
                    b"node\0/usr/lib/node_modules/@google/gemini-cli/dist/index.js\0",
                ),
                ("node", b"node\0/opt/gemini\0"),
            ],
            not_agents: &[
                ("node", b"node\0/srv/app/dist/index.js\0"),
                ("node", b"node\0/tmp/gemini-cli/index.js\0"),
                ("node", b"node\0-e\0require('gemini')\0"),
                ("bash", b"bash\0gemini\0"),
                ("python3", b"python3\0/opt/gemini\0"),
            ],
            hook_events: &[
                ("SessionStart", json!({}), Some(State::Idle)),
                ("BeforeAgent", json!({}), Some(State::Running)),
                ("AfterAgent", json!({}), Some(State::Input)),
                ("SessionEnd", json!({}), Some(State::Idle)),
                ("Future", json!({}), Some(State::Unknown)),
            ],
            pane_titles: &[("  A task  ", Some("Named"), "app", "/w/app", "A task")],
        },
    );
}

#[test]
fn its_hook_is_found_on_its_own_branch_of_the_process_tree() {
    let tree = HashMap::from([
        (10, (1, "codex".into())),
        (20, (10, "gemini".into())),
        (30, (20, "sh".into())),
        (40, (30, "vendetta-harness-gemini".into())),
        (50, (10, "gemini".into())),
    ]);
    let detect = Gemini.declaration().detect;
    assert_eq!(ancestor(40, &tree, &Gemini, &detect), Some(20));
    assert_eq!(ancestor(10, &tree, &Gemini, &detect), None);
}

#[test]
fn its_hooks_name_a_safe_session() {
    assert!(Gemini.hook_session_id("session-123"));
    assert!(!Gemini.hook_session_id(""));
    assert!(!Gemini.hook_session_id("../session"));
}

#[test]
fn permission_notifications_only_allow_explicit_questions() {
    for (details, expected) in [
        (json!({"type":"ask_user"}), State::Input),
        (json!({"type":"exec","prompt":"ask_user"}), State::Approval),
        (json!({"type":"future_permission"}), State::Approval),
        (json!({"type":null}), State::Approval),
        (json!(null), State::Approval),
    ] {
        let value = json!({"notification_type":"ToolPermission","details":details});
        assert_eq!(status("Notification", &value).0, expected);
    }
    for value in [
        json!({"notification_type":"future","details":{"type":"ask_user"}}),
        json!({"message":"ToolPermission","details":{"type":"ask_user"}}),
        json!({"notification_type":{"type":"ToolPermission"}}),
        json!(null),
    ] {
        assert_eq!(status("Notification", &value).0, State::Unknown);
    }
}

#[test]
fn its_lifecycle_records_no_prompt_or_tool_content() {
    let value = json!({
        "session_id":"gemini-session",
        "prompt":"private sentinel",
        "prompt_response":"private sentinel",
        "tool_name":"private sentinel",
        "tool_input":{"command":"private sentinel"},
        "tool_response":{"error":"private sentinel"},
        "transcript_path":"private sentinel",
        "message":"private sentinel",
        "notification_type":"ToolPermission",
        "details":{"type":"exec","command":"private sentinel"}
    });
    for (event, expected_state, expected_activity) in [
        ("SessionStart", State::Idle, Activity::Started),
        ("BeforeAgent", State::Running, Activity::Working),
        ("BeforeTool", State::Running, Activity::Working),
        ("AfterTool", State::Running, Activity::Working),
        ("Notification", State::Approval, Activity::Approval),
        ("AfterAgent", State::Input, Activity::Completed),
        ("SessionEnd", State::Idle, Activity::Stopped),
        ("", State::Unknown, Activity::Detected),
    ] {
        let (state, detail, activity) = status(event, &value);
        assert_eq!((state, activity), (expected_state, expected_activity));
        assert!(!detail.contains("private sentinel"));
    }
}

#[test]
fn install_preserves_user_hooks_and_security_settings() {
    let settings = Gemini.hook_settings().unwrap();
    let existing = json!({
        "matcher":"run_shell_command",
        "hooks":[{"type":"command","command":"check-permission","timeout":9000}]
    });
    let mut value = json!({
        "hooksConfig":{"enabled":false,"disabled":["vendetta","other"]},
        "security":{"folderTrust":{"enabled":true}},
        "hooks":{"Notification":[existing.clone()],"BeforeModel":[existing.clone()]}
    });
    let original = value.clone();
    let executable = "/tmp/it's here/vendetta-harness-gemini";
    assert!(merge(&mut value, executable, &settings).unwrap());
    assert_eq!(value["hooksConfig"], original["hooksConfig"]);
    assert_eq!(value["security"], original["security"]);
    assert_eq!(value["hooks"]["Notification"][0], existing);
    assert_eq!(
        value["hooks"]["BeforeModel"],
        original["hooks"]["BeforeModel"]
    );
    for event in EVENTS {
        let handler = &value["hooks"][*event].as_array().unwrap().last().unwrap()["hooks"][0];
        assert_eq!(handler["name"], "vendetta");
        assert_eq!(handler["timeout"], 3000);
        assert_eq!(
            handler["command"],
            "'/tmp/it'\"'\"'s here/vendetta-harness-gemini' hook >/dev/null 2>&1 || true"
        );
    }
    let installed = value.clone();
    assert!(!merge(&mut value, executable, &settings).unwrap());
    assert_eq!(value, installed);
}
