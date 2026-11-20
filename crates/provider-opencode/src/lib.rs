//! OpenCode as a Vendetta provider: launched and resumed by session ID; its
//! transcripts are not read.

use anyhow::Result;
use vendetta_protocol::{Capability, Declaration, Detect, HarnessIcon, Logo, Provider, ProviderId};
use vendetta_provider::{ProviderPlugin, ResumeTarget, Unattended};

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
        }
    }
    fn name(&self) -> &'static str {
        "OpenCode"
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resumes_by_session_and_identifies_by_name() {
        let target = ResumeTarget {
            session_id: "ses_1",
            session_file: "",
            cwd: "/",
        };
        assert_eq!(
            OpenCode.resume_arguments(&target).unwrap(),
            ["--session", "ses_1"]
        );
        assert!(OpenCode.identifies("opencode", b"opencode\0"));
        assert!(!OpenCode.identifies("node", b"node\0opencode\0"));
    }
}
