//! Tests for Master launch receipt validation and directory setup.

use super::*;
use vendetta_base::logins::Login;
use vendetta_protocol::LoginProvider;

fn directory() -> PathBuf {
    let nonce = vendetta_protocol_rt::process::uuid().unwrap();
    let path = std::env::temp_dir().join(format!("vendetta-master-start-{nonce}"));
    private_directory(&path).unwrap();
    path
}

fn live_receipt() -> Receipt {
    let pid = std::process::id();
    let start = crate::agents::discovery::process_start(pid);
    assert!(!start.is_empty());
    let boot = vendetta_protocol_rt::process::boot_id();
    Receipt {
        target: "$1:@2.%3".into(),
        server: format!("/tmp/master-test.sock,{pid},{start},{}", boot.trim()),
        pane_pid: pid,
        pane_start: start,
    }
}

#[test]
fn previous_boot_receipt_retries_even_with_reused_live_pid() {
    for has_intent in [true, false] {
        let dir = directory();
        let guard = Guard::at(dir.clone()).unwrap();
        if has_intent {
            guard.claim("Master").unwrap();
        }
        let mut receipt = live_receipt();
        let previous = vendetta_protocol_rt::process::uuid().unwrap();
        let (server, current) = receipt.server.rsplit_once(',').unwrap();
        assert_ne!(previous.trim(), current);
        receipt.server = format!("{server},{}", previous.trim());
        assert!(receipt.exited());
        guard.record(&receipt).unwrap();
        drop(guard);
        let restarted = Guard::at(dir.clone()).unwrap();
        assert!(!restarted.pending().unwrap());
        assert!(!dir.join("receipt.json").exists());
        restarted.claim("Master").unwrap();
        drop(restarted);
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn current_boot_live_receipt_blocks_with_or_without_intent() {
    for has_intent in [true, false] {
        let dir = directory();
        let guard = Guard::at(dir.clone()).unwrap();
        if has_intent {
            guard.claim("Master").unwrap();
        }
        let receipt = live_receipt();
        assert!(!receipt.exited());
        guard.record(&receipt).unwrap();
        let recorded = fs::read(dir.join("receipt.json")).unwrap();
        drop(guard);
        let restarted = Guard::at(dir.clone()).unwrap();
        assert_eq!(restarted.pending().unwrap(), has_intent);
        assert!(restarted.claim("Master").is_err());
        assert_eq!(fs::read(dir.join("receipt.json")).unwrap(), recorded);
        drop(restarted);
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn same_boot_exited_receipt_allows_retry() {
    let dir = directory();
    let guard = Guard::at(dir.clone()).unwrap();
    guard.claim("Master").unwrap();
    let mut receipt = live_receipt();
    // A different start time proves that this exact process exited, even
    // if its PID has already been reused within the same boot.
    receipt.pane_start = if receipt.pane_start == "1" { "2" } else { "1" }.into();
    assert!(receipt.exited());
    guard.record(&receipt).unwrap();
    drop(guard);
    let restarted = Guard::at(dir.clone()).unwrap();
    assert!(!restarted.pending().unwrap());
    assert!(!dir.join("receipt.json").exists());
    restarted.claim("Master").unwrap();
    drop(restarted);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn invalid_boot_identity_does_not_retire_receipt() {
    let dir = directory();
    let guard = Guard::at(dir.clone()).unwrap();
    guard.claim("Master").unwrap();
    let mut receipt = live_receipt();
    receipt.server = "/tmp/master-test.sock,1,1,not-a-boot".into();
    assert!(!receipt.exited());
    guard.record(&receipt).unwrap();
    let recorded = fs::read(dir.join("receipt.json")).unwrap();
    drop(guard);
    let restarted = Guard::at(dir.clone()).unwrap();
    assert!(restarted.pending().unwrap());
    assert!(restarted.claim("Master").is_err());
    assert_eq!(fs::read(dir.join("receipt.json")).unwrap(), recorded);
    drop(restarted);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn malformed_or_nonprivate_receipt_fails_closed() {
    use std::os::unix::fs::PermissionsExt;

    for malformed in [true, false] {
        let dir = directory();
        let guard = Guard::at(dir.clone()).unwrap();
        guard.claim("Master").unwrap();
        guard.record(&live_receipt()).unwrap();
        let path = dir.join("receipt.json");
        if malformed {
            fs::write(&path, b"{").unwrap();
        } else {
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        }
        let recorded = fs::read(&path).unwrap();
        let intent = fs::read(dir.join("intent.json")).unwrap();
        drop(guard);
        assert!(Guard::at(dir.clone()).is_err());
        assert_eq!(fs::read(&path).unwrap(), recorded);
        assert_eq!(fs::read(dir.join("intent.json")).unwrap(), intent);
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn the_master_is_scoped_to_its_exact_socket_and_needs_a_start() {
    let dir = directory();
    let socket = dir.join("owned.sock");
    let mut config = Configuration {
        socket: Some(socket.clone()),
        start: Some(start(Vec::new())),
    };
    assert!(config.on_server(&socket).unwrap());
    assert!(config.on_server(&dir.join("./owned.sock")).unwrap());
    assert!(!config.on_server(&dir.join("other.sock")).unwrap());
    config.start = None;
    assert!(!config.on_server(&socket).unwrap());
    // The Master is the agent of Chats in the Master's folder, and only it.
    let folder = vendetta_protocol_rt::master_directory();
    let folder = folder.to_str().unwrap();
    assert!(is_master(
        Some(vendetta_protocol::CHATS),
        vendetta_protocol::CHATS,
        folder
    ));
    assert!(!is_master(None, vendetta_protocol::CHATS, folder));
    assert!(!is_master(Some(vendetta_protocol::CHATS), "web", folder));
    let chat = vendetta_protocol_rt::chats_directory().join("2026-11-25-k3f9");
    assert!(!is_master(
        Some(vendetta_protocol::CHATS),
        vendetta_protocol::CHATS,
        chat.to_str().unwrap()
    ));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn concurrent_startup_receipt_blocks_until_exact_ready_confirmation() {
    let dir = directory();
    let guard = Guard::at(dir.clone()).unwrap();
    guard.claim("configured-master").unwrap();
    let receipt = Receipt {
        target: "$1:@1.%1".into(),
        server: "owned-server".into(),
        pane_pid: 100,
        pane_start: "start-100".into(),
    };
    guard.record(&receipt).unwrap();
    let other_dir = dir.clone();
    assert!(
        vendetta_instance::spawn(move || Guard::at(other_dir).is_err())
            .join()
            .unwrap()
    );
    // A concurrent fork can retain this open file description until exec.
    let inherited_lock = guard._lock.try_clone().unwrap();
    drop(guard);
    let restarted = Guard::at(dir.clone()).unwrap();
    assert!(restarted.pending().unwrap());
    assert!(restarted.claim("configured-master").is_err());
    restarted.confirm(&receipt).unwrap();
    assert!(!restarted.pending().unwrap());
    restarted.claim("configured-master").unwrap();
    drop(restarted);
    drop(inherited_lock);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn rejected_master_launch_is_atomic_and_unknown_launch_never_replays() {
    vendetta_layers_testing::serve();
    let dir = directory();
    let guard = Guard::at(dir.clone()).unwrap();
    let terminals = crate::terminals::terminal::Terminals::new(dir.join("absent.sock"));
    let cwd = dir.to_str().unwrap();
    for (cwd, command, name) in [
        ("relative", vec!["fixture"], "configured-master"),
        (cwd, vec![], "configured-master"),
        (cwd, vec!["fixture", "bad\0arg"], "configured-master"),
        (cwd, vec!["fixture"], "bad:name"),
    ] {
        assert!(
            crate::agents::launch::master_command(
                &terminals,
                &guard,
                "configured-master",
                cwd,
                crate::terminals::terminal::LaunchDestination::New { name },
                &command,
            )
            .is_err()
        );
        assert!(!guard.pending().unwrap());
        assert!(!dir.join("receipt.json").exists());
    }
    guard.claim("configured-master").unwrap();
    let intent = fs::read(dir.join("intent.json")).unwrap();
    let error = crate::agents::launch::master_command(
        &terminals,
        &guard,
        "configured-master",
        cwd,
        crate::terminals::terminal::LaunchDestination::New {
            name: "configured-master",
        },
        &["fixture"],
    )
    .unwrap_err();
    assert!(error.to_string().contains("already attempted"), "{error}");
    // A scheduled run waits for the start that claimed it.
    assert!(error.is::<vendetta_scheduler::NotYet>());
    assert_eq!(fs::read(dir.join("intent.json")).unwrap(), intent);
    assert!(!dir.join("absent.sock").exists());
    assert!(!dir.join("receipt.json").exists());
    drop(guard);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn concurrent_owner_and_uncertain_restart_cannot_claim_again() {
    let dir = directory();
    let first = Guard::at(dir.clone()).unwrap();
    assert!(Guard::at(dir.clone()).is_err());
    first.claim("Master").unwrap();
    drop(first);
    let restarted = Guard::at(dir.clone()).unwrap();
    assert!(restarted.claim("Master").is_err());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fs::read(dir.join("intent.json")).unwrap())
            .unwrap(),
        serde_json::json!({"version":1,"project":"Master","status":"creation_uncertain"})
    );
    drop(restarted);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn malformed_or_partial_intent_still_blocks_creation() {
    let dir = directory();
    let guard = Guard::at(dir.clone()).unwrap();
    fs::write(dir.join("intent.json"), b"{").unwrap();
    assert!(guard.claim("Master").is_err());
    assert_eq!(fs::read(dir.join("intent.json")).unwrap(), b"{");
    drop(guard);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn only_exact_receipt_settles_intent_and_allows_later_start() {
    let dir = directory();
    let guard = Guard::at(dir.clone()).unwrap();
    let mut receipt = Receipt {
        target: "$1:@2.%3".into(),
        server: "server-one".into(),
        pane_pid: 42,
        pane_start: "1234".into(),
    };
    guard.claim("Master").unwrap();
    // Observing a live Master is not enough when creation's target is unknown.
    guard.confirm(&receipt).unwrap();
    assert!(guard.claim("Master").is_err());
    guard.record(&receipt).unwrap();
    receipt.server = "replacement-server".into();
    guard.confirm(&receipt).unwrap();
    assert!(guard.claim("Master").is_err());
    receipt.server = "server-one".into();
    receipt.pane_start = "recycled-pid".into();
    guard.confirm(&receipt).unwrap();
    assert!(guard.claim("Master").is_err());
    receipt.pane_start = "1234".into();
    guard.confirm(&receipt).unwrap();
    // Simulates a later prompt after the confirmed Master exits.
    guard.claim("Master").unwrap();
    drop(guard);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn receipt_write_failure_preserves_launch_intent() {
    let dir = directory();
    let guard = Guard::at(dir.clone()).unwrap();
    guard.claim("Master").unwrap();
    fs::create_dir(dir.join("receipt.json")).unwrap();
    assert!(
        guard
            .record(&Receipt {
                target: "$1:@2.%3".into(),
                server: "server".into(),
                pane_pid: 42,
                pane_start: "1234".into(),
            })
            .is_err()
    );
    drop(guard);
    assert!(Guard::at(dir.clone()).is_err());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn settings_reject_invalid_argv_and_any_cwd() {
    // No command: the harness's own launcher.
    assert!(start(vec![]).validate().is_ok());
    for command in [
        vec!["".into()],
        vec!["--help".into()],
        vec!["KEY=value".into()],
        vec!["fixture".into(), "bad\0arg".into()],
    ] {
        assert!(start(command).validate().is_err());
    }
    assert!(
        start(vec!["fixture".into(), "space ; literal".into()])
            .validate()
            .is_ok()
    );
    assert!(serde_json::from_value::<Settings>(serde_json::json!({"command":["fixture"]})).is_ok());
    assert!(serde_json::from_value::<Settings>(serde_json::json!({"command":"fixture"})).is_err());
    for value in [
        serde_json::json!({"cwd":"/tmp","command":["fixture"]}),
        serde_json::json!({"command":["fixture"],"prompt":"never"}),
    ] {
        let parsed: Settings = serde_json::from_value(value).unwrap();
        assert_eq!(parsed.command, ["fixture"]);
    }
}

fn start(command: Vec<String>) -> Settings {
    Settings {
        harness: None,
        arguments: Vec::new(),
        command,
    }
}

#[test]
fn the_masters_command_is_the_owners_or_comes_from_a_harness_that_runs_the_master() {
    vendetta_layers_testing::serve();
    let dir = std::env::temp_dir();
    let cwd = format!("VENDETTA_MASTER_CWD={}", dir.display());
    let owners = start(vec!["/bin/my-master".into(), "--yes".into()]);
    // Its own logins, a marker its terminal carries cleared.
    assert_eq!(
        super::command(&owners, &dir, None, &Taken::default(), &[]).unwrap(),
        [
            cwd.as_str(),
            "VENDETTA_LOGINS=",
            "VENDETTA_LOGIN=",
            "/bin/my-master",
            "--yes"
        ]
    );
    assert_eq!(
        super::command(
            &owners,
            &dir,
            Some(std::path::Path::new("/s/a.jsonl")),
            &Taken::default(),
            &[]
        )
        .unwrap(),
        [
            cwd.as_str(),
            "VENDETTA_LOGINS=",
            "VENDETTA_LOGIN=",
            "/bin/my-master",
            "--yes",
            "--resume",
            "/s/a.jsonl"
        ]
    );
    // This one of the test registry declares no Master.
    let mut other = start(Vec::new());
    other.harness = Some(vendetta_layers_testing::BRIDGED.into());
    let error = format!(
        "{:#}",
        super::command(&other, &dir, None, &Taken::default(), &[]).unwrap_err()
    );
    assert!(error.contains("runs no Master"), "{error}");
}

/// A harness plugin that answers `master_command` with what it is given,
/// then the request's arguments.
struct Answers(vendetta_harness::wire::MasterCommand);

impl vendetta_harness::Harness for Answers {
    fn hello(&self) -> anyhow::Result<vendetta_harness::wire::Hello> {
        unreachable!()
    }
    fn master_command(
        &self,
        request: &vendetta_harness::wire::MasterRequest,
    ) -> anyhow::Result<vendetta_harness::wire::MasterCommand> {
        let mut answer = self.0.clone();
        answer.argv.extend(request.arguments.iter().cloned());
        Ok(answer)
    }
}

fn launcher<'a>(
    harness: &'a Answers,
    policy: &'a crate::agents::harnesses::LaunchPolicy,
    taken: &'a Taken,
    own: &'a [String],
) -> super::Launcher<'a> {
    super::Launcher {
        id: "answers",
        harness,
        policy,
        taken,
        own,
    }
}

#[test]
fn a_harness_answering_a_command_no_host_can_launch_is_refused() {
    crate::agents::above::stand_in();
    let dir = std::env::temp_dir();
    let settings = start(Vec::new());
    let policy = crate::agents::harnesses::LaunchPolicy {
        arguments: Vec::new(),
        environment: Vec::new(),
    };
    let answer = |argv: &[&str], env: &[&str]| {
        let harness = Answers(vendetta_harness::wire::MasterCommand {
            argv: argv.iter().map(|part| (*part).to_owned()).collect(),
            env: env.iter().map(|part| (*part).to_owned()).collect(),
        });
        super::from(
            &settings,
            &dir,
            None,
            Some(launcher(&harness, &policy, &Taken::default(), &[])),
        )
    };
    assert_eq!(
        answer(&["/state/launchers/m", "--x"], &["A=1"]).unwrap(),
        [
            "VENDETTA_LOGINS=",
            "VENDETTA_LOGIN=",
            &format!("VENDETTA_MASTER_CWD={}", dir.display()),
            "A=1",
            "/state/launchers/m",
            "--x"
        ]
    );
    for (argv, env) in [
        (&[][..], &[][..]),
        (&["--flag"][..], &[][..]),
        (&["/m", "bad\0arg"][..], &[][..]),
        (&["/m"][..], &["NOVALUE"][..]),
        (&["/m"][..], &["=1"][..]),
    ] {
        let error = format!("{:#}", answer(argv, env).unwrap_err());
        assert!(
            error.contains("answers answered an invalid Master command"),
            "{error}"
        );
    }
}

#[test]
fn the_master_takes_its_harness_arguments_and_environment() {
    crate::agents::above::stand_in();
    let harness = Answers(vendetta_harness::wire::MasterCommand {
        argv: vec!["/state/launchers/m".into()],
        env: vec!["A=1".into()],
    });
    let policy = crate::agents::harnesses::LaunchPolicy {
        arguments: vec!["--skip".into(), "--model=opus".into()],
        environment: vec!["KEY=value".into(), "VENDETTA_MASTER_CWD=/else".into()],
    };
    let mut settings = start(Vec::new());
    settings.arguments = vec!["--model=sonnet".into()];
    let dir = std::env::temp_dir();
    // On the logins it is given, and with its conversation's own model.
    let taken = Taken {
        logins: [(LoginProvider::Claude, Login::Coordinator)].into(),
        login: Some(LoginProvider::Claude),
    };
    let own = ["--model=haiku".to_owned()];
    let command = super::from(
        &settings,
        &dir,
        None,
        Some(launcher(&harness, &policy, &taken, &own)),
    )
    .unwrap();
    // Its own come last: `env` and the harness take the last of two.
    assert_eq!(
        command,
        [
            "VENDETTA_LOGINS=claude=coordinator",
            "VENDETTA_LOGIN=claude=coordinator",
            "KEY=value",
            "VENDETTA_MASTER_CWD=/else",
            &format!("VENDETTA_MASTER_CWD={}", dir.display()),
            "A=1",
            "/state/launchers/m",
            "--skip",
            "--model=opus",
            "--model=sonnet",
            "--model=haiku",
        ]
    );
}

#[test]
fn a_start_waits_for_the_lock_and_still_never_replays() {
    let dir = directory();
    let held = Guard::at(dir.clone()).unwrap();
    // Held: refused at once, and after the wait.
    assert!(Guard::at(dir.clone()).is_err());
    let error = Guard::wait_at(dir.clone(), std::time::Duration::from_millis(100))
        .err()
        .unwrap();
    assert!(
        format!("{error:#}").contains("already in progress"),
        "{error:#}"
    );
    // The holder's intent is durable before anyone waits: its syncs, seconds
    // on a loaded disk, are the holder's own work, not the wait's.
    held.claim("Master").unwrap();
    // Released while it waits: taken.
    let waiter = {
        let dir = dir.clone();
        vendetta_instance::spawn(move || Guard::wait_at(dir, std::time::Duration::from_secs(10)))
    };
    // sleep-ok: lets the waiter start waiting; it takes the lock either way.
    std::thread::sleep(std::time::Duration::from_millis(50));
    drop(held);
    let taken = waiter.join().unwrap().unwrap();
    // The first holder's intent still fences a second launch.
    assert!(taken.pending().unwrap());
    assert!(taken.claim("Master").is_err());
    drop(taken);
    fs::remove_dir_all(dir).unwrap();
}
