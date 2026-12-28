//! What a process the worker supervises hears from it: its control socket,
//! and the signals that end it.
use crate::{Client, Heartbeat};
use anyhow::{Context, Result};
use std::{
    io::{Read, Write},
    os::{fd::AsRawFd, unix::net::UnixStream},
    path::{Path, PathBuf},
    sync::{
        Condvar, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicI32, Ordering},
    },
    time::Duration,
};
use vendetta_protocol::SOCKET_ENV;

pub const HANDOVER_ACK_ENV: &str = "VENDETTA_HANDOVER_ACK";

static TERMINATE: AtomicBool = AtomicBool::new(false);
static STANDBY: AtomicBool = AtomicBool::new(false);
static STOP_AT_ONCE: AtomicBool = AtomicBool::new(false);
/// Whether a SIGTERM came.
static SIGNALS: AtomicBool = AtomicBool::new(false);

/// The socket a signal writes a byte to, for the thread that then wakes every wait.
static SIGNALLED: AtomicI32 = AtomicI32::new(-1);

/// The longest a supervised loop waits with nothing to do, well below a [`Heartbeat`]'s
/// limit. The process being asked to end cuts it short in [`rest`] and in
/// [`Client::next_event`], so no loop wakes to look for that.
pub const QUIET: Duration = Duration::from_secs(30);

/// How often [`rest`] was cut short, and what tells it.
static RESTS: (Mutex<u64>, Condvar) = (Mutex::new(0), Condvar::new());

extern "C" fn on_terminate(_: i32) {
    if SIGNALS.swap(true, Ordering::AcqRel) {
        STOP_AT_ONCE.store(true, Ordering::Release);
    }
    TERMINATE.store(true, Ordering::Release);
    let one = 1u8;
    // SAFETY: write is async-signal-safe, and the nonblocking socket is never closed.
    unsafe {
        libc::write(
            SIGNALLED.load(Ordering::Acquire),
            (&raw const one).cast(),
            1,
        )
    };
}

/// Sleeps `time`, less once this process is asked to end.
pub fn rest(time: Duration) {
    let cut = RESTS.0.lock().unwrap_or_else(PoisonError::into_inner);
    let before = *cut;
    let _ = RESTS
        .1
        .wait_timeout_while(cut, time, |cut| *cut == before && !terminating());
}

/// Ends every wait that [`QUIET`] names.
fn wake_all() {
    *RESTS.0.lock().unwrap_or_else(PoisonError::into_inner) += 1;
    RESTS.1.notify_all();
    crate::client::wake_all();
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

/// What [`terminating`] reads, for a wait that takes a flag.
pub fn terminating_flag() -> &'static AtomicBool {
    &TERMINATE
}

/// Set by the second SIGTERM: a plugin that drains stops at once. One stop is stdin's end and
/// a SIGTERM, in either order, so stdin's end never counts.
pub fn stop_at_once() -> &'static AtomicBool {
    &STOP_AT_ONCE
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

/// Watch for the worker's SIGTERM and for its stdin pipe reaching end of file. Either wakes
/// what waits in [`rest`] and [`Client::next_event`].
pub fn watch_termination() -> Result<()> {
    let (signalled, raise) = UnixStream::pair()?;
    raise.set_nonblocking(true)?;
    signalled.set_nonblocking(true)?;
    crate::client::wakes();
    // Never closed: a signal may come for as long as the process runs.
    SIGNALLED.store(
        std::os::fd::IntoRawFd::into_raw_fd(raise),
        Ordering::Release,
    );
    // SAFETY: the handler only stores to an atomic flag and writes to a socket.
    unsafe {
        unsafe extern "C" {
            fn signal(signum: i32, handler: extern "C" fn(i32)) -> usize;
        }
        signal(15, on_terminate);
    }
    vendetta_instance::Builder::new()
        .name("supervisor-pipe".into())
        .spawn(move || until_ended(&signalled))?;
    Ok(())
}

