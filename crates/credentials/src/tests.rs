use super::*;
use std::{
    fs,
    os::unix::{ffi::OsStringExt, fs::PermissionsExt},
    path::Path,
    thread,
};

fn script(directory: &Path, body: &str, args: &[&str]) -> TokenSource {
    let path = directory.join("credential-helper");
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    let mut command = vec![path.to_str().unwrap().to_owned()];
    command.extend(args.iter().map(|argument| (*argument).to_owned()));
    TokenSource::Command { command }
}

/// Runs `source`'s script once with `warm` as its first argument, which its
/// body answers by exiting: a host that checks a new program before its
/// first run (macOS) has done so before a test times the next.
fn warm(source: &TokenSource) {
    let TokenSource::Command { command } = source else {
        unreachable!()
    };
    let ran = vendetta_instance::command(&command[0])
        .arg("warm")
        .status()
        .unwrap();
    assert!(ran.success());
}

#[test]
fn rejects_ambiguous_and_unknown_sources() {
    for text in [
        "{}",
        r#"{ "env": "TOKEN", "command": ["lookup"] }"#,
        r#"{ "env": "TOKEN", "extra": true }"#,
        r#"{ "command": ["lookup"], "extra": true }"#,
        r#"{ "token_env": "TOKEN" }"#,
        r#"{ "pass_item": "item" }"#,
        r#""literal-token""#,
    ] {
        assert!(serde_json::from_str::<TokenSource>(text).is_err());
    }
    for text in [
        r#"env = "TOKEN""#,
        r#"command = ["lookup", "argument with spaces"]"#,
    ] {
        toml::from_str::<TokenSource>(text)
            .unwrap()
            .validate()
            .unwrap();
    }
    for env in [
        "", "1TOKEN", " TOKEN", "TOKEN\n", "TO=KEN", "TOKEN\0", "TÖKEN",
    ] {
        assert!(TokenSource::Env { env: env.into() }.validate().is_err());
    }
    for command in [
        vec![],
        vec![String::new()],
        vec!["lookup".into(), "secret\0".into()],
    ] {
        assert!(TokenSource::Command { command }.validate().is_err());
    }
}

#[test]
fn passes_literal_argv_and_trims_without_shell_expansion() {
    let directory = tempfile::tempdir().unwrap();
    let source = script(
        directory.path(),
        "[ \"$#\" -eq 2 ] || exit 1\n[ \"$1\" = 'space $HOME $(exit 7) ; *' ] || exit 2\n[ -z \"$2\" ] || exit 3\nprintf '\\342\\200\\203synthetic-token\\342\\200\\203\\n'",
        &["space $HOME $(exit 7) ; *", ""],
    );
    assert_eq!(
        source.load(&AtomicBool::new(false)).unwrap(),
        "synthetic-token"
    );
}

#[test]
fn a_command_runs_with_the_given_environment_over_the_inherited_one() {
    let directory = tempfile::tempdir().unwrap();
    let source = script(
        directory.path(),
        "[ \"$VENDETTA_TEST_REASON\" = 'git proxy' ] || exit 1\n[ -n \"$PATH\" ] || exit 2\necho token",
        &[],
    );
    let stop = AtomicBool::new(false);
    let deadline = Instant::now() + Duration::from_secs(5);
    assert!(source.load(&stop).is_err(), "the variable was not set");
    let environment = [("VENDETTA_TEST_REASON".to_owned(), "git proxy".to_owned())];
    assert_eq!(
        source
            .load_with_environment(&stop, deadline, MAX_CREDENTIAL, &environment)
            .unwrap(),
        "token"
    );
}

#[test]
fn bounds_output_and_rejects_failed_or_invalid_credentials_privately() {
    let directory = tempfile::tempdir().unwrap();
    let stop = AtomicBool::new(false);
    let exact = "x".repeat(MAX_CREDENTIAL);
    let source = script(directory.path(), "printf '%s' \"$1\"", &[&exact]);
    assert_eq!(source.load(&stop).unwrap(), exact);
    for body in [
        "printf '%257s' secret-output",
        "while :; do printf secret-output; done",
        "printf secret-output; printf secret-stderr >&2; exit 7",
        "printf '\\377secret-output'",
        "printf ' \\t\\n'",
        "exit 0",
    ] {
        let source = script(directory.path(), body, &["secret-argument"]);
        let error = source.load(&stop).unwrap_err();
        for diagnostic in [error.to_string(), format!("{error:?}")] {
            assert!(!diagnostic.contains("secret"));
            assert!(!diagnostic.contains("credential-helper"));
        }
    }
    let source = TokenSource::Command {
        command: vec![
            directory
                .path()
                .join("secret-missing")
                .to_str()
                .unwrap()
                .into(),
        ],
    };
    assert!(!format!("{:?}", source.load(&stop).unwrap_err()).contains("secret"));
}

