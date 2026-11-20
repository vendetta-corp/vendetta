//! Aider, only observed: how its processes are told apart, and the hooks
//! its opt-in `vendetta-aider` launcher records, which `install` writes.

use anyhow::{Context, Result};
use serde_json::Value;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};
use vendetta_harness::detect::{self, Entry};
use vendetta_protocol::{
    Declaration, Detect, HarnessIcon, Logo, Provider, ProviderId, Runtime, Script, State,
    history::Activity,
};
use vendetta_provider::{Extension, ExtensionFile, HookStatus, ProviderPlugin, install, owned};

/// The launcher Aider runs under to be observed.
const LAUNCHER: &str = "vendetta-aider";

pub struct Aider;

impl ProviderPlugin for Aider {
    fn id(&self) -> Provider {
        Provider::Aider
    }
    fn declaration(&self) -> Declaration {
        let script = |basename: &str| Script {
            runtime: Runtime::Python,
            basename: basename.into(),
            suffix: None,
        };
        Declaration {
            id: ProviderId::new("aider").expect("valid id"),
            name: "Aider".into(),
            icon: HarnessIcon {
                glyph: "\u{f0ad}".into(), // nf-fa-wrench
                fallback: "Aider".into(),
                color: "#a6e3a1".into(),
                large_glyph: false,
                logo: Some(Logo {
                    svg: include_str!("logo.svg").into(),
                    svg_dark: None,
                }),
            },
            capabilities: Vec::new(),
            detect: Detect {
                names: owned(&["aider"]),
                scripts: vec![script("aider"), script(LAUNCHER)],
                python_modules: owned(&["aider"]),
                services: None,
            },
            efforts: Vec::new(),
            profile_tools: Vec::new(),
            refusals: Default::default(),
        }
    }
    /// The launcher, in `~/.local/bin`; it runs the plugin's `hook` from
    /// beside itself or `PATH`.
    fn extension(&self) -> Result<Option<Extension>> {
        Ok(Some(launcher(&home()?)))
    }
    fn install(&self, executable: &Path) -> Result<()> {
        install_in(&home()?, executable)
    }
    fn hook_status(&self, event: &str, value: &Value) -> Option<HookStatus> {
        let (state, detail, activity) = match event {
            "SessionStart" => (State::Unknown, "Starting", Activity::Detected),
            "UserPromptSubmit" | "BeforeModel" | "PermissionResolved" => {
                (State::Running, "Working", Activity::Working)
            }
            "InputReady" if value["completed"].as_bool() == Some(true) => (
                State::Input,
                "Turn complete · ready for you",
                Activity::Completed,
            ),
            "InputReady" if value["completed"].as_bool() == Some(false) => {
                (State::Input, "Ready for a prompt", Activity::Started)
            }
            "PermissionRequest" => (State::Approval, "Permission needed", Activity::Approval),
            "SessionEnd" => (State::Unknown, "Session ended", Activity::Stopped),
            _ => (
                State::Unknown,
                "Unrecognized hook event",
                Activity::Detected,
            ),
        };
        Some(HookStatus::new(state, detail, activity))
    }
    /// Aider has no resumable conversation ID: its hooks name none, and the
    /// agent is its process alone.
    fn hook_session_id(&self, id: &str) -> bool {
        id.is_empty()
    }
    /// Only the opt-in launcher has the version-gated observer contract.
    fn records_hooks(&self, name: &str, command_line: &[u8]) -> bool {
        let Some(Runtime::Python) = Runtime::of(name) else {
            return false;
        };
        matches!(
            detect::entry(Runtime::Python, command_line),
            Some(Entry::Script(script))
                if Path::new(script).file_name().is_some_and(|name| name == LAUNCHER)
        )
    }
}

#[cfg(test)]
mod tests;

fn home() -> Result<PathBuf> {
    Ok(std::env::var_os("HOME").context("HOME is not set")?.into())
}

/// The launcher under `home`.
fn launcher(home: &Path) -> Extension {
    Extension {
        files: vec![ExtensionFile {
            path: home.join(".local/bin").join(LAUNCHER),
            contents: include_str!("../integrations/vendetta-aider"),
        }],
        next: "Run vendetta-aider instead of aider to have Vendetta observe it.",
    }
}

/// Installs the launcher under `home`, executable.
fn install_in(home: &Path, executable: &Path) -> Result<()> {
    let extension = launcher(home);
    let path = extension.files[0].path.clone();
    install::install("Aider", None, Some(extension), executable)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755))
        .with_context(|| format!("Make {} executable", path.display()))
}
