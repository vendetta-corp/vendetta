//! What a process the worker supervises hears from it: its control socket,
//! and the signals that end it.
use crate::{Client, Heartbeat};
use anyhow::{Context, Result};
use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};
use vendetta_protocol::SOCKET_ENV;

pub const HANDOVER_ACK_ENV: &str = "VENDETTA_HANDOVER_ACK";

static TERMINATE: AtomicBool = AtomicBool::new(false);
static STANDBY: AtomicBool = AtomicBool::new(false);

extern "C" fn on_terminate(_: i32) {
    TERMINATE.store(true, Ordering::Release);
}

/// Whether the worker asked this plugin to end: SIGTERM, or its stdin closed.
pub fn terminating() -> bool {
    TERMINATE.load(Ordering::Acquire)
}

/// Whether the supervisor asked this plugin to stand down without a replacement
/// starting (for example, `elsewhere` or `enabled = false`).
pub fn terminating_standby() -> bool {
    STANDBY.load(Ordering::Acquire)
}

/// Clears the termination flag so a second signal can interrupt a draining loop.
pub fn reset_termination() {
    TERMINATE.store(false, Ordering::Release);
}

/// Exposes the termination atomic flag for poll/handover loops that must stop
/// on a second `SIGTERM`.
pub fn terminating_flag() -> &'static AtomicBool {
    &TERMINATE
}

/// Notifies the supervisor that this plugin has stopped accepting and is ready
/// to hand over its listeners while draining in-flight requests.
pub fn handover_ack() {
    let Some(path) = vendetta_instance::var_os(HANDOVER_ACK_ENV) else {
        return;
    };
    acknowledge(&PathBuf::from(path));
}

/// Stays until the supervisor closes, which it does as soon as it has read:
/// macOS names no peer that has gone, and one it can't name it passes over.
fn acknowledge(path: &Path) {
    let bound = Some(Duration::from_secs(2));
    if let Ok(mut stream) = UnixStream::connect(path) {
        let _ = stream.set_write_timeout(bound);
        let _ = stream.set_read_timeout(bound);
        if stream.write_all(&[1]).is_ok() {
            let _ = stream.read(&mut [0u8; 1]);
        }
    }
}

impl Heartbeat {
    /// A turn of a supervised main loop: false once the worker asks the
    /// process to end; otherwise beats, and fails once the control
    /// connection closed, so the supervisor restarts it.
    pub fn running(&self, client: &Client) -> Result<bool> {
        if terminating() {
            return Ok(false);
        }
        self.beat();
        anyhow::ensure!(!client.closed(), "Control connection closed");
        Ok(true)
    }
}

/// Watch for the worker's SIGTERM and for its stdin pipe reaching end of file.
pub fn watch_termination() -> Result<()> {
    // SAFETY: the handler only stores to an atomic flag.
    unsafe {
        unsafe extern "C" {
            fn signal(signum: i32, handler: extern "C" fn(i32)) -> usize;
        }
        signal(15, on_terminate);
    }
    vendetta_instance::Builder::new()
        .name("supervisor-pipe".into())
        .spawn(|| {
            let mut stdin = std::io::stdin();
            let mut buf = [0u8; 64];
            let mut seen = Vec::new();
            loop {
                match stdin.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => {
                        if seen.len() < 64 {
                            let take = (64 - seen.len()).min(read);
                            seen.extend_from_slice(&buf[..take]);
                            if seen.windows(7).any(|w| w == b"standby") {
                                STANDBY.store(true, Ordering::Release);
                            }
                        }
                    }
                }
            }
            TERMINATE.store(true, Ordering::Release);
        })?;
    Ok(())
}

/// The control socket the worker passed to this plugin.
pub fn control_socket() -> Result<PathBuf> {
    vendetta_instance::var_os(SOCKET_ENV)
        .map(PathBuf::from)
        .with_context(|| format!("{SOCKET_ENV} is not set; this plugin is started by the worker"))
}

/// The file a plugin leaves the error it ends on in; see [`take_last_error`].
pub const LAST_ERROR_ENV: &str = "VENDETTA_LAST_ERROR";
/// More of an error than this is cut: it goes into one line for the owner.
const LAST_ERROR_CHARS: usize = 300;
/// How much of the file is read: a plugin may write anything there.
const LAST_ERROR_BYTES: u64 = 4096;

/// Where plugin `name` of the supervisor on the control socket `control` leaves its error:
/// its process ID, a new line and the reason.
pub fn last_error_file(control: &Path, name: &str) -> PathBuf {
    control.with_extension("errors").join(name)
}

/// The error process `pid` left in `file` as it ended, which goes. A program the plugin ran
/// has the same file: what another process wrote counts for nothing.
pub fn take_last_error(file: &Path, pid: u32) -> Option<String> {
    let left = read_last_error(file);
    let _ = std::fs::remove_file(file);
    let (by, why) = left.as_deref()?.split_once('\n')?;
    (by == pid.to_string())
        .then(|| error_line(why))
        .filter(|why| !why.is_empty())
}

