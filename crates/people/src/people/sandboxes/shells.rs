//! Shells a host opened in a sandbox (`vendetta sandbox shell`, `login`): each
//! a terminal the runtime made inside for a command on the host's. A runtime
//! leaves what runs there when the host's end is cut, so each carries a tag
//! ([`SHELL_ENV`]), in the host's command line as in its own environment, and
//! the link hangs up those whose command is gone, as it reaps attach panes.
//!
//! Only what is still on such a shell's terminal goes with it, as when any
//! terminal closes: a server it started, or what runs under `nohup`, stays.

use super::{SHELL_ENV, link::Link, report::Op};
use serde_json::Value;
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};
use vendetta_protocol_rt::process::{self, Pinned};

/// How long what was hung up has to end before it is killed.
const GRACE: Duration = Duration::from_secs(5);
/// The most tags read from one sandbox.
const MAX_TAGS: usize = 64;

/// Inside: each process that entered this sandbox from its host with a tag.
fn shells() -> impl Iterator<Item = (u32, String)> {
    process::table()
        .into_iter()
        .filter_map(|(pid, (parent, _))| {
            if pid == 1 || !super::report::from_outside(parent) {
                return None;
            }
            Some((pid, tag_in(&process::environment(pid)?)?))
        })
}

fn tag_in(environment: &[u8]) -> Option<String> {
    let marker = format!("{SHELL_ENV}=");
    environment
        .split(|byte| *byte == 0)
        .find_map(|entry| entry.strip_prefix(marker.as_bytes()))
        .map(|tag| String::from_utf8_lossy(tag).into_owned())
}

/// Inside: the tags of the shells open now.
pub(super) fn open() -> BTreeSet<String> {
    shells().map(|(_, tag)| tag).collect()
}

/// Inside: ends the shells with these tags, and what is on their terminals.
pub(super) fn hang_up(tags: &[String]) {
    end(shells()
        .filter(|(_, tag)| tags.contains(tag))
        .map(|(shell, _)| shell));
}

/// Hangs up each of `shells` with what is on its terminal, and kills after
/// [`GRACE`] what neither ended nor ignores that.
fn end(shells: impl Iterator<Item = u32>) {
    let ended: Vec<(u32, Pinned)> = shells
        .flat_map(on_terminal_of)
        .filter_map(|pid| Some((pid, Pinned::pin(pid).ok()?)))
        .collect();
    for (_, process) in &ended {
        let _ = process.hang_up();
    }
    let end = Instant::now() + vendetta_protocol::deadline("SHELL_GRACE", GRACE);
    vendetta_instance::spawn(move || {
        for (pid, process) in ended {
            let left = end.saturating_duration_since(Instant::now());
            if !process.wait(left).unwrap_or(true) && !ignores_hang_up(pid) {
                let _ = process.kill();
            }
        }
    });
}

/// `shell` and every process with its controlling terminal.
fn on_terminal_of(shell: u32) -> Vec<u32> {
    let Some(terminal) = process::controlling_terminal(shell) else {
        return vec![shell];
    };
    process::table()
        .into_keys()
        .filter(|pid| *pid == shell || process::controlling_terminal(*pid) == Some(terminal))
        .collect()
}

/// Whether `pid` ignores SIGHUP, as `nohup` has it: it is to outlive its terminal.
fn ignores_hang_up(pid: u32) -> bool {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
    status
        .lines()
        .find_map(|line| line.strip_prefix("SigIgn:"))
        .and_then(|mask| u64::from_str_radix(mask.trim(), 16).ok())
        .is_some_and(|mask| mask & (1 << (libc::SIGHUP - 1)) != 0)
}

