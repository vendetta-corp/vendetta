//! A helper program run within bounds: killed with everything it started and
//! reaped when dropped, ended if its owner dies, and its output read without
//! blocking, so a stalled or flooding program never outlives its deadline or
//! its limit, nor leaves a child of its own running.
use anyhow::{Result, anyhow, bail, ensure};
use std::{
    io::{ErrorKind, Read},
    ops::ControlFlow,
    os::fd::AsRawFd,
    process::{Child, ChildStdout},
    thread,
    time::{Duration, Instant},
};

/// A child that is killed and reaped when dropped. Unless it already ended
/// successfully, its process group goes with it: a helper's own children,
/// such as a password manager it called, end with it instead of living on
/// orphaned.
pub struct OwnedChild(pub Child);

impl Drop for OwnedChild {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(status)) if status.success()) {
            // SAFETY: a negative pid names the group the child leads
            // (`exit_with_parent`); a child that leads none matches no group.
            unsafe {
                libc::kill(-(self.0.id() as i32), libc::SIGKILL);
            }
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// End the program if this process dies, where the system supports it, and
/// start it in a process group of its own, which [`OwnedChild`] ends with it.
pub fn exit_with_parent(command: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;
    command.process_group(0);
    #[cfg(target_os = "linux")]
    {
        let parent = std::process::id() as i32;
        unsafe {
            command.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0
                    || libc::getppid() != parent
                {
                    return Err(std::io::Error::other("Owner exited"));
                }
                Ok(())
            });
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = command;
}

/// Makes `pipe` nonblocking, else fails with `error`.
pub fn nonblocking(pipe: &impl AsRawFd, error: &'static str) -> Result<()> {
    let fd = pipe.as_raw_fd();
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    ensure!(
        flags >= 0 && unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } >= 0,
        error
    );
    Ok(())
}

/// What a [`pump`] says when reading fails, when waiting fails, and when the
/// program exits unsuccessfully.
pub struct Failures {
    pub read: &'static str,
    pub wait: &'static str,
    pub exit: &'static str,
}

/// How a [`pump`] reads: its chunk size and how long it sleeps when idle.
pub struct Pace {
    pub chunk: usize,
    pub idle: Duration,
}

/// Reads `stdout`, nonblocking, until the program exits successfully and the
/// pipe ends; with no `stdout`, until it exits. `running` is checked before
/// each read; `take` gets each chunk and may stop early with a value. Idle
/// sleeps never pass `deadline`.
pub fn pump<T>(
    child: &mut Child,
    mut stdout: Option<&mut ChildStdout>,
    pace: Pace,
    deadline: Instant,
    failures: Failures,
    mut running: impl FnMut() -> Result<()>,
    mut take: impl FnMut(&[u8]) -> Result<ControlFlow<T>>,
) -> Result<Option<T>> {
    let mut buffer = vec![0u8; pace.chunk];
    let mut eof = stdout.is_none();
    let mut status = None;
    loop {
        running()?;
        let mut progressed = false;
        if let Some(pipe) = stdout.as_mut().filter(|_| !eof) {
            match pipe.read(&mut buffer) {
                Ok(0) => eof = true,
                Ok(count) => {
                    if let ControlFlow::Break(value) = take(&buffer[..count])? {
                        return Ok(Some(value));
                    }
                    progressed = true;
                }
                Err(error)
                    if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
                Err(_) => bail!(failures.read),
            }
        }
        if status.is_none() {
            status = child.try_wait().map_err(|_| anyhow!(failures.wait))?;
        }
        if let Some(status) = status {
            ensure!(status.success(), failures.exit);
            if eof {
                return Ok(None);
            }
        }
        if !progressed {
            thread::sleep(
                pace.idle
                    .min(deadline.saturating_duration_since(Instant::now())),
            );
        }
    }
}
