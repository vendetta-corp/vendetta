//! A target's `shared/` folder: one Claude plugin its Claude loads with
//! `CLAUDE_CODE_PLUGIN_DIRS`, the skills picked for it copied beside it, and
//! a bridge entry per picked MCP server.
//!
//! ```text
//! shared/plugin/.claude-plugin/plugin.json
//! shared/plugin/skills/NAME -> ../../store/NAME-HASH
//! shared/plugin/.mcp.json        each server runs `vendetta mcp-bridge SOCKET`
//! shared/store/NAME-HASH/…        read-only copies
//! shared/mcp/HASH.sock            the bridge sockets
//! shared/state.json               what changed: {skills, mcp} digests
//! ```
//!
//! Everything is private: only the account's own processes and the one
//! container it is mounted into read it.
use super::inventory::{Server, Skill, hex};
use anyhow::{Context, Result};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};

pub const DIR: &str = "shared";
pub const PLUGIN_NAME: &str = "shared";

/// Where a target's shared folder is, and how its processes see it.
pub struct Place<'a> {
    pub dir: &'a Path,
    pub inside: &'a Path,
    /// The `vendetta` executable as the target's processes see it.
    pub bridge: &'a Path,
}

impl Place<'_> {
    fn root(&self) -> PathBuf {
        self.dir.join(DIR)
    }
}

/// A server's socket, relative to the target's folder: named by a digest of
/// its name, so the path stays short.
pub fn socket(server: &str) -> String {
    let digest = hex(&Sha256::digest(server.as_bytes()));
    format!("{DIR}/mcp/{}.sock", &digest[..12])
}

