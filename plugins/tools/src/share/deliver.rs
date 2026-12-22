//! A target's `shared/` folder, in Claude's plugin layout (which omp also
//! loads): the skills the library gave it as links to read-only copies, and
//! the gateway's entry while any MCP server is reachable.
//!
//! ```text
//! vendetta-tools/shared/.claude-plugin/plugin.json
//! vendetta-tools/shared/skills/NAME -> ../../store/HEX
//! vendetta-tools/shared/.mcp.json   the gateway, `vendetta`: `vendetta mcp-bridge SOCKET`
//! vendetta-tools/shared/state.json  what changed: {skills, mcp} digests, and the revision
//! vendetta-tools/store/HEX/…        read-only copies, hard-linked from the worker's store
//! mcp/H.sock                        the gateway's socket, beside `vendetta-tools`
//! ```
//!
//! `vendetta-tools` is what a container mounts, read-only, at
//! `/run/vendetta-tools`; its gateway socket is served by its link at
//! `/run/vendetta-link/tools`. Everything is private: only the account's own
//! processes and the one container it is mounted into read it.
use anyhow::{Context, Result};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};
use vendetta_library::{
    files::bare,
    store::{Store, remove_tree, sweep},
};

pub const DIR: &str = "shared";
/// The folder a container mounts, holding `shared` and `store`.
pub const TOP: &str = "vendetta-tools";
pub const PLUGIN_NAME: &str = "shared";
/// Where a container sees `TOP`, and where its link serves the gateway sockets.
pub const MOUNT: &str = "/run/vendetta-tools";
pub const LINK: &str = "/run/vendetta-link/tools";

/// Where a target's shared folder is, and how its processes see it.
pub struct Place<'a> {
    pub dir: &'a Path,
    pub inside: &'a Path,
    /// The `vendetta` executable as the target's processes see it.
    pub bridge: &'a Path,
}

impl Place<'_> {
    /// A container: its `dir` is mounted and its sockets are served by its link.
    fn in_container(&self) -> bool {
        self.inside != self.dir
    }

    pub fn top(&self) -> PathBuf {
        self.dir.join(TOP)
    }

    pub fn root(&self) -> PathBuf {
        self.top().join(DIR)
    }

    fn store_dir(&self) -> PathBuf {
        self.top().join("store")
    }

    /// The folder as the target's processes see it.
    pub fn inside_root(&self) -> PathBuf {
        if self.in_container() {
            Path::new(MOUNT).join(DIR)
        } else {
            self.root()
        }
    }

    /// A server's socket as the target's processes see it.
    fn inside_socket(&self, server: &str) -> PathBuf {
        let file = socket(server);
        let file = Path::new(&file).file_name().unwrap_or_default().to_owned();
        if self.in_container() {
            Path::new(LINK).join(file)
        } else {
            self.dir.join("mcp").join(file)
        }
    }
}

pub fn hex(bytes: &[u8]) -> String {
    vendetta_library::files::hex(bytes)
}

/// A server's socket, relative to the target's folder: named by a digest of
/// its name, so the path stays short.
pub fn socket(server: &str) -> String {
    let digest = hex(&Sha256::digest(server.as_bytes()));
    format!("mcp/{}.sock", &digest[..12])
}

/// A skill the target gets: its name and the hash of its copy.
pub type Skill<'a> = (&'a str, &'a str);

/// The digests that tell a target's sessions what changed.
pub fn digests(skills: &[Skill], servers: &[&str]) -> (String, String) {
    let mut sorted: Vec<&Skill> = skills.iter().collect();
    sorted.sort();
    let mut skill_digest = Sha256::new();
    for (name, hash) in sorted {
        skill_digest.update(format!("{name}={hash}\n"));
    }
    let mut server_digest = Sha256::new();
    for server in servers {
        server_digest.update(format!("{server}\n"));
    }
    (
        format!("sha256:{}", hex(&skill_digest.finalize())),
        hex(&server_digest.finalize())[..16].to_owned(),
    )
}

fn folder(path: &Path) -> Result<()> {
    if path.is_dir() {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        folder(parent)?;
    }
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(path)
        .or_else(|error| if path.is_dir() { Ok(()) } else { Err(error) })
        .with_context(|| format!("Make {}", path.display()))
}

