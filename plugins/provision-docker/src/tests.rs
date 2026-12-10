use super::*;
use vendetta_provision::{Terminal, Volume};

fn runtime(kind: Kind) -> Runtime {
    Runtime {
        kind,
        program: kind.program().into(),
        ssh: None,
    }
}

fn spec() -> Spec {
    Spec {
        name: "vendetta-groceries".into(),
        image: "img:1".into(),
        labels: vec![
            ("dev.vendetta.machine".into(), "groceries".into()),
            ("dev.vendetta.instance".into(), "abc".into()),
        ],
        memory: "1g".into(),
        cpus: None,
        pids: Some(64),
        volumes: vec![Volume {
            volume: "vendetta-groceries-claude".into(),
            path: "/home/agent/.claude".into(),
        }],
        binds: vec![
            Bind {
                source: "/s/clone".into(),
                path: "/s/clone".into(),
                read_only: false,
            },
            Bind {
                source: "/s/git".into(),
                path: "/run/vendetta-git".into(),
                read_only: true,
            },
        ],
        env: vec![("VENDETTA_SANDBOX".into(), "groceries".into())],
        workdir: "/s/clone".into(),
    }
}

#[test]
fn run_arguments_differ_only_in_the_user_namespace_and_restart() {
    let docker = runtime(Kind::Docker).run_arguments(&spec());
    assert_eq!(
        docker,
        [
            "run",
            "--detach",
            "--init",
            "--name=vendetta-groceries",
            "--hostname=vendetta-groceries",
            "--restart=unless-stopped",
            "--memory=1g",
            "--security-opt=no-new-privileges",
            "--label=dev.vendetta.machine=groceries",
            "--label=dev.vendetta.instance=abc",
            "--volume=vendetta-groceries-claude:/home/agent/.claude",
            "--volume=/s/clone:/s/clone",
            "--volume=/s/git:/run/vendetta-git:ro",
            "--workdir=/s/clone",
            "--env=VENDETTA_SANDBOX=groceries",
            "--pids-limit=64",
            "img:1",
        ]
    );
    let podman = runtime(Kind::Podman).run_arguments(&spec());
    let mut expected = docker.clone();
    expected.insert(
        expected.len() - 1,
        "--userns=keep-id:uid=1000,gid=1000".into(),
    );
    // Podman's restart unit starts only these at boot.
    let restart = expected
        .iter()
        .position(|argument| argument == "--restart=unless-stopped")
        .unwrap();
    expected[restart] = "--restart=always".into();
    assert_eq!(podman, expected);
    assert!(
        !docker
            .iter()
            .any(|argument| argument.starts_with("--publish")
                || argument.starts_with("-p")
                || argument.contains("docker.sock")
                || argument.starts_with("--network")
                || argument.starts_with("--net="))
    );
}

#[test]
fn throwaway_runs_have_no_network_unless_asked() {
    let binds = [Bind {
        source: "/s/.check".into(),
        path: "/run/vendetta-claude".into(),
        read_only: true,
    }];
    let check = runtime(Kind::Docker).run_once_arguments(
        "t:1",
        "/usr/local/bin/claude",
        &strings(&["-p", "ok"]),
        &binds,
        &[],
        false,
        None,
    );
    assert_eq!(
        check,
        [
            "run",
            "--rm",
            "--network=none",
            "--volume=/s/.check:/run/vendetta-claude:ro",
            "--entrypoint",
            "/usr/local/bin/claude",
            "t:1",
            "-p",
            "ok"
        ]
    );
    let version = runtime(Kind::Podman).run_once_arguments(
        "t:1",
        "/usr/local/bin/vendetta",
        &strings(&["--version"]),
        &[],
        &[],
        true,
        None,
    );
    assert_eq!(
        version,
        [
            "run",
            "--rm",
            "--userns=keep-id:uid=1000,gid=1000",
            "--entrypoint",
            "/usr/local/bin/vendetta",
            "t:1",
            "--version"
        ]
    );
}

