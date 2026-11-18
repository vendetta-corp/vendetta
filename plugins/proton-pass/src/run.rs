//! Runs one program to its end within a deadline: argv and environment
//! exactly as given (no shell, no inherited variables), a payload on stdin,
//! and stdout and stderr captured in memory with bounds. Nothing here logs or
//! keeps what a program printed; its output and the payload are zeroed when
//! dropped.

use std::{
    ffi::OsString,
    io::{ErrorKind, Read, Write},
    os::fd::AsRawFd,
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};
use zeroize::{Zeroize, Zeroizing};

/// What stderr is kept to, for telling failures apart; the rest is read and dropped.
const STDERR_KEPT: usize = 16 * 1024;
const POLL: Duration = Duration::from_millis(10);

pub struct Output {
    pub success: bool,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl Output {
    /// Stdout and stderr together, lowercased, for an allowlisted classifier
    /// alone: never shown, logged, or passed on.
    pub fn diagnostic(&self) -> Zeroizing<String> {
        let mut text = Zeroizing::new(String::from_utf8_lossy(&self.stderr).to_lowercase());
        text.push('\n');
        text.push_str(&String::from_utf8_lossy(&self.stdout).to_lowercase());
        text
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        self.stdout.zeroize();
        self.stderr.zeroize();
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    /// The program could not be started (missing, not executable).
    Start,
    TimedOut,
    Stopped,
    /// Stdout went past its bound; the program was killed.
    TooLarge,
    Io,
}

/// A program to run: its argv and its whole environment.
pub struct Run<'a> {
    pub argv: &'a [OsString],
    pub env: &'a [(OsString, OsString)],
    pub stdin: Option<&'a [u8]>,
    pub stdout_limit: usize,
    pub deadline: Instant,
    pub stop: &'a AtomicBool,
}

pub fn run(spec: Run<'_>) -> Result<Output, Failure> {
    let (program, args) = spec.argv.split_first().ok_or(Failure::Start)?;
    let mut command = Command::new(program);
    command
        .args(args)
        .env_clear()
        .envs(spec.env.iter().map(|(key, value)| (key, value)))
        .stdin(if spec.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        let parent = std::process::id() as i32;
        // SAFETY: prctl and getppid are async-signal-safe.
        unsafe {
            command.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0
                    || libc::getppid() != parent
                {
                    return Err(std::io::Error::other("The plugin exited"));
                }
                Ok(())
            });
        }
    }
    if expired(&spec) {
        return Err(Failure::TimedOut);
    }
    let mut child = command.spawn().map_err(|_| Failure::Start)?;
    let result = collect(&mut child, &spec);
    if result.is_err() {
        let _ = child.kill();
    }
    let _ = child.wait();
    result
}

fn expired(spec: &Run<'_>) -> bool {
    Instant::now() >= spec.deadline
}

fn nonblocking(fd: i32) -> Result<(), Failure> {
    // SAFETY: fcntl on a pipe this process owns.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(Failure::Io);
    }
    Ok(())
}

/// Reads what is there now: `Ok(true)` at end of file.
fn drain(
    pipe: &mut impl Read,
    into: &mut Vec<u8>,
    limit: usize,
    keep_past_limit: bool,
) -> Result<bool, Failure> {
    let mut buffer = Zeroizing::new([0u8; 8192]);
    loop {
        match pipe.read(&mut buffer[..]) {
            Ok(0) => return Ok(true),
            Ok(count) => {
                let room = limit.saturating_sub(into.len());
                if count > room && !keep_past_limit {
                    return Err(Failure::TooLarge);
                }
                // Never grown past its first room: no copy is left behind unzeroed.
                if !keep_past_limit && limit <= 64 * 1024 && into.capacity() < limit {
                    into.reserve_exact(limit - into.len());
                }
                into.extend_from_slice(&buffer[..count.min(room)]);
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) if error.kind() == ErrorKind::WouldBlock => return Ok(false),
            Err(_) => return Err(Failure::Io),
        }
    }
}