/// On the host: hangs up the shells in `link`'s sandbox whose commands here
/// are gone. An attached sandbox's are its own host's to look for.
pub(super) fn reap(link: &Link) {
    if link.sandbox.attached {
        return;
    }
    let Ok(open) = link.op(Op::Shells) else {
        return;
    };
    let open: Vec<&str> = open["tags"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .take(MAX_TAGS)
        .collect();
    if open.is_empty() {
        return;
    }
    let commands: Vec<Vec<u8>> = process::table()
        .into_keys()
        .filter_map(process::command_line)
        .collect();
    let tags = gone(&open, &commands);
    if !tags.is_empty() {
        let _ = link.op(Op::HangUp { tags });
    }
}

/// Those of `tags` that no command line here carries.
fn gone(tags: &[&str], commands: &[Vec<u8>]) -> Vec<String> {
    tags.iter()
        .filter(|tag| {
            let marker = format!("{SHELL_ENV}={tag}").into_bytes();
            !commands.iter().any(|command| {
                command
                    .windows(marker.len())
                    .any(|part| part == marker.as_slice())
            })
        })
        .map(|tag| (*tag).to_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tag_is_read_where_the_runtime_puts_it() {
        assert_eq!(
            tag_in(b"LANG=C.UTF-8\0VENDETTA_SHELL=a1\0HOME=/home/agent\0").as_deref(),
            Some("a1")
        );
        assert_eq!(tag_in(b"NOT_VENDETTA_SHELL=a1\0"), None);
    }

    /// A runtime's own command, one through SSH in one quoted argument, and
    /// one of an attached Vendetta's keep their shells; any other is gone.
    #[test]
    fn a_shell_is_gone_once_no_command_here_carries_its_tag() {
        let commands = [
            b"podman\0exec\0--env=VENDETTA_SHELL=a1\0box\0bash\0".to_vec(),
            b"ssh\0host\0'podman' 'exec' '--env=VENDETTA_SHELL=b2' 'box' 'bash'\0".to_vec(),
        ];
        assert_eq!(gone(&["a1", "b2", "c3"], &commands), ["c3"]);
    }

    /// A shell on a terminal of its own that outlives its host's end: it goes,
    /// with what it left running there and what does not end when told to;
    /// what was to outlive its terminal stays.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_shell_ends_with_what_is_on_its_terminal_and_nothing_else() {
        use std::os::{fd::FromRawFd, unix::process::CommandExt};
        let instance = vendetta_instance::Instance::new("shells");
        instance.set_var("VENDETTA_TEST_SHELL_GRACE_MS", "200");
        let dir = tempfile::tempdir().unwrap();
        let (mut near, mut far) = (0, 0);
        // SAFETY: openpty only writes the two new descriptors, owned from here on.
        let (_near, far) = unsafe {
            let none = std::ptr::null_mut();
            let made = libc::openpty(&mut near, &mut far, none, none.cast(), none.cast());
            assert_eq!(made, 0, "{}", std::io::Error::last_os_error());
            (
                std::os::fd::OwnedFd::from_raw_fd(near),
                std::os::fd::OwnedFd::from_raw_fd(far),
            )
        };
        let mut shell = std::process::Command::new("sh");
        shell
            .args([
                "-c",
                "sleep 60 & echo $! > plain
                 sh -c 'trap : HUP; echo $$ > stubborn; while :; do sleep 1; done' &
                 nohup sleep 60 > /dev/null 2>&1 & echo $! > nohup
                 setsid sleep 60 & echo $! > setsid
                 while [ ! -s stubborn ]; do sleep 0.01; done
                 touch ready
                 while :; do wait; done",
            ])
            .current_dir(dir.path());
        let terminal = std::os::fd::AsRawFd::as_raw_fd(&far);
        // SAFETY: login_tty is setsid, ioctl, dup2 and close.
        unsafe {
            shell.pre_exec(move || match libc::login_tty(terminal) {
                0 => Ok(()),
                _ => Err(std::io::Error::last_os_error()),
            })
        };
        let mut shell = shell.spawn().unwrap();
        let end_by = Instant::now() + Duration::from_secs(20);
        let pid = |name: &str| {
            let text = std::fs::read_to_string(dir.path().join(name)).unwrap();
            text.trim().parse::<u32>().unwrap()
        };
        while !dir.path().join("ready").exists() {
            assert!(Instant::now() < end_by, "the shell never started");
            std::thread::sleep(Duration::from_millis(10));
        }
        let gone = ["plain", "stubborn"].map(|name| Pinned::pin(pid(name)).unwrap());
        let kept = ["nohup", "setsid"].map(|name| Pinned::pin(pid(name)).unwrap());
        // Each is its own program by now, past what its shell set up for it.
        while !ignores_hang_up(pid("nohup"))
            || process::controlling_terminal(pid("setsid")).is_some()
        {
            assert!(Instant::now() < end_by, "nohup or setsid never ran");
            std::thread::sleep(Duration::from_millis(10));
        }

        instance.run(|| end([shell.id()].into_iter()));
        let left = || end_by.saturating_duration_since(Instant::now());
        for process in &gone {
            assert!(process.wait(left()).unwrap(), "left on its terminal");
        }
        shell.wait().unwrap();
        for process in &kept {
            assert!(!process.wait(Duration::from_millis(300)).unwrap(), "ended");
            process.kill().unwrap();
        }
    }
}
