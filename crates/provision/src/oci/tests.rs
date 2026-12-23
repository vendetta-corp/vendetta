//! Unit tests for the shared OCI runtime helper.

use super::*;
use crate::{Terminal, Volume};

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
        copied: Vec::new(),
        user: ImageUser {
            uid: 1000,
            gid: 1000,
        },
        arch: "amd64".into(),
    }
}

#[test]
fn run_arguments_differ_only_in_the_user_namespace_and_restart() {
    let docker = runtime(Kind::Docker).run_arguments(&spec(), true);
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
    let podman = runtime(Kind::Podman).run_arguments(&spec(), true);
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

/// Podman before 5 wedges a container its restart policy brings back with
/// keep-id: there a sandbox whose process died stays stopped instead.
#[test]
fn podman_before_5_starts_sandboxes_that_stay_stopped() {
    assert!(!podman_restarts("4.9.3\n"));
    assert!(!podman_restarts("3.4.4"));
    assert!(podman_restarts("5.0.0"));
    assert!(podman_restarts("6.2.1"));
    assert!(podman_restarts("unexpected"));
    for kind in [Kind::Docker, Kind::Podman] {
        let arguments = runtime(kind).run_arguments(&spec(), false);
        let restart: Vec<&String> = arguments
            .iter()
            .filter(|argument| argument.starts_with("--restart"))
            .collect();
        assert_eq!(restart, ["--restart=no"], "{kind:?}");
    }
}

#[test]
fn throwaway_runs_have_no_network_unless_asked() {
    let binds = [Bind {
        source: "/s/.check".into(),
        path: "/run/vendetta-claude".into(),
        read_only: true,
    }];
    let check = runtime(Kind::Docker).run_once_arguments(RunOnceArgs {
        image: "t:1",
        entrypoint: "/usr/local/bin/claude",
        args: &strings(&["-p", "ok"]),
        binds: &binds,
        volumes: &[],
        network: false,
        user: None,
    });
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
    let version = runtime(Kind::Podman).run_once_arguments(RunOnceArgs {
        image: "t:1",
        entrypoint: "/usr/local/bin/vendetta",
        args: &strings(&["--version"]),
        binds: &[],
        volumes: &[],
        network: true,
        user: None,
    });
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
                long_lived: false,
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
        "/m\tabc123\trunning\t4216\tsha256:1\t{\"dev.vendetta.instance\":\"abc\",\"dev.vendetta.machine\":\"groceries\"}\n",
    )
    .unwrap();
    assert_eq!(name, "m");
    assert_eq!((parsed.id.as_str(), parsed.pid), ("abc123", Some(4216)));
    let parsed = parsed.container;
    assert_eq!(parsed.status, Status::Running);
    assert!(!parsed.lost);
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
    let (_, unlabeled) = parse_inspect("m\tabc\texited\t0\tsha256:1\tnull").unwrap();
    assert!(unlabeled.container.labels.is_empty());
    assert!(parse_inspect("m\tabc\trunning\t1\tx").is_none());
    assert_eq!(
        parse_pids("abc\t42\ndef\t0\nbad\n"),
        [("abc".to_owned(), 42)]
    );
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

fn failed(code: i32, stderr: &str) -> Ran {
    Ran {
        code,
        stdout: String::new(),
        stderr: stderr.into(),
    }
}

#[test]
fn only_what_the_runtime_says_is_missing_reads_as_none() {
    let none = [
        "Error: No such container: a\nError: No such container: b\n",
        "Error response from daemon: get v: no such volume\n",
        "Error: no such volume v\n",
        "Error response from daemon: No such image: i:1\n",
        "Error: i:1: image not known\n",
    ];
    // What comes among them and is not the runtime's word on the name.
    for beside in [
        "",
        "time=\"x\" level=warning msg=\"no systemd user session\"\n",
        "ControlSocket /run/user/1000/vendetta/ssh/5f2 already exists, disabling multiplexing\r\n",
        "bash: warning: setlocale: LC_ALL: cannot change locale (en_GB.UTF-8): No such file or directory\n",
        "Warning: Permanently added 'lab' (ED25519) to the list of known hosts.\r\n",
    ] {
        for said in none {
            for said in [format!("{beside}{said}"), format!("{said}{beside}")] {
                assert!(all_missing(&failed(125, &said)), "{said}");
            }
        }
        for said in [
            "",
            "/bin/sh: podman: not found\n",
            "podman: command not found\n",
            "Error: stat /run/user/1000/containers: no such file or directory\n",
            "Cannot connect to the Docker daemon at unix:///var/run/docker.sock.\n",
            "error during connect: lookup lab: no such host\n",
            "Error: no such container a\nError: database is locked\n",
            "Error: no such container a\ntime=\"x\" level=error msg=\"database is locked\"\n",
            "Error: No such container: a\nCannot connect to the Docker daemon at unix:///x.\n",
        ] {
            for said in [format!("{beside}{said}"), format!("{said}{beside}")] {
                assert!(!all_missing(&failed(125, &said)), "{said}");
            }
        }
    }
    // Cut off by its connection, or killed, the runtime had more to say.
    for code in [255, -1, 0] {
        assert!(!all_missing(&failed(code, none[0])), "{code}");
    }
}

/// A runtime of `script`, which gets the arguments a runtime's CLI does.
fn scripted(folder: &Path, script: &str) -> Runtime {
    use std::os::unix::fs::PermissionsExt;
    let program = folder.join("podman");
    std::fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    Runtime {
        kind: Kind::Podman,
        program,
        ssh: None,
    }
}

#[test]
fn a_failed_read_of_a_volume_or_an_image_is_never_none() {
    let folder = tempfile::tempdir().unwrap();
    let read = |script: &str, request: Request| {
        scripted(folder.path(), script).call(request, Duration::from_secs(10))
    };
    let volume = || Request::Volume { name: "v".into() };
    let image = || Request::Image {
        reference: "i:1".into(),
    };
    let broken = "echo 'Error: database is locked' >&2; exit 125";
    for request in [volume(), image()] {
        let error = read(broken, request).unwrap_err().to_string();
        assert!(error.contains("database is locked"), "{error}");
    }
    let none = "echo '[]'; echo 'Error: no such volume v' >&2; exit 125";
    assert_eq!(read(none, volume()).unwrap(), Value::Null);
    let none = "echo '[]'; echo 'Error: i:1: image not known' >&2; exit 125";
    assert_eq!(read(none, image()).unwrap(), Value::Null);
}

#[test]
fn a_runtime_with_no_room_for_a_container_is_not_prepared() {
    let folder = tempfile::tempdir().unwrap();
    let prepare = |script: &str| {
        scripted(folder.path(), script).call(
            Request::Prepare {
                image: "i:1".into(),
                name: "m".into(),
            },
            Duration::from_secs(10),
        )
    };
    let once = r#"while [ "$1" != --entrypoint ]; do shift; done; e=$2; shift 3; exec "$e" "$@""#;
    assert_eq!(prepare(once).unwrap(), Value::Null);
    let full = "echo 'Error: creating container storage: no space left on device' >&2; exit 125";
    let error = prepare(full).unwrap_err().to_string();
    assert!(error.contains("no space left on device"), "{error}");
}

#[test]
fn an_exec_the_runtime_could_not_run_is_an_error_and_a_commands_code_its_own() {
    let folder = tempfile::tempdir().unwrap();
    let exec = |script: &str, command: &[&str]| -> Result<Ran> {
        let answer = scripted(folder.path(), script).call(
            Request::Exec {
                name: "m".into(),
                user: None,
                workdir: None,
                command: strings(command),
            },
            Duration::from_secs(10),
        )?;
        Ok(serde_json::from_value(answer)?)
    };
    let run_once = |script: &str, command: &str| -> Result<Ran> {
        let answer = scripted(folder.path(), script).call(
            Request::RunOnce {
                image: "i:1".into(),
                entrypoint: "/bin/sh".into(),
                args: strings(&["-c", command]),
                binds: Vec::new(),
                volumes: Vec::new(),
                network: false,
                user: ImageUser {
                    uid: 1000,
                    gid: 1000,
                },
                arch: "amd64".into(),
            },
            Duration::from_secs(10),
        )?;
        Ok(serde_json::from_value(answer)?)
    };
    // `exec --interactive m COMMAND`, run here.
    let works = r#"shift 3; exec "$@""#;
    let ran = exec(works, &["/bin/sh", "-c", "echo x; exit 125"]).unwrap();
    assert_eq!(
        (ran.code, ran.stdout.as_str(), ran.stderr.as_str()),
        (125, "x\n", "")
    );
    // `run … --entrypoint /bin/sh i:1 ARGUMENTS`, run here.
    let once = r#"while [ "$1" != --entrypoint ]; do shift; done; e=$2; shift 3; exec "$e" "$@""#;
    assert_eq!(run_once(once, "exit 126").unwrap().code, 126);
    // Not running, and a client cut off while the command ran.
    for script in [
        "echo 'Error: can only create exec sessions on running containers' >&2; exit 255",
        "echo 'Error: no such container m' >&2; exit 125",
        "echo half; exit 1",
        "exit 0",
    ] {
        assert!(exec(script, &["/usr/bin/true"]).is_err(), "{script}");
        assert!(run_once(script, "true").is_err(), "{script}");
    }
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
        ssh: Some(Ssh {
            destination: "box".into(),
            config: None,
            control: None,
        }),
    };
    let mut spec = spec();
    spec.binds.clear();
    let arguments = boxed.run_arguments(&spec, true);
    assert!(
        !arguments
            .iter()
            .any(|argument| argument.starts_with("--userns")),
        "{arguments:?}"
    );
    let local = runtime(Kind::Podman).run_arguments(&spec, true);
    assert!(local.contains(&"--userns=keep-id:uid=1000,gid=1000".to_owned()));
}

