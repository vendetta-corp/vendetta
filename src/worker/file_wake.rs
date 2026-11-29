//! Wakes the worker's file loop when a watched directory changes, so a
//! transcript line or a status record is seen as it is written rather than
//! at the loop's next tick. On Linux this is inotify; elsewhere, or when
//! inotify is unavailable, the loop keeps its tick alone.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// What wakes the loop early: directories it watches, each watched once.
pub(crate) struct Wake {
    #[cfg(target_os = "linux")]
    inner: Option<linux::Inotify>,
}

impl Wake {
    pub(crate) fn new() -> Self {
        Self {
            #[cfg(target_os = "linux")]
            inner: linux::Inotify::new(),
        }
    }

    /// Wakes only for a change to a file named `name` in a watched directory.
    pub(crate) fn named(name: &str) -> Self {
        #[cfg(target_os = "linux")]
        let inner = linux::Inotify::new().map(|inner| inner.only(name));
        #[cfg(not(target_os = "linux"))]
        let _ = name;
        Self {
            #[cfg(target_os = "linux")]
            inner,
        }
    }

    /// Watches exactly these directories: new ones are added, gone ones
    /// dropped. A directory that cannot be watched only waits for the tick.
    pub(crate) fn watch(&mut self, directories: &HashSet<PathBuf>) {
        #[cfg(target_os = "linux")]
        if let Some(inner) = self.inner.as_mut() {
            inner.watch(directories);
        }
        #[cfg(not(target_os = "linux"))]
        let _ = directories;
    }

    fn watching(&self, directory: &Path) -> bool {
        #[cfg(target_os = "linux")]
        if let Some(inner) = self.inner.as_ref() {
            return inner.watches.contains_key(directory);
        }
        let _ = directory;
        false
    }

    /// Whether `directory` changed since last asked, without waiting; always
    /// when it is not watched.
    fn changed(&mut self, directory: &Path) -> bool {
        #[cfg(target_os = "linux")]
        if let Some(inner) = self.inner.as_mut() {
            // Drained first: a watch the kernel dropped is forgotten.
            let seen = inner.drain();
            return seen || !inner.watches.contains_key(directory);
        }
        let _ = directory;
        true
    }

    /// Sleeps until `deadline`, or until a watched directory changes, but
    /// never past `deadline` nor before `earliest`: changes until then are
    /// one wake, so a burst of writes is one pass of the loop.
    /// Whether a change woke it.
    pub(crate) fn sleep(&mut self, earliest: Instant, deadline: Instant) -> bool {
        #[cfg(target_os = "linux")]
        if let Some(inner) = self.inner.as_mut() {
            loop {
                if !inner.wait(deadline) {
                    return false;
                }
                // A wake for one file sleeps on through every other file's
                // change: the state folder's records are rewritten many
                // times a second, and each woke the notification loop.
                if inner.is_named() && !inner.drain() {
                    continue;
                }
                sleep_until(earliest.min(deadline));
                return inner.drain() || inner.is_named();
            }
        }
        let _ = earliest;
        sleep_until(deadline);
        false
    }
}

/// The longest a watched directory goes unread: a change inotify does not
/// report (a file's time set alone) is seen within it.
const BACKSTOP: Duration = Duration::from_secs(10);

/// Whether one directory may have changed, so a caller reads it again only
/// then rather than on every pass.
#[derive(Default)]
pub(crate) struct Changes {
    wake: Option<Wake>,
    directory: PathBuf,
    read: Option<Instant>,
}

impl Changes {
    /// Whether `directory` may have changed since the last call that said
    /// so: on the first, whenever a change was seen in it, when it cannot be
    /// watched (it does not exist yet), and at least every [`BACKSTOP`].
    pub(crate) fn maybe(&mut self, directory: &Path) -> bool {
        if self.directory != directory {
            *self = Self {
                directory: directory.to_owned(),
                ..Self::default()
            };
        }
        let wake = self.wake.get_or_insert_with(Wake::new);
        // A watch just added saw nothing written before it.
        let before = wake.watching(directory);
        wake.watch(&HashSet::from([directory.to_owned()]));
        let seen = wake.changed(directory) || !before;
        if seen || self.read.is_none_or(|at| at.elapsed() >= BACKSTOP) {
            self.read = Some(Instant::now());
            return true;
        }
        false
    }
}

