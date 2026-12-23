//! Live page state (docs/app-protocol.md, "Pages"): the pages each connection
//! follows (`watch`), and a thread that, while any is followed, watches the
//! pages folder and sends each follower `page_state` when a followed page's
//! state file changes. A connection's own save reaches the others at once
//! and never itself; the file change it causes then sends nothing more.

use super::*;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Condvar;

/// Pages one connection follows at most.
pub(super) const MAX_FOLLOWED: usize = 16;
/// Writes this close together are one frame with the newest value.
const SETTLE: Duration = Duration::from_millis(200);
/// The longest the thread blocks, so it sees a stop.
const TICK: Duration = Duration::from_secs(1);

#[derive(Default)]
struct Followed {
    connections: HashSet<u64>,
    /// The value followers last got, or read when the first followed it.
    last: Value,
    /// Its file's stamp when last seen, where inotify is not.
    stamp: Option<Stamp>,
}

/// A state file's modification time, inode, and size: an agent's rename
/// changes the inode even within the clock's granularity.
type Stamp = (std::time::SystemTime, u64, u64);

#[derive(Default)]
pub(super) struct Following {
    pages: HashMap<String, Followed>,
    /// Followed pages whose file changed, and when last.
    dirty: HashMap<String, Instant>,
}

/// What the server shares: who follows what, and the thread's wake.
#[derive(Default)]
pub(super) struct Live {
    following: Mutex<Following>,
    wake: Condvar,
}

impl Live {
    fn lock(&self) -> std::sync::MutexGuard<'_, Following> {
        self.following.lock().unwrap_or_else(|p| p.into_inner())
    }
}

fn frame(page: &str, data: &Value) -> Value {
    json!({"type": "page_state", "page": page, "data": data})
}

fn send(shared: &Shared, connections: impl IntoIterator<Item = u64>, page: &str, data: &Value) {
    let mut hub = shared.hub.lock();
    let mut sent = false;
    for connection in connections {
        sent |= hub.reply(connection, frame(page, data));
    }
    drop(hub);
    if sent {
        shared.hub.changed.notify_all();
    }
}

fn stamp(directory: &Path, page: &str) -> Option<Stamp> {
    use std::os::unix::fs::MetadataExt;
    let metadata = std::fs::symlink_metadata(directory.join(format!("{page}.state.json"))).ok()?;
    Some((metadata.modified().ok()?, metadata.ino(), metadata.len()))
}

/// Marks each followed page whose file's stamp changed dirty, the stamp
/// taken now: the next look compares with it, so a change settles once.
fn poll(shared: &Shared, directory: &Path, now: Instant) {
    let mut following = shared.page_state.lock();
    let Following { pages, dirty } = &mut *following;
    for (page, followed) in pages.iter_mut() {
        let stamp = stamp(directory, page);
        if stamp != followed.stamp {
            followed.stamp = stamp;
            dirty.insert(page.clone(), now);
        }
    }
}

#[cfg(test)]
pub(super) static POLLED: Mutex<Vec<std::path::PathBuf>> = Mutex::new(Vec::new());

/// What a test does in a pages folder at a moment that is hard to meet.
#[cfg(test)]
pub(super) type Hooks = Mutex<Vec<(std::path::PathBuf, Box<dyn FnOnce() + Send>)>>;
/// Just before the folder's watch is made.
#[cfg(test)]
pub(super) static BEFORE_WATCH: Hooks = Mutex::new(Vec::new());
/// Once a page's state was read for a `watch`, before it is followed.
#[cfg(test)]
pub(super) static BEFORE_FOLLOW: Hooks = Mutex::new(Vec::new());

#[cfg(test)]
fn run_hook(hooks: &Hooks, directory: &Path) {
    let mut hooks = hooks.lock().unwrap();
    if let Some(at) = hooks.iter().position(|(folder, _)| folder == directory) {
        (hooks.swap_remove(at).1)();
    }
}

/// The folder's watch; none where tests read its files' times instead, as
/// where inotify is not.
fn watcher(directory: &Path) -> Option<sys::Watcher> {
    #[cfg(test)]
    if POLLED
        .lock()
        .unwrap()
        .iter()
        .any(|polled| polled == directory)
    {
        return None;
    }
    #[cfg(test)]
    run_hook(&BEFORE_WATCH, directory);
    sys::Watcher::new(directory)
}