/// Only a folder with some other user's files in it is given to the image's
/// user, links as themselves, and a folder that cannot be read ends it.
#[test]
fn a_hosts_volumes_go_to_the_images_user_where_they_are_not_its_own() {
    use std::os::unix::fs::PermissionsExt;
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path();
    let volumes = [folder.join("one"), folder.join("two")];
    for volume in &volumes {
        std::fs::create_dir(volume).unwrap();
        std::fs::write(volume.join("file"), "").unwrap();
    }
    let calls = folder.join("calls");
    let chown = folder.join("chown");
    std::fs::write(
        &chown,
        format!("#!/bin/sh\necho \"$@\" >> {}\n", calls.display()),
    )
    .unwrap();
    std::fs::set_permissions(&chown, std::fs::Permissions::from_mode(0o755)).unwrap();
    let own = |user: String, folders: &[PathBuf]| {
        let _ = std::fs::remove_file(&calls);
        let mut command = Command::new("/bin/sh");
        let path = format!("{}:{}", folder.display(), std::env::var("PATH").unwrap());
        command
            .args(["-c", OWN, "sh", &user])
            .args(folders)
            .env("PATH", path);
        let ran = bounded(command, Duration::from_secs(10)).unwrap();
        (
            ran.code,
            std::fs::read_to_string(&calls).unwrap_or_default(),
        )
    };
    let (uid, gid) = image_uid(Kind::Docker);
    assert_eq!(own(format!("{uid}:{gid}"), &volumes), (0, String::new()));
    let other = format!("{}:{gid}", uid + 1);
    let [one, two] = [&volumes[0], &volumes[1]].map(|volume| volume.display().to_string());
    let given = format!("-hR {other} {one}\n-hR {other} {two}\n");
    assert_eq!(own(other.clone(), &volumes), (0, given));
    assert_eq!(own(other, &[folder.join("gone")]), (1, String::new()));
}

