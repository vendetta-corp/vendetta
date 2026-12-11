//! The harness's tests: conformance, and what its records read as, over
//! `Served` in this process and again over a loopback socket.

mod sessions;
mod support;
mod titles;
mod usage;

use super::*;

#[test]
fn it_conforms() {
    use vendetta_harness::conformance::{Fixtures, run};
    run(
        &Omp,
        &Fixtures {
            agents: &[
                ("omp", b"omp\0fix the browser-relay\0"),
                ("omp", b"omp\0--model\0x\0"),
            ],
            not_agents: &[
                ("omp", b"omp\0browser-relay\0--port\09224\0"),
                ("omp", b"omp\0auth-broker\0serve\0"),
                ("node", b"node\0omp\0"),
            ],
            pane_titles: &[
                ("π ⠸ acme-art.shop", None, "", "", "acme-art.shop"),
                ("π acme-art.shop", None, "", "", "acme-art.shop"),
                (
                    "\u{e22c} ⠋ Fix π calculation",
                    None,
                    "",
                    "",
                    "Fix π calculation",
                ),
                ("Fix π calculation", None, "", "", "Fix π calculation"),
                (
                    "π > Fix a > b comparison",
                    None,
                    "",
                    "",
                    "Fix a > b comparison",
                ),
                (
                    "> Fix a > b comparison",
                    None,
                    "",
                    "",
                    "Fix a > b comparison",
                ),
                ("omp", Some("Named"), "omp", "/w/omp", "omp"),
            ],
            ..Default::default()
        },
    );
}

#[test]
fn terminal_less_agents_get_no_commands() {
    let reported = Reported {
        name: "deploy".into(),
        description: String::new(),
        source: "extension".into(),
    };
    assert_eq!(
        Omp.commands(Some(vec![reported]), false, "/"),
        (false, Vec::new())
    );
}

#[test]
fn a_rewrite_runs_print_mode_with_nothing_of_the_users() {
    let command = Omp
        .complete_command(&vendetta_harness::wire::CompleteRequest {
            prompt: "Rewrite this".into(),
            effort: Some("low".into()),
            model: Some("haiku".into()),
            program: Vec::new(),
        })
        .unwrap();
    assert_eq!(command.argv[..2], ["omp", "-p"]);
    let configured = Omp
        .complete_command(&vendetta_harness::wire::CompleteRequest {
            program: vec!["/opt/b/omp-b".into()],
            ..Default::default()
        })
        .unwrap();
    assert_eq!(configured.argv[..2], ["/opt/b/omp-b", "-p"]);
    for flag in [
        "--no-session",
        "--no-tools",
        "--no-extensions",
        "--no-skills",
        "--no-rules",
        "--thinking=low",
    ] {
        assert!(command.argv.contains(&flag.to_owned()), "{flag}");
    }
    assert!(
        command
            .argv
            .windows(2)
            .any(|pair| pair == ["--model", "haiku"])
    );
    assert_eq!(command.stdin.as_deref(), Some("Rewrite this"));
}

#[test]
fn the_extension_goes_where_omp_loads_it() {
    let home = Some("/home/a".into());
    assert_eq!(
        agent_dir(None, home.clone()).unwrap(),
        PathBuf::from("/home/a/.omp/agent")
    );
    assert_eq!(
        agent_dir(Some("".into()), home.clone()).unwrap(),
        PathBuf::from("/home/a/.omp/agent")
    );
    // A sandbox keeps omp's folder in its state volume.
    assert_eq!(
        agent_dir(Some("/home/agent/.local/state/omp/agent".into()), home).unwrap(),
        PathBuf::from("/home/agent/.local/state/omp/agent")
    );
    assert!(agent_dir(None, None).is_err());
}

#[test]
fn it_runs_in_sandboxes() {
    assert!(Omp.declaration().has(Capability::Sandboxes));
}

#[test]
fn settings_schema_is_current() {
    vendetta_protocol::plugin_settings::check_settings_schema::<Settings>(
        "harness-omp",
        env!("CARGO_MANIFEST_DIR"),
    );
}
