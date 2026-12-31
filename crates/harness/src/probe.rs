//! A harness's own program run for a moment, to read or renew what it lists:
//! bounded in time, in a systemd scope of its own, and gone, with whatever it
//! started, once it answered, its time passed, or this process ends.

use anyhow::{Context, Result, ensure};
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{ChildStdin, Command, Stdio},
    sync::mpsc::{Receiver, channel},
    time::{Duration, Instant},
};

use vendetta_protocol_rt::child::exited;

/// The most of its output kept: Codex prints a megabyte for its models.
const MAX_OUTPUT: u64 = 4 * 1024 * 1024;
/// How long it may take to end once its input closed.
const CLOSING: Duration = Duration::from_secs(5);
/// How often it is looked at while it runs.
const LOOK: Duration = Duration::from_millis(100);

/// The wrapper of [`wrap_for_group`], which ends with this process. On Linux it is
/// signalled then, and stops its scope before its group; the watcher of an `OwnedChild`
/// would kill it in the middle of that. Elsewhere there is no such signal, and no scope.
#[cfg(target_os = "linux")]
type Wrapper = std::process::Child;
#[cfg(not(target_os = "linux"))]
type Wrapper = vendetta_protocol_rt::child::OwnedChild;

/// Its group is killed as it is dropped, however it ended; it is waited for only
/// then, so that its pid, which names the group, is still its own.
struct ProbeGroup {
    child: Wrapper,
    unit: Option<String>,
}

impl ProbeGroup {
    /// Whether it succeeded, once it ended, by `deadline`.
    fn wait(&self, deadline: Instant) -> Option<bool> {
        loop {
            match exited(&self.child) {
                Ok(Some(success)) => return Some(success),
                Ok(None) if Instant::now() < deadline => std::thread::sleep(LOOK),
                _ => return None,
            }
        }
    }
}

