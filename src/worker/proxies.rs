//! The coordinator's proxies on a joined worker (docs/dev/coordinator-proxies.md):
//! what its welcome said it runs, kept in `coordinator/proxies.json`, and
//! each of this worker's proxy targets mirrored from the coordinator's
//! folder for it into the one it would give its own proxies: the host's,
//! `coordinator/proxies/` (`claude.sock`, `git.sock`, and the `gitconfig`
//! naming it), each sandbox's, and each of its people's sandboxes', once this
//! worker knows it, whenever the coordinator said what it has ([`Word`]). Their
//! files are copied, and each connection to one of their sockets is a pipe
//! on the coordinator link, joined there to the coordinator's proxy for that
//! target. While the link is down a connection ends at once, and the next
//! one after the relink goes through.
//!
//! The coordinator asks what this worker's own proxies would ask
//! ([`proxy_call`]), answered by the same code, and this worker runs no
//! proxy it runs ([`elsewhere`]). Sandboxes reach the mirrored sockets
//! through their links as their own proxies' (`people::sandboxes::sockets`),
//! and the agents it starts on its host through their launch environment
//! ([`launch_environment`]). A worker joined to no coordinator, or one
//! whose coordinator runs no proxy, mirrors nothing and keeps its own
//! proxies as before.

