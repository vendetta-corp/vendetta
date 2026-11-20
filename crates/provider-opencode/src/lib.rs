//! OpenCode as a Vendetta provider: launched and resumed by session ID; its
//! transcripts are not read.

use anyhow::{Context, Result};
use std::path::PathBuf;
use vendetta_protocol::{Capability, Declaration, Detect, HarnessIcon, Logo, Provider, ProviderId};
use vendetta_provider::{Extension, ExtensionFile, ProviderPlugin, ResumeTarget, Unattended};

pub struct OpenCode;

impl ProviderPlugin for OpenCode {
    fn id(&self) -> Provider {
        Provider::OpenCode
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
            ],
            detect: Detect {
                names: vendetta_provider::owned(&["opencode"]),
                ..Detect::default()
            },
            efforts: Vec::new(),
            profile_tools: Vec::new(),
            refusals: Default::default(),
            status_source: "plugin".into(),
            open_transcript_prefix: None,
            pane_title: Default::default(),
        }
    }
    fn status_source(&self) -> &'static str {
        "plugin"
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
        let dir = if let Some(path) = std::env::var_os("OPENCODE_CONFIG_DIR") {
            PathBuf::from(path)
        } else if let Some(path) = std::env::var_os("XDG_CONFIG_HOME") {
            PathBuf::from(path).join("opencode")
        } else {
            PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?)
                .join(".config/opencode")
        }
        .join("plugins");
        Ok(Some(Extension {
            files: vec![
                ExtensionFile {
                    path: dir.join(".vendetta/interactive.ts"),
                    contents: include_str!("../../../integrations/.vendetta/interactive.ts"),
                    mode: 0o644,
                },
                ExtensionFile {
                    path: dir.join("vendetta.ts"),
                    contents: include_str!("../../../integrations/opencode.ts"),
                    mode: 0o644,
                },
            ],
            next: "Restart OpenCode to load the integration.",
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_conforms() {
        use vendetta_provider::conformance::{Fixtures, run};
        run(
            &OpenCode,
            &Fixtures {
                agents: &[("opencode", b"opencode\0")],
                not_agents: &[
                    ("node", b"node\0opencode\0"),
                    ("bash", b"bash\0-c\0opencode\0"),
                ],
                pane_titles: &[(
                    "  OpenCode session  ",
                    Some("Named"),
                    "app",
                    "/w/app",
                    "OpenCode session",
                )],
                ..Default::default()
            },
        );
    }

    #[test]
    fn resumes_by_session() {
        let target = ResumeTarget {
            session_id: "ses_1",
            session_file: "",
            cwd: "/",
        };
        assert_eq!(
            OpenCode.resume_arguments(&target).unwrap(),
            ["--session", "ses_1"]
        );
    }
}
