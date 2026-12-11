//! The harness's tests: conformance, and what its records read as, over
//! `Served` in this process and again over a loopback socket.

mod calls;
mod sessions;
mod support;
mod transcripts;
mod usage;

use super::*;

#[test]
fn it_conforms() {
    use vendetta_harness::conformance::{Fixtures, run};
    run(
        &Claude,
        &Fixtures {
            agents: &[
                ("claude", b"claude\0"),
                (
                    "node",
                    b"node\0/usr/lib/node_modules/@anthropic-ai/claude-code/cli.js\0",
                ),
                ("node", b"node\0/home/me/.local/bin/claude\0--resume\0"),
                ("node", b"node\0/opt/claude\0"),
                // A prompt naming a service is no service of Claude's.
                ("claude", b"agent\0browser-relay\0"),
            ],
            not_agents: &[
                ("node", b"node\0/srv/app/cli.js\0"),
                ("python3", b"python3\0/home/me/.local/bin/claude\0"),
                ("bash", b"bash\0-c\0claude\0"),
                ("node", b"node\0/tmp/tool.js\0claude\0"),
                ("node", b"node\0/tmp/claude-code/cli.js\0"),
                ("python3", b"python3\0/opt/claude\0"),
            ],
            pane_titles: &[
                ("✳ Fix the login form", None, "", "", "Fix the login form"),
                ("✻ Fix the login form", None, "", "", "Fix the login form"),
                ("· Fix the login form", None, "", "", "Fix the login form"),
                ("✳ ✢ Twice", None, "", "", "Twice"),
                ("✳", None, "", "", "✳"),
                ("*nix tools", None, "", "", "*nix tools"),
                ("Fix ✳ glyphs", None, "", "", "Fix ✳ glyphs"),
                ("  Plain  ", Some("Named"), "app", "/w/app", "Plain"),
            ],
            ..Default::default()
        },
    );
}

#[test]
fn profiles_inherit_or_disable_skills_but_never_list_them() {
    let profile = |skills: Option<&[&str]>| vendetta_protocol::Profile {
        name: "p".into(),
        description: String::new(),
        provider: ProviderId::new("claude").unwrap(),
        skills: skills.map(owned),
        tools: Some(owned(PROFILE_TOOLS)),
        model: None,
    };
    assert!(Claude.check_profile(&profile(None)).is_ok());
    assert!(Claude.check_profile(&profile(Some(&[]))).is_ok());
    assert!(Claude.check_profile(&profile(Some(&["review"]))).is_err());
}

#[test]
fn a_launch_names_its_conversation() {
    assert_eq!(
        Claude.name_arguments("Gym refund"),
        ["--name", "Gym refund"]
    );
}

#[test]
fn a_fresh_account_gets_a_private_config_past_onboarding() {
    let directory = tempfile::tempdir().unwrap();
    let config = directory.path().join(".claude.json");
    trust(&config, Path::new("/a")).unwrap();
    let value: Value = serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
    assert_eq!(value["hasCompletedOnboarding"], true);
    assert_eq!(value["projects"]["/a"]["hasTrustDialogAccepted"], true);
    assert_eq!(
        fs::metadata(&config).unwrap().permissions().mode() & 0o777,
        0o600
    );
}

#[test]
fn trust_marks_only_the_root_and_keeps_everything_else() {
    let directory = tempfile::tempdir().unwrap();
    let config = directory.path().join(".claude.json");
    fs::write(&config, r#"{"other":1,"projects":{"/a":{"x":2}}}"#).unwrap();
    fs::set_permissions(&config, fs::Permissions::from_mode(0o600)).unwrap();
    trust(&config, Path::new("/a")).unwrap();
    trust(&config, Path::new("/b")).unwrap();
    let value: Value = serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
    assert_eq!(value["other"], 1);
    assert_eq!(value["projects"]["/a"]["x"], 2);
    assert_eq!(value["projects"]["/a"]["hasTrustDialogAccepted"], true);
    assert_eq!(value["projects"]["/b"]["hasTrustDialogAccepted"], true);
    assert_eq!(
        fs::metadata(&config).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(!config.with_extension("json.lock").exists());
    // Onboarding already answered stays as it was; trust alone is added.
    assert!(value.get("hasCompletedOnboarding").is_some());
    fs::write(&config, r#"{"hasCompletedOnboarding":false}"#).unwrap();
    trust(&config, Path::new("/a")).unwrap();
    let value: Value = serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
    assert_eq!(value["hasCompletedOnboarding"], false);
    // While Claude holds its lock, the dialog is left to Claude.
    fs::create_dir(config.with_extension("json.lock")).unwrap();
    assert!(trust(&config, Path::new("/c")).is_err());
}

#[test]
fn trust_is_keyed_on_the_real_path() {
    let directory = tempfile::tempdir().unwrap();
    let real = directory.path().join("var/home/agent");
    fs::create_dir_all(&real).unwrap();
    std::os::unix::fs::symlink("var/home", directory.path().join("home")).unwrap();
    let real = fs::canonicalize(&real).unwrap();
    assert_eq!(trust_root(&directory.path().join("home/agent")), real);
}

#[test]
fn settings_schema_is_current() {
    vendetta_protocol::plugin_settings::check_settings_schema::<Settings>(
        "harness-claude",
        env!("CARGO_MANIFEST_DIR"),
    );
}