impl Drop for ProbeGroup {
    fn drop(&mut self) {
        // Kill the whole process group and stop any systemd scope so helpers
        // that called setsid() never outlive a timeout.
        #[cfg(unix)]
        unsafe {
            libc::kill(-(self.child.id() as libc::pid_t), libc::SIGKILL);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(scope) = &self.unit {
            #[allow(clippy::disallowed_methods)]
            let _ = Command::new("systemctl")
                .args(["--user", "stop", scope])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

fn scope_unit(command: &Command) -> Option<String> {
    command.get_args().find_map(|arg| {
        arg.to_str()?
            .strip_prefix("--unit=")
            .map(|name| format!("{name}.scope"))
    })
}

/// A shell that ends `inner`'s whole group when it is told to end. A shell
/// gives a background command no input of its own, so it is handed over.
fn wrap_for_group(inner: Command, scope: Option<&str>) -> Command {
    let trap = match scope {
        Some(scope) => {
            format!(
                "systemctl --user stop '{scope}' >/dev/null 2>&1 || true; kill -9 -$$ 2>/dev/null"
            )
        }
        None => "kill -9 -$$ 2>/dev/null".to_owned(),
    };
    #[allow(clippy::disallowed_methods)]
    let mut command = Command::new("sh");
    command
        .arg("-c")
        .arg(format!(
            "trap '{trap}' TERM INT; exec 3<&0; \"$@\" <&3 3<&- & pid=$!; exec 3<&- </dev/null; wait $pid"
        ))
        .arg("_")
        .arg(inner.get_program())
        .args(inner.get_args());
    for (key, value) in inner.get_envs() {
        match value {
            Some(value) => command.env(key, value),
            None => command.env_remove(key),
        };
    }
    if let Some(dir) = inner.get_current_dir() {
        command.current_dir(dir);
    }
    command
}

/// What `command` printed when it succeeds within `limit`, run in a scope of
/// its own named for `unit`: a harness takes hundreds of MB, not the worker's
/// service's.
pub fn output(command: Command, unit: &str, limit: Duration) -> Option<String> {
    let mut group = start(command, unit, Stdio::null(), Stdio::piped()).ok()?;
    let stdout = group.child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        stdout.take(MAX_OUTPUT).read_to_string(&mut text).ok()?;
        Some(text)
    });
    let status = group.wait(Instant::now() + limit);
    drop(group);
    let text = reader.join().ok().flatten()?;
    (status == Some(true)).then_some(text)
}

/// Runs `command` as [`output`] does, given `input`, until `done`: its input
/// is held open until then, or until it exits or `limit` passes, then closed,
/// and it has [`CLOSING`] to end by itself. Whether `done` came true.
pub fn until(
    command: Command,
    unit: &str,
    limit: Duration,
    input: &str,
    mut done: impl FnMut() -> bool,
) -> Result<bool> {
    let mut group = start(command, unit, Stdio::piped(), Stdio::null())?;
    let mut stdin = group.child.stdin.take().context("Its input")?;
    // A few bytes, which a pipe takes whole whether or not they are read.
    ensure!(input.len() <= 4096, "Its input is too long");
    stdin.write_all(input.as_bytes())?;
    let deadline = Instant::now() + limit;
    let mut met = done();
    while !met && Instant::now() < deadline && exited(&group.child)?.is_none() {
        std::thread::sleep(LOOK);
        met = done();
    }
    drop(stdin);
    group.wait(Instant::now() + CLOSING);
    Ok(met || done())
}

/// A command that is asked one line after another, and ends as this is dropped.
pub struct Asked {
    stdin: ChildStdin,
    lines: Receiver<String>,
    deadline: Instant,
    _group: ProbeGroup,
}

/// Runs `command` as [`output`] does, to be asked until `limit` passed.
pub fn asked(command: Command, unit: &str, limit: Duration) -> Result<Asked> {
    let mut group = start(command, unit, Stdio::piped(), Stdio::piped())?;
    let stdin = group.child.stdin.take().context("Its input")?;
    let stdout = group.child.stdout.take().context("Its output")?;
    let (tell, lines) = channel();
    std::thread::spawn(move || {
        let printed = BufReader::new(stdout.take(MAX_OUTPUT)).lines();
        for line in printed.map_while(Result::ok) {
            if tell.send(line).is_err() {
                break;
            }
        }
    });
    Ok(Asked {
        stdin,
        lines,
        deadline: Instant::now() + limit,
        _group: group,
    })
}

impl Asked {
    /// Writes `line`, then reads what it prints up to the first line that is
    /// an `answer`, and returns that.
    pub fn ask<T>(&mut self, line: &str, answer: impl Fn(&str) -> Option<T>) -> Result<T> {
        // A few bytes, which a pipe takes whole whether or not they are read.
        ensure!(line.len() <= 4096, "Its input is too long");
        self.stdin.write_all(format!("{line}\n").as_bytes())?;
        loop {
            let left = self.deadline.saturating_duration_since(Instant::now());
            let printed = self.lines.recv_timeout(left).context("It did not answer")?;
            if let Some(answer) = answer(&printed) {
                return Ok(answer);
            }
        }
    }
}

fn start(inner: Command, unit: &str, stdin: Stdio, stdout: Stdio) -> Result<ProbeGroup> {
    // The group wrapper stays outside systemd-run so PR_SET_PDEATHSIG reaches it.
    let scoped = vendetta_instance::own_unit(inner, unit);
    let unit = scope_unit(&scoped);
    let mut command = wrap_for_group(scoped, unit.as_deref());
    command.stdin(stdin).stdout(stdout).stderr(Stdio::null());
    // It ends with the plugin: left running, it writes into the state the worker leaves.
    #[cfg(target_os = "linux")]
    let child = {
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let parent = std::process::id() as libc::pid_t;
        unsafe {
            std::os::unix::process::CommandExt::pre_exec(&mut command, move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0
                    || libc::getppid() != parent
                {
                    return Err(std::io::Error::other("Parent exited"));
                }
                Ok(())
            });
        }
        command.spawn()?
    };
    #[cfg(not(target_os = "linux"))]
    let child = Wrapper::spawn(&mut command)?;
    Ok(ProbeGroup { child, unit })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process_alive(pid: u32) -> bool {
        unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
    }

    fn wait_gone(pid: u32) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if !process_alive(pid) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("process {pid} survived");
    }

