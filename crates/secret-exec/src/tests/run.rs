//! Real commands: values reach them by environment, stdin, and file, never their output;
//! statuses and signals pass through; captures stay unprinted.

use super::{Shared, contains};
use crate::{Capture, Error, Exec, MARKER, Secret, exit_with, read_secret};
use std::{
    env, fs,
    io::{self, BufRead, BufReader, Write},
    os::unix::process::ExitStatusExt,
    path::PathBuf,
    process::{Command, ExitStatus, Stdio},
    sync::mpsc,
    time::Duration,
};

const TOKEN: &[u8] = b"made-up_T0ken-for/the+tests=1234567890";

fn token() -> Secret {
    Secret::new(TOKEN.to_vec())
}

/// The bytes `od -An -tx1 -v` printed before the line `END`, and the lines after it.
fn hex_then_lines(output: &[u8]) -> (Vec<u8>, Vec<String>) {
    let text = String::from_utf8(output.to_vec()).expect("the test commands print text");
    let mut lines = text.lines();
    let mut bytes = Vec::new();
    for line in lines.by_ref() {
        if line == "END" {
            break;
        }
        for pair in line.split_whitespace() {
            bytes.push(u8::from_str_radix(pair, 16).expect("od prints hex"));
        }
    }
    (bytes, lines.map(str::to_owned).collect())
}

fn sh(script: &str) -> Exec {
    Exec::new("sh", ["-c", script])
}

#[test]
fn an_environment_value_reaches_the_command_and_never_its_output() {
    let (out, err) = (Shared::default(), Shared::default());
    let status = sh(r#"printf %s "$TOKEN" | od -An -tx1 -v; echo END
        printf 'token=%s\n' "$TOKEN"
        printf %s "$TOKEN" | base64
        printf %s "$TOKEN" | base64 | tr -d '=\n'; echo
        printf 'half %s' "$TOKEN" >&2"#)
    .env("TOKEN", token())
    .output(out.clone(), err.clone())
    .run()
    .unwrap();
    assert!(status.success());
    let (out, err) = (out.take(), err.take());
    let (received, lines) = hex_then_lines(&out);
    assert!(received == TOKEN, "the command got the value");
    assert_eq!(lines, ["token=[secret]", "[secret]", "[secret]"]);
    assert!(err == b"half [secret]");
    assert!(!contains(&out, TOKEN) && !contains(&err, TOKEN));
}

#[test]
fn a_stdin_value_is_read_exactly_then_end_of_file() {
    let out = Shared::default();
    let status = sh("od -An -tx1 -v; echo END")
        .stdin(token())
        .output(out.clone(), io::sink())
        .run()
        .unwrap();
    assert!(status.success());
    let (received, _) = hex_then_lines(&out.take());
    assert!(
        received == TOKEN,
        "the command read the value and nothing more"
    );
}

#[test]
fn a_file_value_is_private_and_removed_when_the_command_exits() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("secrets");
    let value = [b"apiVersion: v1\ntoken: ".as_slice(), TOKEN, b"\n"].concat();
    let out = Shared::default();
    let status = sh(r#"od -An -tx1 -v < "$KUBECONFIG"; echo END
        printf '%s\n' "$KUBECONFIG"
        ls -ld "$KUBECONFIG" "$(dirname "$KUBECONFIG")"
        cat "$KUBECONFIG""#)
    .file("KUBECONFIG", Secret::new(value.clone()))
    .files_in(&root)
    .output(out.clone(), io::sink())
    .run()
    .unwrap();
    assert!(status.success());
    let out = out.take();
    let (received, lines) = hex_then_lines(&out);
    assert!(received == value, "the file held the value");
    let path = PathBuf::from(&lines[0]);
    assert_eq!(path.parent().unwrap().parent().unwrap(), root);
    // The mode's ten characters: macOS may add `@` or `+` after them for attributes.
    let modes: Vec<&str> = lines[1..3]
        .iter()
        .filter_map(|line| line.get(..10))
        .collect();
    assert!(modes.contains(&"-rw-------"), "{modes:?}");
    assert!(modes.contains(&"drwx------"), "{modes:?}");
    assert_eq!(lines[3], "[secret]", "printing the file is redacted");
    assert!(!contains(&out, TOKEN));
    assert!(!path.exists() && !path.parent().unwrap().exists());
    assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
}

#[test]
fn exit_codes_and_signals_pass_through() {
    let status = sh("exit 7").output(io::sink(), io::sink()).run().unwrap();
    assert_eq!(status.code(), Some(7));
    let status = sh("kill -TERM $$")
        .output(io::sink(), io::sink())
        .run()
        .unwrap();
    assert_eq!(status.signal(), Some(libc::SIGTERM));
}

#[test]
fn refused_names_and_values_run_nothing() {
    let temporary = tempfile::tempdir().unwrap();
    let mark = temporary.path().join("ran");
    let attempt = || {
        Exec::new(
            "sh",
            [
                "-c".into(),
                r#"touch "$0""#.into(),
                mark.clone().into_os_string(),
            ],
        )
    };
    for name in ["", "1ST", "A-B", "A=B", "../X"] {
        let result = attempt().env(name, token()).run();
        assert!(matches!(result, Err(Error::Name(_))), "{name:?} is refused");
    }
    assert!(matches!(
        attempt().env("A", token()).file("A", token()).run(),
        Err(Error::Duplicate(_))
    ));
    assert!(matches!(
        attempt().stdin(token()).stdin(token()).run(),
        Err(Error::Stdin)
    ));
    assert!(matches!(
        attempt().env("A", Secret::new(b"a\0b".to_vec())).run(),
        Err(Error::Nul(_))
    ));
    let large = || Secret::new(vec![b'x'; crate::MAX_VALUE + 1]);
    assert!(matches!(
        attempt().env("A", large()).run(),
        Err(Error::TooLarge(_))
    ));
    assert!(matches!(
        attempt().stdin(large()).run(),
        Err(Error::TooLarge(_))
    ));
    assert!(!mark.exists());
}

#[test]
fn a_command_that_does_not_start_leaves_no_files() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("secrets");
    let result = Exec::new("/nonexistent/vendetta-test-program", Vec::<String>::new())
        .file("TOKEN", token())
        .files_in(&root)
        .run();
    assert!(matches!(result, Err(Error::Spawn(error)) if error.kind() == io::ErrorKind::NotFound));
    assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
}