/// `watch {blob}`: follows the page on `connection`; its name and value.
pub(super) fn watch(shared: &Shared, connection: u64, blob: &str) -> Result<Value> {
    let page = crate::app::page_name(blob)
        .context("That is not a page")?
        .to_owned();
    let directory = shared.hub.lock().pages.clone();
    // Read and followed under the lock a save writes under and the folder's
    // watch marks changes under: a change is in this state, or it is heard.
    let mut following = shared.page_state.lock();
    // Taken first: a write in between shows as a change once the folder is watched.
    let seen = stamp(&directory, &page);
    let state = crate::app::load_state_of(&directory, &page)?;
    #[cfg(test)]
    run_hook(&BEFORE_FOLLOW, &directory);
    if !following
        .pages
        .get(&page)
        .is_some_and(|f| f.connections.contains(&connection))
    {
        let count = following
            .pages
            .values()
            .filter(|f| f.connections.contains(&connection))
            .count();
        ensure!(
            count < MAX_FOLLOWED,
            "A connection follows at most {MAX_FOLLOWED} pages"
        );
    }
    let followed = following.pages.entry(page.clone()).or_default();
    if followed.connections.is_empty() {
        followed.last = state.clone();
        followed.stamp = seen;
    }
    followed.connections.insert(connection);
    drop(following);
    shared.page_state.wake.notify_all();
    Ok(json!({"page": page, "state": state}))
}

/// `unwatch {page}`.
pub(super) fn unwatch(shared: &Shared, connection: u64, page: &str) {
    let mut following = shared.page_state.lock();
    if let Some(followed) = following.pages.get_mut(page) {
        followed.connections.remove(&connection);
        if followed.connections.is_empty() {
            following.pages.remove(page);
            following.dirty.remove(page);
        }
    }
}

/// A connection closed: it follows nothing.
pub(super) fn forget(shared: &Shared, connection: u64) {
    let mut following = shared.page_state.lock();
    following.pages.retain(|_, followed| {
        followed.connections.remove(&connection);
        !followed.connections.is_empty()
    });
    let Following { pages, dirty } = &mut *following;
    dirty.retain(|page, _| pages.contains_key(page));
}

/// `connection` saves `data` as the page's state with `write`: the page's
/// other followers get it now. The write and the state it leaves are one step
/// under the lock `settle` reads under, so the watcher never sends the saver
/// its own save.
pub(super) fn save(
    shared: &Shared,
    connection: u64,
    blob: &str,
    data: &Value,
    write: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let mut following = shared.page_state.lock();
    write()?;
    let Some(page) = crate::app::page_name(blob) else {
        return Ok(());
    };
    let Some(followed) = following.pages.get_mut(page) else {
        return Ok(());
    };
    if followed.last == *data {
        return Ok(());
    }
    followed.last = data.clone();
    let others: Vec<u64> = followed
        .connections
        .iter()
        .copied()
        .filter(|c| *c != connection)
        .collect();
    drop(following);
    send(shared, others, page, data);
    Ok(())
}

/// Reads the dirty pages that settled and sends what changed.
fn settle(shared: &Shared, directory: &Path, now: Instant) {
    let ready: Vec<String> = {
        let mut following = shared.page_state.lock();
        let ready: Vec<String> = following
            .dirty
            .iter()
            .filter(|(_, at)| now.duration_since(**at) >= SETTLE)
            .map(|(page, _)| page.clone())
            .collect();
        for page in &ready {
            following.dirty.remove(page);
        }
        ready
    };
    for page in ready {
        // Read under the lock a save writes under: never between a save's
        // write and the state it leaves.
        let mut following = shared.page_state.lock();
        // Not valid JSON, too large, or a link: nothing until it is again.
        let Ok(value) = crate::app::load_state_of(directory, &page) else {
            continue;
        };
        let Some(followed) = following.pages.get_mut(&page) else {
            continue;
        };
        followed.stamp = stamp(directory, &page);
        if followed.last == value {
            continue;
        }
        followed.last = value.clone();
        let connections: Vec<u64> = followed.connections.iter().copied().collect();
        drop(following);
        send(shared, connections, &page, &value);
    }
}

/// Marks a followed page dirty from a changed file's name.
fn changed(shared: &Shared, name: &str, now: Instant) {
    let Some(page) = name.strip_suffix(".state.json") else {
        return;
    };
    let mut following = shared.page_state.lock();
    if following.pages.contains_key(page) {
        following.dirty.insert(page.to_owned(), now);
    }
}

