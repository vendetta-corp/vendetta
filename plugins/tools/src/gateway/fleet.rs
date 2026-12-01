//! Gateways chained across the fleet (owner, 2026-12-01): another worker's
//! gateway, or the coordinator's, is an upstream of this one, reached
//! through this worker's coordinator link.
//!
//! The consumer's side connects to its worker's `coordinator/tools.sock`,
//! says `{"to": PROVIDER}`, and speaks MCP to that provider's gateway: its
//! own servers' tools, each named `SERVER/TOOL`, never what it chains from
//! others. `notifications/vendetta/wanted {servers}` says which of them
//! this consumer needs kept listed; `vendetta/skills`, `vendetta/skill`,
//! and `vendetta/skill_file` hand over a skill's files. The provider's side
//! is a socket of the plugin's, `tools/provide.sock`, which only its
//! worker joins a pipe to, after a line `{"from": CONSUMER}` the
//! coordinator wrote.
use super::upstream::{Notify, Upstream};
use crate::share::inventory::{Inventory, State};
use anyhow::{Context, Result, bail, ensure};
use base64::Engine as _;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Read, Write},
    os::unix::{fs::DirBuilderExt, net::UnixStream},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

/// The coordinator's own gateway, as consumers name it.
pub const COORDINATOR: &str = "coordinator";
/// How long a provider has to answer `initialize` through the fleet.
pub const CONNECT: Duration = Duration::from_secs(20);
/// The largest file of a skill handed across the fleet.
pub const MAX_FILE: u64 = 3 * 1024 * 1024;
/// The longest first line on either socket.
const MAX_HEADER: usize = 512;

/// `SERVER@PROVIDER` as `(SERVER, PROVIDER)`; a server of this worker's is none.
pub fn remote(key: &str) -> Option<(&str, &str)> {
    key.rsplit_once('@')
        .filter(|(server, provider)| !server.is_empty() && valid_provider(provider))
}

/// A worker's name as the coordinator knows it, or `coordinator`.
pub fn valid_provider(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

/// Where this worker carries a connection to another gateway: its link.
pub fn fleet_socket(state: &Path) -> PathBuf {
    state.join("coordinator/tools.sock")
}

/// Where this plugin's gateway takes connections from the fleet.
pub fn provide_socket(state: &Path) -> PathBuf {
    state.join("tools/provide.sock")
}

/// Reads one line of at most [`MAX_HEADER`] bytes, a byte at a time, so
/// nothing after it is taken from the stream.
pub fn read_header(stream: &mut UnixStream) -> Result<Value> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        let read = stream.read(&mut byte)?;
        ensure!(read == 1, "The connection ended before its first line");
        if byte[0] == b'\n' {
            break;
        }
        line.push(byte[0]);
        ensure!(line.len() <= MAX_HEADER, "The first line is too long");
    }
    stream.set_read_timeout(None)?;
    Ok(serde_json::from_slice(&line)?)
}

/// A session to `provider`'s gateway through this worker's link.
pub fn connect(state: &Path, provider: &str, notify: Notify) -> Result<Arc<Upstream>> {
    let mut stream = UnixStream::connect(fleet_socket(state))
        .with_context(|| format!("{provider} is offline: this worker is not linked"))?;
    let mut header = json!({"to": provider}).to_string();
    header.push('\n');
    stream.write_all(header.as_bytes())?;
    Upstream::over(stream, &format!("@{provider}"), "", notify, CONNECT)
        .with_context(|| format!("{provider} is offline"))
}

/// The skills this gateway offers the fleet: name, description, hash.
pub fn skills(inventory: &Inventory) -> Value {
    json!({"skills": inventory.skills.values()
        .filter(|skill| skill.state == State::Ok)
        .map(|skill| json!({"name": skill.name, "description": skill.description, "hash": skill.hash}))
        .collect::<Vec<_>>()})
}

/// One skill's folders and files, without their contents.
pub fn skill(inventory: &Inventory, name: &str) -> Result<Value> {
    let skill = inventory
        .skills
        .get(name)
        .filter(|skill| skill.state == State::Ok)
        .with_context(|| format!("No skill {name} is offered"))?;
    let mut files = Vec::new();
    for file in &skill.files {
        let size = std::fs::metadata(&file.source)?.len();
        ensure!(
            size <= MAX_FILE,
            "{name}/{} is too large to share across workers",
            file.relative.display()
        );
        files.push(json!({"path": file.relative, "executable": file.executable}));
    }
    Ok(json!({"name": name, "hash": skill.hash, "folders": skill.folders, "files": files}))
}