/// A sink that is closed, as this process's stdout is when its reader went away.
struct Closed;

impl Write for Closed {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::ErrorKind::BrokenPipe.into())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn closed_output_stops_the_command_as_a_pipeline_would() {
    let status = Exec::new("yes", Vec::<String>::new())
        .output(Closed, io::sink())
        .run()
        .unwrap();
    assert_eq!(status.signal(), Some(libc::SIGPIPE));
}

/// Runs one test of this binary alone in a new process, in `mode`.
fn rerun(test: &str, mode: &str) -> Command {
    let mut command = vendetta_instance::command(env::current_exe().unwrap());
    command
        .args([test, "--exact", "--nocapture", "--test-threads=1"])
        .env(MODE, mode);
    command
}

const MODE: &str = "VENDETTA_SECRET_EXEC_TEST_MODE";

#[test]
fn exit_with_ends_this_process_as_the_command_ended() {
    match vendetta_instance::var(MODE).as_deref() {
        Ok("code") => exit_with(ExitStatus::from_raw(7 << 8)),
        Ok("signal") => exit_with(ExitStatus::from_raw(libc::SIGTERM)),
        _ => {}
    }
    let test = "tests::run::exit_with_ends_this_process_as_the_command_ended";
    let quiet = |mode| {
        rerun(test, mode)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap()
    };
    assert_eq!(quiet("code").code(), Some(7));
    assert_eq!(quiet("signal").signal(), Some(libc::SIGTERM));
}

#[test]
fn a_signal_another_process_sends_reaches_the_command() {
    if vendetta_instance::var(MODE).as_deref() == Ok("forward") {
        let status = sh(r#"trap 'echo stopping; exit 42' TERM; echo ready
            while :; do sleep 0.05; done"#)
        .run()
        .unwrap();
        exit_with(status);
    }
    let test = "tests::run::a_signal_another_process_sends_reaches_the_command";
    let mut child = rerun(test, "forward")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let pid = child.id() as libc::pid_t;
    let (lines, read) = mpsc::channel();
    let stdout = child.stdout.take().unwrap();
    vendetta_instance::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if lines.send(line).is_err() {
                return;
            }
        }
    });
    let ready = loop {
        match read.recv_timeout(Duration::from_secs(30)) {
            // libtest writes "test NAME ... " on the same line first.
            Ok(line) if line.ends_with("ready") => break true,
            Ok(_) => continue,
            Err(_) => break false,
        }
    };
    if !ready {
        let _ = child.kill();
        let _ = child.wait();
        panic!("the command never started");
    }
    // SAFETY: the test's own child, not yet reaped.
    unsafe { libc::kill(pid, libc::SIGTERM) };
    let status = child.wait().unwrap();
    assert_eq!(
        status.code(),
        Some(42),
        "the command handled it and its code came back"
    );
    let rest: Vec<String> = read.iter().collect();
    assert!(rest.iter().any(|line| line == "stopping"));
}