/// The start of `file`, if it is a file: a pipe there would hold whoever opens it.
fn read_last_error(file: &Path) -> Option<String> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(file)
        .ok()?;
    let mut text = Vec::new();
    file.metadata().ok().filter(std::fs::Metadata::is_file)?;
    file.take(LAST_ERROR_BYTES).read_to_end(&mut text).ok()?;
    Some(String::from_utf8_lossy(&text).into_owned())
}

/// `why` on one short line, without control characters.
pub fn error_line(why: &str) -> String {
    let words = why.split(|letter: char| letter.is_whitespace() || letter.is_control());
    let words: Vec<_> = words.filter(|word| !word.is_empty()).collect();
    let mut line = words.join(" ");
    if let Some((cut, _)) = line.char_indices().nth(LAST_ERROR_CHARS) {
        line.truncate(cut);
        line.push('…');
    }
    line
}

/// Leaves the error this plugin ends on for its supervisor.
pub fn leave_error(error: &anyhow::Error) {
    if let Some(file) = vendetta_instance::var_os(LAST_ERROR_ENV) {
        let why = error_line(&format!("{error:#}"));
        let _ = std::fs::write(file, format!("{}\n{why}", std::process::id()));
    }
}

/// Runs `run` as a binary's `main`: an error is printed after `label`, left for the
/// supervisor and exits with status 1.
pub fn run_main(label: &str, run: impl FnOnce() -> Result<()>) {
    if let Err(error) = run() {
        eprintln!("{label}: {error:#}");
        leave_error(&error);
        std::process::exit(1);
    }
}

/// Exit on any panic and watch for the worker ending this plugin.
pub fn supervise() -> Result<()> {
    crate::exit_on_panic();
    watch_termination()
}

/// A plugin another worker serves for this one: reported unavailable, it
/// says why in `notice` and idles until the worker ends it.
pub fn idle(client: &Client, heartbeat: &Heartbeat, notice: &str) -> Result<()> {
    client.call("report_health", serde_json::json!({"state": "unavailable"}))?;
    eprintln!("{notice}");
    while !terminating() && !client.closed() {
        heartbeat.beat();
        thread::sleep(Duration::from_secs(1));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{os::unix::net::UnixListener, time::Instant};

    #[test]
    fn a_last_error_is_one_short_line_of_its_own_process_and_read_once() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("app");
        let left = |text: &[u8]| {
            std::fs::write(&file, text).unwrap();
            let taken = take_last_error(&file, 7);
            assert!(!file.exists());
            taken
        };
        assert_eq!(take_last_error(&file, 7), None);
        assert_eq!(
            left(b"7\nParse config.toml:\n  line 3, \x1b[31munknown\x07 field `web`\n").as_deref(),
            Some("Parse config.toml: line 3, [31munknown field `web`")
        );
        for nothing in [&b"8\nanother's"[..], b"7\n\x1b\n", b"7", b"", b"\xff\xff"] {
            assert_eq!(left(nothing), None);
        }
        let long = format!("7\n{}", "ж\n".repeat(10_000_000));
        assert_eq!(left(long.as_bytes()).unwrap().chars().count(), 301);
    }

    #[test]
    fn what_is_no_file_holds_nobody_and_goes() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("app");
        let path = std::ffi::CString::new(file.to_str().unwrap()).unwrap();
        // SAFETY: a path that lives across the call.
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
        assert_eq!(take_last_error(&file, 7), None);
        assert!(!file.exists());
        let other = directory.path().join("other");
        std::fs::write(&other, "7\nelsewhere").unwrap();
        std::os::unix::fs::symlink(&other, &file).unwrap();
        assert_eq!(take_last_error(&file, 7), None);
        assert!(!file.exists() && other.exists());
    }

    #[test]
    fn a_stopping_plugin_waits_to_be_heard_and_no_longer() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("ack");
        let listener = UnixListener::bind(&path).unwrap();
        let said = thread::spawn(move || acknowledge(&path));
        // A supervisor busy elsewhere: one that did not wait ends meanwhile.
        let began = Instant::now();
        while !said.is_finished() && began.elapsed() < Duration::from_millis(200) {
            thread::yield_now();
        }
        let (mut stream, _) = listener.accept().unwrap();
        assert_eq!(
            crate::process::peer(&stream).unwrap().1,
            crate::process::uid()
        );
        stream.read_exact(&mut [0u8; 1]).unwrap();
        assert!(!said.is_finished());
        let heard = Instant::now();
        drop(stream);
        said.join().unwrap();
        assert!(heard.elapsed() < Duration::from_secs(1));
    }
}
