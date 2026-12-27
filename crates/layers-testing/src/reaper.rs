//! What a test starts or makes that would outlive it, ended or removed when the
//! test ends however it ends, SIGKILL included.

use std::ffi::OsStr;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Mutex;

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

/// Reads folders, a line each, until this process has ended, then removes them, but no volume
/// mounted in one: again after a second if something the test left was still writing there.
const REMOVER: &str = "while IFS= read -r folder; do set -- \"$@\" \"$folder\"; done; \
    rm -rf \"$0\" -- \"$@\" || { sleep 1; rm -rf \"$0\" -- \"$@\"; }";
const ONE_DEVICE: &str = if cfg!(target_os = "macos") {
    "-x"
} else {
    "--one-file-system"
};

/// Removes `folder` once this process ends, however it ends. A `TempDir` alone
/// stays when no destructor runs: when the test is killed, and when a worker or
/// coordinator in its process ends it at the first panic (`exit_on_panic`).
/// One watcher, as [`OnExit`]'s, serves every folder of the process.
pub fn remove_at_end(folder: &Path) -> std::io::Result<()> {
    static WATCHER: Mutex<Option<ChildStdin>> = Mutex::new(None);
    let mut watcher = WATCHER.lock().unwrap_or_else(|broken| broken.into_inner());
    if watcher.is_none() {
        let mut child = Command::new("/bin/sh")
            .args(["-c", REMOVER, ONE_DEVICE])
            // Without tests/slot's marks, by which it would be ended at work.
            .env_remove("VENDETTA_TEST_RUN")
            .env_remove("VENDETTA_TEST_OWNER")
            .current_dir("/")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()?;
        *watcher = child.stdin.take();
    }
    let line = [folder.as_os_str().as_bytes(), b"\n"].concat();
    watcher.as_mut().expect("spawned").write_all(&line)
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    /// In a process of its own: names two folders, one then dropped, and ends as told.
    #[test]
    fn a_process_with_folders() {
        let Some(end) = std::env::var_os("VENDETTA_TEST_FOLDERS_END") else {
            return;
        };
        drop(crate::tempdir().unwrap());
        let kept = crate::tempdir().unwrap();
        std::fs::create_dir_all(kept.path().join("state/vendetta")).unwrap();
        println!("\nfolder {}", kept.path().display());
        if end == "exit" {
            std::process::exit(101);
        }
        // sleep-ok: its test kills it.
        std::thread::sleep(Duration::from_secs(60));
    }

    #[test]
    fn a_folder_goes_with_its_process_however_that_ends() {
        for end in ["exit", "kill"] {
            let mut child = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "reaper::tests::a_process_with_folders"])
                .arg("--nocapture")
                .env("VENDETTA_TEST_FOLDERS_END", end)
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let folder = BufReader::new(child.stdout.take().unwrap())
                .lines()
                .find_map(|line| Some(line.unwrap().strip_prefix("folder ")?.to_owned()))
                .unwrap();
            if end == "kill" {
                assert!(Path::new(&folder).exists());
                child.kill().unwrap();
            }
            child.wait().unwrap();
            let deadline = Instant::now() + Duration::from_secs(20);
            while Path::new(&folder).exists() {
                assert!(Instant::now() < deadline, "{folder} stayed after {end}");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    /// On macOS alone, where a user may mount a volume.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_volume_mounted_in_a_folder_keeps_its_files() {
        let hdiutil = |args: &[&str], paths: &[&Path]| {
            let mut command = Command::new("hdiutil");
            let done = command.args(args).args(paths).output().unwrap();
            assert!(done.status.success(), "{done:?}");
        };
        let place = crate::tempdir().unwrap();
        let (folder, image) = (place.path().join("made"), place.path().join("v.dmg"));
        let volume = folder.join("volume");
        std::fs::create_dir_all(&volume).unwrap();
        std::fs::write(folder.join("left"), "").unwrap();
        let create = ["create", "-size", "4m", "-fs", "HFS+", "-volname", "vt"];
        hdiutil(&create, &[&image]);
        hdiutil(&["attach", "-nobrowse", "-mountpoint"], &[&volume, &image]);
        std::fs::write(volume.join("kept"), "").unwrap();
        let mut remover = Command::new("/bin/sh")
            .args(["-c", super::REMOVER, super::ONE_DEVICE])
            .stdin(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let line = format!("{}\n", folder.display());
        std::io::Write::write_all(&mut remover.stdin.take().unwrap(), line.as_bytes()).unwrap();
        remover.wait().unwrap();
        let kept = volume.join("kept").exists();
        hdiutil(&["detach", "-force"], &[&volume]);
        assert!(kept, "the files of a mounted volume were removed");
        assert!(!folder.join("left").exists());
    }
}