/// Folders on one disk have no size: it is refused, not left out.
#[test]
fn a_volumes_size_is_refused() {
    let folder = tempfile::tempdir().unwrap();
    let runtime = scripted(folder.path(), "exit 0");
    let create = |size| Request::VolumeCreate {
        name: "v".into(),
        labels: Vec::new(),
        group: "vendetta-groceries".into(),
        size,
        user: ImageUser::default(),
    };
    let deadline = Duration::from_secs(10);
    runtime.call(create(None), deadline).unwrap();
    let grow = Request::VolumeGrow {
        name: "v".into(),
        size: 1 << 30,
    };
    for refused in [create(Some(1 << 30)), grow] {
        let error = runtime.call(refused, deadline).unwrap_err();
        assert!(error.to_string().starts_with(NOT_SUPPORTED), "{error}");
    }
}

#[test]
fn a_throwaway_run_as_root_names_its_user() {
    let volumes = [Volume {
        volume: "v-claude".into(),
        path: "/home/agent/.claude".into(),
    }];
    let arguments = runtime(Kind::Docker).run_once_arguments(RunOnceArgs {
        image: "t:1",
        entrypoint: "/bin/sh",
        args: &strings(&["-c", "true"]),
        binds: &[],
        volumes: &volumes,
        network: false,
        user: Some("root"),
    });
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

/// Podman here never sees the worker's service mark, so each conmon gets a
/// scope of its own and a unit stop or restart cannot kill it; Docker's
/// daemon owns its containers, and over SSH the mark is that host's.
#[test]
fn podman_here_runs_outside_the_callers_service() {
    let podman = Runtime {
        kind: Kind::Podman,
        program: "/usr/bin/podman".into(),
        ssh: None,
    };
    let command = podman.command(&strings(&["start", "m"]));
    assert!(
        command
            .get_envs()
            .any(|(key, value)| key == "INVOCATION_ID" && value.is_none()),
        "{command:?}"
    );
    let argv = podman.argv(strings(&["exec", "m", "true"]), false);
    assert_eq!(argv[..3], strings(&["/usr/bin/env", "-u", "INVOCATION_ID"]));
    assert!(argv.contains(&"/usr/bin/podman".to_owned()), "{argv:?}");
    let docker = Runtime {
        kind: Kind::Docker,
        program: "/usr/bin/docker".into(),
        ssh: None,
    };
    assert!(
        docker
            .command(&strings(&["start", "m"]))
            .get_envs()
            .all(|(key, _)| key != "INVOCATION_ID")
    );
    assert_eq!(
        docker.argv(strings(&["ps"]), false),
        strings(&["/usr/bin/docker", "ps"])
    );
}

#[test]
fn a_push_runs_here_with_the_reference_alone() {
    let request = || Request::PushCommand {
        reference: "registry.example:5000/me/sandbox:1-abc".into(),
    };
    let deadline = Duration::from_secs(1);
    for kind in [Kind::Docker, Kind::Podman] {
        let answer = runtime(kind).call(request(), deadline).unwrap();
        let Argv { argv } = serde_json::from_value(answer).unwrap();
        assert_eq!(
            argv[argv.len() - 3..],
            [
                kind.program(),
                "push",
                "registry.example:5000/me/sandbox:1-abc"
            ]
        );
    }
    let mut far = runtime(Kind::Podman);
    far.ssh = Some(Ssh {
        destination: "box".into(),
        config: None,
        control: None,
    });
    let refused = far.call(request(), deadline).unwrap_err().to_string();
    assert!(refused.contains("never from another"), "{refused}");
}
