//! Wakes the worker's file loop when a watched directory changes, so a
//! transcript line or a status record is seen as it is written rather than
//! at the loop's next tick. On Linux this is inotify; elsewhere, or when
//! inotify is unavailable, the loop keeps its tick alone.

use std::{
    collections::{BTreeSet, HashSet},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

/// What wakes the loop early: directories it watches, each watched once.
pub struct Wake {
    #[cfg(target_os = "linux")]
    inner: Option<linux::Inotify>,
}

impl Default for Wake {
    fn default() -> Self {
        Self::new()
    }
}

impl Wake {
    pub fn new() -> Self {
        Self {
            #[cfg(target_os = "linux")]
            inner: linux::Inotify::new(),
        }
    }

    /// Wakes only for a change to a file named `name` in a watched directory.
    pub fn named(name: &str) -> Self {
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
    pub fn watch(&mut self, directories: &HashSet<PathBuf>) {
        #[cfg(target_os = "linux")]
        if let Some(inner) = self.inner.as_mut() {
            inner.watch(directories);
        }
        #[cfg(not(target_os = "linux"))]
        let _ = directories;
    }

    /// Makes `directory`, once watched, a folder of records: only a `.json`
    /// file written, renamed in, or removed there wakes the loop, and
    /// [`Self::written`] names it.
    pub fn records(&mut self, directory: &Path) {
        #[cfg(target_os = "linux")]
        if let Some(inner) = self.inner.as_mut() {
            inner.records.insert(directory.to_owned());
        }
        #[cfg(not(target_os = "linux"))]
        let _ = directory;
    }

    /// The records written since last asked, as [`Self::records`] set.
    pub fn written(&mut self) -> Written {
        #[cfg(target_os = "linux")]
        if let Some(inner) = self.inner.as_mut() {
            return std::mem::take(&mut inner.written);
        }
        Written::default()
    }

    /// The folders nothing was written in since last asked: watched all that time, not of
    /// records, and no event lost. None where changes are not told.
    pub fn quiet(&mut self) -> HashSet<PathBuf> {
        #[cfg(target_os = "linux")]
        if let Some(inner) = self.inner.as_mut() {
            let touched = std::mem::take(&mut inner.touched);
            if std::mem::take(&mut inner.overflowed) {
                return HashSet::new();
            }
            return (inner.watches.keys())
                .filter(|directory| {
                    !inner.records.contains(*directory) && !touched.contains(*directory)
                })
                .cloned()
                .collect();
        }
        HashSet::new()
    }

    /// Has the next [`Self::watch`] watch `directory` anew: what was moved away is still watched,
    /// not the one made in its place.
    pub fn forget(&mut self, directory: &Path) {
        #[cfg(target_os = "linux")]
        if let Some(inner) = self.inner.as_mut() {
            inner.forget(directory);
        }
        #[cfg(not(target_os = "linux"))]
        let _ = directory;
    }

    /// Whether a change in `directory` wakes the loop: when it is not, only
    /// reading it tells what changed there.
    pub fn watching(&self, directory: &Path) -> bool {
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

    /// A handle another thread wakes this loop's sleep with, for a change it
    /// makes in memory, which no file tells.
    pub fn nudge(&mut self) -> Nudge {
        #[cfg(target_os = "linux")]
        if let Some(inner) = self.inner.as_mut() {
            return Nudge { fd: inner.nudge() };
        }
        Nudge::default()
    }

    /// Sleeps until `deadline`, or until a watched directory changes, but
    /// never past `deadline` nor before `earliest`: changes until then are
    /// one wake, so a burst of writes is one pass of the loop.
    /// Whether a change woke it.
    pub fn sleep(&mut self, earliest: Instant, deadline: Instant) -> bool {
        #[cfg(target_os = "linux")]
        if let Some(inner) = self.inner.as_mut() {
            // Events that do not count (a file beside the records, another
            // name than the one asked for) wait on.
            while inner.wait(deadline) {
                sleep_until(earliest.min(deadline));
                if inner.drain() {
                    return true;
                }
            }
            return false;
        }
        let _ = earliest;
        sleep_until(deadline);
        false
    }
}

/// Wakes a [`Wake`]'s sleep at once, from any thread; one that is not
/// sleeping wakes from its next. Without inotify, the loop keeps its tick.
#[derive(Clone, Default)]
pub struct Nudge {
    #[cfg(target_os = "linux")]
    fd: Option<std::sync::Arc<std::os::fd::OwnedFd>>,
}

impl Nudge {
    pub fn wake(&self) {
        #[cfg(target_os = "linux")]
        if let Some(fd) = &self.fd {
            use std::os::fd::AsRawFd;
            let one = 1u64.to_ne_bytes();
            // A full counter already wakes it.
            let _ = unsafe { libc::write(fd.as_raw_fd(), one.as_ptr().cast(), one.len()) };
        }
    }
}

/// The records folders of them had written, by path.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Written {
    pub paths: BTreeSet<PathBuf>,
    /// Events were lost: any record may have changed.
    pub lost: bool,
}

impl Written {
    pub fn is_empty(&self) -> bool {
        self.paths.is_empty() && !self.lost
    }
}

/// The longest a watched file or folder goes without a look of its own, for a change inotify
/// does not report.
pub const BACKSTOP: Duration = Duration::from_secs(10);

/// The longest a folder whose own times stay the same goes unread: only a file's time set alone,
/// or one written in place where inotify is not, waits for it.
const UNREAD: Duration = Duration::from_secs(5 * 60);

/// A folder's identity and times, which any file made, renamed or removed in it changes.
type FolderStamp = (u64, SystemTime, (i64, i64));

fn folder_stamp(directory: &Path) -> Option<FolderStamp> {
    let metadata = std::fs::metadata(directory).ok()?;
    let changed = (metadata.ctime(), metadata.ctime_nsec());
    Some((metadata.ino(), metadata.modified().ok()?, changed))
}

/// Whether one directory may have changed, so a caller reads it again only
/// then rather than on every pass.
#[derive(Default)]
pub struct Changes {
    wake: Option<Wake>,
    directory: PathBuf,
    read: Option<Instant>,
    /// The folder as it was when last said to have changed, and when it was last looked at.
    stamp: Option<FolderStamp>,
    looked: Option<Instant>,
}

impl Changes {
    /// Whether `directory` may have changed since the last call that said
    /// so: on the first, whenever a change was seen in it, while it does not
    /// exist, and at least every [`UNREAD`]. Its files are the caller's to
    /// read; here only the folder itself is looked at, on every call where it
    /// cannot be watched and every [`BACKSTOP`] where it is.
    pub fn maybe(&mut self, directory: &Path) -> bool {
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
        let seen = wake.changed(directory);
        let watched = before && wake.watching(directory);
        let due = |at: Option<Instant>, every| at.is_none_or(|at| at.elapsed() >= every);
        if watched && !seen && !due(self.looked, BACKSTOP) {
            return false;
        }
        self.looked = Some(Instant::now());
        let stamp = folder_stamp(directory);
        let changed = watched && seen
            || stamp.is_none()
            || stamp != self.stamp
            || !before && wake.watching(directory)
            || due(self.read, UNREAD);
        if changed {
            self.stamp = stamp;
            self.read = self.looked;
        }
        changed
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
        ffi::{CString, OsStr},
        os::{
            fd::{AsRawFd, FromRawFd, OwnedFd},
            unix::ffi::OsStrExt,
        },
        path::PathBuf,
        sync::Arc,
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
        /// The folders of records, whose `.json` files alone count.
        pub(super) records: HashSet<PathBuf>,
        pub(super) written: super::Written,
        /// The other folders with an event, or newly watched, since [`super::Wake::quiet`].
        pub(super) touched: HashSet<PathBuf>,
        /// Events were lost since then.
        pub(super) overflowed: bool,
        /// The eventfd a [`super::Nudge`] writes, once one was asked for.
        nudged: Option<Arc<OwnedFd>>,
    }

    impl Inotify {
        pub(super) fn new() -> Option<Self> {
            let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
            (fd >= 0).then(|| Self {
                fd: unsafe { OwnedFd::from_raw_fd(fd) },
                watches: HashMap::new(),
                only: None,
                records: HashSet::new(),
                written: super::Written::default(),
                touched: HashSet::new(),
                overflowed: false,
                nudged: None,
            })
        }

        pub(super) fn nudge(&mut self) -> Option<Arc<OwnedFd>> {
            if self.nudged.is_none() {
                let fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
                if fd >= 0 {
                    self.nudged = Some(Arc::new(unsafe { OwnedFd::from_raw_fd(fd) }));
                }
            }
            self.nudged.clone()
        }

        /// Whether a nudge came since last asked; reading clears it.
        fn take_nudge(&mut self) -> bool {
            let Some(fd) = &self.nudged else {
                return false;
            };
            let mut count = [0u8; 8];
            let read =
                unsafe { libc::read(fd.as_raw_fd(), count.as_mut_ptr().cast(), count.len()) };
            read == count.len() as isize
        }

        pub(super) fn only(mut self, name: &str) -> Self {
            self.only = Some(name.as_bytes().to_vec());
            self
        }

        pub(super) fn forget(&mut self, directory: &std::path::Path) {
            if let Some(watch) = self.watches.remove(directory) {
                unsafe { libc::inotify_rm_watch(self.fd.as_raw_fd(), watch) };
            }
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
                // Re-verify records folders even if an entry exists: if removed
                // and recreated before drain() ran, inotify_add_watch gives the
                // new wd while remaining idempotent on the same inode.
                if self.watches.contains_key(directory) && !self.records.contains(directory) {
                    continue;
                }
                let Ok(path) = CString::new(directory.as_os_str().as_bytes()) else {
                    continue;
                };
                let watch = unsafe { libc::inotify_add_watch(fd, path.as_ptr(), MASK) };
                if watch >= 0
                    && self.watches.insert(directory.clone(), watch) != Some(watch)
                    && !self.records.contains(directory)
                {
                    self.touched.insert(directory.clone());
                }
            }
        }

        /// Whether a watched directory changed before `deadline`.
        pub(super) fn wait(&mut self, deadline: Instant) -> bool {
            loop {
                let left = deadline.saturating_duration_since(Instant::now());
                let timeout = left.as_millis().saturating_add(1).min(i32::MAX as u128) as i32;
                let pollfd = |fd: i32| libc::pollfd {
                    fd,
                    events: libc::POLLIN,
                    revents: 0,
                };
                // The nudge's slot polls nothing (-1) while none was asked for.
                let mut polls = [
                    pollfd(self.fd.as_raw_fd()),
                    pollfd(self.nudged.as_ref().map_or(-1, |fd| fd.as_raw_fd())),
                ];
                let ready = unsafe {
                    libc::poll(
                        polls.as_mut_ptr(),
                        polls.len() as libc::nfds_t,
                        if left.is_zero() { 0 } else { timeout },
                    )
                };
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
        /// Whether any event read counts: a nudge, any event at all, or one for the `only` name.
        pub(super) fn drain(&mut self) -> bool {
            let mut buffer = [0u8; 16 * 1024];
            let mut counted = self.take_nudge();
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
                let records: HashMap<i32, &PathBuf> = self
                    .records
                    .iter()
                    .filter_map(|directory| Some((*self.watches.get(directory)?, directory)))
                    .collect();
                let mut offset = 0;
                let header = std::mem::size_of::<libc::inotify_event>();
                while offset + header <= read {
                    let event = unsafe {
                        std::ptr::read_unaligned(
                            buffer[offset..].as_ptr().cast::<libc::inotify_event>(),
                        )
                    };
                    if event.mask & libc::IN_IGNORED != 0 {
                        if records.contains_key(&event.wd) {
                            self.written.lost = true;
                            counted = true;
                        }
                        self.watches.retain(|_, watch| *watch != event.wd);
                    }
                    let start = (offset + header).min(read);
                    let end = (start + event.len as usize).min(read);
                    let name = &buffer[start..end];
                    let name = &name[..name.iter().position(|b| *b == 0).unwrap_or(name.len())];
                    let lost = event.mask & libc::IN_Q_OVERFLOW != 0;
                    self.overflowed |= lost;
                    // Two paths of one folder share its watch.
                    if !records.contains_key(&event.wd) {
                        let written = self.watches.iter().filter(|(_, watch)| **watch == event.wd);
                        self.touched.extend(written.map(|(path, _)| path.clone()));
                    }
                    if lost && !records.is_empty() {
                        self.written.lost = true;
                        counted = true;
                    } else if let Some(directory) = records.get(&event.wd) {
                        // Temporary files and locks beside the records never count.
                        if name.ends_with(b".json") {
                            self.written
                                .paths
                                .insert(directory.join(OsStr::from_bytes(name)));
                            counted = true;
                        }
                    } else if let Some(only) = &self.only {
                        // A lost queue may have held it.
                        counted |= name == only.as_slice() || lost;
                    } else {
                        counted = true;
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
        let dir = vendetta_layers_testing::tempdir().unwrap();
        let mut wake = Wake::new();
        wake.watch(&HashSet::from([dir.path().to_path_buf()]));
        let started = Instant::now();
        let writer = {
            let path = dir.path().join("transcript.jsonl");
            vendetta_instance::spawn(move || {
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
    fn a_folder_is_quiet_only_while_watched_and_unwritten() {
        let dir = vendetta_layers_testing::tempdir().unwrap();
        let other = vendetta_layers_testing::tempdir().unwrap();
        let both = HashSet::from([dir.path().to_path_buf(), other.path().to_path_buf()]);
        let mut wake = Wake::new();
        assert!(wake.quiet().is_empty());
        wake.watch(&both);
        // Watched only now: written before, for all it knows.
        assert!(wake.quiet().is_empty());
        assert_eq!(wake.quiet(), both);
        std::fs::write(dir.path().join("transcript.jsonl"), "{}\n").unwrap();
        let now = Instant::now();
        assert!(wake.sleep(now, now + Duration::from_secs(5)));
        assert_eq!(wake.quiet(), HashSet::from([other.path().to_path_buf()]));
        // A folder of records names its files instead.
        wake.records(other.path());
        assert!(!wake.quiet().contains(other.path()));
    }

    #[test]
    fn a_folder_made_in_the_place_of_a_moved_one_is_watched_once_the_old_is_forgotten() {
        let dir = vendetta_layers_testing::tempdir().unwrap();
        let folder = dir.path().join("sessions");
        std::fs::create_dir(&folder).unwrap();
        let watched = HashSet::from([folder.clone()]);
        let mut wake = Wake::new();
        wake.watch(&watched);
        std::fs::rename(&folder, dir.path().join("away")).unwrap();
        std::fs::create_dir(&folder).unwrap();
        wake.watch(&watched);
        wake.forget(&folder);
        wake.watch(&watched);
        let now = Instant::now();
        wake.sleep(now, now + Duration::from_millis(20));
        wake.quiet();
        assert_eq!(wake.quiet(), watched);
        std::fs::write(folder.join("transcript.jsonl"), "{}\n").unwrap();
        let now = Instant::now();
        assert!(wake.sleep(now, now + Duration::from_secs(5)));
        assert!(wake.quiet().is_empty());
    }

    #[test]
    fn a_nudge_wakes_the_sleep_at_once_and_only_once() {
        let mut wake = Wake::named("stop.json");
        let nudge = wake.nudge();
        // From another thread, before the loop sleeps: its next sleep wakes.
        vendetta_instance::spawn(move || {
            nudge.wake();
            nudge.wake();
        })
        .join()
        .unwrap();
        let started = Instant::now();
        assert!(wake.sleep(started, started + Duration::from_secs(20)));
        assert!(started.elapsed() < Duration::from_secs(10));
        // Both taken at once: the next sleep lasts to its deadline.
        let quiet = Instant::now();
        assert!(!wake.sleep(quiet, quiet + Duration::from_millis(100)));
        assert!(quiet.elapsed() >= Duration::from_millis(100));
    }

    #[test]
    fn a_named_wake_counts_only_that_file() {
        let dir = vendetta_layers_testing::tempdir().unwrap();
        let mut wake = Wake::named("vendetta.toml");
        wake.watch(&HashSet::from([dir.path().to_path_buf()]));
        std::fs::write(dir.path().join("other.txt"), "x").unwrap();
        let now = Instant::now();
        assert!(
            !wake.sleep(now, now + Duration::from_millis(300)),
            "another file counted"
        );
        std::fs::write(dir.path().join("vendetta.toml"), "x").unwrap();
        let now = Instant::now();
        assert!(
            wake.sleep(now, now + Duration::from_secs(5)),
            "its file did not count"
        );
    }

    #[test]
    fn records_folders_wake_only_for_records_and_name_them() {
        let dir = vendetta_layers_testing::tempdir().unwrap();
        let other = vendetta_layers_testing::tempdir().unwrap();
        let mut wake = Wake::new();
        wake.records(dir.path());
        wake.records(other.path());
        wake.watch(&HashSet::from([
            dir.path().to_path_buf(),
            other.path().to_path_buf(),
        ]));
        assert!(wake.watching(dir.path()) && wake.watching(other.path()));
        // A lock and a record's temporary file beside the records.
        std::fs::write(dir.path().join("projects.lock"), "x").unwrap();
        std::fs::write(dir.path().join("7.json.tmp"), "{}").unwrap();
        let now = Instant::now();
        assert!(
            !wake.sleep(now, now + Duration::from_millis(300)),
            "a file beside the records counted"
        );
        assert!(
            now.elapsed() >= Duration::from_millis(300),
            "it woke the loop"
        );
        assert!(wake.written().is_empty());
        std::fs::rename(dir.path().join("7.json.tmp"), dir.path().join("7.json")).unwrap();
        let now = Instant::now();
        assert!(
            wake.sleep(now, now + Duration::from_secs(5)),
            "a record did not count"
        );
        let written = wake.written();
        assert_eq!(written.paths, BTreeSet::from([dir.path().join("7.json")]));
        assert!(!written.lost);
        // Asked once: the next ask has nothing new.
        assert!(wake.written().is_empty());
        std::fs::remove_file(dir.path().join("7.json")).unwrap();
        std::fs::write(other.path().join("8.json"), "{}").unwrap();
        let now = Instant::now();
        assert!(
            wake.sleep(now, now + Duration::from_secs(5)),
            "a removal did not count"
        );
        // Both, whichever woke the sleep: the other's events are drained by the next ask.
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut paths = BTreeSet::new();
        while paths.len() < 2 && Instant::now() < deadline {
            paths.extend(wake.written().paths);
            let now = Instant::now();
            wake.sleep(now, now + Duration::from_millis(20));
        }
        assert_eq!(
            paths,
            BTreeSet::from([dir.path().join("7.json"), other.path().join("8.json")])
        );
    }

    #[test]
    fn a_directory_no_longer_watched_never_wakes_the_loop() {
        let dir = vendetta_layers_testing::tempdir().unwrap();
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

    #[test]
    fn a_removed_and_recreated_records_folder_is_watched_again() {
        let base = vendetta_layers_testing::tempdir().unwrap();
        let records = base.path().join("native");
        std::fs::create_dir_all(&records).unwrap();
        let mut wake = Wake::new();
        wake.records(&records);
        let dirs = HashSet::from([records.clone()]);
        wake.watch(&dirs);
        assert!(wake.watching(&records));

        // Removing the folder queues IN_IGNORED; sleep()/drain() drops the dead
        // wd and marks written().lost so the next watch() re-adds it once recreated.
        std::fs::remove_dir_all(&records).unwrap();
        let now = Instant::now();
        assert!(wake.sleep(now, now + Duration::from_secs(5)));
        assert!(!wake.watching(&records));
        assert!(wake.written().lost);

        std::fs::create_dir_all(&records).unwrap();
        wake.watch(&dirs);
        assert!(wake.watching(&records));

        let record = records.join("9.json");
        std::fs::write(&record, "{}").unwrap();
        let now = Instant::now();
        assert!(
            wake.sleep(now, now + Duration::from_secs(5)),
            "recreated records folder did not wake on write"
        );
        assert_eq!(wake.written().paths, BTreeSet::from([record]));
    }
}

#[cfg(test)]
mod folder_tests {
    use super::*;

    #[test]
    fn a_directory_is_read_again_only_after_a_change_in_it() {
        let dir = vendetta_layers_testing::tempdir().unwrap();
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
        // Looked at again, the folder is as it was: its files stay unread, but not for ever.
        changes.looked = Some(Instant::now() - BACKSTOP);
        assert!(!changes.maybe(&watched));
        changes.read = Some(Instant::now() - UNREAD);
        changes.looked = changes.read;
        assert!(changes.maybe(&watched));
    }
}
