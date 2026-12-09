//! `install` writes Vendetta's agy plugin, `~/.gemini/config/plugins/vendetta`:
//! its manifest and its `hooks.json`, each event running this program's
//! `hook`, and links to the skills and MCP tools the owner shares with this
//! worker's own agents (the tools plugin's `tools/host/shared/plugin`, which
//! Claude takes as its plugin folder). agy loads every plugin there; nothing
//! else of agy's is changed.
//! Launches trust their workspace in agy's settings first, as its trust
//! dialog would.

use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

/// The events the plugin hooks.
pub const EVENTS: &[&str] = &[
    "SessionStart",
    "PreInvocation",
    "PreToolUse",
    "PostToolUse",
    "PostInvocation",
    "Stop",
];
/// Per-event seconds; the slowest event asks the worker twice, 3 s each.
const TIMEOUT: u64 = 10;

fn plugin_dir() -> Result<PathBuf> {
    Ok(crate::index::gemini_home(None)
        .context("No home folder")?
        .join("config/plugins/vendetta"))
}

/// The plugin's `hooks.json`, every event running `executable hook`; what it
/// prints is agy's answer, and a missing or failing program answers nothing.
pub fn hooks(executable: &Path) -> Value {
    let command = format!(
        "{} hook 2>/dev/null || true",
        quote(&executable.to_string_lossy())
    );
    let handler = json!({"type": "command", "command": command, "timeout": TIMEOUT});
    let mut events = serde_json::Map::new();
    for event in EVENTS {
        let entry = if event.ends_with("ToolUse") {
            json!([{"matcher": "*", "hooks": [handler.clone()]}])
        } else {
            json!([handler.clone()])
        };
        events.insert((*event).into(), entry);
    }
    json!({ "vendetta": Value::Object(events) })
}

fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

pub fn install(executable: &Path) -> Result<()> {
    let dir = plugin_dir()?;
    let manifest = json!({
        "name": "vendetta",
        "description": "Vendetta: this agent's status, the owner's note and workflows, and link checks.",
    });
    let files = [
        (dir.join("plugin.json"), format!("{manifest:#}\n")),
        (dir.join("hooks.json"), format!("{:#}\n", hooks(executable))),
    ];
    let mut changed = false;
    for (path, contents) in &files {
        changed |= vendetta_harness::install::install_extension_file(path, contents, Some(0o644))?;
    }
    for (name, target) in shared(&vendetta_protocol::state_directory()) {
        changed |= link(&dir.join(name), &target)?;
    }
    if changed {
        println!(
            "Installed {}. New agy sessions load it; restart running ones to report their status.",
            dir.display()
        );
    } else {
        println!("Vendetta's Antigravity integration is already installed.");
    }
    Ok(())
}

pub fn uninstall() -> Result<()> {
    let dir = plugin_dir()?;
    if !dir.exists() {
        println!("Vendetta's Antigravity integration is not installed.");
        return Ok(());
    }
    for (name, _) in shared(&vendetta_protocol::state_directory()) {
        let path = dir.join(name);
        if path.is_symlink() {
            std::fs::remove_file(&path).with_context(|| format!("Remove {}", path.display()))?;
        }
    }
    for name in ["hooks.json", "plugin.json"] {
        let path = dir.join(name);
        if path.exists() {
            std::fs::remove_file(&path).with_context(|| format!("Remove {}", path.display()))?;
        }
    }
    // Only its own files: a folder holding anything else stays.
    let _ = std::fs::remove_dir(&dir);
    println!("Removed {}.", dir.display());
    Ok(())
}

