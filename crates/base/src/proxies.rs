//! What the coordinator's welcome said it runs for this worker, kept in
//! `coordinator/proxies.json`, and where this worker serves those proxies.

use std::{
    os::unix::fs::FileTypeExt,
    path::{Path, PathBuf},
    sync::Mutex,
};
use vendetta_protocol::{LoginProvider, rpc::coordinator::Proxies};

/// A worker's own target for its host's agents: the folder it serves them in.
pub const HOST: &str = "host";
pub const FILE: &str = "proxies.json";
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
/// Where a sandbox reaches the folder's sockets, `claude.sock` and the
/// tools gateway's: its link serves them there (`people::sandboxes::sockets`).
pub const LINK: &str = "/run/vendetta-link/claude";

pub fn coordinator_dir() -> PathBuf {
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
    vendetta_instance::instance_local! {
        static LAST: Mutex<Option<(Stamp, Option<Proxies>)>> = Mutex::new(None);
    }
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

/// The target this worker's own Claude proxy serves the fleet's
/// Antigravity login on, while the coordinator names this worker's login
/// for it (`serves_agy`): the coordinator pipes each agy connection of its
/// workers' targets here.
pub const AGY_FLEET: &str = "fleet-agy";

/// Its folder.
pub fn agy_fleet_dir() -> PathBuf {
    coordinator_dir().join(AGY_FLEET)
}

/// Whether this worker's own Antigravity login serves the fleet now.
pub fn serves_agy() -> bool {
    joined() && told().is_some_and(|proxies| proxies.claude && proxies.serves_agy)
}

/// Whether this worker is joined to a coordinator now.
pub fn joined() -> bool {
    coordinator_dir().join("enrollment.json").is_file()
}

/// In a sandbox, whether its project is granted the admin's `login`: Codex's
/// or Google's while its link serves that socket.
pub fn sandbox_granted(login: LoginProvider) -> bool {
    let socket = match login {
        LoginProvider::Codex => CODEX_SOCKET,
        LoginProvider::Google => AGY_SOCKET,
        LoginProvider::Claude | LoginProvider::Native => return false,
    };
    granted(&Path::new(LINK).join(socket))
}

/// Whether `socket` is a socket: the link serves it only while granted.
pub fn granted(socket: &Path) -> bool {
    std::fs::metadata(socket).is_ok_and(|meta| meta.file_type().is_socket())
}
