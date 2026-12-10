//! The coordinator's proxies on a joined worker (docs/dev/coordinator-proxies.md):
//! what its welcome said it runs, kept in `coordinator/proxies.json`, and
//! each of this worker's proxy targets mirrored from the coordinator's
//! folder for it into the one it would give its own proxies: the host's,
//! `coordinator/proxies/` (`claude.sock`, `git.sock`, and the `gitconfig`
//! naming it), each sandbox's, and each of its people's sandboxes'. Their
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
/// The mirrored sockets, kept so they stay across a restart while unlinked.
const SOCKETS_FILE: &str = "proxy-sockets.json";
pub const CLAUDE_SOCKET: &str = "claude.sock";
/// The Codex login's, beside it on every target that takes Claude's (#298).
pub const CODEX_SOCKET: &str = "codex.sock";
/// The Antigravity login's, beside them (#299).
pub const AGY_SOCKET: &str = "agy.sock";
pub const GITCONFIG: &str = "gitconfig";
pub const CLAUDE_PLUGIN: &str = "claude-proxy";
pub const GIT_PLUGIN: &str = "git-proxy";
/// The plugins a coordinator may run for this worker.
pub const PLUGINS: &[&str] = &[CLAUDE_PLUGIN, GIT_PLUGIN];
/// Connections one socket takes a second, at most, as a sandbox's link does.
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

/// Whether the coordinator runs plugin `name` for this worker.
pub fn offered(name: &str) -> bool {
    match name {
        CLAUDE_PLUGIN => claude(),
        GIT_PLUGIN => git(),
        _ => false,
    }
}

/// Whether plugin `name` waits in standby here: the coordinator runs it for
/// this worker, and, for the Claude proxy, no target takes this worker's own
/// login (`[claude] login`, `claude@own`).
pub fn elsewhere(name: &str) -> bool {
    offered(name) && (name != CLAUDE_PLUGIN || !crate::claude_proxy::own_targets())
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
        .and_then(|bytes| vendetta_protocol::write_private(&path, &bytes));
    if let Err(error) = written {
        eprintln!("Coordinator: keeping its proxies: {error:#}");
    }
    sync();
}

/// What an agent this worker starts on its host runs with: each provider's
/// login `logins` takes from the coordinator's proxy (`agents::logins`),
/// and git to its hosts through the coordinator's, by an include of this
/// worker's `gitconfig`. Sandboxes take theirs from the image, but for
/// omp's login (`sandbox_login_environment`).
pub fn launch_environment(provider: &str, logins: &crate::agents::logins::Logins) -> Vec<String> {
    use vendetta_protocol::LoginProvider;
    let mut environment: Vec<String> = crate::agents::logins::marker(logins).into_iter().collect();
    if crate::people::sandboxes::inside::inside() {
        let proxy = std::env::var("VENDETTA_CLAUDE_PROXY").unwrap_or_default();
        environment.extend(sandbox_login_environment(provider, &proxy));
        return environment;
    }
    // The skills and tools the owner picked for this worker's own agents.
    let plugin = crate::claude_proxy::host_tools_dir().join("shared/plugin");
    if provider == "claude" && plugin.join(".claude-plugin/plugin.json").is_file() {
        environment.push(format!("CLAUDE_CODE_PLUGIN_DIRS={}", plugin.display()));
    }
    let dir = dir();
    let coordinator = |login| logins.get(&login) == Some(&crate::claude_proxy::Login::Coordinator);
    // The coordinator's login, when this agent takes it: a refusal naming
    // why while it cannot serve them.
    if coordinator(LoginProvider::Claude) {
        environment.extend(claude_login_environment(provider, &dir.join(CLAUDE_SOCKET)));
    }
    // omp's Codex models on the coordinator's Codex login, through the
    // socket its extension routes them to.
    if provider == "omp" && coordinator(LoginProvider::Codex) {
        environment.extend(omp_codex_environment(&dir.join(CODEX_SOCKET)));
    }
    // Codex's and agy's own CLIs through the worker's loopback bridge
    // (#298, #299).
    if ((provider == "codex" && coordinator(LoginProvider::Codex))
        || (provider == "agy" && coordinator(LoginProvider::Google)))
        && let Some(bridge) = crate::worker::login_bridge::ensure()
    {
        if provider == "codex" {
            environment.extend(codex_login_environment(&bridge));
        } else if crate::worker::login_bridge::place_agy(&bridge.agy_key) {
            environment.extend(agy_login_environment(&bridge));
        }
    }
    // agy on its own login reads no placeholder an earlier launch left.
    if provider == "agy" && !coordinator(LoginProvider::Google) {
        crate::worker::login_bridge::clear_agy();
    }
    if git() {
        environment.extend([
            "GIT_CONFIG_COUNT=1".into(),
            "GIT_CONFIG_KEY_0=include.path".into(),
            format!("GIT_CONFIG_VALUE_0={}", dir.join(GITCONFIG).display()),
        ]);
    }
    environment
}