/// Wakes every wait at each signal and at stdin's end, for as long as the process runs.
fn until_ended(mut signalled: &UnixStream) {
    let mut stdin = libc::STDIN_FILENO;
    let mut buf = [0u8; 64];
    let mut seen = Vec::new();
    loop {
        let polled = |fd| libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // A negative descriptor, stdin's once it ended, is passed over.
        let mut fds = [polled(stdin), polled(signalled.as_raw_fd())];
        // SAFETY: `fds` lives across the call, which is given its length.
        if unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) } < 0 {
            continue;
        }
        // Stdin first: a `standby` written before the signal is known when the loops wake.
        if fds[0].revents != 0 {
            // SAFETY: reads at most `buf.len()` bytes into `buf`.
            match unsafe { libc::read(stdin, buf.as_mut_ptr().cast(), buf.len()) } {
                read @ 1.. => {
                    let take = (64 - seen.len()).min(read as usize);
                    seen.extend_from_slice(&buf[..take]);
                    if seen.windows(7).any(|w| w == b"standby") {
                        STANDBY.store(true, Ordering::Release);
                    }
                }
                -1 if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted => {
                }
                _ => {
                    stdin = -1;
                    TERMINATE.store(true, Ordering::Release);
                    wake_all();
                }
            }
        }
        if fds[1].revents != 0 {
            let _ = signalled.read(&mut buf);
            wake_all();
        }
    }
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
        let _ = client.next_event(QUIET);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{os::unix::net::UnixListener, thread, time::Instant};

    /// Run in a child by `what_a_plugin_waits_in_ends_as_it_is_asked_to_end`: rests, waits for
    /// an event, and says when each wait ended.
    #[test]
    #[ignore]
    fn waiting_child() {
        let Some(path) = vendetta_instance::var_os("VENDETTA_WAITING_CHILD") else {
            return;
        };
        watch_termination().unwrap();
        let client = Client::connect(Path::new(&path), "waiting").unwrap();
        let resting = thread::spawn(|| rest(QUIET));
        println!("it waits");
        assert!(client.next_event(QUIET).unwrap().is_none());
        resting.join().unwrap();
        assert!(terminating());
        println!("ended, standby {}", terminating_standby());
    }

    /// Run in a child by `one_stop_is_never_the_second`: drains once asked to end, until the
    /// second SIGTERM.
    #[test]
    #[ignore]
    fn draining_child() {
        if vendetta_instance::var_os("VENDETTA_DRAINING_CHILD").is_none() {
            return;
        }
        watch_termination().unwrap();
        println!("it runs");
        while !terminating() {
            rest(QUIET);
        }
        // Both signs of the one stop are in: the signal here, stdin's end below.
        while !SIGNALS.load(Ordering::Acquire) {
            thread::yield_now();
        }
        let _ = std::io::stdin().read(&mut [0u8; 1]);
        assert!(!stop_at_once().load(Ordering::Acquire), "cut short");
        println!("it drains");
        while !stop_at_once().load(Ordering::Acquire) {
            thread::yield_now();
        }
        println!("it stopped");
    }

    #[test]
    fn one_stop_is_never_the_second() {
        use std::io::{BufRead, BufReader};
        for round in 0..40 {
            let mut child = vendetta_instance::command(std::env::current_exe().unwrap())
                .args(["--exact", "supervised::tests::draining_child"])
                .args(["--ignored", "--nocapture"])
                .env("VENDETTA_DRAINING_CHILD", "1")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            let mut said = BufReader::new(child.stdout.take().unwrap()).lines();
            let mut says = |what: &str| said.any(|line| line.unwrap().contains(what));
            let pid = child.id() as i32;
            // SAFETY: the child is ours and unreaped.
            let signal = || unsafe { libc::kill(pid, libc::SIGTERM) };
            assert!(says("it runs"));
            // As the supervisor stops it, and the other way round.
            if round % 2 == 0 {
                drop(child.stdin.take());
                signal();
            } else {
                signal();
                drop(child.stdin.take());
            }
            assert!(says("it drains"), "round {round}");
            signal();
            assert!(says("it stopped"), "round {round}");
            assert!(!says("nothing more"));
            assert!(child.wait().unwrap().success());
        }
    }

    #[test]
    fn what_a_plugin_waits_in_ends_as_it_is_asked_to_end() {
        use std::io::{BufRead, BufReader};
        for signal in [true, false] {
            let folder = tempfile::tempdir().unwrap();
            let path = folder.path().join("control.sock");
            let listener = UnixListener::bind(&path).unwrap();
            let core = thread::spawn(move || {
                let (stream, _) = listener.accept().unwrap();
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let hello: serde_json::Value =
                    serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
                let answer = serde_json::json!({"type": "response", "id": hello["id"],
                    "result": {"protocol": vendetta_protocol::PROTOCOL, "tmux_socket": ""}});
                writeln!(&stream, "{answer}").unwrap();
                while lines.next().is_some_and(|line| line.is_ok()) {}
            });
            let mut child = vendetta_instance::command(std::env::current_exe().unwrap())
                .args(["--exact", "supervised::tests::waiting_child"])
                .args(["--ignored", "--nocapture"])
                .env("VENDETTA_WAITING_CHILD", &path)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            let mut said = BufReader::new(child.stdout.take().unwrap()).lines();
            assert!(said.any(|line| line.unwrap().contains("it waits")));
            let asked = Instant::now();
            let mut stdin = child.stdin.take().unwrap();
            if signal {
                // SAFETY: the child is ours and unreaped.
                unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
            } else {
                stdin.write_all(b"standby\n").unwrap();
                drop(stdin);
            }
            // To its end: a test process that cannot write its last lines fails.
            let rest: String = said.map(Result::unwrap).collect();
            assert!(asked.elapsed() < Duration::from_secs(10), "{signal}");
            assert!(rest.contains(&format!("standby {}", !signal)), "{rest}");
            assert!(child.wait().unwrap().success());
            core.join().unwrap();
        }
    }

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
