//! The harness registry: each harness's implementation of the
//! `vendetta-provider` contract, keyed by its declared id, with its
//! declaration read and checked once. Adding a harness is its crate and one
//! line in `PLUGINS`, or a plugin that declares it (`harness_plugins`).

use std::sync::{Arc, LazyLock, Mutex, RwLock};
use vendetta_protocol::{Declaration, Provider, ProviderId};
use vendetta_provider::{Capabilities, ProviderPlugin};

/// Every harness, in the order clients list them.
const PLUGINS: [&dyn ProviderPlugin; 4] = [
    &vendetta_provider_codex::Codex,
    &vendetta_provider_omp::Omp,
    &vendetta_provider_claude::Claude,
    &vendetta_provider_opencode::OpenCode,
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
            if let Err(error) = vendetta_harness::check(&declaration) {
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

/// Every harness in this process, in order.
pub(crate) fn all() -> &'static [Harness] {
    &HARNESSES
}

/// Every harness whose agents are identified: those in this process, then
/// those plugins declared, running or kept. Rebuilt only when a plugin's
/// declaration changes, so a scan reads it without building anything.
static KNOWN: LazyLock<RwLock<Arc<[&'static Harness]>>> =
    LazyLock::new(|| RwLock::new(HARNESSES.iter().collect()));

/// A plugin-declared harness, kept for the worker's life while its
/// declaration stays the same: what a scan holds stays valid after a change.
static DECLARED: Mutex<Vec<&'static Harness>> = Mutex::new(Vec::new());

/// What core asks of a harness a plugin serves: its declaration alone, every
/// other answer the contract's default.
struct Declared {
    provider: Provider,
    declaration: Declaration,
}

impl ProviderPlugin for Declared {
    fn id(&self) -> Provider {
        self.provider
    }
    fn declaration(&self) -> Declaration {
        self.declaration.clone()
    }
}

/// The harnesses plugins declare now, after those of this process. One whose
/// id agents cannot carry yet (`Provider`) is left unidentified.
pub(crate) fn declared(declarations: Vec<Declaration>) {
    let known = with_declared(declarations);
    *KNOWN.write().unwrap() = known;
}

/// This process's harnesses, then those of `declarations`.
fn with_declared(declarations: Vec<Declaration>) -> Arc<[&'static Harness]> {
    let mut kept = DECLARED.lock().unwrap();
    let mut known: Vec<&'static Harness> = HARNESSES.iter().collect();
    for declaration in declarations {
        let Some(provider) = Provider::parse(declaration.id.as_str()) else {
            continue;
        };
        let harness = match kept
            .iter()
            .find(|harness| harness.declaration == declaration)
        {
            Some(harness) => *harness,
            None => {
                let harness: &'static Harness = Box::leak(Box::new(Harness {
                    capabilities: Capabilities::declared(&declaration.capabilities),
                    plugin: Box::leak(Box::new(Declared {
                        provider,
                        declaration: declaration.clone(),
                    })),
                    declaration,
                }));
                kept.push(harness);
                harness
            }
        };
        known.push(harness);
    }
    known.into()
}

/// Every harness whose agents are identified, as of the last change.
pub(crate) fn known() -> Arc<[&'static Harness]> {
    KNOWN.read().unwrap().clone()
}

/// The harnesses Vendetta starts agents of, in order.
pub(crate) fn launchable() -> impl Iterator<Item = &'static Harness> {
    all()
        .iter()
        .filter(|harness| harness.capabilities.launchable)
}

/// Harness `id`, when one is registered or declared.
pub(crate) fn get(id: &str) -> Option<&'static Harness> {
    known()
        .iter()
        .find(|harness| harness.declaration.id == id)
        .copied()
}

/// What harness `id` declared it can do; nothing for an unknown one.
pub(crate) fn capabilities(id: &str) -> Capabilities {
    get(id).map_or_else(Capabilities::default, |harness| harness.capabilities)
}

/// The implementation of `provider`; with none registered or declared (its
/// plugin is off), the contract's defaults: it supports nothing.
pub(crate) fn plugin(provider: Provider) -> &'static dyn ProviderPlugin {
    static UNSUPPORTED: LazyLock<Vec<Unsupported>> =
        LazyLock::new(|| Provider::ALL.map(Unsupported).into());
    match get(provider.as_str()) {
        Some(harness) => harness.plugin,
        None => UNSUPPORTED
            .iter()
            .find(|unsupported| unsupported.0 == provider)
            .expect("one for each provider"),
    }
}

/// A provider no harness serves now.
struct Unsupported(Provider);

impl ProviderPlugin for Unsupported {
    fn id(&self) -> Provider {
        self.0
    }
    fn declaration(&self) -> Declaration {
        unreachable!("an unsupported provider is never registered")
    }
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
        assert_eq!(ids, ["codex", "omp", "claude", "opencode"]);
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

    fn declaration(id: &str, names: &[&str]) -> Declaration {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "name": "Fixture",
            "icon": {"glyph": "F", "fallback": "Fixture", "color": "#123456"},
            "capabilities": [],
            "detect": {"names": names},
        }))
        .unwrap()
    }

    #[test]
    fn plugin_declared_harnesses_are_identified_after_this_processs_own() {
        let declared = with_declared(vec![
            declaration("gemini", &["fixture-agent"]),
            // Agents cannot carry this id yet.
            declaration("not-a-provider", &["other-agent"]),
        ]);
        let ids: Vec<_> = declared
            .iter()
            .map(|harness| harness.id().as_str())
            .collect();
        assert_eq!(ids, ["codex", "omp", "claude", "opencode", "gemini"]);
        let found = detect::harness_in(&declared, "fixture-agent", b"fixture-agent\0").unwrap();
        assert_eq!(found.id().as_str(), "gemini");
        assert_eq!(found.plugin.id(), Provider::Gemini);
        assert_eq!(
            found.declaration.pane_title.apply(" Task ", None, "p", "/"),
            "Task"
        );
        assert!(found.plugin.session_roots(None).is_empty());
        assert!(detect::harness_in(&declared, "other-agent", b"other-agent\0").is_none());
        // The same declaration is the same harness; a changed one is new.
        let again = with_declared(vec![declaration("gemini", &["fixture-agent"])]);
        assert!(std::ptr::eq(again[4], found));
        let changed = with_declared(vec![declaration("gemini", &["renamed"])]);
        assert!(!std::ptr::eq(changed[4], found));
        assert_eq!(with_declared(Vec::new()).len(), all().len());
    }

    #[test]
    fn a_provider_no_harness_serves_supports_nothing() {
        let plugin = plugin(Provider::Aider);
        assert_eq!(plugin.id(), Provider::Aider);
        assert!(plugin.session_roots(None).is_empty());
        assert!(plugin.usage().is_none());
    }
}