/// Writes `path` whole, through a temporary file beside it.
fn write(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    let temporary = path.with_file_name(format!(
        ".{}.tmp",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("file")
    ));
    let _ = std::fs::remove_file(&temporary);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&temporary)
        .with_context(|| format!("Write {}", temporary.display()))?;
    file.write_all(bytes)?;
    drop(file);
    std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(mode))?;
    std::fs::rename(&temporary, path)?;
    Ok(())
}

/// Points `skills/NAME` at its copy, replacing the link in one step.
fn link(place: &Place, skill: &str, copy: &str) -> Result<()> {
    let skills = place.root().join("skills");
    let path = skills.join(skill);
    let target = Path::new("../../store").join(copy);
    if std::fs::read_link(&path).is_ok_and(|current| current == target) {
        return Ok(());
    }
    let temporary = skills.join(format!(".{skill}.link"));
    let _ = std::fs::remove_file(&temporary);
    std::os::unix::fs::symlink(&target, &temporary)?;
    std::fs::rename(&temporary, &path)?;
    Ok(())
}

/// What a sync delivered: the `state.json` digests, the folder's revision,
/// and the skills the store did not hold yet (they keep the copy they had).
#[derive(Debug, PartialEq)]
pub struct Synced {
    pub skills: String,
    pub servers: String,
    pub revision: u64,
    pub missing: Vec<String>,
}

/// Brings the target's folder to these skills (each in `store`) and servers.
pub fn sync(
    place: &Place,
    store: &Store,
    skills: &[Skill],
    servers: &[&str],
    revision: u64,
) -> Result<Synced> {
    let root = place.root();
    let copies = place.store_dir();
    for path in [
        root.join(".claude-plugin"),
        root.join("skills"),
        copies.clone(),
        place.dir.join("mcp"),
    ] {
        folder(&path)?;
    }
    let manifest = json!({
        "name": PLUGIN_NAME,
        "version": "1.0.0",
        "description": "Skills and tools the owner keeps in Vendetta's library",
    });
    let manifest_path = root.join(".claude-plugin/plugin.json");
    if std::fs::read(&manifest_path).ok().as_deref() != Some(manifest.to_string().as_bytes()) {
        write(&manifest_path, manifest.to_string().as_bytes(), 0o600)?;
    }
    let mut kept = Vec::new();
    let mut linked = Vec::new();
    let mut missing = Vec::new();
    for (name, hash) in skills {
        let copy = bare(hash)?.to_owned();
        let at = copies.join(&copy);
        if !at.is_dir() {
            if !store.has(hash) {
                missing.push((*name).to_owned());
                // Not fetched yet: what the link had stays.
                if let Ok(current) = std::fs::read_link(root.join("skills").join(name))
                    && let Some(old) = current.file_name()
                {
                    kept.push(old.to_string_lossy().into_owned());
                    linked.push((*name).to_owned());
                }
                continue;
            }
            store.link_into(hash, &at)?;
        }
        link(place, name, &copy)?;
        kept.push(copy);
        linked.push((*name).to_owned());
    }
    // Links of skills no longer given go, then their copies.
    if let Ok(entries) = std::fs::read_dir(root.join("skills")) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !linked.contains(&name) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    if let Ok(entries) = std::fs::read_dir(&copies) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with(".tmp-") && !kept.contains(&name) {
                let _ = remove_tree(&entry.path());
            }
        }
    }
    sweep(&copies, |_| true);
    let mut entries = Map::new();
    for server in servers {
        entries.insert(
            (*server).to_owned(),
            json!({
                "type": "stdio",
                "command": place.bridge,
                "args": ["mcp-bridge", place.inside_socket(server)],
            }),
        );
    }
    let mcp = json!({ "mcpServers": Value::Object(entries) }).to_string();
    let mcp_path = root.join(".mcp.json");
    if std::fs::read(&mcp_path).ok().as_deref() != Some(mcp.as_bytes()) {
        write(&mcp_path, mcp.as_bytes(), 0o600)?;
    }
    let (skill_digest, server_digest) = digests(skills, servers);
    let folder_revision = changes(&skill_digest, &server_digest, revision);
    let state =
        json!({"skills": skill_digest, "mcp": server_digest, "gateway": !servers.is_empty(),
        "revision": folder_revision})
        .to_string();
    let state_path = root.join("state.json");
    if std::fs::read(&state_path).ok().as_deref() != Some(state.as_bytes()) {
        write(&state_path, state.as_bytes(), 0o600)?;
    }
    Ok(Synced {
        skills: skill_digest,
        servers: server_digest,
        revision: folder_revision,
        missing,
    })
}

