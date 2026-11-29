//! The coordinator's proxies on a joined worker (docs/dev/coordinator-proxies.md):
//! what its welcome said it runs, kept in `coordinator/proxies.json`, and
//! each of this worker's proxy targets mirrored from the coordinator's
//! folder for it into the one it would give its own proxies: the host's,
//! `coordinator/proxies/` (`claude.sock`, `git.sock`, and the `gitconfig`
//! naming it), each machine's, and each of its people's machines'. Their
//! files are copied, and each connection to one of their sockets is a pipe
//! on the coordinator link, joined there to the coordinator's proxy for that
//! target. While the link is down a connection ends at once, and the next
//! one after the relink goes through.
//!
//! The coordinator asks what this worker's own proxies would ask
//! ([`proxy_call`]), answered by the same code, and this worker runs no
//! proxy it runs ([`elsewhere`]). Machines reach the mirrored sockets
//! through their links as their own proxies' (`people::machines::sockets`),
//! and the agents it starts on its host through their launch environment
//! ([`launch_environment`]). A worker joined to no coordinator, or one
//! whose coordinator runs no proxy, mirrors nothing and keeps its own
//! proxies as before.

use crate::coordinator::proxies::{Folder, HOST, is_git, valid_file, valid_socket};
use anyhow::{Context, Result, bail, ensure};
use base64::Engine as _;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    os::unix::{
        fs::{DirBuilderExt, FileTypeExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Component, Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use vendetta_protocol::rpc::coordinator::Proxies;

const FILE: &str = "proxies.json";
/// The mirrored sockets, kept so they stay across a restart while unlinked.
const SOCKETS_FILE: &str = "proxy-sockets.json";
pub const CLAUDE_SOCKET: &str = "claude.sock";
pub const GITCONFIG: &str = "gitconfig";
pub const CLAUDE_PLUGIN: &str = "claude-proxy";
pub const GIT_PLUGIN: &str = "git-proxy";
/// The plugins a coordinator may run for this worker.
pub const PLUGINS: &[&str] = &[CLAUDE_PLUGIN, GIT_PLUGIN];
/// Connections one socket takes a second, at most, as a machine's link does.
const ACCEPTS_PER_SECOND: u32 = 256;
/// The most sockets mirrored, every target's together.
const MAX_SOCKETS: usize = 1024;

fn coordinator_dir() -> PathBuf {
    vendetta_protocol::state_directory().join("coordinator")
}

/// Where this worker serves the coordinator's proxies to its host's agents.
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

/// Whether the coordinator runs plugin `name` for this worker: it then
/// waits in standby here.
pub fn elsewhere(name: &str) -> bool {
    match name {
        CLAUDE_PLUGIN => claude(),
        GIT_PLUGIN => git(),
        _ => false,
    }
}

/// Whether a proxy's report counts: the coordinator's for a proxy it runs
/// for this worker, else this worker's own plugin's.
pub fn counts(as_proxy: Option<&str>, plugin: &str) -> bool {
    as_proxy.is_some() || !elsewhere(plugin)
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
        "proxy_targets"
        | "proxy_report"
        | "share_items_report"
        | "share_clash_names"
        | "share_clashes_report"
        | "service_call" => (CLAUDE_PLUGIN, claude()),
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
        .and_then(|bytes| crate::coordinator::write_private(&path, &bytes));
    if let Err(error) = written {
        eprintln!("Coordinator: keeping its proxies: {error:#}");
    }
    sync();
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

// The mirror.

/// Each target's folders on this side, the Claude proxy's and the git
/// proxy's, for the proxies the coordinator runs: those this worker's own
/// would have served.
fn local_folders() -> BTreeMap<String, [Option<PathBuf>; 2]> {
    let mut folders: BTreeMap<String, [Option<PathBuf>; 2]> = BTreeMap::new();
    if claude() {
        for target in crate::claude_proxy::current_targets().unwrap_or_default() {
            folders.entry(target.id).or_default()[0] = Some(target.dir);
        }
    }
    if git() {
        for target in crate::git_proxy::current_targets().unwrap_or_default() {
            folders.entry(target.id).or_default()[1] = Some(target.dir);
        }
    }
    folders
}

/// The folder on this side a socket or file of `target`'s goes in.
fn place(folders: &[Option<PathBuf>; 2], name: &str) -> Option<PathBuf> {
    folders[usize::from(is_git(name))]
        .as_ref()
        .map(|dir| dir.join(name))
}

/// The mirrored sockets: (target, socket) and where it is served here.
type Wanted = BTreeMap<(String, String), PathBuf>;

/// The coordinator's `proxy_folders`: every target's sockets and, where
/// they changed, files, mirrored into this worker's folders for them.
pub fn folders(told: Vec<Folder>) {
    let local = local_folders();
    let mut wanted = Wanted::new();
    for folder in told {
        let Some(places) = local.get(&folder.target) else {
            continue;
        };
        if let Some(files) = &folder.files
            && let Err(error) = mirror(places, files)
        {
            eprintln!("Coordinator proxies: {}: {error:#}", folder.target);
        }
        for socket in folder.sockets.into_iter().filter(|name| valid_socket(name)) {
            if let Some(path) = place(places, &socket)
                && wanted.len() < MAX_SOCKETS
            {
                wanted.insert((folder.target.clone(), socket), path);
            }
        }
    }
    let path = coordinator_dir().join(SOCKETS_FILE);
    let entries: Vec<_> = wanted.iter().collect();
    let kept = serde_json::to_vec(&entries)
        .map_err(anyhow::Error::from)
        .and_then(|bytes| crate::coordinator::write_private(&path, &bytes));
    if let Err(error) = kept {
        eprintln!("Coordinator proxies: keeping its sockets: {error:#}");
    }
    *WANTED.lock().unwrap() = Some(wanted);
    sync();
}

/// Whether a link from `path`, a folder's file, stays under `shared/`.
fn link_inside(path: &str, link: &str) -> bool {
    let mut at: Vec<&str> = path.split('/').collect();
    at.pop();
    for component in Path::new(link).components() {
        match component {
            Component::Normal(part) => match part.to_str() {
                Some(part) => at.push(part),
                None => return false,
            },
            Component::ParentDir => {
                if at.pop().is_none() {
                    return false;
                }
            }
            Component::CurDir => {}
            _ => return false,
        }
    }
    at.first() == Some(&"shared") && at.len() > 1
}

fn folder(path: &Path) -> Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .with_context(|| format!("Make {}", path.display()))
}

/// Brings this side's folders to `files`: each written whole when it
/// differs, through a temporary file beside it, and every other file under
/// `shared/` removed. Sockets stay: they are [`sync`]'s.
fn mirror(
    places: &[Option<PathBuf>; 2],
    files: &[crate::coordinator::proxies::File],
) -> Result<()> {
    let mut kept = BTreeSet::new();
    for file in files.iter().filter(|file| valid_file(&file.path)) {
        let Some(path) = place(places, &file.path) else {
            continue;
        };
        kept.insert(path.clone());
        if file.data.is_none() && file.link.is_none() {
            if std::fs::symlink_metadata(&path).is_ok_and(|meta| !meta.is_dir()) {
                std::fs::remove_file(&path)?;
            }
            folder(&path)?;
            continue;
        }
        let parent = path.parent().context("A file has a folder")?;
        folder(parent)?;
        let temporary = parent.join(format!(
            ".{}.mirror",
            path.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("file")
        ));
        let _ = std::fs::remove_file(&temporary);
        if let Some(link) = &file.link {
            ensure!(
                link_inside(&file.path, link),
                "{} leaves its folder",
                file.path
            );
            if std::fs::read_link(&path).is_ok_and(|now| now == Path::new(link)) {
                continue;
            }
            std::os::unix::fs::symlink(link, &temporary)?;
        } else {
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
            std::fs::write(&temporary, &bytes)?;
            std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(mode))?;
        }
        if std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_dir()) {
            std::fs::remove_dir_all(&path)?;
        }
        std::fs::rename(&temporary, &path).with_context(|| format!("Write {}", path.display()))?;
    }
    if let Some(claude) = &places[0] {
        prune(&claude.join("shared"), &kept);
    }
    if let Some(git) = &places[1] {
        let gitconfig = git.join(GITCONFIG);
        if !kept.contains(&gitconfig) {
            let _ = std::fs::remove_file(gitconfig);
        }
    }
    Ok(())
}