use anyhow::{Context, Result, bail, ensure};
use base64::Engine as _;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::ErrorKind,
    os::unix::{
        fs::{DirBuilderExt, FileTypeExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::{
        Condvar, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use vendetta_base::link::wire::{File, Folder};
use vendetta_base::proxies::HOST;
use vendetta_base::proxies::{
    AGY_SOCKET, CLAUDE_PLUGIN, CLAUDE_SOCKET, CODEX_SOCKET, GIT_PLUGIN, GITCONFIG, claude, dir,
    git, joined, offered, told,
};
use vendetta_base::proxies::{FILE, coordinator_dir};
use vendetta_coordinator::coordinator::proxies::{is_git, valid_file, valid_socket};
use vendetta_protocol::rpc::coordinator::Proxies;
use vendetta_protocol_rt::poller::{Event, Events, PollMode, Poller};

/// The mirrored sockets, kept so they stay across a restart while unlinked.
const SOCKETS_FILE: &str = "proxy-sockets.json";
/// Connections one socket takes a second, at most, as a sandbox's link does.
const ACCEPTS_PER_SECOND: u32 = 256;
/// The most sockets mirrored, every target's together, and the most targets
/// whose files are kept.
const MAX_SOCKETS: usize = 1024;
/// The files kept, every target's together, in base64: more than one
/// `proxy_folders` line carries.
const MAX_FILE_BYTES: usize = 48 * 1024 * 1024;

/// Whether plugin `name` waits in standby here: the coordinator runs it for
/// this worker, and, for the Claude proxy, no target takes this worker's own
/// login (`[claude] login`, `claude@own`).
pub fn elsewhere(name: &str) -> bool {
    offered(name) && (name != CLAUDE_PLUGIN || !vendetta_people::claude_proxy::own_targets())
}

/// Whether a proxy's report counts: the coordinator's for a proxy it runs
/// for this worker, else this worker's own plugin's. The Claude proxy's
/// both count, each for its own targets.
pub fn counts(as_proxy: Option<&str>, plugin: &str) -> bool {
    as_proxy.is_some() || plugin == CLAUDE_PLUGIN || !elsewhere(plugin)
}

/// The coordinator's `proxy_call {method, params}` on its link: the
/// question of a proxy it runs for this worker, and the plugin whose it is.
pub fn proxy_call(coordinator: bool, params: Value) -> Result<(String, Value, &'static str)> {
    ensure!(coordinator, "proxy_call is only the coordinator's");
    let method = params["method"]
        .as_str()
        .context("proxy_call names a method")?
        .to_owned();
    let (plugin, runs) = match method.as_str() {
        "git_targets" | "git_report" => (GIT_PLUGIN, git()),
        "proxy_targets" | "proxy_report" => (CLAUDE_PLUGIN, claude()),
        "people" => (CLAUDE_PLUGIN, told().is_some()),
        _ => bail!("proxy_call: {method} is no proxy's"),
    };
    ensure!(
        runs,
        "proxy_call: the coordinator runs no {plugin} for this worker"
    );
    Ok((method, params["params"].clone(), plugin))
}

/// Keeps the coordinator's word from its welcome.
pub fn remember(proxies: &Proxies) {
    if told().as_ref() == Some(proxies) || (!proxies.any() && told().is_none()) {
        return;
    }
    let path = coordinator_dir().join(FILE);
    let written = serde_json::to_vec(proxies)
        .map_err(anyhow::Error::from)
        .and_then(|bytes| vendetta_protocol_rt::write_private(&path, &bytes));
    if let Err(error) = written {
        eprintln!("Coordinator: keeping its proxies: {error:#}");
    }
    sync();
}

// The mirror.

/// The mirrored sockets: (target, socket) and where it is served here.
type Wanted = BTreeMap<(String, String), PathBuf>;

/// The coordinator's word on its folders for this worker, whole: a target
/// this worker does not know yet, as a person's sandbox until their worker
/// lists it, is served once it does ([`refresh`]), as the coordinator says
/// each only once a link.
#[derive(Default)]
struct Word {
    /// (target, socket), kept in [`SOCKETS_FILE`] too.
    sockets: BTreeSet<(String, String)>,
    /// Each target's files, in memory alone: each link tells them again.
    files: BTreeMap<String, Files>,
    /// Whether the coordinator said it, on some link, or none has yet.
    heard: bool,
}

struct Files {
    told: Vec<File>,
    /// The folder on this side they were last written to.
    written: Option<PathBuf>,
    /// Why they could not be, said once.
    failed: Option<String>,
}

impl Word {
    /// The word `told` replaces this one with: a target's files stay as they
    /// were where it says nothing of them.
    fn next(&mut self, told: Vec<Folder>) -> Word {
        let mut next = Word {
            heard: true,
            ..Word::default()
        };
        let mut bytes = 0;
        for Folder {
            target,
            sockets,
            files,
        } in told
        {
            for socket in sockets.into_iter().filter(|name| valid_socket(name)) {
                if next.sockets.len() < MAX_SOCKETS {
                    next.sockets.insert((target.clone(), socket));
                }
            }
            let files = match files {
                Some(mut told) => {
                    told.retain(|file| valid_file(&file.path));
                    told.truncate(1);
                    Some(Files {
                        told,
                        written: None,
                        failed: None,
                    })
                }
                None => self.files.remove(&target),
            };
            let Some(files) = files else { continue };
            let size = files
                .told
                .iter()
                .filter_map(|file| file.data.as_ref())
                .map(String::len)
                .sum::<usize>();
            if next.files.len() < MAX_SOCKETS && bytes + size <= MAX_FILE_BYTES {
                bytes += size;
                next.files.insert(target, files);
            } else {
                eprintln!("Coordinator proxies: {target}: too many files to keep");
            }
        }
        next
    }
}

/// The coordinator's `proxy_folders`: every target's sockets and, where
/// they changed, files, mirrored into this worker's folders for them.
pub fn folders(told: Vec<Folder>) {
    let changed = with_word(|word| {
        let next = word.next(told);
        let changed = !word.heard || next.sockets != word.sockets;
        *word = next;
        changed.then(|| serde_json::to_vec(&word.sockets))
    });
    if let Some(sockets) = changed {
        let path = coordinator_dir().join(SOCKETS_FILE);
        let kept = sockets
            .map_err(anyhow::Error::from)
            .and_then(|bytes| vendetta_protocol_rt::write_private(&path, &bytes));
        if let Err(error) = kept {
            eprintln!("Coordinator proxies: keeping its sockets: {error:#}");
        }
    }
    refresh();
    wake_awaiting();
}

/// Reads which targets this worker has for the coordinator's git proxy, and
/// writes the files the coordinator told for each into its folder.
fn refresh_git_folders() {
    let mut folders = GIT_FOLDERS.lock().unwrap();
    *folders = if git() {
        vendetta_people::git_proxy::current_targets()
            .into_iter()
            .map(|target| (target.id, target.dir))
            .collect()
    } else {
        // Another coordinator's, or this one's again, come with its link: asked
        // anew, as one may have come since.
        with_word(|word| {
            if !git() {
                word.files.clear();
            }
        });
        return folders.clear();
    };
    with_word(|word| {
        for (target, files) in &mut word.files {
            let Some(dir) = folders.get(target) else {
                // Written anew if it returns.
                files.written = None;
                continue;
            };
            if files.written.as_ref() == Some(dir)
                && files.told.iter().all(|file| dir.join(&file.path).exists())
            {
                continue;
            }
            match mirror(dir, &files.told) {
                Ok(()) => (files.written, files.failed) = (Some(dir.clone()), None),
                Err(error) => {
                    let why = format!("{error:#}");
                    if files.failed.as_ref() != Some(&why) {
                        eprintln!("Coordinator proxies: {target}: {why}");
                    }
                    files.failed = Some(why);
                }
            }
        }
    });
}

fn folder(path: &Path) -> Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .with_context(|| format!("Make {}", path.display()))
}

/// Brings a target's git folder `dir` to `files`: the `gitconfig`,
/// written whole when it differs, through a temporary file beside it, and
/// removed when not told. Sockets stay: they are [`sync`]'s.
fn mirror(dir: &Path, files: &[File]) -> Result<()> {
    let mut kept = false;
    for file in files.iter().filter(|file| valid_file(&file.path)) {
        let path = dir.join(&file.path);
        ensure!(file.link.is_none(), "{} is a file, not a link", file.path);
        kept = true;
        folder(dir)?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(file.data.as_deref().unwrap_or_default())
            .context("A file's contents are base64")?;
        let mode = file.mode & 0o700;
        let same = std::fs::symlink_metadata(&path)
            .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o777 == mode)
            && std::fs::read(&path).is_ok_and(|now| now == bytes);
        if same {
            continue;
        }
        let temporary = dir.join(format!(".{}.mirror", file.path));
        let _ = std::fs::remove_file(&temporary);
        std::fs::write(&temporary, &bytes)?;
        std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(mode))?;
        std::fs::rename(&temporary, &path).with_context(|| format!("Write {}", path.display()))?;
    }
    if !kept {
        let _ = std::fs::remove_file(dir.join(GITCONFIG));
    }
    Ok(())
}

struct Listening {
    path: PathBuf,
    /// The socket file's device and inode: stopping removes only this one,
    /// never one this worker's own proxy bound there since.
    inode: (u64, u64),
    /// Its listener's key in [`ACCEPTING`].
    key: u64,
}

/// A listener handed over whose target is not served yet.
struct Waiting {
    path: PathBuf,
    /// The socket file's, as [`Listening`]'s.
    inode: (u64, u64),
    listener: UnixListener,
}

impl Waiting {
    fn close(self) {
        drop(self.listener);
        unlink(&self.path, self.inode);
    }
}

