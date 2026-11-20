//! The harness registry: each harness's implementation of the
//! `vendetta-provider` contract, keyed by its declared id, with its
//! declaration read and checked once. Adding a harness is its crate and one
//! line in `PLUGINS`.

use super::{aider::Aider, gemini::Gemini};
use std::sync::LazyLock;
use vendetta_protocol::{Declaration, Provider, ProviderId};
use vendetta_provider::{Capabilities, ProviderPlugin};

/// Every harness, in the order clients list them.
const PLUGINS: [&dyn ProviderPlugin; 6] = [
    &vendetta_provider_codex::Codex,
    &vendetta_provider_omp::Omp,
    &vendetta_provider_claude::Claude,
    &vendetta_provider_opencode::OpenCode,
    &Gemini,
    &Aider,
];

/// A registered harness: its implementation and what it declared.
pub(crate) struct Harness {
    pub(crate) plugin: &'static dyn ProviderPlugin,
    pub(crate) declaration: Declaration,
    pub(crate) capabilities: Capabilities,
}

impl Harness {
    pub(crate) fn id(&self) -> &ProviderId {
        &self.declaration.id
    }
}

static HARNESSES: LazyLock<Vec<Harness>> = LazyLock::new(|| {
    PLUGINS
        .into_iter()
        .filter_map(|plugin| {
            let declaration = plugin.declaration();
            if let Err(error) = crate::agents::declared::check(&declaration) {
                eprintln!("Harness {} refused: {error:#}", declaration.id);
                return None;
            }
            Some(Harness {
                plugin,
                capabilities: Capabilities::declared(&declaration.capabilities),
                declaration,
            })
        })
        .collect()
});

/// Every registered harness, in order.
pub(crate) fn all() -> &'static [Harness] {
    &HARNESSES
}

/// The harnesses Vendetta starts agents of, in order.
pub(crate) fn launchable() -> impl Iterator<Item = &'static Harness> {
    all()
        .iter()
        .filter(|harness| harness.capabilities.launchable)
}

/// Harness `id`, when one is registered.
pub(crate) fn get(id: &str) -> Option<&'static Harness> {
    all().iter().find(|harness| harness.declaration.id == id)
}

/// What harness `id` declared it can do; nothing for an unknown one.
pub(crate) fn capabilities(id: &str) -> Capabilities {
    get(id).map_or_else(Capabilities::default, |harness| harness.capabilities)
}

/// The implementation of a known `provider`.
pub(crate) fn plugin(provider: Provider) -> &'static dyn ProviderPlugin {
    get(provider.as_str())
        .expect("every provider is registered")
        .plugin
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::providers::detect;
    use crate::agents::providers::{resume_arguments, sessions::tests::exited_entry};
    use vendetta_protocol::Runtime;
    use vendetta_provider::ResumeTarget;

    #[test]
    fn each_harness_registers_under_its_own_id_in_order() {
        let ids: Vec<_> = all().iter().map(|harness| harness.id().as_str()).collect();
        assert_eq!(
            ids,
            ["codex", "omp", "claude", "opencode", "gemini", "aider"]
        );
        for harness in all() {
            assert_eq!(harness.plugin.id(), harness.id().as_str());
            assert_eq!(get(harness.id().as_str()).unwrap().id(), harness.id());
            assert_eq!(
                harness.capabilities,
                Capabilities::declared(&harness.declaration.capabilities)
            );
        }
        assert!(get("unknown").is_none());
        assert_eq!(capabilities("unknown"), Capabilities::default());
    }

    #[test]
    fn each_declared_detection_rule_finds_its_harness() {
        for harness in all() {
            let detect = &harness.declaration.detect;
            for name in &detect.names {
                let found = detect::harness(name, b"x\0").map(Harness::id);
                assert_eq!(found, Some(harness.id()), "{name}");
            }
            for script in &detect.scripts {
                let path = match &script.suffix {
                    Some(suffix) => format!("/opt{suffix}"),
                    None => format!("/opt/{}", script.basename),
                };
                let runtime = match script.runtime {
                    Runtime::Node => "node",
                    Runtime::Python => "python3",
                };
                let line = format!("{runtime}\0{path}\0");
                let found = detect::harness(runtime, line.as_bytes()).map(Harness::id);
                assert_eq!(found, Some(harness.id()), "{line}");
            }
            for module in &detect.python_modules {
                let line = format!("python3\0-m\0{module}\0");
                let found = detect::harness("python3", line.as_bytes()).map(Harness::id);
                assert_eq!(found, Some(harness.id()), "{line}");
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
}
