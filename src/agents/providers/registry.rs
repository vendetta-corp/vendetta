//! The provider registry: each `Provider`'s implementation of the
//! `vendetta-provider` contract. Adding a provider is its crate and one line
//! in `plugin`. Gemini and Aider, only observed, are defined here.

use super::detect;
use vendetta_protocol::Provider;
use vendetta_provider::ProviderPlugin;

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
    fn identifies(&self, name: &str, command_line: &[u8]) -> bool {
        identifies(self.id(), name, command_line)
    }
}

struct Aider;

impl ProviderPlugin for Aider {
    fn id(&self) -> Provider {
        Provider::Aider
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
