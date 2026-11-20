//! The harness's tests: conformance, and what its records read as, over
//! `Served` in this process and again over a loopback socket.

mod sessions;
mod support;
mod titles;
mod transcripts;
mod usage;

use super::*;

#[test]
fn it_conforms() {
    use vendetta_harness::conformance::{Fixtures, run};
    run(
        &Codex,
        &Fixtures {
            agents: &[("codex", b"codex\0"), ("codex", b"codex\0resume\0--last\0")],
            not_agents: &[("node", b"node\0codex\0"), ("bash", b"bash\0-c\0codex\0")],
            hook_events: &[
                (
                    "SessionStart",
                    serde_json::json!({}),
                    Some(vendetta_protocol::State::Idle),
                ),
                (
                    "UserPromptSubmit",
                    serde_json::json!({}),
                    Some(vendetta_protocol::State::Running),
                ),
                ("Unheard", serde_json::json!({}), None),
            ],
            pane_titles: &[
                (
                    "⠋ Fix the build",
                    Some("Named"),
                    "app",
                    "/w/app",
                    "Fix the build",
                ),
                ("⠋ codex", Some("Named"), "app", "/w/app", "Named"),
                ("OMP", Some("Named"), "app", "/w/app", "Named"),
                ("app", Some("Named"), "app", "/w/other", "Named"),
                ("other", Some("Named"), "app", "/w/other", "Named"),
                ("", Some("Named"), "app", "/w/app", "Named"),
                ("", None, "app", "/w/app", ""),
                ("codex", Some(""), "app", "/w/app", "codex"),
                (
                    "⠏ project",
                    Some("Fix authentication"),
                    "project",
                    "/work/project",
                    "Fix authentication",
                ),
                (
                    "Deploying staging",
                    Some("Fix authentication"),
                    "project",
                    "/work/project",
                    "Deploying staging",
                ),
                ("⠏ project", None, "project", "/work/project", "project"),
            ],
        },
    );
}

#[test]
fn arguments_sent_as_json_text_become_objects() {
    let text = Value::String("{\"cmd\":\"ls\"}".into());
    assert_eq!(Codex.call_input(&text)["cmd"], "ls");
    let plain = Value::String("ls".into());
    assert_eq!(*Codex.call_input(&plain), plain);
}

#[test]
fn codex_user_messages_count_and_other_records_do_not() {
    let line = serde_json::json!({"type":"event_msg","payload":{"type":"user_message","message":"Fix it"}});
    assert_eq!(Codex.user_text(&line).as_deref(), Some("Fix it"));
    let item = serde_json::json!({"type":"response_item","payload":{"type":"message","role":"user","content":[]}});
    assert_eq!(Codex.user_text(&item), None);
}
