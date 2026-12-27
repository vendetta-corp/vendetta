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

/// The file a plugin leaves its last error in; see [`last_error`].
pub const LAST_ERROR_ENV: &str = "VENDETTA_LAST_ERROR";
/// More of an error than this is cut: it goes into one line for the owner.
const LAST_ERROR_CHARS: usize = 300;

/// Where the supervisor on the control socket `control` keeps why its plugin `name` last ended
/// by itself: the process it was, then the reason.
pub fn last_error_file(control: &Path, name: &str) -> PathBuf {
    control.with_extension("errors").join(name)
}

/// Why process `pid`, or whichever ran last without one, ended by itself, on one line.
pub fn last_error(file: &Path, pid: Option<u32>) -> Option<String> {
    let text = std::fs::read_to_string(file).ok()?;
    let (by, why) = text.split_once('\n')?;
    (pid.is_none_or(|pid| by == pid.to_string()) && !why.is_empty()).then(|| why.to_owned())
}

/// Keeps why process `pid` ended, or did not start.
pub fn keep_last_error(file: &Path, pid: u32, why: &str) {
    let mut words = why.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some((cut, _)) = words.char_indices().nth(LAST_ERROR_CHARS) {
        words.truncate(cut);
        words.push('…');
    }
    if let Some(folder) = file.parent() {
        let _ = crate::private_state_directory(folder);
    }
    let _ = std::fs::write(file, format!("{pid}\n{words}"));
}

/// Leaves the error this plugin ends on for its supervisor. A program a plugin runs has the
/// same file and may write it too: the supervisor takes only its plugin's own.
pub fn leave_error(error: &anyhow::Error) {
    if let Some(file) = vendetta_instance::var_os(LAST_ERROR_ENV) {
        keep_last_error(Path::new(&file), std::process::id(), &format!("{error:#}"));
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
    fn a_last_error_is_one_short_line_and_its_own_processs() {
        let directory = tempfile::tempdir().unwrap();
        let file = last_error_file(&directory.path().join("notify.sock"), "app");
        assert_eq!(last_error(&file, None), None);
        keep_last_error(
            &file,
            7,
            "Parse config.toml:\n  line 3, unknown field `web`",
        );
        let said = "Parse config.toml: line 3, unknown field `web`".to_owned();
        assert_eq!(last_error(&file, None), Some(said.clone()));
        assert_eq!(last_error(&file, Some(7)), Some(said));
        assert_eq!(last_error(&file, Some(8)), None);
        keep_last_error(&file, 7, &"ж".repeat(1000));
        assert_eq!(last_error(&file, None).unwrap().chars().count(), 301);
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