#[test]
fn capture_takes_stdout_and_keeps_it_out_of_stderr() {
    let err = Shared::default();
    let value = Capture::new(
        "sh",
        [
            "-c",
            r#"t=$(od -An -tx1 -N24 /dev/urandom | tr -d ' \n')
            printf '%s\n' "$t"
            printf 'minted %s\n' "$t" >&2
            printf %s "$t" | base64 >&2"#,
        ],
    )
    .stderr(err.clone())
    .run()
    .unwrap();
    assert_eq!(value.len(), 48, "the value without its line break");
    assert!(value.expose().iter().all(u8::is_ascii_hexdigit));
    let err = err.take();
    assert!(err == [b"minted ".as_slice(), MARKER, b"\n", MARKER, b"\n"].concat());
}

#[test]
fn capture_drops_trailing_line_breaks_only() {
    let value = Capture::new("printf", ["line one\nline-two-value\r\n\n"])
        .stderr(io::sink())
        .run()
        .unwrap();
    assert!(value.expose() == b"line one\nline-two-value");
    assert_eq!(value.into_string().as_deref().map(str::len), Some(23));
}

#[test]
fn capture_refuses_a_failure_nothing_and_too_much() {
    let capture = |script: &str| Capture::new("sh", ["-c", script]).stderr(io::sink()).run();
    assert!(
        matches!(capture("echo partial; exit 3"), Err(Error::Exited(status)) if status.code() == Some(3))
    );
    assert!(matches!(capture("printf '\\n\\n'"), Err(Error::Empty)));
    let over = format!("head -c {} /dev/zero", crate::MAX_VALUE + 1);
    assert!(matches!(capture(&over), Err(Error::TooLarge(_))));
    let exact = format!("head -c {} /dev/zero | tr '\\0' x", crate::MAX_VALUE);
    assert!(matches!(capture(&exact), Ok(value) if value.len() == crate::MAX_VALUE));
    assert!(
        matches!(capture("yes"), Err(Error::TooLarge(_))),
        "endless output is cut off"
    );
}

#[test]
fn capture_keeps_the_start_of_a_long_stderr() {
    let err = Shared::default();
    let value = Capture::new(
        "sh",
        [
            "-c",
            "head -c 70000 /dev/zero | tr '\\0' e >&2; echo v4lue-xyz",
        ],
    )
    .stderr(err.clone())
    .run()
    .unwrap();
    assert!(value.expose() == b"v4lue-xyz");
    let err = err.take();
    assert!(err.starts_with(&[b'e'; 64 * 1024]) && err.ends_with(b"\n[more output cut]\n"));
    assert_eq!(err.len(), 64 * 1024 + b"\n[more output cut]\n".len());
}

#[test]
fn run_protects_this_process_and_gives_the_command_its_core_limit() {
    if vendetta_instance::var(MODE).as_deref() == Ok("protect") {
        // Reported by the exit code alone.
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: plain system calls on this process with initialized arguments.
        unsafe {
            libc::getrlimit(libc::RLIMIT_CORE, &mut limit);
            limit.rlim_cur = limit.rlim_max;
            libc::setrlimit(libc::RLIMIT_CORE, &limit);
        }
        let plain = vendetta_instance::command("sh")
            .args(["-c", "ulimit -c"])
            .output()
            .unwrap();
        let out = Shared::default();
        let status = sh("ulimit -c")
            .output(out.clone(), io::sink())
            .run()
            .unwrap();
        let mut after = limit;
        // SAFETY: as above.
        unsafe { libc::getrlimit(libc::RLIMIT_CORE, &mut after) };
        #[cfg(target_os = "linux")]
        // SAFETY: reads this process's flag.
        let dumpable = unsafe { libc::prctl(libc::PR_GET_DUMPABLE) };
        #[cfg(not(target_os = "linux"))]
        let dumpable = 0;
        let held = status.success()
            && out.take() == plain.stdout
            && after.rlim_cur == 0
            && after.rlim_max == limit.rlim_max
            && dumpable == 0;
        std::process::exit(if held { 0 } else { 1 });
    }
    // A process of its own: protection lasts, and the other tests share this one.
    let test = "tests::run::run_protects_this_process_and_gives_the_command_its_core_limit";
    let status = rerun(test, "protect")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(
        status.success(),
        "not dumpable, no core dumps, and the command kept its own limit"
    );
}

#[test]
fn read_secret_takes_a_piped_value_without_its_line_breaks() {
    let value = read_secret(&b"made-up-value\n"[..]).unwrap();
    assert!(value.expose() == b"made-up-value");
    assert!(matches!(read_secret(&b"\n"[..]), Err(Error::Empty)));
    let large = vec![b'x'; crate::MAX_VALUE + 1];
    assert!(matches!(read_secret(&large[..]), Err(Error::TooLarge(_))));
}