fn collect(child: &mut Child, spec: &Run<'_>) -> Result<Output, Failure> {
    // The payload goes in on its own thread, so a program that prints before
    // reading all of it cannot stall both sides; it ends with the pipe.
    let writer = match (child.stdin.take(), spec.stdin) {
        (Some(mut pipe), Some(payload)) => {
            let payload = Zeroizing::new(payload.to_vec());
            Some(
                thread::Builder::new()
                    .name("pass-cli-stdin".into())
                    .spawn(move || {
                        let _ = pipe.write_all(&payload);
                    })
                    .map_err(|_| Failure::Io)?,
            )
        }
        _ => None,
    };
    let mut stdout = child.stdout.take().ok_or(Failure::Io)?;
    let mut stderr = child.stderr.take().ok_or(Failure::Io)?;
    nonblocking(stdout.as_raw_fd())?;
    nonblocking(stderr.as_raw_fd())?;
    let mut output = Output {
        success: false,
        stdout: Vec::new(),
        stderr: Vec::new(),
    };
    let (mut out_done, mut err_done, mut status) = (false, false, None);
    loop {
        if spec.stop.load(Ordering::Acquire) {
            return Err(Failure::Stopped);
        }
        if expired(spec) {
            return Err(Failure::TimedOut);
        }
        if !out_done {
            out_done = drain(&mut stdout, &mut output.stdout, spec.stdout_limit, false)?;
        }
        if !err_done {
            err_done = drain(&mut stderr, &mut output.stderr, STDERR_KEPT, true)?;
        }
        if status.is_none() {
            status = child.try_wait().map_err(|_| Failure::Io)?;
        }
        if let Some(status) = status
            && out_done
            && err_done
        {
            output.success = status.success();
            break;
        }
        thread::sleep(POLL.min(spec.deadline.saturating_duration_since(Instant::now())));
    }
    if let Some(writer) = writer {
        let _ = writer.join();
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(script: &str) -> Vec<OsString> {
        vec!["/bin/sh".into(), "-c".into(), script.into()]
    }

    fn spec<'a>(argv: &'a [OsString], stdin: Option<&'a [u8]>, stop: &'a AtomicBool) -> Run<'a> {
        Run {
            argv,
            env: &[],
            stdin,
            stdout_limit: 64,
            deadline: Instant::now() + Duration::from_secs(5),
            stop,
        }
    }

    #[test]
    fn captures_output_payload_and_status_with_no_inherited_environment() {
        let stop = AtomicBool::new(false);
        let argv = sh("cat; echo \"[$HOME]\" >&2; exit 3");
        let output = run(spec(&argv, Some(b"payload"), &stop)).unwrap();
        assert!(!output.success);
        assert_eq!(output.stdout, b"payload");
        assert_eq!(output.stderr, b"[]\n");
        let argv = sh("printf ok");
        assert!(run(spec(&argv, None, &stop)).unwrap().success);
    }

    #[test]
    fn bounds_stdout_time_and_stop() {
        let stop = AtomicBool::new(false);
        let argv = sh("head -c 65 /dev/zero");
        assert_eq!(run(spec(&argv, None, &stop)).err(), Some(Failure::TooLarge));
        let argv = sh("sleep 5");
        let mut slow = spec(&argv, None, &stop);
        slow.deadline = Instant::now() + Duration::from_millis(200);
        let started = Instant::now();
        assert_eq!(run(slow).err(), Some(Failure::TimedOut));
        assert!(started.elapsed() < Duration::from_secs(2));
        let stopped = AtomicBool::new(true);
        assert_eq!(
            run(spec(&argv, None, &stopped)).err(),
            Some(Failure::Stopped)
        );
        let missing = vec![OsString::from("/nonexistent/pass-cli")];
        assert_eq!(run(spec(&missing, None, &stop)).err(), Some(Failure::Start));
    }

    #[test]
    fn a_large_payload_and_noisy_stderr_do_not_stall() {
        let stop = AtomicBool::new(false);
        let argv = sh("head -c 300000 /dev/zero >&2; wc -c");
        let payload = vec![b'x'; 200_000];
        let mut big = spec(&argv, Some(&payload), &stop);
        big.stdout_limit = 64;
        let output = run(big).unwrap();
        assert!(output.success);
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "200000");
        assert_eq!(output.stderr.len(), STDERR_KEPT);
    }
}
