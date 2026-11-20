//! The provider registry: each `Provider`'s implementation of the
//! `vendetta-provider` contract. Adding a provider is its crate and one line
//! in `plugin`. Gemini and Aider, only observed, are defined here.

use super::detect;
use vendetta_protocol::{Declaration, Detect, HarnessIcon, Logo, Provider, ProviderId, Script};
use vendetta_provider::{ProviderPlugin, owned};

/// The implementation of `provider`.
pub(crate) fn plugin(provider: Provider) -> &'static dyn ProviderPlugin {
    match provider {
        Provider::Codex => &vendetta_provider_codex::Codex,
        Provider::Omp => &vendetta_provider_omp::Omp,
        Provider::Claude => &vendetta_provider_claude::Claude,
        Provider::OpenCode => &vendetta_provider_opencode::OpenCode,
        Provider::Gemini => &Gemini,
        Provider::Aider => &Aider,
    }
}

fn identifies(provider: Provider, name: &str, command_line: &[u8]) -> bool {
    detect::process_provider(name, command_line) == Some(provider)
}

struct Gemini;

impl ProviderPlugin for Gemini {
    fn id(&self) -> Provider {
        Provider::Gemini
    }
    fn declaration(&self) -> Declaration {
        Declaration {
            id: ProviderId::new("gemini").expect("valid id"),
            name: "Gemini".into(),
            icon: HarnessIcon {
                glyph: "\u{f005}".into(), // nf-fa-star
                fallback: "Gemini".into(),
                color: "#89b4fa".into(),
                large_glyph: false,
                logo: Some(Logo {
                    svg: include_str!("logo/gemini.svg").into(),
                    svg_dark: None,
                }),
            },
            capabilities: Vec::new(),
            detect: Detect {
                names: owned(&["gemini"]),
                scripts: vec![
                    Script {
                        basename: "gemini".into(),
                        suffix: None,
                    },
                    Script {
                        basename: "index.js".into(),
                        suffix: Some("/@google/gemini-cli/dist/index.js".into()),
                    },
                ],
                ..Detect::default()
            },
            efforts: Vec::new(),
            profile_tools: Vec::new(),
            refusals: Default::default(),
        }
    }
    fn identifies(&self, name: &str, command_line: &[u8]) -> bool {
        identifies(self.id(), name, command_line)
    }
}

struct Aider;

impl ProviderPlugin for Aider {
    fn id(&self) -> Provider {
        Provider::Aider
    }
    fn declaration(&self) -> Declaration {
        let script = |basename: &str| Script {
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
                    svg: include_str!("logo/aider.svg").into(),
                    svg_dark: None,
                }),
            },
            capabilities: Vec::new(),
            detect: Detect {
                names: owned(&["aider"]),
                scripts: vec![script("aider"), script("vendetta-aider")],
                python_modules: owned(&["aider"]),
                services: None,
            },
            efforts: Vec::new(),
            profile_tools: Vec::new(),
            refusals: Default::default(),
        }
    }
    fn identifies(&self, name: &str, command_line: &[u8]) -> bool {
        identifies(self.id(), name, command_line)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::providers::{resume_arguments, sessions::tests::exited_entry};
    use vendetta_provider::ResumeTarget;

    #[test]
    fn each_provider_registers_under_its_own_id() {
        for provider in Provider::ALL {
            assert_eq!(plugin(provider).id(), provider);
        }
    }

    #[test]
    fn declarations_say_what_the_providers_do() {
        for provider in Provider::ALL {
            let plugin = plugin(provider);
            let declaration = plugin.declaration();
            assert_eq!(declaration.id, provider.as_str());
            assert_eq!(
                vendetta_provider::Capabilities::declared(&declaration.capabilities),
                plugin.capabilities(),
                "{provider}"
            );
            assert_eq!(declaration.efforts, owned(plugin.efforts()), "{provider}");
            assert_eq!(
                declaration.refusals.reset.is_some(),
                provider == Provider::Claude
            );
            assert!(
                declaration
                    .detect
                    .names
                    .iter()
                    .all(|name| detect::process_provider(name, b"x\0") == Some(provider)),
                "{provider}"
            );
            for script in &declaration.detect.scripts {
                let path = match &script.suffix {
                    Some(suffix) => format!("/opt{suffix}"),
                    None => format!("/opt/{}", script.basename),
                };
                let runtime = if declaration.detect.python_modules.is_empty() {
                    "node"
                } else {
                    "python3"
                };
                let line = format!("{runtime}\0{path}\0");
                assert_eq!(
                    detect::process_provider(runtime, line.as_bytes()),
                    Some(provider),
                    "{line}"
                );
            }
        }
    }

    #[test]
    fn resume_arguments_match_the_core_dispatch() {
        let dir = crate::test_support::tempdir().unwrap();
        let session = dir.path().join("omp session.jsonl");
        std::fs::write(&session, b"").unwrap();
        for (provider, file) in [
            ("codex", String::new()),
            ("opencode", String::new()),
            ("omp", String::new()),
            ("omp", session.to_string_lossy().into_owned()),
        ] {
            let mut entry = exited_entry(dir.path());
            entry.provider = provider.into();
            entry.session_file = file;
            let target = ResumeTarget {
                session_id: &entry.session_id,
                session_file: &entry.session_file,
                cwd: &entry.cwd,
            };
            assert_eq!(
                plugin(Provider::parse(provider).unwrap())
                    .resume_arguments(&target)
                    .unwrap(),
                resume_arguments(&entry).unwrap(),
                "{provider}"
            );
        }
    }

    #[test]
    fn detection_matches_process_names() {
        assert!(plugin(Provider::Claude).identifies("claude", b"claude\0"));
        assert!(!plugin(Provider::Codex).identifies("claude", b"claude\0"));
        assert!(!plugin(Provider::Omp).identifies("omp", b"omp\0browser-relay\0"));
    }
}