/// The arguments an agent this worker starts on its host takes after its own:
/// Codex's base URLs on the bridge while it takes the coordinator's login;
/// omp, which reads no variable for it, loads the plugin of the skills and
/// tools the owner picked for this worker's agents with `--plugin-dir`, as
/// Claude does through `CLAUDE_CODE_PLUGIN_DIRS`.
pub fn launch_arguments(provider: &str, logins: &crate::agents::logins::Logins) -> Vec<String> {
    if crate::people::sandboxes::inside::inside() {
        return Vec::new();
    }
    if provider == "codex"
        && logins.get(&vendetta_protocol::LoginProvider::Codex)
            == Some(&crate::claude_proxy::Login::Coordinator)
        && let Some(bridge) = crate::worker::login_bridge::ensure()
    {
        return codex_login_arguments(&bridge);
    }
    let plugin = crate::claude_proxy::host_tools_dir().join("shared/plugin");
    if provider == "omp" && plugin.join(".claude-plugin/plugin.json").is_file() {
        return vec!["--plugin-dir".into(), plugin.display().to_string()];
    }
    Vec::new()
}

/// The variable naming the socket omp's extension sends its Codex
/// (`openai-codex`) requests to (`plugins/harness-omp/integrations/omp.ts`).
pub const OMP_CODEX_SOCKET: &str = "VENDETTA_CODEX_UNIX_SOCKET";

/// The variables that give omp's Codex models the login behind `socket`:
/// the socket for its extension, and plain HTTP, which the proxy speaks,
/// in place of omp's WebSocket transport. None holds a credential.
pub fn omp_codex_environment(socket: &Path) -> Vec<String> {
    vec![
        format!("{OMP_CODEX_SOCKET}={}", socket.display()),
        "PI_CODEX_WEBSOCKET=0".into(),
    ]
}

/// Where omp's Anthropic requests go while it takes a proxied login: a host
/// that resolves nowhere, which Vendetta's omp extension sends to the socket
/// (`plugins/harness-omp/integrations/omp.ts`), so without it they fail.
pub const OMP_CLAUDE_ORIGIN: &str = "http://claude.vendetta.invalid";
/// The variable naming that socket to the extension.
pub const OMP_CLAUDE_SOCKET: &str = "VENDETTA_ANTHROPIC_UNIX_SOCKET";
/// The key the extension gives omp in the login's place (`claudePlaceholder`),
/// which the proxy drops.
pub const OMP_PLACEHOLDER: &str = "sk-ant-oat01-vendetta-placeholder";

/// The variables that give `provider` the Claude login behind `socket`:
/// Claude's socket mode with a placeholder token; for omp, its base URL and
/// the socket its extension routes it to as well, Claude's own kept so a
/// `claude` omp runs takes the same login (omp reads none of them). None
/// holds a credential.
pub fn claude_login_environment(provider: &str, socket: &Path) -> Vec<String> {
    let base = match provider {
        "claude" => "http://localhost",
        "omp" => OMP_CLAUDE_ORIGIN,
        _ => return Vec::new(),
    };
    let mut environment = vec![
        format!("ANTHROPIC_UNIX_SOCKET={}", socket.display()),
        format!("ANTHROPIC_BASE_URL={base}"),
        format!(
            "CLAUDE_CODE_OAUTH_TOKEN={}",
            crate::claude_proxy::PLACEHOLDER
        ),
        "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1".into(),
    ];
    if provider == "omp" {
        environment.push(format!("{OMP_CLAUDE_SOCKET}={}", socket.display()));
    }
    environment
}

