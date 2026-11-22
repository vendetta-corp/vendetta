//! Watches the repos with open changes for moved refs, with inotify: a
//! thread blocks until a ref file changes and marks that repo, so an idle
//! plugin wakes for nothing. Where inotify is unavailable (it is Linux's, so
//! everywhere else too), the main loop's own recheck still finds moves, late.

use std::{
    collections::HashMap,
    os::fd::OwnedFd,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// Each watch's repo, and each watched folder's watch.
type Watches = (HashMap<i32, PathBuf>, HashMap<PathBuf, i32>);

/// Repos whose refs moved, and when last.
#[derive(Default)]
struct Moved {
    repos: HashMap<PathBuf, Instant>,
}

pub struct Watch {
    fd: Option<Arc<OwnedFd>>,
    /// Each watch's repo, and each watched folder's watch.
    watches: Arc<Mutex<Watches>>,
    moved: Arc<Mutex<Moved>>,
}

/// The folders whose changes move a repo's refs: its branches and origin's,
/// each folder of them (branch names may hold `/`), and the common folder
/// itself for `packed-refs`.
fn folders(common: &Path) -> Vec<PathBuf> {
    let mut out = vec![common.to_path_buf()];
    let mut walk = vec![
        common.join("refs/heads"),
        common.join("refs/remotes/origin"),
    ];
    while let Some(dir) = walk.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        out.push(dir);
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                walk.push(entry.path());
            }
        }
    }
    out
}

impl Watch {
    pub fn new() -> Self {
        let fd = sys::init().map(Arc::new);
        let watch = Self {
            fd,
            watches: Arc::default(),
            moved: Arc::default(),
        };
        if let Some(fd) = watch.fd.clone() {
            let watches = watch.watches.clone();
            let moved = watch.moved.clone();
            std::thread::Builder::new()
                .name("ref-watch".into())
                .spawn(move || sys::read_events(&fd, &watches, &moved))
                .expect("a thread");
        }
        watch
    }

    pub fn works(&self) -> bool {
        self.fd.is_some()
    }

    /// Watches exactly these repos' ref folders: new folders (a branch with a
    /// new `/` part) are found each time this is called.
    pub fn watch(&self, repos: &[PathBuf]) {
        let Some(fd) = &self.fd else { return };
        let wanted: HashMap<PathBuf, PathBuf> = repos
            .iter()
            .flat_map(|repo| {
                folders(repo)
                    .into_iter()
                    .map(move |folder| (folder, repo.clone()))
            })
            .collect();
        let mut watches = self.watches.lock().unwrap();
        let (by_wd, by_dir) = &mut *watches;
        by_dir.retain(|dir, wd| {
            let keep = wanted.contains_key(dir);
            if !keep {
                sys::remove(fd, *wd);
                by_wd.remove(wd);
            }
            keep
        });
        for (dir, repo) in wanted {
            if by_dir.contains_key(&dir) {
                continue;
            }
            if let Some(wd) = sys::add(fd, &dir) {
                by_wd.insert(wd, repo);
                by_dir.insert(dir, wd);
            }
        }
    }

    /// Repos whose refs moved and have been still for `settle`: one fetch
    /// takes a whole burst of moves.
    pub fn settled(&self, settle: Duration) -> Vec<PathBuf> {
        let mut moved = self.moved.lock().unwrap();
        let now = Instant::now();
        let ready: Vec<PathBuf> = moved
            .repos
            .iter()
            .filter(|(_, at)| now.duration_since(**at) >= settle)
            .map(|(repo, _)| repo.clone())
            .collect();
        for repo in &ready {
            moved.repos.remove(repo);
        }
        ready
    }

    /// Whether any repo moved and is waiting to settle.
    pub fn pending(&self) -> bool {
        !self.moved.lock().unwrap().repos.is_empty()
    }
}

/// inotify, on Linux.
#[cfg(target_os = "linux")]
mod sys {
    use super::{Instant, Moved, Mutex, Watches};
    use std::collections::HashSet;
    use std::{
        ffi::CString,
        os::{
            fd::{AsRawFd, FromRawFd, OwnedFd},
            unix::ffi::OsStrExt,
        },
        path::Path,
    };

