//! The admin's proxy sockets inside a sandbox, carried over its link. The
//! host reads which sockets the sandbox's proxy targets have (`claude.sock`,
//! each shared MCP server's, `git.sock`, each of the person's providers'
//! `git.sock`) and tells the reporter; the reporter
//! serves each under [`ROOT`] at the same name, and each connection is a pipe
//! (`vendetta_link::pipes`) the host joins to that socket. Credentials stay on the host:
//! only bytes cross. The same path serves a sandbox on this host and one
//! elsewhere.

use super::report::{FromSandbox, Up};
use anyhow::{Context, Result, ensure};
use std::{
    collections::{BTreeMap, HashMap},
    os::unix::{
        fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};
use vendetta_link::Pipes;

/// Where the reporter serves them inside a sandbox: `claude/…` is what the
/// Claude proxy's target folder holds, `tools/…` the gateway's sockets,
/// `git/…` the git proxy's, `providers/ID/…` each provider's (`people::connections`).
pub const ROOT: &str = "/run/vendetta-link";
/// The most sockets one sandbox is served.
pub const MAX_SOCKETS: usize = 64;

/// A served socket's name: `claude/`, `git/`, or `providers/`, then plain path components,
/// ending `.sock`, short enough for a socket path under [`ROOT`].
pub fn valid_name(name: &str) -> bool {
    let mut parts = name.split('/');
    matches!(parts.next(), Some("claude" | "tools" | "git" | "providers"))
        && name.len() <= 80
        && name.ends_with(".sock")
        && parts.clone().count() >= 1
        && parts.all(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
}

/// A sandbox's folders whose sockets its link serves.
#[derive(Clone, Default)]
pub struct Folders {
    pub claude: Option<PathBuf>,
    /// The folder of the gateway's sockets (`mcp`, in the Claude target's).
    pub tools: Option<PathBuf>,
    pub git: Option<PathBuf>,
    /// Its providers' folder: one folder per provider.
    pub providers: Option<PathBuf>,
}

/// The host's side: the sockets of a sandbox's proxy targets, by name. A
/// target folder's sockets are at its top.
pub fn scan(folders: &Folders) -> BTreeMap<String, PathBuf> {
    let mut targets: Vec<(String, PathBuf)> = Vec::new();
    for (kind, dir) in [
        ("claude", &folders.claude),
        ("tools", &folders.tools),
        ("git", &folders.git),
    ] {
        if let Some(dir) = dir {
            targets.push((kind.to_owned(), dir.clone()));
        }
    }
    if let Some(providers) = &folders.providers {
        for entry in std::fs::read_dir(providers)
            .into_iter()
            .flatten()
            .flatten()
            .take(MAX_SOCKETS)
        {
            if entry.file_type().is_ok_and(|kind| kind.is_dir())
                && let Some(id) = entry.file_name().to_str()
            {
                targets.push((format!("providers/{id}"), entry.path()));
            }
        }
    }
    let mut found = BTreeMap::new();
    for (kind, dir) in &targets {
        {
            let folder = dir.clone();
            let Ok(entries) = std::fs::read_dir(&folder) else {
                continue;
            };
            for entry in entries.flatten().take(MAX_SOCKETS) {
                let is_socket = entry
                    .file_type()
                    .is_ok_and(|kind| kind.is_socket() && !kind.is_symlink());
                let Some(file) = entry.file_name().to_str().map(str::to_owned) else {
                    continue;
                };
                let name = format!("{kind}/{file}");
                if is_socket && valid_name(&name) && found.len() < MAX_SOCKETS {
                    found.insert(name, entry.path());
                }
            }
        }
    }
    found
}

/// In [`ROOT`], the reporter whose sockets are there.
const CLAIM: &str = ".serving";

/// One reporter process, as [`CLAIM`] names it.
#[derive(Clone, Debug, PartialEq)]
struct Claimant {
    pid: u32,
    start: String,
}

impl Claimant {
    fn of(pid: u32) -> Self {
        Self {
            pid,
            start: vendetta_protocol_rt::process::running_start(pid).unwrap_or_default(),
        }
    }

    fn read(file: &std::path::Path) -> Option<Self> {
        let text = std::fs::read_to_string(file).ok()?;
        let (pid, start) = text.trim_end().split_once(' ')?;
        Some(Self {
            pid: pid.parse().ok()?,
            start: start.to_owned(),
        })
    }

    /// Whether it still runs, and started after `other`.
    fn follows(&self, other: &Self) -> bool {
        let order = |start: &str| start.parse::<u64>().unwrap_or(0);
        !self.start.is_empty()
            && Self::of(self.pid) == *self
            && order(&self.start) > order(&other.start)
    }
}

/// The reporter's side: what it serves now.
pub struct Served {
    root: PathBuf,
    me: Claimant,
    listening: HashMap<String, Listening>,
    pipes: Arc<Pipes>,
    up: Arc<dyn Fn(&Up) + Send + Sync>,
}

struct Listening {
    path: PathBuf,
    /// The socket's own file: another reporter's may be at its path by now.
    file: Option<(u64, u64)>,
    stop: Arc<AtomicBool>,
}

impl Listening {
    /// Whether the socket at its path is still its own.
    fn there(&self) -> bool {
        self.file.is_some() && file_at(&self.path) == self.file
    }
}

/// Which file is at `path`: its device and inode.
fn file_at(path: &std::path::Path) -> Option<(u64, u64)> {
    let metadata = std::fs::symlink_metadata(path).ok()?;
    Some((metadata.dev(), metadata.ino()))
}

impl Served {
    pub fn new(root: PathBuf, pipes: Arc<Pipes>, up: Arc<dyn Fn(&Up) + Send + Sync>) -> Self {
        Self {
            root,
            me: Claimant::of(std::process::id()),
            listening: HashMap::new(),
            pipes,
            up,
        }
    }

    /// Makes the sockets here this reporter's, unless a later one serves
    /// them: a host relinks while an earlier reporter, cut or frozen, still
    /// has lines of its old link to read.
    fn claim(&self) -> Result<bool> {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.root)
            .with_context(|| format!("Make {}", self.root.display()))?;
        std::fs::set_permissions(&self.root, std::fs::Permissions::from_mode(0o700))?;
        let file = self.root.join(CLAIM);
        match Claimant::read(&file) {
            Some(there) if there == self.me => return Ok(true),
            Some(there) if there.follows(&self.me) => return Ok(false),
            _ => {}
        }
        let text = format!("{} {}\n", self.me.pid, self.me.start);
        vendetta_base::files::write_replacing(&file, &text, 0o600)?;
        Ok(true)
    }

    /// Serves again what it served, where another reporter took a socket away:
    /// one frozen after it asked whether the sockets are its own acts on that
    /// once thawed. No lock is held over both, as one frozen with it would
    /// keep every later reporter out.
    pub fn keep(&mut self) {
        if self.listening.values().all(Listening::there) {
            return;
        }
        let names: Vec<String> = self.listening.keys().cloned().collect();
        self.serve(&names);
    }

    /// Serves exactly `names`: new ones bound, gone ones removed. A name
    /// that is no socket's, or fails to bind, is said on stderr and skipped.
    pub fn serve(&mut self, names: &[String]) {
        match self.claim() {
            Ok(true) => {}
            Ok(false) => return eprintln!("sandbox-report: a later reporter serves the sockets"),
            Err(error) => return eprintln!("sandbox-report: serving sockets: {error:#}"),
        }
        let gone: Vec<String> = self
            .listening
            .keys()
            .filter(|name| !names.contains(name))
            .cloned()
            .collect();
        for name in gone {
            if let Some(listening) = self.listening.remove(&name) {
                listening.stop.store(true, Ordering::Release);
                if listening.there() {
                    // Wakes its accept, which then sees the stop.
                    let _ = UnixStream::connect(&listening.path);
                    let _ = std::fs::remove_file(&listening.path);
                }
            }
        }
        for name in names.iter().take(MAX_SOCKETS) {
            if self.listening.get(name).is_some_and(Listening::there) {
                continue;
            }
            match self.bind(name) {
                Ok(listening) => {
                    self.listening.insert(name.clone(), listening);
                }
                Err(error) => eprintln!("sandbox-report: serving {name}: {error:#}"),
            }
        }
    }

    fn bind(&self, name: &str) -> Result<Listening> {
        ensure!(valid_name(name), "Not a socket name");
        let path = self.root.join(name);
        let parent = path.parent().context("A socket has a folder")?;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)
            .with_context(|| format!("Make {}", parent.display()))?;
        // A socket left by an earlier reporter, or anything else there.
        if let Ok(metadata) = std::fs::symlink_metadata(&path) {
            ensure!(!metadata.is_dir(), "{} is a folder", path.display());
            std::fs::remove_file(&path)?;
        }
        let listener =
            UnixListener::bind(&path).with_context(|| format!("Bind {}", path.display()))?;
        let file = file_at(&path);
        let stop = Arc::new(AtomicBool::new(false));
        let accepting = Accepting {
            name: name.to_owned(),
            listener,
            stop: stop.clone(),
            pipes: self.pipes.clone(),
            up: self.up.clone(),
        };
        vendetta_instance::Builder::new()
            .name(format!("serve {name}"))
            .spawn(move || accepting.run())
            .context("Start a socket's thread")?;
        Ok(Listening { path, file, stop })
    }
}

