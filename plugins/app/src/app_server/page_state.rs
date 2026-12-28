//! Live page state (docs/app-protocol.md, "Pages"): the pages each connection
//! follows (`watch`), and a thread that, while any is followed, watches the
//! pages folder and sends each follower `page_state` when a followed page's
//! state file changes. A connection's own save reaches the others at once
//! and never itself; the file change it causes then sends nothing more. A page
//! kept elsewhere is asked for there instead (`fleet_pages`).

use super::fleet_pages::{Home, Place, in_time, read_there};
use super::*;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Condvar;
use vendetta_protocol_rt::page_state::{Stamp, load, stamp};

/// Pages one connection follows at most.
pub(super) const MAX_FOLLOWED: usize = 16;
/// Writes this close together are one frame with the newest value.
const SETTLE: Duration = Duration::from_millis(200);
/// How often a followed page kept elsewhere is asked for its state, and how
/// soon again when it could not be.
#[cfg(not(test))]
const ASK_EVERY: Duration = Duration::from_secs(3);
#[cfg(test)]
const ASK_EVERY: Duration = Duration::from_millis(50);
#[cfg(not(test))]
const ASK_AGAIN: Duration = Duration::from_secs(10);
#[cfg(test)]
const ASK_AGAIN: Duration = Duration::from_millis(50);
/// The longest the thread blocks, so it sees a stop.
const TICK: Duration = Duration::from_secs(1);

#[derive(Default)]
struct Followed {
    connections: HashSet<u64>,
    /// The value followers last got, or read when the first followed it.
    last: Value,
    /// Its file's stamp when last seen, where inotify is not.
    stamp: Option<Stamp>,
    /// Kept elsewhere: the file here is a copy, whose changes tell nothing.
    away: Option<Away>,
}

struct Away {
    home: Home,
    /// Its answer's, that `last` is; empty when `last` is not known to be.
    etag: String,
    /// When it is asked again.
    due: Instant,
}

/// The state of a page kept elsewhere, as read there or from the copy here.
pub(super) struct Read {
    pub(super) state: Value,
    /// Its home's answer's; empty when it gave none.
    pub(super) etag: String,
    /// Its home is not this worker's own folder.
    pub(super) away: bool,
    /// The copy here: its home could not be asked.
    pub(super) copy: bool,
}

#[derive(Default)]
pub(super) struct Following {
    pages: HashMap<String, Followed>,
    /// Followed pages whose file changed, and when last.
    dirty: HashMap<String, Instant>,
    /// The newest `watch` of a page asked for elsewhere, until it is answered
    /// or taken back: an `unwatch` or a closed connection may come first.
    asked: HashMap<(u64, String), u64>,
    asks: u64,
    /// Connections with saves on their way elsewhere, by page.
    saving: HashMap<String, usize>,
    /// Moves with each such save and each change heard: what was asked for
    /// before says nothing after.
    turn: u64,
    /// The places a thread asks for the pages followed there.
    asking: HashSet<Place>,
}

impl Following {
    /// The pages `connection` follows, or asked to.
    fn followed_by(&self, connection: u64) -> HashSet<&str> {
        let asked = self.asked.keys().filter(|(id, _)| *id == connection);
        self.pages
            .iter()
            .filter(|(_, followed)| followed.connections.contains(&connection))
            .map(|(page, _)| page.as_str())
            .chain(asked.map(|(_, page)| page.as_str()))
            .collect()
    }

    fn room(&self, connection: u64, page: &str) -> Result<()> {
        let mine = self.followed_by(connection);
        ensure!(
            mine.contains(page) || mine.len() < MAX_FOLLOWED,
            "A connection follows at most {MAX_FOLLOWED} pages"
        );
        Ok(())
    }

    /// Whether what was read of a page kept elsewhere since `turn` may be old.
    fn old(&self, page: &str, turn: u64) -> bool {
        self.turn != turn || self.saving.contains_key(page)
    }