#[test]
fn terminals_reach_ctrl_p_and_pipes_have_none() {
    let env = vec![("VENDETTA_ATTACH".to_owned(), "%4:99".to_owned())];
    let command = strings(&[
        "/usr/bin/tmux",
        "-L",
        "vendetta",
        "attach-session",
        "-t",
        "g",
    ]);
    let attach = runtime(Kind::Docker).exec_arguments("c", None, None, Some(&env), &command);
    assert_eq!(
        attach,
        [
            "exec",
            "--interactive",
            "--tty",
            "--detach-keys=ctrl-@,ctrl-@,ctrl-@,ctrl-@",
            "--env=VENDETTA_ATTACH=%4:99",
            "c",
            "/usr/bin/tmux",
            "-L",
            "vendetta",
            "attach-session",
            "-t",
            "g"
        ]
    );
    let podman = runtime(Kind::Podman).exec_arguments("c", None, None, Some(&[]), &command);
    assert!(podman.contains(&"--detach-keys=".to_owned()));
    let reporter = runtime(Kind::Podman).exec_arguments(
        "c",
        None,
        None,
        None,
        &strings(&["/usr/local/bin/vendetta", "sandbox-report"]),
    );
    assert_eq!(
        reporter,
        [
            "exec",
            "--interactive",
            "c",
            "/usr/local/bin/vendetta",
            "sandbox-report"
        ]
    );
    let answer = runtime(Kind::Docker)
        .call(
            Request::ExecCommand {
                name: "c".into(),
                user: None,
                workdir: Some("/w".into()),
                command: strings(&["/bin/bash"]),
                terminal: Some(Terminal {
                    env: vec![("LANG".into(), "C.UTF-8".into())],
                }),
            },
            Duration::from_secs(1),
        )
        .unwrap();
    assert_eq!(
        answer["argv"],
        json!([
            "docker",
            "exec",
            "--interactive",
            "--tty",
            "--detach-keys=ctrl-@,ctrl-@,ctrl-@,ctrl-@",
            "--env=LANG=C.UTF-8",
            "--workdir=/w",
            "c",
            "/bin/bash"
        ])
    );
}

#[test]
fn builds_carry_the_image_user_first() {
    let build = runtime(Kind::Podman).build_arguments(
        "t:1",
        Path::new("/ctx"),
        &[("CLAUDE_VERSION".into(), "2.1.318".into())],
    );
    assert_eq!(
        build,
        [
            "build",
            "--tag",
            "t:1",
            "--build-arg",
            "UID=1000",
            "--build-arg",
            "GID=1000",
            "--build-arg",
            "CLAUDE_VERSION=2.1.318",
            "--build-context",
            "binaries=/ctx",
            "--build-context",
            "guest-binaries=/ctx",
            "--build-context",
            "host-binaries=/ctx",
            "/ctx"
        ]
    );
}

#[test]
fn inspect_output_is_normalized() {
    let (name, parsed) = parse_inspect(
        "/m\trunning\tsha256:1\t{\"dev.vendetta.instance\":\"abc\",\"dev.vendetta.machine\":\"groceries\"}\n",
    )
    .unwrap();
    assert_eq!(name, "m");
    assert_eq!(parsed.status, Status::Running);
    assert_eq!(parsed.labels["dev.vendetta.machine"], "groceries");
    for (text, expected) in [
        ("exited", Status::Stopped),
        ("stopped", Status::Stopped),
        ("created", Status::Stopped),
        ("restarting", Status::Busy),
        ("paused", Status::Busy),
    ] {
        assert_eq!(status(text), expected);
    }
    let (_, unlabeled) = parse_inspect("m\texited\tsha256:1\tnull").unwrap();
    assert!(unlabeled.labels.is_empty());
    assert_eq!(parse_inspect("m\trunning\tx"), None);
}

#[test]
fn both_runtimes_describe_their_platform_in_gos_names() {
    assert_eq!(
        parse_description("linux\tx86_64\n"),
        Some(Description {
            os: "linux".into(),
            arch: "amd64".into(),
            ..Description::default()
        })
    );
    assert_eq!(
        parse_description("linux\tarm64").map(|d| d.arch),
        Some("arm64".into())
    );
    assert_eq!(parse_description("linux"), None);
}