struct Accepting {
    name: String,
    listener: UnixListener,
    stop: Arc<AtomicBool>,
    pipes: Arc<Pipes>,
    up: Arc<dyn Fn(&Up) + Send + Sync>,
}

/// Connections one served socket takes a second, at most: a client that
/// reconnects at once whenever the host refuses it waits, never spins the link.
const ACCEPTS_PER_SECOND: u32 = 256;

impl Accepting {
    fn run(self) {
        let (mut second, mut taken) = (std::time::Instant::now(), 0);
        for stream in self.listener.incoming() {
            if self.stop.load(Ordering::Acquire) {
                return;
            }
            if second.elapsed() >= std::time::Duration::from_secs(1) {
                (second, taken) = (std::time::Instant::now(), 0);
            }
            taken += 1;
            if taken > ACCEPTS_PER_SECOND {
                thread::sleep(std::time::Duration::from_secs(1).saturating_sub(second.elapsed()));
                (second, taken) = (std::time::Instant::now(), 1);
            }
            let Ok(stream) = stream else {
                // Out of descriptors, say: tried again shortly, never spun on.
                thread::sleep(std::time::Duration::from_millis(100));
                continue;
            };
            // Too many open: the client sees its connection end.
            let Ok(s) = self.pipes.open() else {
                continue;
            };
            (self.up)(&Up::Other(FromSandbox::Connect {
                s,
                socket: self.name.clone(),
            }));
            self.pipes.start(s, stream);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_proxies_name_the_folders_served_here() {
        assert_eq!(vendetta_base::proxies::LINK, format!("{ROOT}/claude"));
        assert_eq!(crate::git_proxy::LINK, format!("{ROOT}/git"));
        assert_eq!(
            crate::people::connections::LINK,
            format!("{ROOT}/providers")
        );
    }

    #[test]
    fn names_are_plain_and_under_a_proxy() {
        for good in [
            "claude/claude.sock",
            "tools/0123abcd.sock",
            "git/git.sock",
            "providers/github/git.sock",
        ] {
            assert!(valid_name(good), "{good}");
        }
        for bad in [
            "claude.sock",
            "other/x.sock",
            "claude/../git/git.sock",
            "claude//x.sock",
            "claude/.x.sock",
            "claude/x",
            "git/",
            "claude/a b.sock",
            &format!("claude/{}.sock", "a".repeat(80)),
        ] {
            assert!(!valid_name(bad), "{bad}");
        }
    }

    #[test]
    fn the_host_finds_only_its_targets_sockets() {
        let dir = tempfile::tempdir().unwrap();
        let claude = dir.path().join("claude");
        let git = dir.path().join("git");
        let tools = dir.path().join("mcp");
        std::fs::create_dir_all(&tools).unwrap();
        std::fs::create_dir_all(claude.join("shared/plugin")).unwrap();
        std::fs::create_dir_all(&git).unwrap();
        let _a = UnixListener::bind(claude.join("claude.sock")).unwrap();
        let _b = UnixListener::bind(tools.join("abc.sock")).unwrap();
        let _c = UnixListener::bind(claude.join("shared/plugin/deep.sock")).unwrap();
        let _d = UnixListener::bind(git.join("git.sock")).unwrap();
        std::fs::write(git.join("gitconfig"), "").unwrap();
        std::fs::write(claude.join("fake.sock"), "").unwrap();
        std::os::unix::fs::symlink(git.join("git.sock"), claude.join("link.sock")).unwrap();
        let found = scan(&Folders {
            claude: Some(claude.clone()),
            tools: Some(tools.clone()),
            git: Some(git.clone()),
            providers: None,
        });
        assert_eq!(
            found.keys().collect::<Vec<_>>(),
            ["claude/claude.sock", "git/git.sock", "tools/abc.sock"]
        );
        assert_eq!(found["git/git.sock"], git.join("git.sock"));
        assert!(scan(&Folders::default()).is_empty());
        // A provider's own socket, one folder each.
        let providers = dir.path().join("providers");
        std::fs::create_dir_all(providers.join("github")).unwrap();
        let _e = UnixListener::bind(providers.join("github/git.sock")).unwrap();
        std::fs::write(providers.join("gitconfig"), "").unwrap();
        let found = scan(&Folders {
            providers: Some(providers.clone()),
            ..Folders::default()
        });
        assert_eq!(
            found.keys().collect::<Vec<_>>(),
            ["providers/github/git.sock"]
        );
    }

    #[test]
    fn the_reporter_serves_what_it_is_told_and_drops_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("link");
        let pipes = Pipes::new(vendetta_link::Side::Listener, Box::new(|_| true));
        let connects = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = connects.clone();
        let mut served = Served::new(
            root.clone(),
            pipes.clone(),
            Arc::new(move |up: &Up| {
                if let Up::Other(FromSandbox::Connect { socket, .. }) = up {
                    seen.lock().unwrap().push(socket.clone());
                }
            }),
        );
        // A stale socket from an earlier reporter is replaced.
        std::fs::create_dir_all(root.join("git")).unwrap();
        drop(UnixListener::bind(root.join("git/git.sock")).unwrap());
        served.serve(&[
            "claude/claude.sock".into(),
            "git/git.sock".into(),
            "../x.sock".into(),
        ]);
        assert!(!dir.path().join("x.sock").exists());
        let _client = UnixStream::connect(root.join("git/git.sock")).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while connects.lock().unwrap().is_empty() {
            assert!(std::time::Instant::now() < deadline);
            thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(*connects.lock().unwrap(), ["git/git.sock"]);
        assert_eq!(pipes.len(), 1);
        served.serve(&["claude/claude.sock".into()]);
        assert!(!root.join("git/git.sock").exists());
        assert!(UnixStream::connect(root.join("claude/claude.sock")).is_ok());
        let mode = std::fs::metadata(&root).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
    }

    /// A reporter whose link was cut may be told what to serve after the next
    /// one serves the same paths: from lines its old link still held.
    #[test]
    fn an_earlier_reporter_leaves_a_later_ones_sockets_alone() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("link");
        let socket = root.join("git/git.sock");
        let reporter = |me: Claimant| {
            let connects = Arc::new(std::sync::Mutex::new(0));
            let seen = connects.clone();
            let mut served = Served::new(
                root.clone(),
                Pipes::new(vendetta_link::Side::Listener, Box::new(|_| true)),
                Arc::new(move |_: &Up| *seen.lock().unwrap() += 1),
            );
            served.me = me;
            (served, connects)
        };
        let claimant = |start: &str| Claimant {
            pid: std::process::id(),
            start: start.into(),
        };
        // This process stands for the later one, as it runs.
        let later = Claimant::of(std::process::id());
        let (mut old, heard_old) = reporter(claimant("1"));
        old.serve(&["git/git.sock".into()]);
        let (mut new, heard_new) = reporter(later.clone());
        new.serve(&["git/git.sock".into()]);
        let served = file_at(&socket);
        // Told of more sockets, of the same, and of none.
        old.serve(&["git/git.sock".into(), "claude/claude.sock".into()]);
        old.serve(&[]);
        assert!(!root.join("claude/claude.sock").exists());
        assert_eq!(file_at(&socket), served);
        let _client = UnixStream::connect(&socket).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while *heard_new.lock().unwrap() == 0 {
            assert!(std::time::Instant::now() < deadline);
            thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(*heard_old.lock().unwrap(), 0);
        // The old one, thawed between its look at the claim and what it did
        // on it: the socket is gone, or its own. It is served again.
        std::fs::remove_file(&socket).unwrap();
        new.keep();
        UnixStream::connect(&socket).unwrap();
        std::fs::remove_file(&socket).unwrap();
        let theirs = UnixListener::bind(&socket).unwrap();
        theirs.set_nonblocking(true).unwrap();
        std::fs::write(root.join(CLAIM), format!("{} 1\n", later.pid)).unwrap();
        new.keep();
        UnixStream::connect(&socket).unwrap();
        assert!(theirs.accept().is_err());
        assert_eq!(Claimant::read(&root.join(CLAIM)), Some(later.clone()));
        let served = file_at(&socket);
        new.keep();
        assert_eq!(file_at(&socket), served, "bound once");
        old.keep();
        assert_eq!(file_at(&socket), served);
        // One that ended claims nothing any more, whenever it started.
        let ended = Claimant {
            pid: later.pid,
            start: u64::MAX.to_string(),
        };
        std::fs::write(root.join(CLAIM), format!("{} {}\n", ended.pid, ended.start)).unwrap();
        new.serve(&[]);
        assert!(!socket.exists());
        assert_eq!(Claimant::read(&root.join(CLAIM)), Some(later));
    }
}
