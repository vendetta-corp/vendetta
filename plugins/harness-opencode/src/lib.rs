//! OpenCode as a Vendetta harness: launched and resumed by session ID, its
//! questions and images answered through the plugin `install` puts in its
//! config folder; its transcripts are not read.

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use vendetta_harness::{Extension, ExtensionFile, Plugin, ResumeTarget, Unattended};
use vendetta_protocol::{Capability, Declaration, Detect, HarnessIcon, Logo, ProviderId};

pub struct OpenCode;

mod blocker;

impl Plugin for OpenCode {
    fn id(&self) -> &'static str {
        "opencode"
    }
    fn blocker(&self, screen: &str) -> Option<vendetta_harness::native::Blocker> {
        blocker::blocker(screen)
    }
    fn declaration(&self) -> Declaration {
        Declaration {
            id: ProviderId::new("opencode").expect("valid id"),
            name: "OpenCode".into(),
            icon: HarnessIcon {
                glyph: "\u{f121}".into(), // nf-fa-code
                fallback: "OpenCode".into(),
                color: "#cdd6f4".into(),
                large_glyph: false,
                logo: Some(Logo {
                    svg: include_str!("../logo/light.svg").into(),
                    svg_dark: Some(include_str!("../logo/dark.svg").into()),
                }),
            },
            capabilities: vec![
                Capability::Launch,
                Capability::NativeImages,
                Capability::NativeInteraction,
                Capability::SystemInstructions,
            ],
            detect: Detect {
                names: vendetta_harness::owned(&["opencode"]),
                ..Detect::default()
            },
            efforts: Vec::new(),
            profile_tools: Vec::new(),
            refusals: Default::default(),
            status_source: "plugin".into(),
            logins: vec![vendetta_protocol::LoginProvider::Native],
            open_transcript_prefix: None,
            pane_title: Default::default(),
        }
    }
    fn unattended(&self) -> Unattended {
        // OPENCODE_PERMISSION is JSON, including the string's quotes.
        Unattended {
            arguments: &[],
            environment: &["OPENCODE_PERMISSION=\"allow\""],
        }
    }
    fn resume_arguments<'a>(&self, target: &ResumeTarget<'a>) -> Result<Vec<&'a str>> {
        Ok(vec!["--session", target.session_id])
    }

    /// The plugin in OpenCode's config folder, beside the interactive helper
    /// it loads.
    fn extension(&self) -> Result<Option<Extension>> {
        Ok(Some(extension_in(&plugins_folder()?)))
    }
}

/// OpenCode's plugins folder: in `OPENCODE_CONFIG_DIR`, else its folder in
/// the config home.
fn plugins_folder() -> Result<PathBuf> {
    Ok(
        if let Some(path) = std::env::var_os("OPENCODE_CONFIG_DIR") {
            PathBuf::from(path)
        } else if let Some(path) = std::env::var_os("XDG_CONFIG_HOME") {
            PathBuf::from(path).join("opencode")
        } else {
            PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?)
                .join(".config/opencode")
        }
        .join("plugins"),
    )
}

/// The plugin and its helper in plugins folder `dir`, the helper first.
fn extension_in(dir: &Path) -> Extension {
    Extension {
        files: vec![
            vendetta_harness::install::interactive_helper(dir),
            ExtensionFile {
                path: dir.join("vendetta.ts"),
                contents: include_str!("../integrations/opencode.ts"),
                mode: 0o644,
            },
        ],
        next: "Restart OpenCode to load the integration.",
    }
}

/// OpenCode's agents: launched and resumed, their questions and images answered.
#[derive(Default, schemars::JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct Settings {}

#[cfg(test)]
mod tests;