#[test]
fn podmans_warnings_are_not_errors() {
    let said =
        "time=\"x\" level=warning msg=\"no systemd user session\"\nError: no such container \"c\"";
    assert!(
        said.to_ascii_lowercase()
            .lines()
            .filter(|line| !line.trim().is_empty() && !warning(line))
            .all(missing)
    );
}

#[test]
fn runtime_calls_past_their_deadline_are_killed() {
    let sleeper = Runtime {
        kind: Kind::Docker,
        program: "/bin/sleep".into(),
        ssh: None,
    };
    let started = std::time::Instant::now();
    assert!(
        sleeper
            .output(&strings(&["30"]), Duration::from_millis(100))
            .is_err()
    );
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
fn images_are_read_with_their_tags_and_layers() {
    let text = "sha256:aa\t[\"m:1\",\"m:2\"]\t[\"sha256:l1\",\"sha256:l2\"]\n\
        sha256:bb\tnull\t[\"sha256:l1\"]\n\n";
    assert_eq!(
        parse_images(text),
        [
            ImageEntry {
                id: "sha256:aa".into(),
                tags: vec!["m:1".into(), "m:2".into()],
                layers: vec!["sha256:l1".into(), "sha256:l2".into()],
            },
            ImageEntry {
                id: "sha256:bb".into(),
                tags: Vec::new(),
                layers: vec!["sha256:l1".into()],
            },
        ]
    );
}

#[test]
fn a_boxs_podman_runs_sandboxes_in_its_own_user_mapping() {
    let boxed = Runtime {
        kind: Kind::Podman,
        program: "podman".into(),
        ssh: Some(ssh::Ssh {
            destination: "box".into(),
            config: None,
            control: None,
        }),
    };
    let mut spec = spec();
    spec.binds.clear();
    let arguments = boxed.run_arguments(&spec);
    assert!(
        !arguments
            .iter()
            .any(|argument| argument.starts_with("--userns")),
        "{arguments:?}"
    );
    let local = runtime(Kind::Podman).run_arguments(&spec);
    assert!(local.contains(&"--userns=keep-id:uid=1000,gid=1000".to_owned()));
}

#[test]
fn a_throwaway_run_as_root_names_its_user() {
    let volumes = [Volume {
        volume: "v-claude".into(),
        path: "/home/agent/.claude".into(),
    }];
    let arguments = runtime(Kind::Docker).run_once_arguments(
        "t:1",
        "/bin/sh",
        &strings(&["-c", "true"]),
        &[],
        &volumes,
        false,
        Some("root"),
    );
    assert_eq!(
        arguments,
        [
            "run",
            "--rm",
            "--network=none",
            "--volume=v-claude:/home/agent/.claude",
            "--user=root",
            "--entrypoint",
            "/bin/sh",
            "t:1",
            "-c",
            "true"
        ]
    );
}

#[test]
fn stats_and_sizes_read_both_runtimes_output() {
    let docker = "vendetta-groceries\t38.21%\t1.2GiB / 4GiB\nvendetta-billing\t--\t-- / --\n";
    let stats = parse_stats(docker);
    assert_eq!(stats[0].0, "vendetta-groceries");
    assert!((stats[0].1.cpu.unwrap() - 0.3821).abs() < 1e-9);
    assert_eq!(stats[0].1.memory, Some(1_288_490_189));
    assert_eq!(stats[0].1.memory_limit, Some(4 * 1024 * 1024 * 1024));
    assert_eq!(stats[1].1.cpu, None);
    assert_eq!(stats[1].1.memory, None);
    let podman = "vendetta-groceries\t212.50%\t1.346GB / 33.3GB\n";
    let stats = parse_stats(podman);
    assert!((stats[0].1.cpu.unwrap() - 2.125).abs() < 1e-9);
    assert_eq!(stats[0].1.memory, Some(1_346_000_000));
    let sizes =
        parse_sizes("vendetta-groceries\t3.1GB (virtual 5.2GB)\nother\t0B (virtual 1GB)\nbad\t\n");
    assert_eq!(
        sizes,
        [
            ("vendetta-groceries".to_owned(), 3_100_000_000),
            ("other".to_owned(), 0)
        ]
    );
}