vendetta_instance::instance_local! {
    /// The Claude sockets of the targets whose login is the coordinator's:
    /// served here whether or not it can serve them now, so a request while it
    /// cannot is refused with why ([`refuse`]). Kept by [`watch`].
    static CLAUDE_SOCKETS: Mutex<Option<Wanted>> = Mutex::new(None);
}
vendetta_instance::instance_local! {
    static ADOPTED: Mutex<BTreeMap<(String, String), Waiting>> =
        Mutex::new(BTreeMap::new());
}
vendetta_instance::instance_local! {
    static STOP_SERVING: AtomicBool = AtomicBool::new(false);
}
vendetta_instance::instance_local! {
    static WATCHED: AtomicBool = AtomicBool::new(false);
}

/// Reads which targets this worker has now, and serves each what it takes of
/// the coordinator's: one that came since the coordinator's word on it too,
/// and one that went no more.
pub(crate) fn refresh() {
    refresh_claude_sockets();
    refresh_git_folders();
    sync();
}

fn refresh_claude_sockets() {
    // Held while read, so an older reading never replaces a newer one.
    let mut sockets = CLAUDE_SOCKETS.lock().unwrap();
    let wanted: Wanted = vendetta_people::claude_proxy::served_targets()
        .into_iter()
        .filter(|target| target.login == vendetta_base::logins::Login::Coordinator)
        .flat_map(|target| {
            // Codex's and agy's logins come from Claude's source, to
            // the targets granted them (#298, #299, #341).
            [
                (CLAUDE_SOCKET, target.claude),
                (CODEX_SOCKET, target.codex),
                (AGY_SOCKET, target.agy),
            ]
            .into_iter()
            .filter(|(_, gets)| *gets)
            .map(|(socket, _)| {
                let path = target.dir.join(socket);
                ((target.id.clone(), socket.to_owned()), path)
            })
            .collect::<Vec<_>>()
        })
        .take(MAX_SOCKETS)
        .collect();
    let host = wanted.keys().any(|(target, _)| target == HOST);
    if host {
        vendetta_people::login_bridge::ensure();
    }
    // agy run by hand here signs in on its own again, unless agy's
    // agents take the coordinator's Google login by default: on
    // the host, or in a sandbox granted it.
    let agy = vendetta_agents::agents::logins::defaults("agy")
        .get(&vendetta_protocol::LoginProvider::Google)
        == Some(&vendetta_base::logins::Login::Coordinator);
    if !(agy && (host || vendetta_base::settings::sandboxes::inside())) {
        vendetta_people::login_bridge::clear_agy();
    }
    *sockets = Some(wanted);
}

/// Every couple of seconds: [`refresh`]. Joined or not.
pub fn watch() {
    if vendetta_base::settings::person::is_person() || WATCHED.swap(true, Ordering::AcqRel) {
        return;
    }
    refresh();
    let _ = vendetta_instance::Builder::new()
        .name("claude-sources".into())
        .spawn(|| {
            let interval = vendetta_protocol::timer("CLAUDE_SOURCES", Duration::from_secs(2));
            loop {
                thread::sleep(interval);
                if STOP_SERVING.load(Ordering::Acquire) {
                    return;
                }
                refresh();
            }
        });
}

/// An in-flight connection waiting for the coordinator link or target word,
/// handed over across a worker restart.
pub struct AwaitingStream {
    pub target: String,
    pub socket: String,
    pub remaining_ms: u64,
    pub stream: UnixStream,
}

/// Listeners and awaiting connections handed over across a worker restart.
pub struct Handover {
    pub listeners: Vec<(String, String, PathBuf, UnixListener)>,
    pub awaiting: Vec<AwaitingStream>,
}

/// Registers listeners handed over from the previous worker process before [`sync`].
pub fn adopt(listeners: Vec<(String, String, PathBuf, UnixListener)>) {
    if STOP_SERVING.load(Ordering::Acquire) {
        return;
    }
    {
        let mut adopted = ADOPTED.lock().unwrap();
        for (target, socket, path, listener) in listeners {
            // One whose file is gone has nothing to reach it.
            if let Some(inode) = inode(&path) {
                let waiting = Waiting {
                    path,
                    inode,
                    listener,
                };
                adopted.insert((target, socket), waiting);
            }
        }
    }
    sync();
}

/// Resumes awaiting connections handed over from the previous worker process.
pub fn adopt_awaiting(items: Vec<AwaitingStream>) {
    if STOP_SERVING.load(Ordering::Acquire) {
        return;
    }
    for item in items {
        let timeout = Duration::from_millis(item.remaining_ms.max(1));
        await_ready_with(&item.target, &item.socket, item.stream, timeout);
    }
}

/// Stops accepting on all mirrored proxy sockets and returns the open listeners
/// and any awaiting connections without removing their socket files, for handover
/// across a worker restart.
pub fn stop_for_handover() -> Handover {
    STOP_SERVING.store(true, Ordering::Release);
    let drained = std::mem::take(&mut *SERVED.lock().unwrap());
    let mut listeners = Vec::with_capacity(drained.len());
    // Only those still behind their path: the next worker takes the file
    // there for the listener's own.
    for ((target, socket), listening) in drained {
        if let Some(listener) = ACCEPTING.remove(listening.key)
            && inode(&listening.path) == Some(listening.inode)
        {
            listeners.push((target, socket, listening.path, listener));
        }
    }
    wake_awaiting();
    let threads = std::mem::take(&mut *AWAIT_THREADS.lock().unwrap());
    let mut awaiting = Vec::new();
    for thread in threads {
        if let Ok(Some(item)) = thread.join() {
            awaiting.push(item);
        }
    }
    // Those still waiting for their target wait on in the next worker.
    for ((target, socket), waiting) in std::mem::take(&mut *ADOPTED.lock().unwrap()) {
        if inode(&waiting.path) == Some(waiting.inode) {
            listeners.push((target, socket, waiting.path, waiting.listener));
        }
    }
    Handover {
        listeners,
        awaiting,
    }
}