    /// The page's followers but `connection`, once `state` is what they have;
    /// none when it already was.
    fn news(&mut self, connection: Option<u64>, page: &str, state: &Value) -> Vec<u64> {
        let Some(followed) = self.pages.get_mut(page).filter(|f| f.last != *state) else {
            return Vec::new();
        };
        followed.last = state.clone();
        followed
            .connections
            .iter()
            .copied()
            .filter(|c| Some(*c) != connection)
            .collect()
    }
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

/// Marks each followed page whose file's stamp changed dirty, the stamp
/// taken now: the next look compares with it, so a change settles once.
fn poll(shared: &Shared, directory: &Path, now: Instant) {
    let mut following = shared.page_state.lock();
    let Following { pages, dirty, .. } = &mut *following;
    for (page, followed) in pages.iter_mut().filter(|(_, f)| f.away.is_none()) {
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
    let state = load(&directory, &page)?;
    #[cfg(test)]
    run_hook(&BEFORE_FOLLOW, &directory);
    following.room(connection, &page)?;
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
    following.asked.remove(&(connection, page.to_owned()));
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
    following.asked.retain(|(id, _), _| *id != connection);
    following.pages.retain(|_, followed| {
        followed.connections.remove(&connection);
        !followed.connections.is_empty()
    });
    let Following { pages, dirty, .. } = &mut *following;
    dirty.retain(|page, _| pages.contains_key(page));
}

/// `connection` saves `data` as the page's state with `write`: the page's
/// other followers get it now. The write and the state it leaves are one step
/// under the lock `settle` reads under, so the watcher never sends the saver
/// its own save.
pub(super) fn save(
    shared: &Shared,
    connection: u64,
    page: &str,
    data: &Value,
    write: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let mut following = shared.page_state.lock();
    write()?;
    let others = following.news(Some(connection), page, data);
    drop(following);
    send(shared, others, page, data);
    Ok(())
}

/// `connection` asks to follow a page kept elsewhere: [`follow`] does, once it
/// was read there, unless this was taken back or asked again since.
pub(super) fn ask(shared: &Shared, connection: u64, page: &str) -> Result<u64> {
    let mut following = shared.page_state.lock();
    following.room(connection, page)?;
    following.asks += 1;
    let ask = following.asks;
    following.asked.insert((connection, page.to_owned()), ask);
    Ok(ask)
}

/// The page asked for could not be read: it is not followed.
pub(super) fn unask(shared: &Shared, connection: u64, page: &str, ask: u64) {
    let mut following = shared.page_state.lock();
    let key = (connection, page.to_owned());
    if following.asked.get(&key) == Some(&ask) {
        following.asked.remove(&key);
    }
}

/// Where a read of a page kept elsewhere starts: what it finds is news only
/// while this holds.
pub(super) fn turn(shared: &Shared) -> u64 {
    shared.page_state.lock().turn
}

/// Follows a page kept elsewhere on `connection`, as `ask` asked, and answers
/// with its state: `read`, begun at `turn`. None when that may be old by now:
/// it is read again, but for the `last` time.
pub(super) fn follow(
    shared: &Arc<Shared>,
    (connection, page, ask): (u64, &str, u64),
    home: &Home,
    read: &Read,
    turn: u64,
    last: bool,
) -> Option<Value> {
    let directory = shared.hub.lock().pages.clone();
    let mut following = shared.page_state.lock();
    let old = following.old(page, turn);
    if old && !last {
        return None;
    }
    let key = (connection, page.to_owned());
    if following.asked.get(&key) != Some(&ask) {
        return Some(read.state.clone());
    }
    following.asked.remove(&key);
    let now = Instant::now();
    // What may be old is read again at once, and heard if it was.
    let away = read.away.then(|| Away {
        home: home.clone(),
        etag: if old {
            String::new()
        } else {
            read.etag.clone()
        },
        due: if old { now } else { now + ASK_EVERY },
    });
    // The copy here may be older than what the page's followers have.
    let others = if old || read.copy {
        Vec::new()
    } else {
        keep(&directory, page, read);
        following.news(None, page, &read.state)
    };
    let followed = following
        .pages
        .entry(page.to_owned())
        .or_insert_with(|| Followed {
            last: read.state.clone(),
            ..Default::default()
        });
    followed.stamp = stamp(&directory, page);
    followed.away = away;
    followed.connections.insert(connection);
    let state = followed.last.clone();
    if !read.away {
        // This worker's own after all: its file may have changed since.
        following.dirty.insert(page.to_owned(), now);
    }
    let place = home.place();
    if read.away && following.asking.insert(place.clone()) {
        let (shared, there) = (shared.clone(), place.clone());
        let started = thread::Builder::new()
            .name("app-page-homes".into())
            .spawn(move || ask_elsewhere(&shared, &there));
        if started.is_err() {
            following.asking.remove(&place);
        }
    }
    drop(following);
    send(shared, others, page, &state);
    shared.page_state.wake.notify_all();
    Some(state)
}

/// Leaves a copy of a page's state kept elsewhere beside the page's copy, for
/// when it cannot be asked for. None saved there leaves the copy as it is.
fn keep(directory: &Path, page: &str, read: &Read) {
    if read.away
        && !read.copy
        && !read.state.is_null()
        && load(directory, page).ok().as_ref() != Some(&read.state)
        && let Err(error) = vendetta_protocol_rt::page_state::save(directory, page, &read.state)
    {
        eprintln!("page state: {error:#}");
    }
}

/// [`keep`] for a page read at `turn` and not followed.
pub(super) fn keep_read(shared: &Shared, page: &str, read: &Read, turn: u64) {
    let directory = shared.hub.lock().pages.clone();
    let following = shared.page_state.lock();
    if !following.old(page, turn) {
        keep(&directory, page, read);
    }
}

/// A connection's saves of `page` go elsewhere: until as many [`sent`],
/// nothing read there is news.
pub(super) fn sending(shared: &Shared, page: &str) {
    let mut following = shared.page_state.lock();
    following.turn += 1;
    *following.saving.entry(page.to_owned()).or_default() += 1;
}

/// None of them is on its way any more.
pub(super) fn sent(shared: &Shared, page: &str) {
    let mut following = shared.page_state.lock();
    following.turn += 1;
    if let Some(count) = following.saving.get_mut(page) {
        *count -= 1;
        if *count == 0 {
            following.saving.remove(page);
        }
    }
    drop(following);
    shared.page_state.wake.notify_all();
}

/// Waits while a save of `page` is on its way, up to `timeout`: a page opened
/// again right after it saved reads what it saved.
pub(super) fn wait_sent(shared: &Shared, page: &str, timeout: Duration) {
    let following = shared.page_state.lock();
    let timeout = vendetta_protocol_rt::deadline::within(timeout);
    let _ = shared
        .page_state
        .wake
        .wait_timeout_while(following, timeout, |following| {
            following.saving.contains_key(page)
        })
        .map(drop);
}

/// `connection` saved `read` as the page's state elsewhere: its other
/// followers get it.
pub(super) fn saved(shared: &Shared, connection: u64, page: &str, read: &Read) {
    let directory = shared.hub.lock().pages.clone();
    let mut following = shared.page_state.lock();
    following.turn += 1;
    keep(&directory, page, read);
    let others = following.news(Some(connection), page, &read.state);
    drop(following);
    send(shared, others, page, &read.state);
}

/// What a thread that asks elsewhere does next.
enum Next {
    /// Asks for these pages, each with the etag held.
    Ask(Vec<(String, Home, String)>),
    Wait(Duration),
    /// No followed page is kept there.
    End,
}

fn next(shared: &Shared, place: &Place) -> Next {
    let mut following = shared.page_state.lock();
    let now = Instant::now();
    let away = |(page, followed): (&String, &Followed)| {
        let away = followed.away.as_ref()?;
        (away.home.place() == *place).then_some(())?;
        Some((page.clone(), away.home.clone(), away.etag.clone(), away.due))
    };
    let mut pages: Vec<_> = following.pages.iter().filter_map(away).collect();
    let Some(next) = pages.iter().map(|(.., due)| *due).min() else {
        following.asking.remove(place);
        return Next::End;
    };
    if next > now {
        return Next::Wait(next - now);
    }
    pages.retain(|(.., due)| *due <= now);
    let pages = pages.into_iter();
    Next::Ask(
        pages
            .map(|(page, home, etag, _)| (page, home, etag))
            .collect(),
    )
}

/// What a followed page has elsewhere, asked for at `turn`: its followers get
/// it when it is new. `None` is unchanged; a page that could not be read is
/// asked for again later.
fn heard(shared: &Shared, page: &str, read: Result<Option<Read>>, turn: u64) {
    let directory = shared.hub.lock().pages.clone();
    let mut following = shared.page_state.lock();
    let old = following.old(page, turn);
    let Some(away) = following
        .pages
        .get_mut(page)
        .and_then(|followed| followed.away.as_mut())
    else {
        return;
    };
    let read = match read {
        Ok(read) => {
            away.due = Instant::now() + ASK_EVERY;
            read
        }
        Err(_) => {
            away.due = Instant::now() + ASK_AGAIN;
            None
        }
    };
    let Some(read) = read.filter(|_| !old) else {
        return;
    };
    away.etag.clone_from(&read.etag);
    following.turn += 1;
    keep(&directory, page, &read);
    let others = following.news(None, page, &read.state);
    if !read.away
        && let Some(followed) = following.pages.get_mut(page)
    {
        followed.away = None;
        followed.stamp = stamp(&directory, page);
        following.dirty.insert(page.to_owned(), Instant::now());
    }
    drop(following);
    send(shared, others, page, &read.state);
    shared.page_state.wake.notify_all();
}

/// Asks for the followed pages kept at `place`, until none is: a place that
/// does not answer holds up no other's.
fn ask_elsewhere(shared: &Shared, place: &Place) {
    while !shared.stop.load(Ordering::Acquire) {
        match next(shared, place) {
            Next::End => return,
            Next::Wait(wait) => {
                let following = shared.page_state.lock();
                let _ = shared
                    .page_state
                    .wake
                    .wait_timeout(following, wait.min(TICK))
                    .map(drop);
            }
            Next::Ask(pages) => {
                for (page, home, etag) in pages {
                    let turn = turn(shared);
                    // One whose answer is lost is asked again.
                    let read = in_time(Instant::now(), || {
                        let client = client(shared)?;
                        read_there(&client, &home, Some(etag))
                    });
                    heard(shared, &page, read, turn);
                }
            }
        }
    }
}

/// Reads the dirty pages that settled and sends what changed.
fn settle(shared: &Shared, directory: &Path, now: Instant) {
    let ready: Vec<String> = {
        let mut following = shared.page_state.lock();
        let ready: Vec<String> = following
            .dirty
            .iter()
            .filter(|(page, at)| {
                now.duration_since(**at) >= SETTLE && !following.saving.contains_key(*page)
            })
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
        let Ok(value) = load(directory, &page) else {
            continue;
        };
        let Some(followed) = following
            .pages
            .get_mut(&page)
            .filter(|followed| followed.away.is_none())
        else {
            continue;
        };
        followed.stamp = stamp(directory, &page);
        let connections = following.news(None, &page, &value);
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
    if following.pages.get(page).is_some_and(|f| f.away.is_none()) {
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
                    if following.pages.values().all(|f| f.away.is_some()) {
                        // Nothing followed: no watch, no reads, until a `watch`.
                        watcher = None;
                        let _ = shared
                            .page_state
                            .wake
                            .wait_timeout(following, QUIET)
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