/// The plugin's links into the tools plugin's shared folder for this worker's
/// own agents: its skills, and its MCP entry, whose `mcpServers` agy reads as
/// Claude does. agy skips a link to nothing, until the tools plugin writes it.
fn shared(state: &Path) -> [(&'static str, PathBuf); 2] {
    let plugin = state.join("tools/host/shared/plugin");
    [
        ("skills", plugin.join("skills")),
        ("mcp_config.json", plugin.join(".mcp.json")),
    ]
}

/// Points `path` at `target`; a file or folder there that is not a link is
/// the owner's and stays. Whether it changed anything.
fn link(path: &Path, target: &Path) -> Result<bool> {
    match std::fs::read_link(path) {
        Ok(current) if current == target => return Ok(false),
        Ok(_) => std::fs::remove_file(path)?,
        Err(_) if path.symlink_metadata().is_ok() => return Ok(false),
        Err(_) => {}
    }
    std::os::unix::fs::symlink(target, path).with_context(|| format!("Link {}", path.display()))?;
    Ok(true)
}

/// Trusts the launch's folder and its git root in agy's settings
/// (`trustedWorkspaces`), keeping every other setting; already trusted,
/// nothing is written.
pub fn trust(cwd: &Path) -> Result<()> {
    let settings = crate::index::data_dir(None)
        .context("No home folder")?
        .join("settings.json");
    let mut wanted = vec![cwd.to_path_buf()];
    if let Some(root) = git_root(cwd).filter(|root| root != cwd) {
        wanted.push(root);
    }
    trust_in(&settings, &wanted)
}

pub fn trust_in(settings: &Path, folders: &[PathBuf]) -> Result<()> {
    let mut value: Value = match std::fs::read(settings) {
        Ok(raw) => serde_json::from_slice(&raw).with_context(|| {
            format!("{} is not JSON; agy will ask to trust", settings.display())
        })?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => json!({}),
        Err(error) => return Err(error.into()),
    };
    let object = value
        .as_object_mut()
        .context("agy's settings are not an object")?;
    let trusted = object
        .entry("trustedWorkspaces")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .context("trustedWorkspaces is not a list")?;
    let mut changed = false;
    for folder in folders {
        let folder = folder.to_string_lossy();
        if !trusted.iter().any(|known| known.as_str() == Some(&folder)) {
            trusted.push(json!(folder));
            changed = true;
        }
    }
    if !changed {
        return Ok(());
    }
    let dir = settings.parent().context("Settings have no folder")?;
    std::fs::create_dir_all(dir)?;
    let temporary = dir.join(format!(".settings.json.vendetta-{}", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&temporary)?;
    file.write_all(format!("{value:#}\n").as_bytes())?;
    file.sync_all()?;
    std::fs::rename(&temporary, settings)?;
    Ok(())
}

fn git_root(cwd: &Path) -> Option<PathBuf> {
    std::process::Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|root| PathBuf::from(root.trim_end_matches('\n')))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_event_runs_the_hook_and_tool_events_match_every_tool() {
        let hooks = hooks(Path::new("/opt/it's/vendetta-harness-agy"));
        let events = hooks["vendetta"].as_object().unwrap();
        assert_eq!(events.len(), EVENTS.len());
        let command = events["Stop"][0]["command"].as_str().unwrap();
        assert_eq!(
            command,
            "'/opt/it'\\''s/vendetta-harness-agy' hook 2>/dev/null || true"
        );
        assert_eq!(events["PreToolUse"][0]["matcher"], "*");
        assert_eq!(events["PreToolUse"][0]["hooks"][0]["command"], command);
    }

    #[test]
    fn shared_tools_are_linked_and_the_owners_files_stay() {
        let dir = tempfile::tempdir().unwrap();
        let [(name, target), (mcp, mcp_target)] = shared(Path::new("/state"));
        assert_eq!(
            (name, target.to_str().unwrap()),
            ("skills", "/state/tools/host/shared/plugin/skills")
        );
        assert_eq!(
            mcp_target,
            Path::new("/state/tools/host/shared/plugin/.mcp.json")
        );
        let path = dir.path().join(mcp);
        assert!(link(&path, &mcp_target).unwrap());
        assert!(!link(&path, &mcp_target).unwrap());
        assert!(link(&path, Path::new("/elsewhere")).unwrap());
        assert_eq!(std::fs::read_link(&path).unwrap(), Path::new("/elsewhere"));
        let owners = dir.path().join(name);
        std::fs::create_dir(&owners).unwrap();
        assert!(!link(&owners, &target).unwrap());
        assert!(owners.is_dir() && !owners.is_symlink());
    }

    #[test]
    fn trusting_keeps_every_other_setting_and_writes_once() {
        let dir = tempfile::tempdir().unwrap();
        let settings = dir.path().join("settings.json");
        std::fs::write(&settings, r#"{"model": "x", "trustedWorkspaces": ["/a"]}"#).unwrap();
        trust_in(&settings, &[PathBuf::from("/a"), PathBuf::from("/b")]).unwrap();
        let value: Value = serde_json::from_slice(&std::fs::read(&settings).unwrap()).unwrap();
        assert_eq!(value["model"], "x");
        assert_eq!(value["trustedWorkspaces"], json!(["/a", "/b"]));
        let written = std::fs::metadata(&settings).unwrap().modified().unwrap();
        trust_in(&settings, &[PathBuf::from("/b")]).unwrap();
        assert_eq!(
            std::fs::metadata(&settings).unwrap().modified().unwrap(),
            written
        );
        let fresh = dir.path().join("new/settings.json");
        trust_in(&fresh, &[PathBuf::from("/c")]).unwrap();
        assert!(std::fs::read_to_string(&fresh).unwrap().contains("/c"));
        std::fs::write(&settings, "not json").unwrap();
        assert!(trust_in(&settings, &[PathBuf::from("/d")]).is_err());
    }
}