vendetta_instance::instance_local! {
    static SERVED: Mutex<BTreeMap<(String, String), Listening>> = Mutex::new(BTreeMap::new());
}
vendetta_instance::instance_local! {
    /// The coordinator's latest word, else what was kept of it.
    static WORD: Mutex<Option<Word>> = Mutex::new(None);
}
vendetta_instance::instance_local! {
    /// Each target of the coordinator's git proxy this worker has, and its
    /// folder on this side.
    static GIT_FOLDERS: Mutex<BTreeMap<String, PathBuf>> = Mutex::new(BTreeMap::new());
}
vendetta_instance::instance_local! {
    /// The proxies the last [`sync`] mirrored: one that moved forgets its reports.
    static MIRRORED: Mutex<(bool, bool)> = Mutex::new((false, false));
}

/// Runs `f` on the coordinator's word, else what was kept of it.
fn with_word<R>(f: impl FnOnce(&mut Word) -> R) -> R {
    let mut word = WORD.lock().unwrap();
    f(word.get_or_insert_with(|| {
        let kept = std::fs::read(coordinator_dir().join(SOCKETS_FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Vec<(String, String)>>(&bytes).ok());
        Word {
            heard: kept.is_some(),
            sockets: kept
                .unwrap_or_default()
                .into_iter()
                .filter(|(_, socket)| valid_socket(socket))
                .take(MAX_SOCKETS)
                .collect(),
            files: BTreeMap::new(),
        }
    }))
}

/// Whether the coordinator's word has `target`'s `socket`: its folder there has it.
fn told_of(target: &str, socket: &str) -> bool {
    with_word(|word| {
        word.sockets
            .contains(&(target.to_owned(), socket.to_owned()))
    })
}

/// Whether `target`'s `socket` is served here: a connection handed over may
/// be of a target this worker does not know yet. Never asked while accepting,
/// as [`sync`] stops listeners holding the same lock.
fn serves(target: &str, socket: &str) -> bool {
    SERVED
        .lock()
        .unwrap()
        .contains_key(&(target.to_owned(), socket.to_owned()))
}

/// Serves exactly the mirrored sockets of the proxies the coordinator's
/// word gives, of the targets this worker has: bound when it runs that proxy, gone when it does not or
/// this worker left. Called on each pass of the link's thread, at each
/// welcome, and for each `proxy_folders`.
pub fn sync() {
    if STOP_SERVING.load(Ordering::Acquire) {
        return;
    }
    let proxies = told().unwrap_or_default();
    let (claude, git) = (proxies.claude, !proxies.git.is_empty());
    {
        // A proxy that moved, to the coordinator or back: the reports of
        // whichever ran it go, and the other's come.
        let mut mirrored = MIRRORED.lock().unwrap();
        if mirrored.0 != claude {
            vendetta_people::claude_proxy::forget_coordinator();
        }
        if mirrored.1 != git {
            vendetta_people::git_proxy::forget();
        }
        *mirrored = (claude, git);
    }
    let mut served = SERVED.lock().unwrap();
    // Handed over meanwhile.
    if STOP_SERVING.load(Ordering::Acquire) {
        return;
    }
    // A worker that never joined, and keeps no Claude sockets, has nothing to do.
    let (claude_ready, claude_sockets) = {
        let guard = CLAUDE_SOCKETS.lock().unwrap();
        (guard.is_some(), guard.clone().unwrap_or_default())
    };
    let (heard, told) = with_word(|word| (word.heard, word.sockets.clone()));
    let mut wanted: Wanted = if git {
        let folders = GIT_FOLDERS.lock().unwrap();
        told.iter()
            .filter(|(_, socket)| is_git(socket))
            .filter_map(|key| Some((key.clone(), folders.get(&key.0)?.join(&key.1))))
            .collect()
    } else {
        Wanted::new()
    };
    // Claude's: at once, linked or not. A connection before the coordinator
    // serves its target waits for it there ([`accept`]), and one it cannot
    // serve is refused with why; a socket gone for that while gave an agent
    // started then nothing to reach (#417).
    wanted.extend(claude_sockets);
    let gone: Vec<_> = served
        .iter()
        .filter(|(key, listening)| {
            !(!claude_ready && !is_git(&key.1)) && wanted.get(*key) != Some(&listening.path)
        })
        .map(|(key, _)| key.clone())
        .collect();
    for key in gone {
        if let Some(listening) = served.remove(&key) {
            stop(listening);
        }
    }
    let mut came = false;
    for (key, path) in wanted {
        if served
            .get(&key)
            .is_some_and(|listening| listening.path.exists())
        {
            continue;
        }
        if let Some(listening) = served.remove(&key) {
            stop(listening);
        }
        match bind(&key.0, &key.1, &path) {
            Ok(listening) => {
                served.insert(key, listening);
                came = true;
            }
            Err(error) => eprintln!("Coordinator proxies: serving {}: {error:#}", path.display()),
        }
    }
    {
        // One handed over whose target this worker does not know yet waits,
        // its connections with it, while the coordinator's word has it, or
        // before its first word.
        let mut adopted = ADOPTED.lock().unwrap();
        let leftover: Vec<_> = adopted
            .keys()
            .filter(|key| {
                let (offered, asked) = if is_git(&key.1) {
                    (git, true)
                } else {
                    (claude, claude_ready)
                };
                let waits = offered && (!heard || told.contains(*key));
                asked && (served.contains_key(*key) || !waits)
            })
            .cloned()
            .collect();
        for key in leftover {
            if let Some(waiting) = adopted.remove(&key) {
                waiting.close();
            }
        }
    }
    drop(served);
    if !git {
        let _ = std::fs::remove_file(dir().join(GITCONFIG));
    }
    if came {
        wake_awaiting();
    }
}

fn inode(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(path)
        .ok()
        .map(|meta| (meta.dev(), meta.ino()))
}

fn stop(listening: Listening) {
    drop(ACCEPTING.remove(listening.key));
    unlink(&listening.path, listening.inode);
}

/// Removes the socket at `path` while it is still the one bound: another
/// proxy that took the path over keeps its own.
fn unlink(path: &Path, bound: (u64, u64)) {
    if inode(path) == Some(bound) {
        let _ = std::fs::remove_file(path);
    }
}

fn bind(target: &str, socket: &str, path: &Path) -> Result<Listening> {
    let adopted = ADOPTED
        .lock()
        .unwrap()
        .remove(&(target.to_owned(), socket.to_owned()));
    let listener = match adopted {
        Some(waiting) if waiting.path == path && inode(path) == Some(waiting.inode) => {
            waiting.listener
        }
        Some(waiting) => {
            waiting.close();
            bind_new(target, path)?
        }
        None => bind_new(target, path)?,
    };
    let inode = inode(path).context("A socket just bound")?;
    listener.set_nonblocking(true)?;
    let key = ACCEPTING
        .add(target, socket, listener)
        .context("Accept on a proxy socket")?;
    Ok(Listening {
        path: path.to_path_buf(),
        inode,
        key,
    })
}

fn bind_new(target: &str, path: &Path) -> Result<UnixListener> {
    let parent = path.parent().context("A socket has a folder")?;
    folder(parent)?;
    if target == HOST {
        std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
    }
    if let Ok(metadata) = std::fs::symlink_metadata(path) {
        ensure!(
            metadata.file_type().is_socket(),
            "{} is not a socket",
            path.display()
        );
        std::fs::remove_file(path)?;
    }
    let listener = UnixListener::bind(path).with_context(|| format!("Bind {}", path.display()))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

vendetta_instance::instance_local! {
    /// Every mirrored socket's listener, accepted on by one thread.
    static ACCEPTING: Accepting = Accepting::new();
}

/// The mirrored sockets' listeners, and the one thread that accepts on
/// them while any is open.
struct Accepting {
    poller: Poller,
    state: Mutex<AcceptState>,
}

#[derive(Default)]
struct AcceptState {
    listeners: std::collections::HashMap<u64, Accepted>,
    next: u64,
    running: bool,
}

struct Accepted {
    target: String,
    socket: String,
    listener: UnixListener,
    /// This second's start, and how many it took in it.
    second: Instant,
    taken: u32,
    /// Taking none until then: it took its second's share, or failed.
    paused: Option<Instant>,
}

impl Accepting {
    fn new() -> Self {
        Self {
            poller: Poller::new().expect("the proxies' poller"),
            state: Mutex::default(),
        }
    }

    /// Accepts on `listener`, nonblocking, until [`Self::remove`].
    fn add(&self, target: &str, socket: &str, listener: UnixListener) -> Result<u64> {
        let mut state = self.state.lock().unwrap();
        let key = state.next;
        state.next += 1;
        self.poller
            .add(&listener, Event::readable(key as usize), PollMode::Level)?;
        state.listeners.insert(
            key,
            Accepted {
                target: target.to_owned(),
                socket: socket.to_owned(),
                listener,
                second: Instant::now(),
                taken: 0,
                paused: None,
            },
        );
        if !state.running {
            let spawned = vendetta_instance::Builder::new()
                .name("proxy accept".into())
                .spawn(|| ACCEPTING.run());
            if let Err(error) = spawned {
                if let Some(accepted) = state.listeners.remove(&key) {
                    self.poller.delete(&accepted.listener);
                }
                return Err(error.into());
            }
            state.running = true;
        }
        Ok(key)
    }

    /// Takes listener `key` back: nothing more is accepted on it once this returns.
    fn remove(&self, key: u64) -> Option<UnixListener> {
        let accepted = self.state.lock().unwrap().listeners.remove(&key)?;
        self.poller.delete(&accepted.listener);
        self.poller.wake();
        Some(accepted.listener)
    }

    fn run(&self) {
        let mut events = Events::new();
        loop {
            let wait = {
                let mut state = self.state.lock().unwrap();
                if state.listeners.is_empty() {
                    state.running = false;
                    return;
                }
                state
                    .listeners
                    .values()
                    .filter_map(|accepted| accepted.paused)
                    .min()
                    .map(|until| until.saturating_duration_since(Instant::now()))
            };
            self.poller.wait(&mut events, wait);
            // Held while it accepts, so a listener removed takes nothing after.
            let mut state = self.state.lock().unwrap();
            for event in events.iter() {
                let key = event.key as u64;
                if let Some(accepted) = state.listeners.get_mut(&key) {
                    self.take(accepted);
                }
            }
            let now = Instant::now();
            for (key, accepted) in state.listeners.iter_mut() {
                if accepted.paused.is_some_and(|until| now >= until) {
                    accepted.paused = None;
                    let _ = self.poller.add(
                        &accepted.listener,
                        Event::readable(*key as usize),
                        PollMode::Level,
                    );
                }
            }
        }
    }

    /// Takes what waits on one listener, up to its second's share.
    fn take(&self, accepted: &mut Accepted) {
        loop {
            if accepted.second.elapsed() >= Duration::from_secs(1) {
                (accepted.second, accepted.taken) = (Instant::now(), 0);
            }
            if accepted.taken >= ACCEPTS_PER_SECOND {
                let until = accepted.second + Duration::from_secs(1);
                return self.pause(accepted, until);
            }
            match accepted.listener.accept() {
                Ok((stream, _)) => {
                    accepted.taken += 1;
                    let _ = stream.set_nonblocking(false);
                    carry(&accepted.target, &accepted.socket, stream);
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => return,
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(_) => {
                    return self.pause(accepted, Instant::now() + Duration::from_millis(100));
                }
            }
        }
    }

    fn pause(&self, accepted: &mut Accepted, until: Instant) {
        self.poller.delete(&accepted.listener);
        accepted.paused = Some(until);
    }
}

/// Carries a connection over the link, or ends it while there is none.
fn carry(target: &str, socket: &str, stream: UnixStream) {
    // SAFETY: getuid has no failure mode.
    let me = unsafe { libc::getuid() };
    // This account's processes only, as the proxies' own sockets take.
    if !vendetta_protocol_rt::process::peer(&stream).is_ok_and(|(_, uid)| uid == me) {
        return;
    }
    let link = vendetta_base::link::link().filter(|link| !link.closed());
    let login_socket = !is_git(socket);
    if link.is_none() {
        if !login_socket {
            // Unlinked: the client sees its connection end, and tries again later.
            return;
        }
        if !joined() {
            refuse_soon(stream, socket, NOT_JOINED);
            return;
        }
        await_ready(target, socket, stream);
        return;
    }
    let Some(link) = link else {
        return;
    };
    if login_socket && !joined() {
        refuse_soon(stream, socket, NOT_JOINED);
        return;
    }
    if login_socket && !claude() {
        refuse_soon(stream, socket, NOT_OFFERED);
        return;
    }
    if login_socket && !told_of(target, socket) {
        await_ready(target, socket, stream);
        return;
    }
    if let Err((stream, error)) = link.try_open_pipe(target, socket, stream) {
        eprintln!("Coordinator proxies: a {socket} connection: {error:#}");
        if login_socket && joined() {
            await_ready(target, socket, stream);
        }
    }
}

vendetta_instance::instance_local! {
    /// Login connections waiting for the coordinator to link or serve their target.
    static AWAITING: AtomicUsize = AtomicUsize::new(0);
}
vendetta_instance::instance_local! {
    static AWAIT_WAKE: (Mutex<()>, Condvar) = (Mutex::new(()), Condvar::new());
}
vendetta_instance::instance_local! {
    static AWAIT_THREADS: Mutex<Vec<thread::JoinHandle<Option<AwaitingStream>>>> =
        Mutex::new(Vec::new());
}
/// The most that wait at once; the rest are refused at once.
const MAX_AWAITING: usize = 64;

/// How many login connections are currently waiting for the coordinator link.
pub fn awaiting() -> usize {
    AWAITING.load(Ordering::Acquire)
}

/// Wakes any waiting login connections so they can check the link or hand over.
pub fn wake_awaiting() {
    AWAIT_WAKE.1.notify_all();
}

/// Waits while the link is coming up, the coordinator has not yet told us
/// about `target`/`socket`, or this worker does not serve it yet, then opens the pipe or refuses with why.
fn await_ready(target: &str, socket: &str, stream: UnixStream) {
    let timeout = vendetta_protocol::timer("PROXY_TOLD", Duration::from_secs(30));
    await_ready_with(target, socket, stream, timeout);
}

fn await_ready_with(target: &str, socket: &str, mut stream: UnixStream, timeout: Duration) {
    let login_socket = !is_git(socket);
    if AWAITING.fetch_add(1, Ordering::AcqRel) >= MAX_AWAITING {
        AWAITING.fetch_sub(1, Ordering::AcqRel);
        if login_socket {
            refuse_soon(stream, socket, STARTING);
        }
        return;
    }
    let (target, socket) = (target.to_owned(), socket.to_owned());
    let spawned = vendetta_instance::Builder::new()
        .name("login await".into())
        .spawn(move || -> Option<AwaitingStream> {
            let deadline = Instant::now() + timeout;
            let mut why = Some(STARTING);
            loop {
                if STOP_SERVING.load(Ordering::Acquire) {
                    let remaining_ms = deadline
                        .saturating_duration_since(Instant::now())
                        .as_millis()
                        .min(u64::MAX as u128) as u64;
                    AWAITING.fetch_sub(1, Ordering::AcqRel);
                    return Some(AwaitingStream {
                        target,
                        socket,
                        remaining_ms,
                        stream,
                    });
                }
                if Instant::now() >= deadline {
                    break;
                }
                if !joined() {
                    why = Some(NOT_JOINED);
                    break;
                }
                if let Some(link) = vendetta_base::link::link().filter(|link| !link.closed()) {
                    if !login_socket {
                        match link.try_open_pipe(&target, &socket, stream) {
                            Ok(()) => {
                                AWAITING.fetch_sub(1, Ordering::AcqRel);
                                return None;
                            }
                            Err((returned, error)) => {
                                eprintln!("Coordinator proxies: a {socket} connection: {error:#}");
                                stream = returned;
                                why = Some(UNREACHABLE);
                            }
                        }
                    } else if !claude() {
                        why = Some(NOT_OFFERED);
                        break;
                    } else if serves(&target, &socket) && told_of(&target, &socket) {
                        match link.try_open_pipe(&target, &socket, stream) {
                            Ok(()) => {
                                AWAITING.fetch_sub(1, Ordering::AcqRel);
                                return None;
                            }
                            Err((returned, error)) => {
                                eprintln!("Coordinator proxies: a {socket} connection: {error:#}");
                                stream = returned;
                                why = Some(UNREACHABLE);
                            }
                        }
                    } else {
                        why = Some(STARTING);
                    }
                } else {
                    why = Some(UNREACHABLE);
                }
                let wait = deadline
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(50));
                if !wait.is_zero() {
                    let (lock, cv) = &*AWAIT_WAKE;
                    let guard = lock.lock().unwrap();
                    let _ = cv.wait_timeout(guard, wait);
                }
            }
            AWAITING.fetch_sub(1, Ordering::AcqRel);
            if login_socket && let Some(why) = why {
                refuse(stream, &login_why(&socket, why));
            }
            None
        });
    match spawned {
        Ok(handle) => {
            let mut threads = AWAIT_THREADS.lock().unwrap();
            threads.retain(|thread| !thread.is_finished());
            threads.push(handle);
        }
        Err(_) => {
            AWAITING.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

const NOT_JOINED: &str = "Vendetta: this Claude login comes from the coordinator, and this worker is not joined to one. Join a coordinator, or take this worker's own login: vendetta share TARGET --claude-login own.";
const UNREACHABLE: &str = "Vendetta: the coordinator is unreachable, and this Claude login comes from it. Agents on this worker's own login keep working; this one works again once the coordinator is back.";
const STARTING: &str = "Vendetta: this Claude login comes from the coordinator, which has not started serving it for this worker yet. Try again in a moment.";
const NOT_OFFERED: &str = "Vendetta: this Claude login comes from the coordinator, which runs no Claude proxy. Add [plugins.claude-proxy] to the coordinator, or take this worker's own login: vendetta share TARGET --claude-login own.";

/// `why` for the login `socket` gives.
fn login_why(socket: &str, why: &str) -> String {
    let login = match socket {
        CODEX_SOCKET => "Codex",
        AGY_SOCKET => "Antigravity",
        _ => "Claude",
    };
    why.replace("Claude login", &format!("{login} login"))
}

/// [`refuse`] on a thread of its own.
fn refuse_soon(stream: UnixStream, socket: &str, why: &str) {
    let why = login_why(socket, why);
    let _ = vendetta_instance::Builder::new()
        .name("login refusal".into())
        .spawn(move || refuse(stream, &why));
}

/// Answers a Claude request the coordinator cannot serve now with an API
/// error naming why, after reading its head, so Claude shows it.
fn refuse(stream: UnixStream, why: &str) {
    use std::io::{Read, Write};
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let mut stream = stream;
    let (mut head, mut buffer) = (Vec::new(), [0u8; 4096]);
    while head.len() < 64 * 1024 && !head.windows(4).any(|four| four == b"\r\n\r\n") {
        match stream.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(read) => head.extend_from_slice(&buffer[..read]),
        }
    }
    let _ = stream.write_all(refusal(why).as_bytes());
    let _ = stream.shutdown(std::net::Shutdown::Both);
}

/// The HTTP answer [`refuse`] sends: 503, which Claude retries, and an API
/// error with `why` as its message.
fn refusal(why: &str) -> String {
    let body = serde_json::json!({"type": "error", "error": {"type": "api_error", "message": why}})
        .to_string();
    format!(
        "HTTP/1.1 503 Service Unavailable\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn one_thread_accepts_on_every_mirrored_socket_and_ends_with_them() {
        use std::io::Read;
        let directory = vendetta_layers_testing::tempdir().unwrap();
        let threads = || {
            std::fs::read_dir("/proc/self/task")
                .unwrap()
                .filter_map(|task| std::fs::read_to_string(task.ok()?.path().join("comm")).ok())
                .filter(|comm| comm.trim_end() == "proxy accept")
                .count()
        };
        let listening: Vec<_> = (0..12)
            .map(|index| {
                let path = directory.path().join(format!("t{index}/git.sock"));
                (
                    super::bind(&format!("t{index}"), "git.sock", &path).unwrap(),
                    path,
                )
            })
            .collect();
        // Unlinked, a git connection on any of them ends at once.
        for (_, path) in &listening {
            let mut client = std::os::unix::net::UnixStream::connect(path).unwrap();
            client
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            assert_eq!(client.read(&mut [0; 8]).unwrap(), 0);
        }
        // Counted once it has answered: a thread names itself only after it starts.
        assert_eq!(threads(), 1);
        for (listening, path) in listening {
            super::stop(listening);
            assert!(!path.exists());
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while threads() > 0 {
            assert!(
                std::time::Instant::now() < deadline,
                "the accepting thread stayed"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[test]
    fn a_refusal_is_an_api_error_claude_shows() {
        let text = refusal(UNREACHABLE);
        let (head, body) = text.split_once("\r\n\r\n").unwrap();
        assert!(head.starts_with("HTTP/1.1 503 "), "{head}");
        assert!(
            head.contains(&format!("content-length: {}", body.len())),
            "{head}"
        );
        let body: serde_json::Value = serde_json::from_str(body).unwrap();
        assert_eq!(body["error"]["type"], "api_error");
        assert!(
            body["error"]["message"]
                .as_str()
                .unwrap()
                .contains("unreachable")
        );
    }

    use super::*;
    use vendetta_base::proxies::granted;

    #[test]
    fn a_launch_takes_the_environment_before_its_command() {
        let environment = vec!["A=1".to_owned()];
        assert_eq!(
            vendetta_agents::agents::launch::launch_command(&environment, &["claude", "--x"]),
            ["env", "--", "A=1", "claude", "--x"]
        );
        assert_eq!(
            vendetta_agents::agents::launch::launch_command(&[], &["claude"]),
            ["claude"]
        );
    }

    #[test]
    fn claude_and_omp_reach_the_login_only_through_the_socket() {
        let socket = Path::new("/run/x/claude.sock");
        let claude = vendetta_people::claude_proxy::claude_login_environment("claude", socket);
        assert!(claude.contains(&"ANTHROPIC_UNIX_SOCKET=/run/x/claude.sock".to_owned()));
        // omp's own base URL; Claude's socket mode kept for a `claude` omp runs.
        let omp = vendetta_people::claude_proxy::claude_login_environment("omp", socket);
        assert_eq!(
            omp,
            [
                "ANTHROPIC_UNIX_SOCKET=/run/x/claude.sock",
                "ANTHROPIC_BASE_URL=http://claude.vendetta.invalid",
                "CLAUDE_CODE_OAUTH_TOKEN=ssh-placeholder",
                "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1",
                "VENDETTA_ANTHROPIC_UNIX_SOCKET=/run/x/claude.sock",
            ]
        );
        assert!(
            vendetta_people::claude_proxy::claude_login_environment("codex", socket).is_empty()
        );
    }

    #[test]
    fn a_login_is_granted_only_while_its_socket_is_one() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("codex.sock");
        assert!(!granted(&socket));
        std::fs::write(&socket, "").unwrap();
        assert!(!granted(&socket), "a file is no socket");
        std::fs::remove_file(&socket).unwrap();
        let _listener = UnixListener::bind(&socket).unwrap();
        assert!(granted(&socket));
    }

    #[test]
    fn only_the_coordinator_asks_and_only_a_proxys_questions() {
        assert!(proxy_call(false, serde_json::json!({"method": "proxy_targets"})).is_err());
        let error = proxy_call(true, serde_json::json!({"method": "list_agents"})).unwrap_err();
        assert!(format!("{error:#}").contains("no proxy's"), "{error:#}");
    }

    #[test]
    fn a_mirror_writes_the_gitconfig_and_removes_it_when_not_told() {
        let dir = tempfile::tempdir().unwrap();
        let git = dir.path().join("git");
        let file = |path: &str, text: &str| File {
            path: path.into(),
            mode: 0o600,
            data: Some(base64::engine::general_purpose::STANDARD.encode(text)),
            link: None,
        };
        // The tools plugin's own folder there is never the mirror's.
        std::fs::create_dir_all(git.join("shared/plugin")).unwrap();
        std::fs::write(git.join("shared/plugin/.mcp.json"), "{}").unwrap();
        mirror(&git, &[file("gitconfig", "[x]\n"), file("shared/x", "no")]).unwrap();
        assert_eq!(
            std::fs::read_to_string(git.join("gitconfig")).unwrap(),
            "[x]\n"
        );
        let mode = std::fs::metadata(git.join("gitconfig"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        assert!(!git.join("shared/x").exists());
        mirror(&git, &[]).unwrap();
        assert!(!git.join("gitconfig").exists());
        assert!(git.join("shared/plugin/.mcp.json").exists());
        let link = File {
            link: Some("../etc".into()),
            ..file("gitconfig", "")
        };
        assert!(mirror(&git, &[link]).is_err());
    }
    #[test]
    fn a_word_keeps_what_it_may_and_files_it_says_nothing_of() {
        let file = |path: &str, data: String| File {
            path: path.into(),
            mode: 0o600,
            data: Some(data),
            link: None,
        };
        let folder = |target: String, files| Folder {
            target,
            sockets: vec!["git.sock".into(), "../x.sock".into()],
            files,
        };
        let config = || {
            vec![
                file("../x", "eA==".into()),
                file("gitconfig", "eA==".into()),
            ]
        };
        let mut word = Word::default().next(vec![folder("a".into(), Some(config()))]);
        let sockets: Vec<_> = word.sockets.iter().cloned().collect();
        assert_eq!(sockets, [("a".to_owned(), "git.sock".to_owned())]);
        assert_eq!(word.files["a"].told, config()[1..]);
        word.files.get_mut("a").unwrap().written = Some("/x".into());

        // Unsaid, its files stay, written; said again, they are written anew.
        let mut word = word.next(vec![folder("a".into(), None)]);
        assert_eq!(word.files["a"].written, Some("/x".into()));
        let mut word = word.next(vec![folder("a".into(), Some(config()))]);
        assert_eq!(word.files["a"].written, None);
        // Unnamed, it is gone; and no more is kept than a worker may have.
        let many = (0..MAX_SOCKETS + 5).map(|n| folder(format!("t{n}"), Some(config())));
        let mut word = word.next(many.collect());
        assert_eq!(
            (word.sockets.len(), word.files.len()),
            (MAX_SOCKETS, MAX_SOCKETS)
        );
        assert!(!word.files.contains_key("a"));
        let big = vec![file("gitconfig", "A".repeat(MAX_FILE_BYTES + 1))];
        let word = word.next(vec![
            folder("a".into(), Some(big)),
            folder("b".into(), Some(config())),
        ]);
        assert_eq!(word.files.keys().collect::<Vec<_>>(), ["b"]);
    }
}