    #[test]
    fn timeout_stops_probe_and_its_helper_processes() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("helper.pid");
        let mut command = Command::new("sh");
        command.arg("-c").arg(format!(
            "sleep 30 >/dev/null 2>&1 & echo $! > '{}'; wait",
            pid_file.display()
        ));
        assert!(output(command, "test-probe", Duration::from_millis(250)).is_none());
        let helper: u32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        wait_gone(helper);
    }

    #[test]
    #[ignore]
    fn probe_parent_helper_for_death_test() {
        let pid_file = std::env::var_os("PROBE_TEST_PID_FILE").unwrap();
        let mut command = Command::new("sh");
        command.arg("-c").arg(format!(
            "sleep 30 >/dev/null 2>&1 & echo $! > '{}'; wait",
            std::path::Path::new(&pid_file).display()
        ));
        let _ = output(command, "test-probe", Duration::from_secs(30));
    }

    #[test]
    fn plugin_exit_stops_probe_and_its_helper_processes() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("helper.pid");
        let mut plugin = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "probe::tests::probe_parent_helper_for_death_test",
                "--ignored",
            ])
            .env("PROBE_TEST_PID_FILE", &pid_file)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let helper: u32 = loop {
            if let Ok(text) = std::fs::read_to_string(&pid_file)
                && let Ok(pid) = text.trim().parse()
            {
                break pid;
            }
            assert!(Instant::now() < deadline, "helper did not write its pid");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(process_alive(helper));
        let _ = plugin.kill();
        let _ = plugin.wait();
        wait_gone(helper);
    }

    #[test]
    fn timeout_stops_setsid_helper_in_probe_scope() {
        if !vendetta_instance::scopes_work() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("setsid-helper.pid");
        let mut command = Command::new("sh");
        command.arg("-c").arg(format!(
            "setsid sleep 30 </dev/null >/dev/null 2>&1 & echo $! > '{}'; wait",
            pid_file.display()
        ));
        assert!(output(command, "test-probe", Duration::from_millis(300)).is_none());
        let helper: u32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        wait_gone(helper);
    }

    #[test]
    #[ignore]
    fn probe_parent_setsid_helper_for_death_test() {
        let pid_file = std::env::var_os("PROBE_TEST_PID_FILE").unwrap();
        let mut command = Command::new("sh");
        command.arg("-c").arg(format!(
            "setsid sleep 30 </dev/null >/dev/null 2>&1 & echo $! > '{}'; wait",
            std::path::Path::new(&pid_file).display()
        ));
        let _ = output(command, "test-probe", Duration::from_secs(30));
    }

    #[test]
    fn plugin_exit_stops_setsid_helper_in_probe_scope() {
        if !vendetta_instance::scopes_work() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("setsid-helper.pid");
        let mut plugin = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "probe::tests::probe_parent_setsid_helper_for_death_test",
                "--ignored",
            ])
            .env("PROBE_TEST_PID_FILE", &pid_file)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let helper: u32 = loop {
            if let Ok(text) = std::fs::read_to_string(&pid_file)
                && let Ok(pid) = text.trim().parse()
            {
                break pid;
            }
            assert!(Instant::now() < deadline, "helper did not write its pid");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(process_alive(helper));
        let _ = plugin.kill();
        let _ = plugin.wait();
        wait_gone(helper);
    }

    #[test]
    fn its_input_stays_open_until_done_and_then_closes() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str| dir.path().join(name);
        let command = |script: &str| {
            let mut command = Command::new("sh");
            command.args(["-c", script]).current_dir(dir.path());
            command
        };
        // `closed` is written only once its input ended.
        let said = "read line; echo \"$line\" > got; cat > rest; echo > closed";
        let limit = Duration::from_secs(20);
        let done = until(command(said), "test-probe", limit, "hello\n", || {
            let got = std::fs::read_to_string(file("got")).is_ok_and(|text| text == "hello\n");
            assert!(!file("closed").exists(), "its input closed early");
            got
        });
        assert!(done.unwrap());
        assert!(file("closed").exists());
        // One that ends, or never does it, says so.
        let started = Instant::now();
        assert!(!until(command("exit 3"), "test-probe", limit, "", || false).unwrap());
        assert!(started.elapsed() < limit);
    }

    #[test]
    fn it_is_asked_line_by_line_until_it_ends_or_its_time_passed() {
        let run = |script: &str, limit: Duration| {
            let mut command = Command::new("sh");
            command.args(["-c", script]);
            asked(command, "test-probe", limit).unwrap()
        };
        let is = |wanted: &'static str| move |line: &str| (line == wanted).then_some(());
        let limit = Duration::from_secs(20);
        let echo = "while read line; do echo noise; echo \"got $line\"; done";
        let mut asked = run(echo, limit);
        asked.ask("one", is("got one")).unwrap();
        asked.ask("two", is("got two")).unwrap();
        let started = Instant::now();
        assert!(run("read line", limit).ask("one", is("never")).is_err());
        assert!(started.elapsed() < limit);
        // One that says nothing is gone once it is dropped, with what it started.
        let mut silent = run("sleep 30 & echo $!; wait", Duration::from_millis(500));
        let helper = silent.ask("", |line| line.parse().ok()).unwrap();
        assert!(silent.ask("one", is("never")).is_err());
        drop(silent);
        wait_gone(helper);
    }
}