/// The digests that tell a target's sessions what changed.
pub fn digests(skills: &[&Skill], servers: &[&Server]) -> (String, String) {
    let mut skill_digest = Sha256::new();
    for skill in skills {
        skill_digest.update(format!("{}={}\n", skill.name, skill.hash));
    }
    let mut server_digest = Sha256::new();
    for server in servers {
        server_digest.update(format!("{}={}\n", server.name, server.hash));
    }
    (
        hex(&skill_digest.finalize())[..16].to_owned(),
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

fn file_mode(executable: bool) -> u32 {
    if executable { 0o700 } else { 0o600 }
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

/// Copies a skill into the store once; a copy of the same content is reused.
fn store(place: &Place, skill: &Skill) -> Result<String> {
    let name = format!("{}-{}", skill.name, skill.hash);
    let store = place.root().join("store");
    let destination = store.join(&name);
    if destination.is_dir() {
        return Ok(name);
    }
    let temporary = store.join(format!(".tmp-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&temporary);
    folder(&temporary)?;
    for relative in &skill.folders {
        folder(&temporary.join(relative))?;
    }
    for file in &skill.files {
        let content = std::fs::read(&file.source)
            .with_context(|| format!("Read {}", file.source.display()))?;
        // The content must be what was scanned.
        let target = temporary.join(&file.relative);
        if let Some(parent) = target.parent() {
            folder(parent)?;
        }
        write(&target, &content, file_mode(file.executable))?;
    }
    match std::fs::rename(&temporary, &destination) {
        Ok(()) => Ok(name),
        Err(_) if destination.is_dir() => {
            let _ = std::fs::remove_dir_all(&temporary);
            Ok(name)
        }
        Err(error) => Err(error).with_context(|| format!("Keep {}", destination.display())),
    }
}

/// Points `plugin/skills/NAME` at its copy, replacing the link in one step.
fn link(place: &Place, skill: &str, stored: &str) -> Result<()> {
    let skills = place.root().join("plugin/skills");
    let path = skills.join(skill);
    let target = Path::new("../../store").join(stored);
    if std::fs::read_link(&path).is_ok_and(|current| current == target) {
        return Ok(());
    }
    let temporary = skills.join(format!(".{skill}.link"));
    let _ = std::fs::remove_file(&temporary);
    std::os::unix::fs::symlink(&target, &temporary)?;
    std::fs::rename(&temporary, &path)?;
    Ok(())
}

/// Brings the target's folder to these skills and servers. Returns the
/// `state.json` digests.
pub fn sync(place: &Place, skills: &[&Skill], servers: &[&Server]) -> Result<(String, String)> {
    let root = place.root();
    for sub in ["plugin/.claude-plugin", "plugin/skills", "store", "mcp"] {
        folder(&root.join(sub))?;
    }
    let mode = file_mode(false);
    let manifest = json!({
        "name": PLUGIN_NAME,
        "version": "1.0.0",
        "description": "Skills and MCP servers the admin shares with you, through Vendetta",
    });
    let manifest_path = root.join("plugin/.claude-plugin/plugin.json");
    if std::fs::read(&manifest_path).ok().as_deref() != Some(manifest.to_string().as_bytes()) {
        write(&manifest_path, manifest.to_string().as_bytes(), mode)?;
    }
    let mut kept = Vec::new();
    for skill in skills {
        let stored = store(place, skill)?;
        link(place, &skill.name, &stored)?;
        kept.push(stored);
    }
    // Links of skills no longer picked go, then their copies.
    if let Ok(entries) = std::fs::read_dir(root.join("plugin/skills")) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !skills.iter().any(|skill| skill.name == name) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    if let Ok(entries) = std::fs::read_dir(root.join("store")) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let young_temporary = name.starts_with(".tmp-")
                && entry
                    .metadata()
                    .and_then(|meta| meta.modified())
                    .is_ok_and(|time| time.elapsed().unwrap_or_default().as_secs() < 60);
            if !kept.contains(&name) && !young_temporary {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
    let mut entries = Map::new();
    for server in servers {
        entries.insert(
            server.name.clone(),
            json!({
                "type": "stdio",
                "command": place.bridge,
                "args": ["mcp-bridge", place.inside.join(socket(&server.name))],
            }),
        );
    }
    let mcp = json!({ "mcpServers": Value::Object(entries) }).to_string();
    let mcp_path = root.join("plugin/.mcp.json");
    if std::fs::read(&mcp_path).ok().as_deref() != Some(mcp.as_bytes()) {
        write(&mcp_path, mcp.as_bytes(), mode)?;
    }
    let (skill_digest, server_digest) = digests(skills, servers);
    let state = json!({"skills": skill_digest, "mcp": server_digest}).to_string();
    let state_path = root.join("state.json");
    if std::fs::read(&state_path).ok().as_deref() != Some(state.as_bytes()) {
        write(&state_path, state.as_bytes(), mode)?;
    }
    Ok((skill_digest, server_digest))
}

/// The servers a target's folder offers now, as last delivered: `None`
/// before a first delivery.
pub fn delivered_servers(dir: &Path) -> Option<std::collections::BTreeSet<String>> {
    let path = dir.join(DIR).join("plugin/.mcp.json");
    let mcp: Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    Some(mcp["mcpServers"].as_object()?.keys().cloned().collect())
}

#[cfg(test)]
mod tests {
    use super::super::inventory::{File, Server, State, Transport};
    use super::*;

    fn skill(dir: &Path, name: &str, text: &str) -> Skill {
        std::fs::create_dir_all(dir.join(name).join("bin")).unwrap();
        std::fs::write(dir.join(name).join("SKILL.md"), text).unwrap();
        std::fs::write(dir.join(name).join("bin/run"), "#!/bin/sh\n").unwrap();
        Skill {
            name: name.into(),
            description: String::new(),
            source: "skills".into(),
            state: State::Ok,
            reason: None,
            hash: hex(&Sha256::digest(text.as_bytes()))[..16].to_owned(),
            files: vec![
                File {
                    relative: "SKILL.md".into(),
                    executable: false,
                    source: dir.join(name).join("SKILL.md"),
                },
                File {
                    relative: "bin/run".into(),
                    executable: true,
                    source: dir.join(name).join("bin/run"),
                },
            ],
            folders: vec!["bin".into()],
        }
    }

    fn server(name: &str) -> Server {
        Server {
            name: name.into(),
            transport: Transport::Stdio,
            source: "user".into(),
            state: State::Ok,
            reason: None,
            definition: json!({"command": "/bin/secret-server", "env": {"T": "S3CRET"}}),
            root: None,
            hash: "abc".into(),
        }
    }

    #[test]
    fn a_target_gets_its_skills_and_bridges_and_loses_what_is_unpicked() {
        let source = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        let place = Place {
            dir: target.path(),
            inside: Path::new("/run/vendetta-claude"),
            bridge: Path::new("/usr/local/bin/vendetta"),
        };
        let one = skill(source.path(), "one", "---\ndescription: one\n---\n");
        let two = skill(source.path(), "two", "---\ndescription: two\n---\n");
        let gate = server("gate");
        let first = sync(&place, &[&one, &two], &[&gate]).unwrap();
        let root = target.path().join(DIR);
        assert_eq!(
            std::fs::read_to_string(root.join("plugin/skills/one/SKILL.md")).unwrap(),
            "---\ndescription: one\n---\n"
        );
        let run = std::fs::metadata(root.join("plugin/skills/one/bin/run")).unwrap();
        assert_eq!(run.permissions().mode() & 0o777, 0o700);
        let mcp = std::fs::read_to_string(root.join("plugin/.mcp.json")).unwrap();
        assert!(mcp.contains("mcp-bridge") && mcp.contains("/run/vendetta-claude/shared/mcp/"));
        assert!(
            !mcp.contains("S3CRET") && !mcp.contains("secret-server"),
            "{mcp}"
        );
        // A changed skill swaps its link; an unpicked one goes, copy and all.
        let changed = skill(source.path(), "one", "---\ndescription: changed\n---\n");
        let second = sync(&place, &[&changed], &[]).unwrap();
        assert_ne!(first, second);
        assert!(
            std::fs::read_to_string(root.join("plugin/skills/one/SKILL.md"))
                .unwrap()
                .contains("changed")
        );
        assert!(!root.join("plugin/skills/two").exists());
        let stores: Vec<_> = std::fs::read_dir(root.join("store")).unwrap().collect();
        assert_eq!(stores.len(), 1);
        assert_eq!(
            std::fs::read_to_string(root.join("plugin/.mcp.json")).unwrap(),
            r#"{"mcpServers":{}}"#
        );
        let state: Value =
            serde_json::from_slice(&std::fs::read(root.join("state.json")).unwrap()).unwrap();
        assert_eq!(state["skills"], second.0);
    }
}