/// Where Codex's base URLs point under the bridge's origin, as the Claude
/// proxy's Codex side serves them (`plugins/claude-proxy/src/codex`).
const CODEX_AUTHAPI_PATH: &str = "/authapi";
const CODEX_OPENAI_PATH: &str = "/backend-api/codex";
const CODEX_CHATGPT_PATH: &str = "/backend-api/";

/// The variables that give Codex the login behind `bridge`: its key as a
/// personal access token, which only the bridge takes, and where Codex
/// checks it. Neither is a credential of the owner's.
pub fn codex_login_environment(bridge: &crate::worker::login_bridge::Bridge) -> Vec<String> {
    vec![
        format!("CODEX_ACCESS_TOKEN={}", bridge.codex_key),
        format!(
            "CODEX_AUTHAPI_BASE_URL={}{}",
            bridge.origin(),
            CODEX_AUTHAPI_PATH
        ),
    ]
}

/// Codex's base URLs on `bridge`, which it reads only from its config:
/// `-c` overrides at launch, never kept in its own config.
pub fn codex_login_arguments(bridge: &crate::worker::login_bridge::Bridge) -> Vec<String> {
    let origin = bridge.origin();
    vec![
        "-c".into(),
        format!("openai_base_url=\"{origin}{}\"", CODEX_OPENAI_PATH),
        "-c".into(),
        format!("chatgpt_base_url=\"{origin}{}\"", CODEX_CHATGPT_PATH),
    ]
}

/// Where agy's user info goes under the bridge's origin, as the Claude
/// proxy's Antigravity side serves it (`plugins/claude-proxy/src/agy`).
const AGY_USERINFO_PATH: &str = "/userinfo";

/// The variables that send agy to the login behind `bridge`: Cloud Code and
/// its user info there, and its login read from its token file, which holds
/// the bridge's key (`login_bridge::place_agy`), not the keyring.
pub fn agy_login_environment(bridge: &crate::worker::login_bridge::Bridge) -> Vec<String> {
    let origin = bridge.origin();
    vec![
        format!("CLOUD_CODE_URL={origin}"),
        format!("USER_INFO_OVERRIDE_URL={origin}{AGY_USERINFO_PATH}"),
        "AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1".into(),
    ]
}

/// What `provider` starts with in a sandbox: Claude takes the admin's login
/// from the image's variables, omp from these, the sandbox's own `claude.sock`
/// that its link serves (`/run/vendetta-link/claude`), in token mode as well.
/// A sandbox with a login of its own (`VENDETTA_CLAUDE_PROXY=own`) gives omp
/// none: omp keeps its own.
fn sandbox_login_environment(provider: &str, proxy: &str) -> Vec<String> {
    if provider != "omp" || proxy == "own" {
        return Vec::new();
    }
    claude_login_environment(
        provider,
        &Path::new(crate::claude_proxy::LINK).join(CLAUDE_SOCKET),
    )
}

/// Where the agents this worker starts on its host take their Claude login.
pub(crate) fn host_login() -> crate::claude_proxy::Login {
    let store = crate::people::sharing::store::read(&vendetta_protocol::state_directory())
        .unwrap_or_default();
    let items =
        crate::people::sharing::resolve::resolve_in(&store, &crate::people::sharing::To::Host);
    crate::people::sharing::resolve::claude_source(&items)
        .unwrap_or_else(crate::claude_proxy::default_login)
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
            if target.login == crate::claude_proxy::Login::Coordinator {
                folders.entry(target.id).or_default()[0] = Some(target.dir);
            }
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
        .and_then(|bytes| vendetta_protocol::write_private(&path, &bytes));
    if let Err(error) = kept {
        eprintln!("Coordinator proxies: keeping its sockets: {error:#}");
    }
    *WANTED.lock().unwrap() = Some(wanted);
    sync();
}

fn folder(path: &Path) -> Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .with_context(|| format!("Make {}", path.display()))
}