/// One file of a skill, as it is now, if the skill still has that hash.
pub fn skill_file(inventory: &Inventory, name: &str, hash: &str, path: &str) -> Result<Value> {
    let skill = inventory
        .skills
        .get(name)
        .filter(|skill| skill.state == State::Ok && skill.hash == hash)
        .with_context(|| format!("{name} changed; ask again"))?;
    let file = skill
        .files
        .iter()
        .find(|file| file.relative == Path::new(path))
        .with_context(|| format!("{name} has no {path}"))?;
    let bytes = std::fs::read(&file.source)?;
    ensure!(bytes.len() as u64 <= MAX_FILE, "{name}/{path} is too large");
    Ok(json!({"data": base64::engine::general_purpose::STANDARD.encode(bytes)}))
}

/// A relative path that stays inside its skill.
fn inside(path: &str) -> bool {
    let path = Path::new(path);
    !path.as_os_str().is_empty()
        && path
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
}

/// Copies `provider`'s skill `name` into `folder` (`fleet/PROVIDER/NAME-HASH`),
/// whole or not at all. Returns its hash.
pub fn fetch_skill(upstream: &Upstream, name: &str, root: &Path) -> Result<(String, PathBuf)> {
    let listing = upstream.request("vendetta/skill", json!({"name": name}), CONNECT)?;
    let hash = listing["hash"]
        .as_str()
        .context("A skill has a hash")?
        .to_owned();
    ensure!(
        hash.bytes().all(|b| b.is_ascii_hexdigit()) && !hash.is_empty() && hash.len() <= 64,
        "A skill's hash is hex"
    );
    let folder = root.join(format!("{name}-{hash}"));
    if folder.is_dir() {
        return Ok((hash, folder));
    }
    let temporary = root.join(format!(".tmp-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&temporary);
    let make = |path: &Path| {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)
    };
    make(&temporary)?;
    for sub in listing["folders"].as_array().into_iter().flatten() {
        let sub = sub.as_str().context("A folder is a path")?;
        ensure!(inside(sub), "{sub} leaves the skill");
        make(&temporary.join(sub))?;
    }
    let files = listing["files"].as_array().cloned().unwrap_or_default();
    ensure!(
        files.len() <= crate::share::inventory::MAX_SKILL_FILES,
        "{name} has too many files"
    );
    for file in files {
        let path = file["path"].as_str().context("A file is a path")?;
        ensure!(inside(path), "{path} leaves the skill");
        let data = upstream.request(
            "vendetta/skill_file",
            json!({"name": name, "hash": hash, "path": path}),
            CONNECT,
        )?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data["data"].as_str().unwrap_or_default())
            .context("A file's contents are base64")?;
        let target = temporary.join(path);
        if let Some(parent) = target.parent() {
            make(parent)?;
        }
        std::fs::write(&target, bytes)?;
        let mode = if file["executable"] == true {
            0o700
        } else {
            0o600
        };
        std::fs::set_permissions(&target, std::os::unix::fs::PermissionsExt::from_mode(mode))?;
    }
    if let Err(error) = std::fs::rename(&temporary, &folder) {
        let _ = std::fs::remove_dir_all(&temporary);
        if !folder.is_dir() {
            bail!("Keep {}: {error}", folder.display());
        }
    }
    Ok((hash, folder))
}

/// Each provider's servers and skills wanted, from every target's picks.
pub fn by_provider(
    servers: &BTreeSet<String>,
    skills: &BTreeSet<String>,
) -> BTreeMap<String, (BTreeSet<String>, BTreeSet<String>)> {
    let mut wanted: BTreeMap<String, (BTreeSet<String>, BTreeSet<String>)> = BTreeMap::new();
    for key in servers {
        if let Some((server, provider)) = remote(key) {
            wanted
                .entry(provider.to_owned())
                .or_default()
                .0
                .insert(server.to_owned());
        }
    }
    for key in skills {
        if let Some((skill, provider)) = remote(key) {
            wanted
                .entry(provider.to_owned())
                .or_default()
                .1
                .insert(skill.to_owned());
        }
    }
    wanted
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_remote_key_names_its_server_and_provider() {
        assert_eq!(remote("web@arch"), Some(("web", "arch")));
        assert_eq!(remote("web"), None);
        assert_eq!(remote("@arch"), None);
        assert_eq!(remote("web@"), None);
        assert_eq!(remote("a@b@coordinator"), Some(("a@b", "coordinator")));
        assert!(!inside("../x") && !inside("/etc") && inside("bin/run"));
    }
}
