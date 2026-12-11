//! What a test starts that would outlive it, ended when the test ends however
//! it ends, SIGKILL included.

use std::ffi::OsStr;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};

/// Runs a command once dropped or once this process ends, however it ends.
/// A watcher in a process group of its own (a test runner kills the test's
/// group) waits for end of file on a pipe only this process holds; the
/// pipe's write end is close-on-exec, so no other child keeps it open.
pub struct OnExit(Option<Child>);

impl OnExit {
    /// Runs `program` with `args` when this guard drops or this process ends.
    pub fn new<S: AsRef<OsStr>>(
        program: impl AsRef<OsStr>,
        args: impl IntoIterator<Item = S>,
    ) -> std::io::Result<Self> {
        let child = Command::new("/bin/sh")
            .args(["-c", "read -r _; exec \"$@\"", "reaper"])
            .arg(program)
            .args(args)
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()?;
        Ok(Self(Some(child)))
    }

    /// Kills the tmux server at `socket`, with its sessions, when this guard
    /// drops or this process ends.
    pub fn tmux(socket: &Path) -> std::io::Result<Self> {
        Self::new(
            "tmux",
            [
                OsStr::new("-S"),
                socket.as_os_str(),
                OsStr::new("kill-server"),
            ],
        )
    }
}

impl Drop for OnExit {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            drop(child.stdin.take());
            let _ = child.wait();
        }
    }
}