/// The folder's revision: it differs whenever what the folder holds does,
/// the library's revision or the target's picks.
fn changes(skills: &str, servers: &str, library: u64) -> u64 {
    let hash = Sha256::digest(format!("{skills}\n{servers}\n{library}"));
    u64::from_be_bytes(hash[..8].try_into().expect("eight bytes")) >> 1
}

/// Whether what was delivered to a target is still there: a folder removed
/// took its `state.json`, written last, with it.
pub fn there(dir: &Path) -> bool {
    dir.join(TOP).join(DIR).join("state.json").exists()
}

/// The servers a target's folder offers now, as last delivered: `None`
/// before a first delivery.
pub fn delivered_servers(dir: &Path) -> Option<std::collections::BTreeSet<String>> {
    let path = dir.join(TOP).join(DIR).join(".mcp.json");
    let mcp: Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    Some(mcp["mcpServers"].as_object()?.keys().cloned().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_library::File;

    fn skill(store: &Store, text: &str) -> String {
        store
            .put(
                &[
                    File {
                        path: "SKILL.md".into(),
                        mode: 0o644,
                        bytes: text.as_bytes().to_vec(),
                    },
                    File {
                        path: "bin/run".into(),
                        mode: 0o755,
                        bytes: b"#!/bin/sh\n".to_vec(),
                    },
                ],
                None,
            )
            .unwrap()
    }

    #[test]
    fn a_target_gets_its_skills_in_claudes_layout_and_loses_what_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().join("store"));
        let target = dir.path().join("target");
        let place = Place {
            dir: &target,
            inside: Path::new("/run/vendetta-claude"),
            bridge: Path::new("/usr/local/bin/vendetta"),
        };
        let one = skill(&store, "one");
        let two = skill(&store, "two");
        let first = sync(
            &place,
            &store,
            &[("one", &one), ("two", &two)],
            &["vendetta"],
            1,
        )
        .unwrap();
        let root = target.join(TOP).join(DIR);
        assert_eq!(
            std::fs::read_to_string(root.join("skills/one/SKILL.md")).unwrap(),
            "one"
        );
        let run = std::fs::metadata(root.join("skills/one/bin/run")).unwrap();
        assert_eq!(run.permissions().mode() & 0o777, 0o555);
        assert!(root.join(".claude-plugin/plugin.json").is_file());
        let mcp: Value =
            serde_json::from_slice(&std::fs::read(root.join(".mcp.json")).unwrap()).unwrap();
        let entry = &mcp["mcpServers"]["vendetta"];
        assert_eq!(entry["type"], "stdio");
        assert_eq!(entry["command"], "/usr/local/bin/vendetta");
        assert!(
            entry["args"][1]
                .as_str()
                .unwrap()
                .starts_with("/run/vendetta-link/tools/")
        );
        // A changed skill swaps its link; a dropped one goes, copy and all.
        let changed = skill(&store, "changed");
        let second = sync(&place, &store, &[("one", &changed)], &[], 2).unwrap();
        assert_ne!(first, second);
        assert_eq!(
            std::fs::read_to_string(root.join("skills/one/SKILL.md")).unwrap(),
            "changed"
        );
        assert!(!root.join("skills/two").exists());
        assert_eq!(
            std::fs::read_dir(target.join(TOP).join("store"))
                .unwrap()
                .count(),
            1
        );
        assert_eq!(
            std::fs::read_to_string(root.join(".mcp.json")).unwrap(),
            r#"{"mcpServers":{}}"#
        );
        // A skill not fetched yet keeps its old copy.
        let missing = "sha256:".to_owned() + &"9".repeat(64);
        let third = sync(&place, &store, &[("one", &missing)], &[], 3).unwrap();
        assert_eq!(third.missing, ["one"]);
        assert_eq!(
            std::fs::read_to_string(root.join("skills/one/SKILL.md")).unwrap(),
            "changed"
        );
        // A pick change with the same library revision still moves the folder's revision
        // and matches `state.json`.
        let unpicked = sync(&place, &store, &[], &[], 3).unwrap();
        assert_ne!(unpicked.revision, third.revision);
        let state: Value =
            serde_json::from_slice(&std::fs::read(root.join("state.json")).unwrap()).unwrap();
        assert_eq!(state["revision"].as_u64(), Some(unpicked.revision));
        remove_tree(&target).unwrap();
    }
}