/// Removes what is not `kept` under `at`, folders too once empty.
fn prune(at: &Path, kept: &BTreeSet<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(at) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            prune(&path, kept);
            if !kept.contains(&path) {
                let _ = std::fs::remove_dir(&path);
            }
        } else if !kind.is_socket() && !kept.contains(&path) {
            let _ = std::fs::remove_file(&path);
        }
    }
}

struct Listening {
    path: PathBuf,
    stop: Arc<AtomicBool>,
}

static SERVED: Mutex<BTreeMap<(String, String), Listening>> = Mutex::new(BTreeMap::new());
/// The coordinator's latest word on the sockets, else what was kept of it.
static WANTED: Mutex<Option<Wanted>> = Mutex::new(None);
/// The proxies the last [`sync`] mirrored: one that moved forgets its reports.
static MIRRORED: Mutex<(bool, bool)> = Mutex::new((false, false));

fn wanted() -> Wanted {
    let mut wanted = WANTED.lock().unwrap();
    wanted
        .get_or_insert_with(|| {
            std::fs::read(coordinator_dir().join(SOCKETS_FILE))
                .ok()
                .and_then(|bytes| {
                    serde_json::from_slice::<Vec<((String, String), PathBuf)>>(&bytes).ok()
                })
                .unwrap_or_default()
                .into_iter()
                .filter(|((_, socket), _)| valid_socket(socket))
                .collect()
        })
        .clone()
}