#[test]
fn caller_limit_accepts_subscription_sized_tokens_without_relaxing_bot_limit() {
    let directory = tempfile::tempdir().unwrap();
    let stop = AtomicBool::new(false);
    let token = "x".repeat(1738);
    let source = script(directory.path(), "printf '%s' \"$1\"", &[&token]);
    assert_eq!(
        source
            .load_with_limits(&stop, Instant::now() + CREDENTIAL_TIMEOUT, 16 * 1024)
            .unwrap(),
        token
    );
    assert!(source.load(&stop).is_err());
    assert!(
        source
            .load_with_limits(&stop, Instant::now() + CREDENTIAL_TIMEOUT, 0)
            .is_err()
    );
    let token = "x".repeat(16 * 1024);
    let source = script(directory.path(), "printf '%s' \"$1\"", &[&token]);
    assert_eq!(
        source
            .load_with_limits(&stop, Instant::now() + CREDENTIAL_TIMEOUT, token.len())
            .unwrap(),
        token
    );
    assert!(
        source
            .load_with_limits(&stop, Instant::now() + CREDENTIAL_TIMEOUT, token.len() - 1)
            .is_err()
    );
}

#[test]
fn caller_deadline_rejects_buffered_token_and_reaps_helper() {
    let directory = tempfile::tempdir().unwrap();
    let pid_file = directory.path().join("pid");
    let source = script(
        directory.path(),
        "[ \"$1\" = warm ] && exit 0\nprintf '%s' \"$$\" > \"$1\"\nprintf synthetic-token\nexec 1>&-\nexec sleep 30",
        &[pid_file.to_str().unwrap()],
    );
    warm(&source);
    let started = Instant::now();
    let deadline = started + Duration::from_secs(1);
    assert!(
        source
            .load_with_limits(&AtomicBool::new(false), deadline, 16 * 1024)
            .is_err()
    );
    assert!(Instant::now() >= deadline);
    assert!(started.elapsed() < Duration::from_secs(5));
    // A loaded host may pass the deadline before the helper's first
    // line runs; it is reaped either way.
    if let Ok(pid) = fs::read_to_string(&pid_file)
        && let Ok(pid) = pid.trim().parse()
    {
        assert!(unsafe { libc::kill(pid, 0) } != 0);
    }
}

#[test]
fn expired_deadline_does_not_spawn_helper() {
    let directory = tempfile::tempdir().unwrap();
    let marker = directory.path().join("spawned");
    let source = script(
        directory.path(),
        "printf spawned > \"$1\"\nprintf synthetic-token",
        &[marker.to_str().unwrap()],
    );
    assert!(
        source
            .load_with_limits(&AtomicBool::new(false), Instant::now(), 16 * 1024)
            .is_err()
    );
    assert!(!marker.exists());
}

#[test]
fn cancellation_and_deadline_kill_and_reap_owned_helpers() {
    let directory = tempfile::tempdir().unwrap();
    let pid_file = directory.path().join("pid");
    let source = script(
        directory.path(),
        "printf '%s' \"$$\" > \"$1\"\nexec sleep 30",
        &[pid_file.to_str().unwrap()],
    );
    // The lookup's own timeout, short.
    let instance = vendetta_instance::Instance::new("credentials");
    instance.set_var("VENDETTA_TEST_CREDENTIAL_TIMEOUT_MS", "1000");
    let _entered = instance.enter();
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        let canceller = vendetta_instance::scoped(scope, || {
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline
                && !fs::read_to_string(&pid_file).is_ok_and(|pid| pid.parse::<u32>().is_ok())
            {
                // sleep-ok: a step of the poll above, until the helper wrote its pid.
                thread::sleep(Duration::from_millis(5));
            }
            stop.store(true, Ordering::Relaxed);
        });
        let started = Instant::now();
        assert!(source.load(&stop).is_err());
        canceller.join().unwrap();
        assert!(started.elapsed() < Duration::from_secs(6));
    });
    let pid = fs::read_to_string(&pid_file).unwrap();
    assert!(unsafe { libc::kill(pid.trim().parse().unwrap(), 0) } != 0);
    fs::remove_file(&pid_file).unwrap();
    stop.store(false, Ordering::Relaxed);
    let source = script(
        directory.path(),
        "printf '%s' \"$$\" > \"$1\"\nprintf synthetic-token\nexec 1>&-\nexec sleep 30",
        &[pid_file.to_str().unwrap()],
    );
    let started = Instant::now();
    assert!(source.load(&stop).is_err());
    assert!(started.elapsed() >= credential_timeout());
    assert!(started.elapsed() < credential_timeout() + Duration::from_secs(3));
    let pid = fs::read_to_string(&pid_file).unwrap();
    assert!(unsafe { libc::kill(pid.trim().parse().unwrap(), 0) } != 0);
    fs::remove_file(&pid_file).unwrap();
    stop.store(true, Ordering::Relaxed);
    assert!(source.load(&stop).is_err());
    assert!(!pid_file.exists());
}