/// The thread: idle on its wake while nothing is followed, else watching
/// the pages folder.
pub(super) fn start(shared: Arc<Shared>) -> Result<()> {
    thread::Builder::new()
        .name("app-page-state".into())
        .spawn(move || {
            let mut watcher: Option<sys::Watcher> = None;
            while !shared.stop.load(Ordering::Acquire) {
                {
                    let following = shared.page_state.lock();
                    if following.pages.is_empty() {
                        // Nothing followed: no watch, no reads, until a `watch`.
                        watcher = None;
                        let _ = shared
                            .page_state
                            .wake
                            .wait_timeout(following, TICK)
                            .map(drop);
                        continue;
                    }
                }
                let directory = shared.hub.lock().pages.clone();
                if watcher.as_ref().is_none_or(|w| !w.watches(&directory)) {
                    watcher = self::watcher(&directory);
                    // What was written since a page was followed and before
                    // this watch, it never tells of.
                    if watcher.is_some() {
                        poll(&shared, &directory, Instant::now());
                    }
                }
                let wait = if shared.page_state.lock().dirty.is_empty() {
                    TICK
                } else {
                    SETTLE / 2
                };
                match watcher.as_mut() {
                    Some(watcher) => {
                        for name in watcher.wait(wait) {
                            changed(&shared, &name, Instant::now());
                        }
                    }
                    None => {
                        // No watch: the followed files' times, once a tick.
                        thread::sleep(wait);
                        poll(&shared, &directory, Instant::now());
                    }
                }
                settle(&shared, &directory, Instant::now());
            }
        })
        .context("Start the page state watcher")?;
    Ok(())
}

#[cfg(target_os = "linux")]
mod sys {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    /// One inotify watch on the pages folder.
    pub(super) struct Watcher {
        fd: OwnedFd,
        directory: PathBuf,
    }

    impl Watcher {
        pub(super) fn new(directory: &Path) -> Option<Self> {
            // SAFETY: inotify_init1 takes flags and returns a new descriptor or -1.
            let raw = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
            if raw < 0 {
                return None;
            }
            // SAFETY: raw is a descriptor this call just opened and owns.
            let fd = unsafe { OwnedFd::from_raw_fd(raw) };
            let path = CString::new(directory.as_os_str().as_bytes()).ok()?;
            let mask = libc::IN_CLOSE_WRITE
                | libc::IN_MOVED_TO
                | libc::IN_MOVED_FROM
                | libc::IN_DELETE
                | libc::IN_ONLYDIR;
            // SAFETY: fd is open and path a NUL-terminated string.
            if unsafe { libc::inotify_add_watch(fd.as_raw_fd(), path.as_ptr(), mask) } < 0 {
                return None;
            }
            Some(Self {
                fd,
                directory: directory.to_path_buf(),
            })
        }

        pub(super) fn watches(&self, directory: &Path) -> bool {
            self.directory == directory
        }

        /// The names that changed within `timeout`.
        pub(super) fn wait(&mut self, timeout: Duration) -> Vec<String> {
            let mut poll = libc::pollfd {
                fd: self.fd.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: one pollfd, valid for the call.
            let ready = unsafe { libc::poll(&mut poll, 1, timeout.as_millis() as i32) };
            if ready <= 0 {
                return Vec::new();
            }
            let mut names = Vec::new();
            let mut buffer = [0u8; 8192];
            loop {
                // SAFETY: the buffer is writable for its length.
                let read = unsafe {
                    libc::read(
                        self.fd.as_raw_fd(),
                        buffer.as_mut_ptr().cast(),
                        buffer.len(),
                    )
                };
                if read <= 0 {
                    break;
                }
                names.extend(parse(&buffer[..read as usize]));
            }
            names
        }
    }

    /// The file names of a buffer of `inotify_event`s.
    pub(super) fn parse(bytes: &[u8]) -> Vec<String> {
        let header = std::mem::size_of::<libc::inotify_event>();
        let mut names = Vec::new();
        let mut at = 0;
        while at + header <= bytes.len() {
            let length = u32::from_ne_bytes(bytes[at + 12..at + 16].try_into().expect("four bytes"))
                as usize;
            let name = &bytes[at + header..(at + header + length).min(bytes.len())];
            let name = name.split(|b| *b == 0).next().unwrap_or_default();
            if !name.is_empty() {
                names.push(String::from_utf8_lossy(name).into_owned());
            }
            at += header + length;
        }
        names
    }
}

#[cfg(not(target_os = "linux"))]
mod sys {
    use std::path::Path;
    use std::time::Duration;

    /// No inotify here: the thread reads the followed files' times instead.
    pub(super) struct Watcher;

    impl Watcher {
        pub(super) fn new(_: &Path) -> Option<Self> {
            None
        }

        pub(super) fn watches(&self, _: &Path) -> bool {
            false
        }

        pub(super) fn wait(&mut self, _: Duration) -> Vec<String> {
            Vec::new()
        }
    }
}
