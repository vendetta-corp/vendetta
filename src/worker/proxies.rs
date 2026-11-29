//! The coordinator's proxies on a joined worker (docs/dev/coordinator-proxies.md):
//! what its welcome said it runs, kept in `coordinator/proxies.json`, and
//! the local sockets this worker serves for them in `coordinator/proxies/`
//! (`claude.sock`, `git.sock`, and the `gitconfig` naming it). Each
//! connection to one is a pipe on the coordinator link, joined there to the
//! coordinator's proxy for this worker. While the link is down a connection
//! ends at once, and the next one after the relink goes through.
//!
//! This worker's machines reach the same sockets through their links
//! ([`machine_sockets`]), and the agents it starts on its host through their
//! launch environment ([`launch_environment`]). A worker joined to no
//! coordinator, or one whose coordinator runs no proxy, serves nothing here
//! and keeps its own proxies as before.

use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeMap,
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
use vendetta_protocol::rpc::coordinator::Proxies;

const FILE: &str = "proxies.json";
pub const CLAUDE_SOCKET: &str = "claude.sock";
pub const GIT_SOCKET: &str = "git.sock";
pub const GITCONFIG: &str = "gitconfig";
/// Connections one socket takes a second, at most, as a machine's link does.
const ACCEPTS_PER_SECOND: u32 = 256;

fn coordinator_dir() -> PathBuf {
    vendetta_protocol::state_directory().join("coordinator")
}

/// Where this worker serves the coordinator's proxies.
pub fn dir() -> PathBuf {
    coordinator_dir().join("proxies")
}

/// What the coordinator last said it runs, while this worker is joined to
/// it: kept across relinks and restarts, so a link down for a while never
/// moves agents back to a login of this worker's.
pub fn told() -> Option<Proxies> {
    type Stamp = [Option<(std::time::SystemTime, u64)>; 2];
    static LAST: Mutex<Option<(Stamp, Option<Proxies>)>> = Mutex::new(None);
    let directory = coordinator_dir();
    let stamp: Stamp = ["enrollment.json", FILE].map(|name| {
        std::fs::metadata(directory.join(name))
            .ok()
            .and_then(|meta| Some((meta.modified().ok()?, meta.len())))
    });
    let mut last = LAST.lock().unwrap();
    if let Some((known, told)) = last.as_ref()
        && *known == stamp
    {
        return told.clone();
    }
    let told = stamp[0]
        .and_then(|_| std::fs::read(directory.join(FILE)).ok())
        .and_then(|bytes| serde_json::from_slice::<Proxies>(&bytes).ok())
        .filter(Proxies::any);
    *last = Some((stamp, told.clone()));
    told
}

/// Whether this worker's Claude comes from the coordinator.
pub fn claude() -> bool {
    told().is_some_and(|proxies| proxies.claude)
}

/// Whether this worker's git to the coordinator's hosts goes through it.
pub fn git() -> bool {
    told().is_some_and(|proxies| !proxies.git.is_empty())
}

/// Keeps the coordinator's word from its welcome.
pub fn remember(proxies: &Proxies) {
    if told().as_ref() == Some(proxies) || (!proxies.any() && told().is_none()) {
        return;
    }
    let path = coordinator_dir().join(FILE);
    let written = serde_json::to_vec(proxies)
        .map_err(anyhow::Error::from)
        .and_then(|bytes| crate::coordinator::write_private(&path, &bytes));
    if let Err(error) = written {
        eprintln!("Coordinator: keeping its proxies: {error:#}");
    }
    sync();
}

/// The gitconfig for git that reaches the proxy at `socket`.
pub fn gitconfig_for(socket: &Path) -> Option<String> {
    let proxies = told()?;
    (!proxies.git.is_empty()).then(|| vendetta_git_proxy::git::gitconfig(&proxies.git, socket))
}

/// A machine's sockets for its link to serve inside, replacing its own
/// folder's: `claude/claude.sock` and `git/git.sock`, this worker's, and
/// its `gitconfig` written to send git there.
pub fn machine_sockets(git_dir: Option<&Path>) -> BTreeMap<String, PathBuf> {
    let mut sockets = BTreeMap::new();
    let Some(proxies) = told() else {
        return sockets;
    };
    let dir = dir();
    if proxies.claude {
        sockets.insert("claude/claude.sock".into(), dir.join(CLAUDE_SOCKET));
    }
    if !proxies.git.is_empty() {
        sockets.insert("git/git.sock".into(), dir.join(GIT_SOCKET));
        if let Some(git_dir) = git_dir
            && let Err(error) = write_machine_gitconfig(git_dir)
        {
            eprintln!("Coordinator proxies: {}: {error:#}", git_dir.display());
        }
    }
    sockets
}

/// A machine's `gitconfig`, naming the socket its link serves inside.
pub fn write_machine_gitconfig(git_dir: &Path) -> Result<()> {
    let Some(text) = gitconfig_for(&Path::new(crate::git_proxy::LINK).join(GIT_SOCKET)) else {
        return Ok(());
    };
    write_if_changed(&git_dir.join(crate::git_proxy::CONFIG), &text)
}

fn write_if_changed(path: &Path, text: &str) -> Result<()> {
    if std::fs::read_to_string(path).is_ok_and(|now| now == text) {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)?;
    }
    let temporary = path.with_extension("tmp");
    std::fs::write(&temporary, text)?;
    std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600))?;
    std::fs::rename(&temporary, path)?;
    Ok(())
}