/// Brings this side's folders to `files`: the git proxy's `gitconfig`,
/// written whole when it differs, through a temporary file beside it, and
/// removed when not told. Sockets stay: they are [`sync`]'s.
fn mirror(
    places: &[Option<PathBuf>; 2],
    files: &[crate::coordinator::proxies::File],
) -> Result<()> {
    let mut kept = BTreeSet::new();
    for file in files.iter().filter(|file| valid_file(&file.path)) {
        let Some(path) = place(places, &file.path) else {
            continue;
        };
        ensure!(file.link.is_none(), "{} is a file, not a link", file.path);
        kept.insert(path.clone());
        let parent = path.parent().context("A file has a folder")?;
        folder(parent)?;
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
        let temporary = parent.join(format!(
            ".{}.mirror",
            path.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("file")
        ));
        let _ = std::fs::remove_file(&temporary);
        std::fs::write(&temporary, &bytes)?;
        std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(mode))?;
        std::fs::rename(&temporary, &path).with_context(|| format!("Write {}", path.display()))?;
    }
    if let Some(git) = &places[1] {
        let gitconfig = git.join(GITCONFIG);
        if !kept.contains(&gitconfig) {
            let _ = std::fs::remove_file(gitconfig);
        }
    }
    Ok(())
}

struct Listening {
    path: PathBuf,
    /// The socket file's device and inode: stopping removes only this one,
    /// never one this worker's own proxy bound there since.
    inode: (u64, u64),
    stop: Arc<AtomicBool>,
}

/// The Claude sockets of the targets whose login is the coordinator's:
/// served here whether or not it can serve them now, so a request while it
/// cannot is refused with why ([`refuse`]). Kept by [`watch`].
static CLAUDE_SOCKETS: Mutex<Option<Wanted>> = Mutex::new(None);

/// Every couple of seconds: which targets take the coordinator's Claude
/// login, their sockets served here. Joined or not.
pub fn watch() {
    if crate::people::person::is_person() {
        return;
    }
    let _ = thread::Builder::new()
        .name("claude-sources".into())
        .spawn(|| {
            loop {
                let wanted: Wanted = crate::claude_proxy::current_targets()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|target| target.login == crate::claude_proxy::Login::Coordinator)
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
                    crate::worker::login_bridge::ensure();
                }
                // agy run by hand here signs in on its own again, unless agy's
                // agents take the coordinator's Google login by default.
                let agy = crate::agents::logins::defaults("agy")
                    .get(&vendetta_protocol::LoginProvider::Google)
                    == Some(&crate::claude_proxy::Login::Coordinator);
                if !(host && agy) {
                    crate::worker::login_bridge::clear_agy();
                }
                *CLAUDE_SOCKETS.lock().unwrap() = Some(wanted);
                sync();
                thread::sleep(crate::worker::timer(
                    "CLAUDE_SOURCES",
                    Duration::from_secs(2),
                ));
            }
        });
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
    // A worker that never joined, and keeps no Claude sockets, has nothing to do.
    let claude_sockets = CLAUDE_SOCKETS.lock().unwrap().clone().unwrap_or_default();
    {
        // A proxy that moved, to the coordinator or back: the reports of
        // whichever ran it go, and the other's come.
        let mut mirrored = MIRRORED.lock().unwrap();
        if mirrored.0 != claude {
            crate::claude_proxy::forget_coordinator();
        }
        if mirrored.1 != git {
            crate::git_proxy::forget();
        }
        *mirrored = (claude, git);
    }
    let told = if claude || git {
        wanted()
    } else {
        Wanted::new()
    };
    // Claude's: once the coordinator serves the target, so the first
    // connection goes through; at once while it cannot, refused with why.
    let serving = claude && crate::worker::fleet::link().is_some_and(|link| !link.closed());
    let mut wanted: Wanted = told
        .iter()
        .filter(|((_, socket), _)| git && is_git(socket))
        .map(|(key, path)| (key.clone(), path.clone()))
        .collect();
    wanted.extend(
        claude_sockets
            .into_iter()
            .filter(|(key, _)| !serving || told.contains_key(key)),
    );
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

fn inode(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(path)
        .ok()
        .map(|meta| (meta.dev(), meta.ino()))
}

