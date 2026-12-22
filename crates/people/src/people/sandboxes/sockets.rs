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
        fs::{DirBuilderExt, FileTypeExt, PermissionsExt},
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
use vendetta_protocol_rt::SocketFile;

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

/// The reporter's side: what it serves now.
pub struct Served {
    root: PathBuf,
    listening: HashMap<String, Listening>,
    pipes: Arc<Pipes>,
    up: Arc<dyn Fn(&Up) + Send + Sync>,
}

struct Listening {
    file: SocketFile,
    /// Its accept's listener, to end that with.
    listener: UnixListener,
    stop: Arc<AtomicBool>,
}

impl Served {
    pub fn new(root: PathBuf, pipes: Arc<Pipes>, up: Arc<dyn Fn(&Up) + Send + Sync>) -> Self {
        Self {
            root,
            listening: HashMap::new(),
            pipes,
            up,
        }
    }

    /// Serves exactly `names`: new ones bound, gone ones removed. A name
    /// that is no socket's, or fails to bind, is said on stderr and skipped.
    pub fn serve(&mut self, names: &[String]) {
        let gone: Vec<String> = self
            .listening
            .keys()
            .filter(|name| !names.contains(name))
            .cloned()
            .collect();
        for name in gone {
            if let Some(listening) = self.listening.remove(&name) {
                listening.stop.store(true, Ordering::Release);
                // Wakes its accept, which then sees the stop: Linux ends one
                // on a socket shut down, elsewhere it takes a connection.
                let _ = rustix::net::shutdown(&listening.listener, rustix::net::Shutdown::Both);
                if listening.file.present() {
                    let _ = UnixStream::connect(listening.file.path());
                    listening.file.remove();
                }
            }
        }
        for name in names.iter().take(MAX_SOCKETS) {
            if self.listening.contains_key(name) {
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
        std::fs::set_permissions(&self.root, std::fs::Permissions::from_mode(0o700))?;
        // A socket left by an earlier reporter is replaced, and so is
        // anything else there.
        if let Ok(metadata) = std::fs::symlink_metadata(&path) {
            ensure!(!metadata.is_dir(), "{} is a folder", path.display());
            std::fs::remove_file(&path)?;
        }
        let (listener, file) = SocketFile::bind(&path)?;
        let stop = Arc::new(AtomicBool::new(false));
        let accepting = Accepting {
            name: name.to_owned(),
            listener: listener.try_clone()?,
            stop: stop.clone(),
            pipes: self.pipes.clone(),
            up: self.up.clone(),
        };
        vendetta_instance::Builder::new()
            .name(format!("serve {name}"))
            .spawn(move || accepting.run())
            .context("Start a socket's thread")?;
        Ok(Listening {
            file,
            listener,
            stop,
        })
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

    #[test]
    fn a_reporter_leaves_the_socket_another_bound_since() {
        let dir = tempfile::tempdir().unwrap();
        let up: Arc<dyn Fn(&Up) + Send + Sync> = Arc::new(|_| {});
        let reporter = || {
            let pipes = Pipes::new(vendetta_link::Side::Listener, Box::new(|_| true));
            Served::new(dir.path().join("link"), pipes, up.clone())
        };
        let names = ["git/git.sock".to_owned()];
        let (mut old, mut new) = (reporter(), reporter());
        old.serve(&names);
        new.serve(&names);
        old.serve(&[]);
        let path = dir.path().join("link/git/git.sock");
        assert!(UnixStream::connect(&path).is_ok(), "the new one's went");
        new.serve(&[]);
        assert!(!path.exists());
        // Both accepts end, the one no connection reaches any more too: on
        // Linux, where a reporter runs, by the shutdown.
        if !cfg!(target_os = "linux") {
            return;
        }
        drop((old, new));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while Arc::strong_count(&up) > 1 {
            assert!(std::time::Instant::now() < deadline, "an accept stayed");
            thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}
