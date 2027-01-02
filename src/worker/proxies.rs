//! The coordinator's proxies on a joined worker (docs/dev/coordinator-proxies.md):
//! what its welcome said it runs, kept in `coordinator/proxies.json`, and
//! each of this worker's proxy targets mirrored from the coordinator's
//! folder for it into the one it would give its own proxies: the host's,
//! `coordinator/proxies/` (`claude.sock`, `git.sock`, and the `gitconfig`
//! naming it), each sandbox's, and each of its people's sandboxes', once this
//! worker knows it, whenever the coordinator said what it has ([`Word`]). Their
//! files are copied, and each connection to one of their sockets is a pipe
//! on the coordinator link, which the coordinator joins to the computer that
//! serves the proxy ([`holder`], this one or another). While the link is down a git connection ends at once, and a login's
//! waits; Claude's goes to this computer's own login meanwhile ([`reserve`]).
//!
//! The coordinator asks what this worker's own proxies would ask
//! ([`proxy_call`]), answered by the same code, and this worker runs no
//! proxy it runs ([`elsewhere`]), but Claude's. Sandboxes reach the mirrored sockets
//! through their links as their own proxies' (`people::sandboxes::sockets`),
//! and the agents it starts on its host through their launch environment
//! ([`launch_environment`]). A worker joined to no coordinator, or one
//! whose coordinator runs no proxy, mirrors nothing and keeps its own
//! proxies as before.

pub mod holder;
mod reserve;