fn sleep_until(at: Instant) {
    let left = at.saturating_duration_since(Instant::now());
    if left > Duration::ZERO {
        std::thread::sleep(left);
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::{
        collections::{HashMap, HashSet},
        ffi::CString,
        os::{
            fd::{AsRawFd, FromRawFd, OwnedFd},
            unix::ffi::OsStrExt,
        },
        path::PathBuf,
        time::Instant,
    };

    /// A file written, closed, created, renamed in, or removed.
    const MASK: u32 = libc::IN_MODIFY
        | libc::IN_CLOSE_WRITE
        | libc::IN_CREATE
        | libc::IN_MOVED_TO
        | libc::IN_MOVED_FROM
        | libc::IN_DELETE
        | libc::IN_ONLYDIR;

    pub(super) struct Inotify {
        fd: OwnedFd,
        pub(super) watches: HashMap<PathBuf, i32>,
        /// The one file name whose events count, when set.
        only: Option<Vec<u8>>,
    }

    impl Inotify {
        pub(super) fn new() -> Option<Self> {
            let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
            (fd >= 0).then(|| Self {
                fd: unsafe { OwnedFd::from_raw_fd(fd) },
                watches: HashMap::new(),
                only: None,
            })
        }

        pub(super) fn is_named(&self) -> bool {
            self.only.is_some()
        }

        pub(super) fn only(mut self, name: &str) -> Self {
            self.only = Some(name.as_bytes().to_vec());
            self
        }

        pub(super) fn watch(&mut self, directories: &HashSet<PathBuf>) {
            let fd = self.fd.as_raw_fd();
            self.watches.retain(|directory, watch| {
                let keep = directories.contains(directory);
                if !keep {
                    unsafe { libc::inotify_rm_watch(fd, *watch) };
                }
                keep
            });
            for directory in directories {
                if self.watches.contains_key(directory) {
                    continue;
                }
                let Ok(path) = CString::new(directory.as_os_str().as_bytes()) else {
                    continue;
                };
                let watch = unsafe { libc::inotify_add_watch(fd, path.as_ptr(), MASK) };
                if watch >= 0 {
                    self.watches.insert(directory.clone(), watch);
                }
            }
        }

        /// Whether a watched directory changed before `deadline`.
        pub(super) fn wait(&mut self, deadline: Instant) -> bool {
            loop {
                let left = deadline.saturating_duration_since(Instant::now());
                let timeout = left.as_millis().saturating_add(1).min(i32::MAX as u128) as i32;
                let mut poll = libc::pollfd {
                    fd: self.fd.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                let ready =
                    unsafe { libc::poll(&mut poll, 1, if left.is_zero() { 0 } else { timeout }) };
                if ready > 0 {
                    return true;
                }
                if ready == 0 || Instant::now() >= deadline {
                    return false;
                }
                // Interrupted by a signal: wait out the rest.
                if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                    return false;
                }
            }
        }

        /// Reads every pending event, forgetting watches the kernel removed
        /// (their directory went), so the next [`Self::watch`] adds them again.
        /// Whether any event read counts: any at all, or one for the `only` name.
        pub(super) fn drain(&mut self) -> bool {
            let mut buffer = [0u8; 16 * 1024];
            let mut counted = false;
            loop {
                let read = unsafe {
                    libc::read(
                        self.fd.as_raw_fd(),
                        buffer.as_mut_ptr().cast(),
                        buffer.len(),
                    )
                };
                let Ok(read) = usize::try_from(read) else {
                    return counted;
                };
                if read == 0 {
                    return counted;
                }
                let mut offset = 0;
                let header = std::mem::size_of::<libc::inotify_event>();
                while offset + header <= read {
                    let event = unsafe {
                        std::ptr::read_unaligned(
                            buffer[offset..].as_ptr().cast::<libc::inotify_event>(),
                        )
                    };
                    if event.mask & libc::IN_IGNORED != 0 {
                        self.watches.retain(|_, watch| *watch != event.wd);
                    }
                    if self.only.is_none() {
                        counted = true;
                    }
                    if let Some(only) = &self.only {
                        let start = (offset + header).min(read);
                        let end = (start + event.len as usize).min(read);
                        let name = &buffer[start..end];
                        let name = &name[..name.iter().position(|b| *b == 0).unwrap_or(name.len())];
                        // A lost queue may have held it.
                        counted |= name == only.as_slice() || event.mask & libc::IN_Q_OVERFLOW != 0;
                    }
                    offset += header + event.len as usize;
                }
            }
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn a_write_in_a_watched_directory_wakes_the_loop_at_once() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut wake = Wake::new();
        wake.watch(&HashSet::from([dir.path().to_path_buf()]));
        let started = Instant::now();
        let writer = {
            let path = dir.path().join("transcript.jsonl");
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(50));
                std::fs::write(path, "{}\n").unwrap();
            })
        };
        wake.sleep(started, started + Duration::from_secs(20));
        writer.join().unwrap();
        assert!(started.elapsed() < Duration::from_secs(10));
        // The write's own later events (modify, close) may come after the
        // first woke it: they are drained before the quiet check.
        let drain = Instant::now();
        wake.sleep(drain, drain + Duration::from_millis(100));
        // Nothing else changed: the next sleep lasts to its deadline.
        let quiet = Instant::now();
        wake.sleep(quiet, quiet + Duration::from_millis(100));
        assert!(quiet.elapsed() >= Duration::from_millis(100));
    }

    #[test]
    fn a_directory_is_read_again_only_after_a_change_in_it() {
        let dir = crate::test_support::tempdir().unwrap();
        let watched = dir.path().join("history");
        let mut changes = Changes::default();
        // Not there yet: read every time, then watched once it is.
        assert!(changes.maybe(&watched));
        assert!(changes.maybe(&watched));
        std::fs::create_dir(&watched).unwrap();
        assert!(changes.maybe(&watched));
        assert!(!changes.maybe(&watched));
        std::fs::write(watched.join("entry.json"), "[]").unwrap();
        assert!(changes.maybe(&watched));
        assert!(!changes.maybe(&watched));
        std::fs::rename(watched.join("entry.json"), watched.join("moved.json")).unwrap();
        assert!(changes.maybe(&watched));
        std::fs::remove_file(watched.join("moved.json")).unwrap();
        assert!(changes.maybe(&watched));
        assert!(!changes.maybe(&watched));
        changes.read = Some(Instant::now() - BACKSTOP);
        assert!(changes.maybe(&watched));
    }

    #[test]
    fn a_named_wake_counts_only_that_file() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut wake = Wake::named("vendetta.toml");
        wake.watch(&HashSet::from([dir.path().to_path_buf()]));
        std::fs::write(dir.path().join("other.txt"), "x").unwrap();
        let now = Instant::now();
        assert!(
            !wake.sleep(now, now + Duration::from_millis(300)),
            "another file counted"
        );
        // Nor did it end the sleep early: it lasts to its deadline.
        assert!(now.elapsed() >= Duration::from_millis(300));
        std::fs::write(dir.path().join("vendetta.toml"), "x").unwrap();
        let now = Instant::now();
        assert!(
            wake.sleep(now, now + Duration::from_secs(5)),
            "its file did not count"
        );
    }

    #[test]
    fn a_directory_no_longer_watched_never_wakes_the_loop() {
        let dir = crate::test_support::tempdir().unwrap();
        let mut wake = Wake::new();
        wake.watch(&HashSet::from([dir.path().to_path_buf()]));
        wake.watch(&HashSet::new());
        // Removing a watch queues its own notice: one early pass, no more.
        let removed = Instant::now();
        wake.sleep(removed, removed + Duration::from_millis(100));
        std::fs::write(dir.path().join("status.json"), "{}").unwrap();
        let quiet = Instant::now();
        wake.sleep(quiet, quiet + Duration::from_millis(100));
        assert!(quiet.elapsed() >= Duration::from_millis(100));
    }
}