/// Serves exactly the mirrored sockets of the proxies the coordinator's
/// word gives: bound when it runs that proxy, gone when it does not or
/// this worker left. Called on each pass of the link's thread, at each
/// welcome, and for each `proxy_folders`.
pub fn sync() {
    let proxies = told().unwrap_or_default();
    let (claude, git) = (proxies.claude, !proxies.git.is_empty());
    {
        // A proxy that moved, to the coordinator or back: the reports of
        // whichever ran it go, and the other's come.
        let mut mirrored = MIRRORED.lock().unwrap();
        if mirrored.0 != claude {
            crate::claude_proxy::forget();
            crate::claude_proxy::shared_tools::forget();
        }
        if mirrored.1 != git {
            crate::git_proxy::forget();
        }
        *mirrored = (claude, git);
    }
    let mut wanted = if claude || git {
        wanted()
    } else {
        Wanted::new()
    };
    wanted.retain(|(_, socket), _| if is_git(socket) { git } else { claude });
    let mut served = SERVED.lock().unwrap();
    let gone: Vec<_> = served
        .iter()
        .filter(|(key, listening)| wanted.get(*key) != Some(&listening.path))
        .map(|(key, _)| key.clone())
        .collect();
    for key in gone {
        if let Some(listening) = served.remove(&key) {
            stop(listening);
        }
    }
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
            }
            Err(error) => eprintln!("Coordinator proxies: serving {}: {error:#}", path.display()),
        }
    }
    if !git {
        let _ = std::fs::remove_file(dir().join(GITCONFIG));
    }
}

fn stop(listening: Listening) {
    listening.stop.store(true, Ordering::Release);
    // Wakes its accept, which then sees the stop.
    let _ = UnixStream::connect(&listening.path);
    let _ = std::fs::remove_file(&listening.path);
}

