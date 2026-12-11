use super::*;
use std::fs;

#[test]
fn it_conforms() {
    use vendetta_harness::conformance::{Fixtures, run};
    run(
        &OpenCode,
        &Fixtures {
            agents: &[
                ("opencode", b"opencode\0"),
                ("opencode", b"opencode\0--session\0ses_1\0"),
            ],
            not_agents: &[
                ("node", b"node\0opencode\0"),
                ("bash", b"bash\0-c\0opencode\0"),
            ],
            pane_titles: &[(
                "  OpenCode session  ",
                Some("Named"),
                "app",
                "/w/app",
                "OpenCode session",
            )],
            ..Default::default()
        },
    );
}

#[test]
fn its_status_comes_from_its_plugin() {
    assert_eq!(OpenCode.declaration().status_source, "plugin");
}

#[test]
fn resumes_by_session() {
    let target = ResumeTarget {
        session_id: "ses_1",
        session_file: "",
        cwd: "/",
    };
    assert_eq!(
        OpenCode.resume_arguments(&target).unwrap(),
        ["--session", "ses_1"]
    );
}

#[test]
fn install_writes_the_plugin_beside_the_helper_it_loads() {
    let dir = tempfile::tempdir().unwrap();
    let plugins = dir.path().join("plugins");
    let install = || {
        vendetta_harness::install::install(
            "OpenCode",
            None,
            Some(extension_in(&plugins)),
            Path::new("/unused/vendetta-harness-opencode"),
        )
        .unwrap()
    };
    install();
    assert_eq!(
        fs::read_to_string(plugins.join("vendetta.ts")).unwrap(),
        include_str!("../integrations/opencode.ts")
    );
    assert_eq!(
        fs::read_to_string(plugins.join(".vendetta/interactive.ts")).unwrap(),
        include_str!("../../../crates/harness/integrations/interactive.ts")
    );
    install();
    assert_eq!(fs::read_dir(&plugins).unwrap().count(), 2);
}

#[test]
fn a_sandbox_launch_allows_everything_and_a_model_is_its_flag() {
    use vendetta_harness::{
        Harness,
        wire::{Choice, LaunchRequest},
    };
    let served = vendetta_harness::served::Served::new(&OpenCode);
    let unattended = served
        .launch(&LaunchRequest {
            unattended: true,
            ..LaunchRequest::default()
        })
        .unwrap();
    assert!(unattended.arguments.is_empty());
    assert_eq!(unattended.environment, ["OPENCODE_PERMISSION=\"allow\""]);
    let chosen = served
        .launch(&LaunchRequest {
            choice: Choice {
                model: Some("anthropic/claude".into()),
                effort: None,
            },
            ..LaunchRequest::default()
        })
        .unwrap();
    assert_eq!(chosen.arguments, ["--model=anthropic/claude"]);
    assert!(chosen.environment.is_empty());
}

#[test]
fn settings_schema_is_current() {
    vendetta_protocol::plugin_settings::check_settings_schema::<Settings>(
        "harness-opencode",
        env!("CARGO_MANIFEST_DIR"),
    );
}