/// What an agent this worker starts on its host runs with: `provider`'s
/// Claude in socket mode on the coordinator's proxy, and git to its hosts
/// through the coordinator's, by an include of this worker's `gitconfig`.
/// Empty with no coordinator proxy. Machines take theirs from the image.
pub fn launch_environment(provider: &str) -> Vec<String> {
    let mut environment = Vec::new();
    let Some(proxies) = told() else {
        return environment;
    };
    let dir = dir();
    if proxies.claude && provider == "claude" {
        environment.extend([
            format!(
                "ANTHROPIC_UNIX_SOCKET={}",
                dir.join(CLAUDE_SOCKET).display()
            ),
            "ANTHROPIC_BASE_URL=http://localhost".into(),
            format!(
                "CLAUDE_CODE_OAUTH_TOKEN={}",
                crate::claude_proxy::PLACEHOLDER
            ),
            "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1".into(),
        ]);
    }
    if !proxies.git.is_empty() {
        environment.extend([
            "GIT_CONFIG_COUNT=1".into(),
            "GIT_CONFIG_KEY_0=include.path".into(),
            format!("GIT_CONFIG_VALUE_0={}", dir.join(GITCONFIG).display()),
        ]);
    }
    environment
}

/// `command` with [`launch_environment`] before it, as a host launches it.
pub fn launch_command<'a>(environment: &'a [String], command: &[&'a str]) -> Vec<&'a str> {
    if environment.is_empty() {
        return command.to_vec();
    }
    let mut out = Vec::with_capacity(command.len() + environment.len() + 2);
    out.extend(["env", "--"]);
    out.extend(environment.iter().map(String::as_str));
    out.extend_from_slice(command);
    out
}

struct Listening {
    path: PathBuf,
    stop: Arc<AtomicBool>,
}

static SERVED: Mutex<BTreeMap<&'static str, Listening>> = Mutex::new(BTreeMap::new());

/// Serves exactly the sockets the coordinator's word gives: bound when it
/// runs that proxy, gone when it does not or this worker left. Called on
/// each pass of the link's thread and at each welcome.
pub fn sync() {
    let proxies = told().unwrap_or_default();
    let wanted = [("claude", proxies.claude), ("git", !proxies.git.is_empty())];
    let mut served = SERVED.lock().unwrap();
    for (name, want) in wanted {
        if !want {
            if let Some(listening) = served.remove(name) {
                stop(listening);
            }
            if name == "git" {
                let _ = std::fs::remove_file(dir().join(GITCONFIG));
            }
            continue;
        }
        if served
            .get(name)
            .is_some_and(|listening| listening.path.exists())
        {
            continue;
        }
        if let Some(listening) = served.remove(name) {
            stop(listening);
        }
        match bind(name) {
            Ok(listening) => {
                served.insert(name, listening);
            }
            Err(error) => eprintln!("Coordinator proxies: serving {name}: {error:#}"),
        }
    }
    // The gitconfig after its socket, naming it, with the hosts said now.
    if served.contains_key("git") {
        let dir = dir();
        if let Some(text) = gitconfig_for(&dir.join(GIT_SOCKET))
            && let Err(error) = write_if_changed(&dir.join(GITCONFIG), &text)
        {
            eprintln!("Coordinator proxies: the gitconfig: {error:#}");
        }
    }
}

fn stop(listening: Listening) {
    listening.stop.store(true, Ordering::Release);
    // Wakes its accept, which then sees the stop.
    let _ = UnixStream::connect(&listening.path);
    let _ = std::fs::remove_file(&listening.path);
}

fn bind(name: &'static str) -> Result<Listening> {
    let dir = dir();
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .with_context(|| format!("Make {}", dir.display()))?;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    let path = dir.join(format!("{name}.sock"));
    if let Ok(metadata) = std::fs::symlink_metadata(&path) {
        ensure!(
            metadata.file_type().is_socket(),
            "{} is not a socket",
            path.display()
        );
        std::fs::remove_file(&path)?;
    }
    let listener = UnixListener::bind(&path).with_context(|| format!("Bind {}", path.display()))?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    let stop = Arc::new(AtomicBool::new(false));
    {
        let stop = stop.clone();
        thread::Builder::new()
            .name(format!("proxy {name}"))
            .spawn(move || accept(name, &listener, &stop))
            .context("Start a proxy socket's thread")?;
    }
    Ok(Listening { path, stop })
}

/// Carries each connection over the link, or ends it while there is none.
fn accept(name: &str, listener: &UnixListener, stop: &AtomicBool) {
    // SAFETY: getuid has no failure mode.
    let me = unsafe { libc::getuid() };
    let (mut second, mut taken) = (Instant::now(), 0);
    for stream in listener.incoming() {
        if stop.load(Ordering::Acquire) {
            return;
        }
        if second.elapsed() >= Duration::from_secs(1) {
            (second, taken) = (Instant::now(), 0);
        }
        taken += 1;
        if taken > ACCEPTS_PER_SECOND {
            thread::sleep(Duration::from_secs(1).saturating_sub(second.elapsed()));
            (second, taken) = (Instant::now(), 1);
        }
        let Ok(stream) = stream else {
            thread::sleep(Duration::from_millis(100));
            continue;
        };
        // This account's processes only, as the proxies' own sockets take.
        if !vendetta_protocol::process::peer(&stream).is_ok_and(|(_, uid)| uid == me) {
            continue;
        }
        let Some(link) = crate::worker::fleet::link().filter(|link| !link.closed()) else {
            // Unlinked: the client sees its connection end, and tries again later.
            continue;
        };
        if let Err(error) = link.open_pipe(name, stream) {
            eprintln!("Coordinator proxies: a {name} connection: {error:#}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_launch_takes_the_environment_before_its_command() {
        let environment = vec!["A=1".to_owned()];
        assert_eq!(
            launch_command(&environment, &["claude", "--x"]),
            ["env", "--", "A=1", "claude", "--x"]
        );
        assert_eq!(launch_command(&[], &["claude"]), ["claude"]);
    }
}