use anyhow::{Context, Result, bail, ensure};
use base64::Engine as _;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    io::ErrorKind,
    os::unix::{
        fs::{DirBuilderExt, FileTypeExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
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
use vendetta_coordinator::coordinator::proxies::{is_git, plugin_of, valid_file, valid_socket};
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

/// Whether plugin `name` waits in standby here: another computer serves it.
/// Claude's runs on every one, for the targets on its own login, as the
/// reserve, and for the fleet's while it holds the grant. Git's waits by its
/// lease; with no hosts of its own it has none, and is another's.
pub fn elsewhere(name: &str) -> bool {
    if name == CLAUDE_PLUGIN {
        joined() && !vendetta_people::claude_proxy::wanted()
    } else {
        offered(name) && holder::git_hosts().is_empty()
    }
}

/// Whether a proxy's report counts: what another computer's proxy serves for
/// this worker, as the coordinator says, else this worker's own plugin's. A
/// joined worker's git proxy serves only the fleet's targets; the Claude
/// proxy's both count, each for its own targets.
pub fn counts(as_proxy: Option<&str>, plugin: &str) -> bool {
    as_proxy.is_some() || plugin == CLAUDE_PLUGIN || !joined()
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
        "proxy_call: no computer serves {plugin} for this worker"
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
    /// cannot is refused with why ([`Refused`]). Kept by [`watch`].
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
    let targets = vendetta_people::claude_proxy::served_targets();
    reserve::keep(
        (targets.iter().filter(|target| target.reserve))
            .map(|target| target.id.clone())
            .collect(),
    );
    let wanted: Wanted = targets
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
    // the host, or in a sandbox granted it. As set: one the coordinator
    // lacks now stays for the agents that run on it.
    let agy = vendetta_agents::agents::logins::set("agy", vendetta_protocol::LoginProvider::Google)
        == vendetta_base::logins::Login::Coordinator;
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
    ACCEPTING.adopt(items);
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
    let awaiting = ACCEPTING.hand_over();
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
        if mirrored.0 && !claude {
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
    // serves its target waits for it there ([`Accepting`]), and one it cannot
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
    /// Every mirrored socket's listener, and its connections not carried yet,
    /// served by one thread.
    static ACCEPTING: Accepting = Accepting::new();
}

/// The most login connections that wait at once; the rest are refused at once.
const MAX_AWAITING: usize = 64;
/// How often those that wait are looked at, besides at [`wake_awaiting`].
const LOOK: Duration = Duration::from_millis(50);

/// The mirrored sockets' listeners, the connections waiting for the
/// coordinator or being refused, and the one thread that serves them while
/// there is any. It waits on no client: what a refused one sends is read as it comes.
struct Accepting {
    poller: Poller,
    state: Mutex<AcceptState>,
}

#[derive(Default)]
struct AcceptState {
    listeners: HashMap<u64, Accepted>,
    /// Login connections waiting for the coordinator to link or serve their
    /// target, at most [`MAX_AWAITING`].
    awaiting: Vec<Awaiting>,
    /// When they are looked at next; at once when none.
    look: Option<Instant>,
    /// Refused connections whose request is still to come.
    refused: HashMap<u64, Refused>,
    /// Those given to the reserve that it has not taken yet.
    passing: HashMap<u64, reserve::Passing>,
    /// The coordinator left a request waiting, and has not been heard since.
    away: bool,
    /// The next key in the poller, of any of these.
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

struct Awaiting {
    target: String,
    socket: String,
    stream: UnixStream,
    /// The reserve's from then on, if it may serve it.
    reserve_at: Instant,
    /// Refused then.
    until: Instant,
}

impl AcceptState {
    fn key(&mut self) -> u64 {
        self.next += 1;
        self.next - 1
    }

    /// When there is something to do though no socket is ready.
    fn due(&self) -> Option<Instant> {
        let paused = self.listeners.values().filter_map(|one| one.paused);
        let refused = self.refused.values().map(|one| one.until);
        let look = (!self.awaiting.is_empty()).then(|| self.look.unwrap_or_else(Instant::now));
        let passing = self.passing.values().map(|one| one.until);
        paused.chain(refused).chain(passing).chain(look).min()
    }
}

impl Accepting {
    fn new() -> Self {
        Self {
            poller: Poller::new().expect("the proxies' poller"),
            state: Mutex::default(),
        }
    }

    /// Starts the thread unless it runs.
    fn start(&self, state: &mut AcceptState) -> std::io::Result<()> {
        if !state.running {
            vendetta_instance::Builder::new()
                .name("proxy accept".into())
                .spawn(|| ACCEPTING.run())?;
            state.running = true;
        }
        Ok(())
    }

    /// Accepts on `listener`, nonblocking, until [`Self::remove`].
    fn add(&self, target: &str, socket: &str, listener: UnixListener) -> Result<u64> {
        let mut state = self.state.lock().unwrap();
        self.start(&mut state)?;
        let key = state.key();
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
        Ok(key)
    }

    /// Takes listener `key` back: nothing more is accepted on it once this returns.
    fn remove(&self, key: u64) -> Option<UnixListener> {
        let accepted = self.state.lock().unwrap().listeners.remove(&key)?;
        self.poller.delete(&accepted.listener);
        self.poller.wake();
        Some(accepted.listener)
    }

    /// Has connections of the worker before this one wait on.
    fn adopt(&self, items: Vec<AwaitingStream>) {
        let mut state = self.state.lock().unwrap();
        if let Err(error) = self.start(&mut state) {
            eprintln!("Coordinator proxies: connections handed over: {error}");
            return;
        }
        for item in items {
            let wait = Duration::from_millis(item.remaining_ms.max(1));
            self.hold(&mut state, item.target, item.socket, item.stream, wait);
        }
        self.poller.wake();
    }

    /// Those waiting, for the next worker.
    fn hand_over(&self) -> Vec<AwaitingStream> {
        let awaiting = std::mem::take(&mut self.state.lock().unwrap().awaiting);
        self.poller.wake();
        let now = Instant::now();
        awaiting
            .into_iter()
            .map(|one| AwaitingStream {
                target: one.target,
                socket: one.socket,
                remaining_ms: one.until.saturating_duration_since(now).as_millis() as u64,
                stream: one.stream,
            })
            .collect()
    }

    fn run(&self) {
        let mut events = Events::new();
        loop {
            let wait = {
                let mut state = self.state.lock().unwrap();
                if state.listeners.is_empty()
                    && state.awaiting.is_empty()
                    && state.refused.is_empty()
                    && state.passing.is_empty()
                {
                    state.running = false;
                    return;
                }
                state
                    .due()
                    .map(|at| at.saturating_duration_since(Instant::now()))
            };
            self.poller.wait(&mut events, wait);
            // Held while it accepts, so a listener removed takes nothing after.
            let mut state = self.state.lock().unwrap();
            for event in events.iter() {
                let key = event.key as u64;
                while let Some(accepted) = state.listeners.get_mut(&key)
                    && let Some(stream) = self.take(accepted)
                {
                    let (target, socket) = (accepted.target.clone(), accepted.socket.clone());
                    self.carry(&mut state, target, socket, stream);
                }
                if state.refused.get_mut(&key).is_some_and(Refused::heard) {
                    self.answer(&mut state, key);
                }
                self.settle(&mut state, key);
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
            let late: Vec<_> = (state.passing.iter())
                .filter(|(_, passing)| now >= passing.until)
                .map(|(key, _)| *key)
                .collect();
            for key in late {
                self.settle(&mut state, key);
            }
            if state.look.is_none_or(|at| now >= at) {
                self.look(&mut state, now);
            }
            let late: Vec<_> = state
                .refused
                .iter()
                .filter(|(_, refused)| now >= refused.until)
                .map(|(key, _)| *key)
                .collect();
            for key in late {
                self.answer(&mut state, key);
            }
        }
    }

    /// The next connection waiting on one listener, up to its second's share.
    fn take(&self, accepted: &mut Accepted) -> Option<UnixStream> {
        loop {
            if accepted.second.elapsed() >= Duration::from_secs(1) {
                (accepted.second, accepted.taken) = (Instant::now(), 0);
            }
            if accepted.taken >= ACCEPTS_PER_SECOND {
                let until = accepted.second + Duration::from_secs(1);
                self.pause(accepted, until);
                return None;
            }
            match accepted.listener.accept() {
                Ok((stream, _)) => {
                    accepted.taken += 1;
                    let _ = stream.set_nonblocking(false);
                    return Some(stream);
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => return None,
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(_) => {
                    self.pause(accepted, Instant::now() + Duration::from_millis(100));
                    return None;
                }
            }
        }
    }

    fn pause(&self, accepted: &mut Accepted, until: Instant) {
        self.poller.delete(&accepted.listener);
        accepted.paused = Some(until);
    }

    /// Carries a connection just accepted over the link, has a login's wait
    /// for the coordinator or refuses it, and ends git's while unlinked: its
    /// client tries again later.
    fn carry(&self, state: &mut AcceptState, target: String, socket: String, stream: UnixStream) {
        // SAFETY: getuid has no failure mode.
        let me = unsafe { libc::getuid() };
        // This account's processes only, as the proxies' own sockets take.
        if !vendetta_protocol_rt::process::peer(&stream).is_ok_and(|(_, uid)| uid == me) {
            return;
        }
        match Reach::now().route(&target, &socket, stream, true) {
            Routed::Waits(stream, _) if !is_git(&socket) => {
                let wait = vendetta_protocol::timer("PROXY_TOLD", Duration::from_secs(30));
                self.hold(state, target, socket, stream, wait);
            }
            Routed::Refused(stream, why) => self.refuse(state, &socket, stream, why),
            Routed::Carried if !is_git(&socket) => state.set_away(false),
            Routed::Waits(..) | Routed::Carried => {}
        }
    }

    /// Has a connection wait up to `wait` for the coordinator.
    fn hold(
        &self,
        state: &mut AcceptState,
        target: String,
        socket: String,
        stream: UnixStream,
        wait: Duration,
    ) {
        if state.awaiting.len() >= MAX_AWAITING {
            return self.refuse(state, &socket, stream, STARTING);
        }
        state.awaiting.push(Awaiting {
            target,
            socket,
            stream,
            reserve_at: Instant::now() + reserve::grace(),
            until: Instant::now() + wait,
        });
        state.look = None;
    }

    /// Carries each waiting connection the coordinator takes by now, gives the
    /// reserve each it left waiting too long, and refuses with why each it
    /// never will take, or whose time is up.
    fn look(&self, state: &mut AcceptState, now: Instant) {
        if state.awaiting.is_empty() {
            return;
        }
        let reach = Reach::now();
        let mut next = now + LOOK;
        // One that waited out its grace speaks for the rest; not one waiting
        // for a login a coordinator in reach has not served yet.
        if (state.awaiting.iter())
            .any(|one| now >= one.reserve_at && reach.unreached(&one.target, &one.socket))
        {
            state.set_away(true);
        }
        for one in std::mem::take(&mut state.awaiting) {
            // One handed over may be of a target this worker does not know yet.
            let served = state
                .listeners
                .values()
                .any(|at| at.target == one.target && at.socket == one.socket);
            match reach.route(&one.target, &one.socket, one.stream, served) {
                Routed::Waits(stream, _) if now < one.until => {
                    next = next.min(one.until);
                    let one = Awaiting { stream, ..one };
                    let passes = reach.reserve
                        && (state.away || now >= one.reserve_at)
                        && reserve::may(&one.target, &one.socket);
                    let kept = if passes {
                        self.pass(state, one)
                    } else {
                        Some(one)
                    };
                    state.awaiting.extend(kept);
                }
                Routed::Waits(stream, why) | Routed::Refused(stream, why) => {
                    let why = reserve::why(&one.target, &one.socket, why);
                    self.refuse(state, &one.socket, stream, &why);
                }
                Routed::Carried => state.set_away(false),
            }
        }
        state.look = Some(next);
    }

    /// Answers a login's request with `why` once its head is here; git's
    /// connection just ends.
    fn refuse(&self, state: &mut AcceptState, socket: &str, stream: UnixStream, why: &str) {
        if is_git(socket) || stream.set_nonblocking(true).is_err() {
            return;
        }
        let mut refused = Refused {
            stream,
            head: Vec::new(),
            why: login_why(socket, why),
            until: Instant::now()
                + vendetta_protocol::deadline("PROXY_REFUSAL", Duration::from_secs(5)),
        };
        let key = state.key();
        if refused.heard()
            || self
                .poller
                .add(
                    &refused.stream,
                    Event::readable(key as usize),
                    PollMode::Level,
                )
                .is_err()
        {
            return refused.answer();
        }
        state.refused.insert(key, refused);
    }

    fn answer(&self, state: &mut AcceptState, key: u64) {
        if let Some(refused) = state.refused.remove(&key) {
            self.poller.delete(&refused.stream);
            refused.answer();
        }
    }
}

/// What the coordinator takes from this worker now.
struct Reach {
    joined: bool,
    link: Option<Arc<vendetta_base::link::Link>>,
    claude: bool,
    /// The plugins whose computer is not linked.
    away: Vec<String>,
    /// This computer's own login can take what the coordinator does not.
    reserve: bool,
}

/// What became of a connection.
enum Routed {
    /// On the link.
    Carried,
    /// It may be carried later; why not now.
    Waits(UnixStream, &'static str),
    /// Never, as things are.
    Refused(UnixStream, &'static str),
}

impl Reach {
    fn now() -> Self {
        Self {
            joined: joined(),
            link: vendetta_base::link::link(),
            claude: claude(),
            away: told().map(|proxies| proxies.away).unwrap_or_default(),
            reserve: vendetta_people::claude_proxy::reserve_ready(),
        }
    }

    /// Whether the coordinator can't be reached for `target`'s `socket`.
    fn unreached(&self, target: &str, socket: &str) -> bool {
        self.link.as_ref().is_none_or(|link| {
            link.closed()
                || self.away(socket)
                || (told_of(target, socket) && self.silent(link, target, socket))
        })
    }

    /// Whether the computer that serves `socket`'s proxy is not linked.
    fn away(&self, socket: &str) -> bool {
        (self.away.iter()).any(|plugin| plugin == plugin_of(socket))
    }

    /// Whether the coordinator hangs, asked only where the reserve could serve.
    fn silent(&self, link: &vendetta_base::link::Link, target: &str, socket: &str) -> bool {
        self.reserve && reserve::may(target, socket) && !link.answers(reserve::FRESH)
    }

    /// Puts a connection to `target`'s `socket` on the link if the
    /// coordinator takes it, and this worker has the socket `served`.
    fn route(&self, target: &str, socket: &str, stream: UnixStream, served: bool) -> Routed {
        let login = !is_git(socket);
        if login && !self.joined {
            return Routed::Refused(stream, NOT_JOINED);
        }
        let Some(link) = &self.link else {
            return Routed::Waits(stream, UNREACHABLE);
        };
        if login && !self.claude {
            return Routed::Refused(stream, NOT_OFFERED);
        }
        if login && !(served && told_of(target, socket)) {
            return Routed::Waits(stream, STARTING);
        }
        // A link that is up though the coordinator hangs would keep the request
        // till it is dropped.
        if self.away(socket) || self.silent(link, target, socket) {
            return Routed::Waits(stream, UNREACHABLE);
        }
        match link.try_open_pipe(target, socket, stream) {
            Ok(()) => Routed::Carried,
            Err((stream, error)) => {
                eprintln!("Coordinator proxies: a {socket} connection: {error:#}");
                Routed::Waits(stream, UNREACHABLE)
            }
        }
    }
}

/// How many login connections are currently waiting for the coordinator link.
pub fn awaiting() -> usize {
    ACCEPTING.state.lock().unwrap().awaiting.len()
}

/// Has the waiting login connections looked at now: the coordinator was heard
/// again, or its word changed.
pub fn wake_awaiting() {
    let mut state = ACCEPTING.state.lock().unwrap();
    state.set_away(false);
    state.look = None;
    if !state.awaiting.is_empty() {
        ACCEPTING.poller.wake();
    }
}

const NOT_JOINED: &str = "Vendetta: this Claude login comes from the coordinator, and this worker is not joined to one. Join a coordinator, or take this worker's own login: vendetta share TARGET --claude-login own.";
const UNREACHABLE: &str = "Vendetta: the coordinator is unreachable, and this Claude login comes from it. Agents on this worker's own login keep working; this one works again once the coordinator is back.";
const STARTING: &str = "Vendetta: this Claude login comes from the coordinator, which has not started serving it for this worker yet. Try again in a moment.";
const NOT_OFFERED: &str = "Vendetta: this Claude login comes from the coordinator, and no computer serves one. Set [plugins.claude-proxy] fleet = true on a computer that is signed in, or take this worker's own login: vendetta share TARGET --claude-login own.";

/// `why` for the login `socket` gives.
fn login_why(socket: &str, why: &str) -> String {
    let login = match socket {
        CODEX_SOCKET => "Codex",
        AGY_SOCKET => "Antigravity",
        _ => "Claude",
    };
    why.replace("Claude login", &format!("{login} login"))
}

/// A connection to answer with an API error naming why the coordinator cannot
/// serve it now, once its request's head is read, so Claude shows it.
struct Refused {
    /// Nonblocking.
    stream: UnixStream,
    head: Vec<u8>,
    why: String,
    /// Answered then, whatever came.
    until: Instant,
}

impl Refused {
    /// Reads what came; true once that is the head, or no more will come.
    fn heard(&mut self) -> bool {
        use std::io::Read;
        let mut buffer = [0u8; 4096];
        loop {
            match self.stream.read(&mut buffer) {
                Ok(0) => return true,
                Ok(read) => {
                    // Only what is new, and an end cut in two: a client
                    // sending byte by byte costs no more than its bytes.
                    let from = self.head.len().saturating_sub(3);
                    self.head.extend_from_slice(&buffer[..read]);
                    let ended = self.head[from..].windows(4).any(|end| end == b"\r\n\r\n");
                    if ended || self.head.len() >= 64 * 1024 {
                        return true;
                    }
                }
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error) => return error.kind() != ErrorKind::WouldBlock,
            }
        }
    }

    /// Nothing was written to it before, so its buffer takes the whole answer
    /// at once, whether or not the client reads.
    fn answer(mut self) {
        use std::io::Write;
        let _ = self.stream.write_all(refusal(&self.why).as_bytes());
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }
}

/// The HTTP answer [`Refused::answer`] sends: 503, which Claude retries, and an API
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
pub(super) mod tests {
    use std::io::{Read, Write};
    use vendetta_base::link::{Lines, Link, set_link};

    const WAIT: Duration = Duration::from_secs(10);
    pub(super) const REQUEST: &[u8] = b"POST /v1/messages HTTP/1.1\r\nhost: x\r\n\r\n";

    /// The names of this process's threads.
    #[cfg(target_os = "linux")]
    fn threads() -> Vec<String> {
        std::fs::read_dir("/proc/self/task")
            .unwrap()
            .filter_map(|task| std::fs::read_to_string(task.ok()?.path().join("comm")).ok())
            .map(|comm| comm.trim_end().to_owned())
            .collect()
    }

    #[cfg(target_os = "macos")]
    fn threads() -> Vec<String> {
        const PROC_PIDLISTTHREADS: libc::c_int = 6;
        let ask = |flavor, arg, buffer: *mut libc::c_void, size: usize| {
            // SAFETY: the kernel writes at most `size` bytes into `buffer`,
            // which each caller below owns.
            unsafe { libc::proc_pidinfo(libc::getpid(), flavor, arg, buffer, size as libc::c_int) }
        };
        let mut handles = [0u64; 4096];
        let bytes = ask(
            PROC_PIDLISTTHREADS,
            0,
            handles.as_mut_ptr().cast(),
            size_of_val(&handles),
        );
        handles[..bytes as usize / size_of::<u64>()]
            .iter()
            .filter_map(|handle| {
                // SAFETY: plain numbers and bytes, for which zeros are a value.
                let mut info: libc::proc_threadinfo = unsafe { std::mem::zeroed() };
                let size = size_of_val(&info);
                let read = ask(
                    libc::PROC_PIDTHREADINFO,
                    *handle,
                    (&raw mut info).cast(),
                    size,
                );
                (read as usize == size).then(|| {
                    let name = info.pth_name.iter().take_while(|&&byte| byte != 0);
                    String::from_utf8_lossy(&name.map(|&byte| byte as u8).collect::<Vec<_>>())
                        .into_owned()
                })
            })
            .collect()
    }

    fn accepting() -> usize {
        threads()
            .iter()
            .filter(|name| *name == "proxy accept")
            .count()
    }

    pub(super) fn wait(what: &str, mut until: impl FnMut() -> bool) {
        let deadline = Instant::now() + WAIT;
        while !until() {
            assert!(Instant::now() < deadline, "{what}; threads {:?}", threads());
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Runs `test` as a worker joined to a coordinator that runs the Claude
    /// proxy, its link down, serving the socket it is given.
    pub(super) fn joined_worker(timers: &[(&str, &str)], test: impl FnOnce(&Path)) {
        for (name, value) in timers {
            // SAFETY: called first in a test, before it starts a thread; nextest
            // runs each test in a process of its own.
            unsafe { std::env::set_var(format!("VENDETTA_TEST_{name}_MS"), value) };
        }
        let state = vendetta_layers_testing::tempdir().unwrap();
        let instance = vendetta_instance::Instance::new("w");
        instance.set_var("XDG_STATE_HOME", state.path());
        instance.run(|| {
            std::fs::create_dir_all(coordinator_dir()).unwrap();
            std::fs::write(coordinator_dir().join("enrollment.json"), "{}").unwrap();
            std::fs::write(coordinator_dir().join(FILE), r#"{"claude": true}"#).unwrap();
            assert!(joined() && claude());
            let path = state.path().join("c.sock");
            let listening = bind(HOST, CLAUDE_SOCKET, &path).unwrap();
            test(&path);
            stop(listening);
            wait("the accepting thread stayed", || accepting() == 0);
        });
    }

    /// A client of the socket at `path` that sent `text`.
    pub(super) fn client(path: &Path, text: &[u8]) -> UnixStream {
        let mut client = UnixStream::connect(path).unwrap();
        if let Err(error) = client.set_read_timeout(Some(WAIT)) {
            // macOS sets none on a connection that ended already; reading it waits for nothing.
            assert!(
                cfg!(target_os = "macos") && error.kind() == ErrorKind::InvalidInput,
                "{error}"
            );
        }
        client.write_all(text).unwrap();
        client
    }

    /// All a client gets until its connection ends.
    pub(super) fn answer(client: &mut UnixStream) -> String {
        let mut answer = Vec::new();
        let _ = client.read_to_end(&mut answer);
        String::from_utf8(answer).unwrap()
    }

    pub(super) fn refused_with(client: &mut UnixStream, why: &str) {
        let answer = answer(client);
        assert!(
            answer.starts_with("HTTP/1.1 503 ") && answer.contains(why) && answer.ends_with('}'),
            "{answer:?} is not refused with {why:?}"
        );
    }

    /// Nothing came yet, and the connection is open.
    fn unanswered(client: &mut UnixStream) {
        client.set_nonblocking(true).unwrap();
        let read = client.read(&mut [0; 8]);
        client.set_nonblocking(false).unwrap();
        assert_eq!(read.unwrap_err().kind(), ErrorKind::WouldBlock);
    }

    pub(super) fn link_up() -> (Arc<Link>, Lines) {
        let (link, lines) = Link::new(
            vendetta_link::Side::Dialer,
            Box::new(|| bail!("no channels")),
            Box::new(|_| ()),
        );
        set_link(Some(link.clone()));
        wake_awaiting();
        (link, lines)
    }

    #[test]
    fn many_connections_wait_on_the_accepting_thread_until_the_coordinator_is_back() {
        joined_worker(&[], |path| {
            wait("no thread accepts", || accepting() == 1);
            let before = threads().len();
            let mut clients: Vec<_> = (0..MAX_AWAITING).map(|_| client(path, REQUEST)).collect();
            wait("they do not all wait", || awaiting() == MAX_AWAITING);
            assert_eq!(threads().len(), before, "{:?}", threads());
            // One more is told at once, and none that waits hears a thing.
            refused_with(&mut client(path, REQUEST), "not started serving");
            clients.iter_mut().for_each(unanswered);

            // Linked, they wait for the coordinator's word on the socket.
            let (link, lines) = link_up();
            wait("they are not looked at", || {
                ACCEPTING.state.lock().unwrap().look.is_some()
            });
            assert_eq!(awaiting(), MAX_AWAITING);
            assert!(lines.try_recv().is_none());
            with_word(|word| word.sockets.insert((HOST.into(), CLAUDE_SOCKET.into())));
            wake_awaiting();
            wait("they still wait", || awaiting() == 0);
            let mut opened = 0;
            wait("not each has a pipe", || {
                while let Some(line) = lines.try_recv() {
                    opened += usize::from(String::from_utf8_lossy(&line).contains(CLAUDE_SOCKET));
                }
                opened == MAX_AWAITING
            });
            clients.iter_mut().for_each(unanswered);
            link.close();
            assert!(clients.iter_mut().all(|client| answer(client).is_empty()));
        });
    }

    #[test]
    fn a_connection_the_coordinator_never_takes_is_refused_at_its_deadline() {
        joined_worker(&[("PROXY_TOLD", "300")], |path| {
            let began = Instant::now();
            let mut waits = client(path, REQUEST);
            refused_with(&mut waits, "coordinator is unreachable");
            assert!(began.elapsed() >= Duration::from_millis(300));
            assert_eq!(awaiting(), 0);
        });
    }

    #[test]
    fn a_worker_that_leaves_refuses_those_that_wait_at_once() {
        joined_worker(&[], |path| {
            let mut waits = client(path, REQUEST);
            wait("it does not wait", || awaiting() == 1);
            std::fs::remove_file(coordinator_dir().join("enrollment.json")).unwrap();
            refused_with(&mut waits, "not joined");
        });
    }

    #[test]
    fn refused_clients_that_send_or_read_nothing_hold_up_nobody_and_no_thread() {
        joined_worker(&[], |path| {
            std::fs::remove_file(coordinator_dir().join("enrollment.json")).unwrap();
            wait("no thread accepts", || accepting() == 1);
            let before = threads().len();
            // Half a head, and nothing more.
            let mut silent: Vec<_> = (0..40).map(|_| client(path, &REQUEST[..20])).collect();
            let mut unread: Vec<_> = (0..20).map(|_| client(path, REQUEST)).collect();
            refused_with(&mut client(path, REQUEST), "not joined");
            silent.iter_mut().for_each(unanswered);
            assert_eq!(threads().len(), before, "{:?}", threads());
            // The rest of the head, its end cut in two.
            for client in &mut silent {
                client
                    .write_all(&REQUEST[20..REQUEST.len() - 2])
                    .and_then(|()| client.write_all(b"\r\n"))
                    .unwrap();
                refused_with(client, "not joined");
            }
            // Whole, though they read it only now.
            for client in &mut unread {
                refused_with(client, "not joined");
            }
        });
    }

    #[test]
    fn a_refused_client_that_never_finishes_its_request_is_answered_by_a_deadline() {
        joined_worker(&[("PROXY_REFUSAL", "300")], |path| {
            std::fs::remove_file(coordinator_dir().join("enrollment.json")).unwrap();
            let began = Instant::now();
            let mut silent = client(path, b"");
            // One that sends on and on gets no longer than one that is silent.
            let mut trickling = client(path, b"");
            wait("a client that sends on is never answered", || {
                trickling.write_all(b"x").is_err()
            });
            refused_with(&mut trickling, "not joined");
            refused_with(&mut silent, "not joined");
            assert!(began.elapsed() >= Duration::from_millis(300));
        });
    }

    #[test]
    fn waiting_connections_are_handed_over_with_the_time_they_have_left() {
        joined_worker(&[], |path| {
            let mut clients: Vec<_> = (0..8).map(|_| client(path, REQUEST)).collect();
            wait("they do not all wait", || awaiting() == 8);
            let handed = stop_for_handover().awaiting;
            assert_eq!((handed.len(), awaiting()), (8, 0));
            for one in &handed {
                assert_eq!((&*one.target, &*one.socket), (HOST, CLAUDE_SOCKET));
                assert!((1..30_000).contains(&one.remaining_ms));
            }
            clients.iter_mut().for_each(unanswered);

            // The next worker serves no such socket yet: they wait there too.
            let state = vendetta_protocol_rt::state_directory();
            let next = vendetta_instance::Instance::new("next");
            next.set_var("XDG_STATE_HOME", state.parent().unwrap());
            next.run(|| {
                adopt_awaiting(handed);
                assert_eq!(awaiting(), 8);
                std::fs::remove_file(coordinator_dir().join("enrollment.json")).unwrap();
                for client in &mut clients {
                    refused_with(client, "not joined");
                }
            });
        });
    }

    #[test]
    fn one_thread_accepts_on_every_mirrored_socket_and_ends_with_them() {
        let directory = vendetta_layers_testing::tempdir().unwrap();
        let listening: Vec<_> = (0..12)
            .map(|index| {
                let path = directory.path().join(format!("t{index}/git.sock"));
                (bind(&format!("t{index}"), "git.sock", &path).unwrap(), path)
            })
            .collect();
        // Unlinked, a git connection on any of them ends at once.
        for (_, path) in &listening {
            assert_eq!(answer(&mut client(path, b"")), "");
        }
        // Counted once it has answered: a thread names itself only after it starts.
        assert_eq!(accepting(), 1);
        for (listening, path) in listening {
            stop(listening);
            assert!(!path.exists());
        }
        wait("the accepting thread stayed", || accepting() == 0);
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