fn stop(listening: Listening) {
    listening.stop.store(true, Ordering::Release);
    if inode(&listening.path) == Some(listening.inode) {
        // Wakes its accept, which then sees the stop.
        let _ = UnixStream::connect(&listening.path);
        let _ = std::fs::remove_file(&listening.path);
    }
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
    let inode = inode(path).context("A socket just bound")?;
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
        inode,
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
        let link = crate::worker::fleet::link().filter(|link| !link.closed());
        let login_socket = !is_git(socket);
        let why = match &link {
            _ if !login_socket => None,
            _ if !joined() => Some(NOT_JOINED),
            None => Some(UNREACHABLE),
            Some(_) if !claude() => Some(NOT_OFFERED),
            Some(_) => None,
        };
        if let Some(why) = why {
            let login = match socket {
                CODEX_SOCKET => "Codex",
                AGY_SOCKET => "Antigravity",
                _ => "Claude",
            };
            let _ = thread::Builder::new()
                .name("login refusal".into())
                .spawn(move || {
                    refuse(
                        stream,
                        &why.replace("Claude login", &format!("{login} login")),
                    )
                });
            continue;
        }
        let Some(link) = link else {
            // Unlinked: the client sees its connection end, and tries again later.
            continue;
        };
        if let Err(error) = link.open_pipe(target, socket, stream) {
            eprintln!("Coordinator proxies: a {socket} connection: {error:#}");
        }
    }
}

/// Whether this worker is joined to a coordinator now.
pub(crate) fn joined() -> bool {
    coordinator_dir().join("enrollment.json").is_file()
}

const NOT_JOINED: &str = "Vendetta: this Claude login comes from the coordinator, and this worker is not joined to one. Choose This worker for it in People, or join a coordinator.";
const UNREACHABLE: &str = "Vendetta: the coordinator is unreachable, and this Claude login comes from it. Agents on this worker's own login keep working; this one works again once the coordinator is back.";
const NOT_OFFERED: &str = "Vendetta: this Claude login comes from the coordinator, which runs no Claude proxy. Choose This worker for it in People, or add [plugins.claude-proxy] to the coordinator.";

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
    fn claude_and_omp_reach_the_login_only_through_the_socket() {
        let socket = Path::new("/run/x/claude.sock");
        let claude = claude_login_environment("claude", socket);
        assert!(claude.contains(&"ANTHROPIC_UNIX_SOCKET=/run/x/claude.sock".to_owned()));
        // omp's own base URL; Claude's socket mode kept for a `claude` omp runs.
        let omp = claude_login_environment("omp", socket);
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
        assert!(claude_login_environment("codex", socket).is_empty());
    }

    #[test]
    fn omp_in_a_sandbox_takes_its_claude_sock_unless_it_has_its_own_login() {
        for proxy in ["", "socket", "token"] {
            let omp = sandbox_login_environment("omp", proxy);
            assert!(
                omp.contains(
                    &"VENDETTA_ANTHROPIC_UNIX_SOCKET=/run/vendetta-link/claude/claude.sock"
                        .to_owned()
                ),
                "{omp:?}"
            );
            assert!(omp.contains(&format!("ANTHROPIC_BASE_URL={OMP_CLAUDE_ORIGIN}")));
            assert!(!omp.iter().any(|variable| variable.contains("sk-ant")));
        }
        assert!(sandbox_login_environment("omp", "own").is_empty());
        // Claude's come with the image.
        assert!(sandbox_login_environment("claude", "socket").is_empty());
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
        let (claude, git) = (dir.path().join("claude"), dir.path().join("git"));
        let places = [Some(claude.clone()), Some(git.clone())];
        let file = |path: &str, text: &str| File {
            path: path.into(),
            mode: 0o600,
            data: Some(base64::engine::general_purpose::STANDARD.encode(text)),
            link: None,
        };
        // The tools plugin's own folder there is never the mirror's.
        std::fs::create_dir_all(claude.join("shared/plugin")).unwrap();
        std::fs::write(claude.join("shared/plugin/.mcp.json"), "{}").unwrap();
        mirror(
            &places,
            &[file("gitconfig", "[x]\n"), file("shared/x", "no")],
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(git.join("gitconfig")).unwrap(),
            "[x]\n"
        );
        let mode = std::fs::metadata(git.join("gitconfig"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        assert!(!claude.join("shared/x").exists());
        mirror(&places, &[]).unwrap();
        assert!(!git.join("gitconfig").exists());
        assert!(claude.join("shared/plugin/.mcp.json").exists());
        let link = File {
            link: Some("../etc".into()),
            ..file("gitconfig", "")
        };
        assert!(mirror(&places, &[link]).is_err());
    }
}