    const MASK: u32 = libc::IN_MODIFY
        | libc::IN_CLOSE_WRITE
        | libc::IN_CREATE
        | libc::IN_MOVED_TO
        | libc::IN_MOVED_FROM
        | libc::IN_DELETE
        | libc::IN_ONLYDIR;

    pub(super) fn init() -> Option<OwnedFd> {
        let fd = unsafe { libc::inotify_init1(libc::IN_CLOEXEC) };
        (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) })
    }

    /// The folder's watch, if it could be added.
    pub(super) fn add(fd: &OwnedFd, dir: &Path) -> Option<i32> {
        let path = CString::new(dir.as_os_str().as_bytes()).ok()?;
        let wd = unsafe { libc::inotify_add_watch(fd.as_raw_fd(), path.as_ptr(), MASK) };
        (wd >= 0).then_some(wd)
    }

    pub(super) fn remove(fd: &OwnedFd, wd: i32) {
        unsafe { libc::inotify_rm_watch(fd.as_raw_fd(), wd) };
    }

    pub(super) fn read_events(fd: &OwnedFd, watches: &Mutex<Watches>, moved: &Mutex<Moved>) {
        let mut buffer = [0u8; 16 * 1024];
        let header = std::mem::size_of::<libc::inotify_event>();
        loop {
            // Blocks until a watched folder changes: no wakeups while idle.
            let read =
                unsafe { libc::read(fd.as_raw_fd(), buffer.as_mut_ptr().cast(), buffer.len()) };
            let Ok(read) = usize::try_from(read) else {
                if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return;
            };
            let mut offset = 0;
            let mut repos = HashSet::new();
            let mut watches = watches.lock().unwrap();
            while offset + header <= read {
                let event = unsafe {
                    std::ptr::read_unaligned(
                        buffer[offset..].as_ptr().cast::<libc::inotify_event>(),
                    )
                };
                if event.mask & libc::IN_IGNORED != 0 {
                    if let Some(_repo) = watches.0.remove(&event.wd) {
                        watches.1.retain(|_, wd| *wd != event.wd);
                    }
                } else if let Some(repo) = watches.0.get(&event.wd) {
                    repos.insert(repo.clone());
                }
                if event.mask & libc::IN_Q_OVERFLOW != 0 {
                    repos.extend(watches.0.values().cloned());
                }
                offset += header + event.len as usize;
            }
            drop(watches);
            let now = Instant::now();
            let mut moved = moved.lock().unwrap();
            for repo in repos {
                moved.repos.insert(repo, now);
            }
        }
    }
}

/// No inotify: nothing is watched, and the main loop's recheck finds moves.
#[cfg(not(target_os = "linux"))]
mod sys {
    use super::{Moved, Mutex, Watches};
    use std::{os::fd::OwnedFd, path::Path};

    pub(super) fn init() -> Option<OwnedFd> {
        None
    }

    pub(super) fn add(_fd: &OwnedFd, _dir: &Path) -> Option<i32> {
        None
    }

    pub(super) fn remove(_fd: &OwnedFd, _wd: i32) {}

    pub(super) fn read_events(_fd: &OwnedFd, _watches: &Mutex<Watches>, _moved: &Mutex<Moved>) {}
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn a_branch_moving_marks_its_repo_once_it_settles() {
        let temp = tempfile::tempdir().unwrap();
        let common = temp.path().join("repo.git");
        std::fs::create_dir_all(common.join("refs/heads/team")).unwrap();
        let watch = Watch::new();
        assert!(watch.works());
        watch.watch(std::slice::from_ref(&common));
        std::fs::write(common.join("refs/heads/team/a"), "x\n").unwrap();
        let start = Instant::now();
        while !watch.pending() && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(watch.pending());
        assert!(
            watch.settled(Duration::from_secs(60)).is_empty(),
            "not settled yet"
        );
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(
            watch.settled(Duration::from_millis(50)),
            vec![common.clone()]
        );
        assert!(!watch.pending());
        std::fs::write(common.join("packed-refs"), "y\n").unwrap();
        let start = Instant::now();
        while !watch.pending() && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(watch.pending(), "packed-refs moves it too");
    }
}