fn bind(target: &str, socket: &str, path: &Path) -> Result<Listening> {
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
    let stop = Arc::new(AtomicBool::new(false));
    {
        let (stop, target, socket) = (stop.clone(), target.to_owned(), socket.to_owned());
        thread::Builder::new()
            .name(format!("proxy {socket}"))
            .spawn(move || accept(&target, &socket, &listener, &stop))
            .context("Start a proxy socket's thread")?;
    }
    Ok(Listening {
        path: path.to_path_buf(),
        stop,
    })
}

/// Carries each connection over the link, or ends it while there is none.
fn accept(target: &str, socket: &str, listener: &UnixListener, stop: &AtomicBool) {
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
        if let Err(error) = link.open_pipe(target, socket, stream) {
            eprintln!("Coordinator proxies: a {socket} connection: {error:#}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coordinator::proxies::File;

    #[test]
    fn a_launch_takes_the_environment_before_its_command() {
        let environment = vec!["A=1".to_owned()];
        assert_eq!(
            launch_command(&environment, &["claude", "--x"]),
            ["env", "--", "A=1", "claude", "--x"]
        );
        assert_eq!(launch_command(&[], &["claude"]), ["claude"]);
    }

    #[test]
    fn only_the_coordinator_asks_and_only_a_proxys_questions() {
        assert!(proxy_call(false, serde_json::json!({"method": "proxy_targets"})).is_err());
        let error = proxy_call(true, serde_json::json!({"method": "list_agents"})).unwrap_err();
        assert!(format!("{error:#}").contains("no proxy's"), "{error:#}");
    }

    #[test]
    fn links_stay_inside_shared() {
        assert!(link_inside(
            "shared/plugin/skills/notes",
            "../../store/notes-1"
        ));
        assert!(!link_inside("shared/plugin/skills/notes", "../../../x"));
        assert!(!link_inside("shared/plugin/skills/notes", "/etc"));
        assert!(!link_inside("shared/x", ".."));
    }

    #[test]
    fn a_mirror_writes_what_changed_and_removes_the_rest_but_sockets() {
        let dir = tempfile::tempdir().unwrap();
        let (claude, git) = (dir.path().join("claude"), dir.path().join("git"));
        let places = [Some(claude.clone()), Some(git.clone())];
        let file = |path: &str, text: &str| File {
            path: path.into(),
            mode: 0o600,
            data: Some(base64::engine::general_purpose::STANDARD.encode(text)),
            link: None,
        };
        let skill = File {
            path: "shared/plugin/skills/notes".into(),
            mode: 0o777,
            data: None,
            link: Some("../../store/notes-1".into()),
        };
        mirror(
            &places,
            &[
                file("gitconfig", "[x]\n"),
                file("shared/store/notes-1/SKILL.md", "notes"),
                file("shared/old", "gone soon"),
                skill.clone(),
            ],
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(git.join("gitconfig")).unwrap(),
            "[x]\n"
        );
        assert_eq!(
            std::fs::read_to_string(claude.join("shared/plugin/skills/notes/SKILL.md")).unwrap(),
            "notes"
        );
        let mode = std::fs::metadata(claude.join("shared/store/notes-1/SKILL.md"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        std::fs::create_dir_all(claude.join("shared/mcp")).unwrap();
        let _socket = UnixListener::bind(claude.join("shared/mcp/a.sock")).unwrap();
        let empty = File {
            path: "shared/plugin/empty".into(),
            mode: 0o700,
            data: None,
            link: None,
        };
        mirror(
            &places,
            &[
                file("shared/store/notes-1/SKILL.md", "notes 2"),
                skill,
                empty,
            ],
        )
        .unwrap();
        assert!(claude.join("shared/plugin/empty").is_dir());
        assert!(!claude.join("shared/old").exists() && !git.join("gitconfig").exists());
        assert!(claude.join("shared/mcp/a.sock").exists());
        assert_eq!(
            std::fs::read_to_string(claude.join("shared/store/notes-1/SKILL.md")).unwrap(),
            "notes 2"
        );
        let escaping = File {
            path: "shared/x".into(),
            mode: 0o777,
            data: None,
            link: Some("../../etc".into()),
        };
        assert!(mirror(&places, &[escaping]).is_err());
    }
}