#[test]
fn environment_values_are_bounded_in_isolated_processes() {
    for value in [
        Some(std::ffi::OsString::from(" x ")),
        Some("x".repeat(MAX_CREDENTIAL).into()),
        Some("x".repeat(MAX_CREDENTIAL + 1).into()),
        Some("x".repeat(1738).into()),
        Some("x".repeat(16 * 1024).into()),
        Some("x".repeat(16 * 1024 + 1).into()),
        Some(" \n".into()),
        Some(std::ffi::OsString::from_vec(vec![0xff])),
        None,
    ] {
        let mut child = vendetta_instance::command(std::env::current_exe().unwrap());
        child
            .args([
                "--exact",
                "credentials::tests::environment_source_subprocess",
            ])
            .env("VENDETTA_CREDENTIAL_TEST_CHILD", "1")
            .env_remove("VENDETTA_CREDENTIAL_TEST_VALUE");
        if let Some(value) = value {
            child.env("VENDETTA_CREDENTIAL_TEST_VALUE", value);
        }
        assert!(child.output().unwrap().status.success());
    }
}

#[test]
fn environment_source_subprocess() {
    if vendetta_instance::var_os("VENDETTA_CREDENTIAL_TEST_CHILD").is_none() {
        return;
    }
    let source = TokenSource::Env {
        env: "VENDETTA_CREDENTIAL_TEST_VALUE".into(),
    };
    let value = vendetta_instance::var("VENDETTA_CREDENTIAL_TEST_VALUE");
    let actual = source.load(&AtomicBool::new(false));
    match &value {
        Ok(value) if value.len() <= MAX_CREDENTIAL && !value.trim().is_empty() => {
            assert_eq!(actual.unwrap(), value.trim());
        }
        _ => assert!(actual.is_err()),
    }
    let actual = source.load_with_limits(
        &AtomicBool::new(false),
        Instant::now() + CREDENTIAL_TIMEOUT,
        16 * 1024,
    );
    match value {
        Ok(value) if value.len() <= 16 * 1024 && !value.trim().is_empty() => {
            assert_eq!(actual.unwrap(), value.trim());
        }
        _ => assert!(actual.is_err()),
    }
    assert!(
        source
            .load_with_limits(&AtomicBool::new(false), Instant::now(), 16 * 1024)
            .is_err()
    );
    assert!(
        source
            .load_with_limits(
                &AtomicBool::new(true),
                Instant::now() + CREDENTIAL_TIMEOUT,
                16 * 1024,
            )
            .is_err()
    );
}

#[test]
fn a_timed_out_helper_takes_the_programs_it_started_with_it() {
    let directory = tempfile::tempdir().unwrap();
    let pid_file = directory.path().join("pid");
    // A wrapper that started a lookup of its own, as a password manager's
    // wrapper does, then stalls.
    let source = script(
        directory.path(),
        "[ \"$1\" = warm ] && exit 0\nsleep 30 &\nprintf '%s' \"$!\" > \"$1\"\nexec sleep 30",
        &[pid_file.to_str().unwrap()],
    );
    warm(&source);
    let deadline = Instant::now() + Duration::from_secs(1);
    assert!(
        source
            .load_with_limits(&AtomicBool::new(false), deadline, 4096)
            .is_err()
    );
    let pid: i32 = fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // Killed at once; reaped by init a moment later.
    let gone = Instant::now() + Duration::from_secs(5);
    while unsafe { libc::kill(pid, 0) } == 0
        && fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
            !stat
                .rsplit(')')
                .next()
                .unwrap_or("")
                .trim_start()
                .starts_with('Z')
        })
    {
        assert!(Instant::now() < gone, "the helper's own child outlived it");
        // sleep-ok: a step of the poll above, until the helper's child is gone.
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn callers_of_one_command_share_its_single_load() {
    let directory = tempfile::tempdir().unwrap();
    let runs = directory.path().join("runs");
    // Slow while the callers share it; at once for the last, alone.
    let quick = directory.path().join("quick");
    let source = script(
        directory.path(),
        "echo run >> \"$1\"\n[ -e \"$2\" ] || sleep 1\nprintf synthetic-token",
        &[runs.to_str().unwrap(), quick.to_str().unwrap()],
    );
    let stop = AtomicBool::new(false);
    let tokens: Vec<_> = thread::scope(|scope| {
        let loads: Vec<_> = (0..4)
            .map(|_| {
                vendetta_instance::scoped(scope, || {
                    source.load_with_limits(&stop, Instant::now() + Duration::from_secs(10), 4096)
                })
            })
            .collect();
        loads
            .into_iter()
            .map(|load| load.join().unwrap().unwrap())
            .collect()
    });
    assert!(tokens.iter().all(|token| token == "synthetic-token"));
    assert_eq!(fs::read_to_string(&runs).unwrap().lines().count(), 1);
    fs::write(&quick, "").unwrap();
    // Once it landed, the next caller loads again.
    assert_eq!(
        source
            .load_with_limits(&stop, Instant::now() + Duration::from_secs(10), 4096)
            .unwrap(),
        "synthetic-token"
    );
    assert_eq!(fs::read_to_string(&runs).unwrap().lines().count(), 2);
}
