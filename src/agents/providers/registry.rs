//! The harness registry: each harness's implementation of the
//! `vendetta-harness` contract, keyed by its declared id, with its
//! declaration read and checked once. Adding a harness is its crate and one
//! line in `PLUGINS`, or a plugin that declares it (`harness_plugins`).

use std::sync::{Arc, LazyLock, Mutex, RwLock};
use vendetta_harness::{Capabilities, Plugin};
use vendetta_protocol::{Declaration, ProviderId};

/// Every harness, in the order clients list them.
#[cfg(not(test))]
const PLUGINS: [&dyn Plugin; 0] = [];

/// The worker's tests keep omp in this process as their fixture: a harness
/// that launches, keeps transcripts, and has native reports and profiles.
#[cfg(test)]
const PLUGINS: [&dyn Plugin; 1] = [&vendetta_harness_omp::Omp];

#[cfg(not(test))]
fn fixtures() -> Vec<&'static dyn Plugin> {
    Vec::new()
}

/// The harness the tests of what the worker does for a harness with a native
/// bridge reach: its declaration alone, and none built in declares one.
#[cfg(test)]
pub(crate) const BRIDGED: &str = "bridged";

#[cfg(test)]
fn fixtures() -> Vec<&'static dyn Plugin> {
    let declaration = serde_json::from_value(serde_json::json!({
        "id": BRIDGED,
        "name": "Bridged",
        "icon": {"glyph": "B", "fallback": "Bridged", "color": "#123456"},
        "capabilities": [
            "mod_bridge",
            "native_interaction",
            "names_at_launch",
            "idle_bookkeeping",
            "titles_pane",
        ],
        "detect": {"names": ["bridged-agent"]},
    }))
    .unwrap();
    vec![
        Box::leak(Box::new(Declared {
            id: BRIDGED,
            declaration,
        })),
        &Strict,
    ]
}

/// The harness the tests of what the worker does for a harness whose
/// transcript header holds the directory a conversation resumes in reach:
/// omp's transcripts, declared `transcript_cwd`; it takes a name at launch.
#[cfg(test)]
pub(crate) const STRICT: &str = "strict";

#[cfg(test)]
struct Strict;

#[cfg(test)]
impl Plugin for Strict {
    fn id(&self) -> &'static str {
        STRICT
    }
    fn declaration(&self) -> Declaration {
        serde_json::from_value(serde_json::json!({
            "id": STRICT,
            "name": "Strict",
            "icon": {"glyph": "S", "fallback": "Strict", "color": "#654321"},
            "capabilities": ["launch", "transcripts", "transcript_cwd", "names_at_launch"],
            "detect": {"names": ["strict-agent"]},
        }))
        .unwrap()
    }
    fn session_roots(&self, home: Option<&std::path::Path>) -> Vec<std::path::PathBuf> {
        vendetta_provider_omp::Omp.session_roots(home)
    }
    fn session_layout(&self, id: &str) -> Option<vendetta_harness::SessionLayout> {
        vendetta_provider_omp::Omp.session_layout(id)
    }
    fn session_header(
        &self,
        reader: &mut dyn std::io::BufRead,
        id: &str,
    ) -> Option<(String, String)> {
        vendetta_provider_omp::Omp.session_header(reader, id)
    }
    fn resume_arguments<'a>(
        &self,
        target: &vendetta_harness::ResumeTarget<'a>,
    ) -> anyhow::Result<Vec<&'a str>> {
        vendetta_provider_omp::Omp.resume_arguments(target)
    }
    fn name_arguments(&self, name: &str) -> Vec<String> {
        vec!["--name".into(), name.into()]
    }
}

/// A registered harness: its implementation and what it declared.
pub(crate) struct Harness {
    pub(crate) plugin: &'static dyn Plugin,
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
        .chain(fixtures())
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
    id: &'static str,
    declaration: Declaration,
}

impl Plugin for Declared {
    fn id(&self) -> &'static str {
        self.id
    }
    fn declaration(&self) -> Declaration {
        self.declaration.clone()
    }
}

/// The harnesses plugins declare now, after those of this process.
pub(crate) fn declared(declarations: Vec<Declaration>) {
    let known = with_declared(declarations);
    *KNOWN.write().unwrap() = known;
}

/// This process's harnesses, then those of `declarations`.
fn with_declared(declarations: Vec<Declaration>) -> Arc<[&'static Harness]> {
    let mut kept = DECLARED.lock().unwrap();
    let mut known: Vec<&'static Harness> = HARNESSES.iter().collect();
    for declaration in declarations {
        let harness = match kept
            .iter()
            .find(|harness| harness.declaration == declaration)
        {
            Some(harness) => *harness,
            None => {
                let harness: &'static Harness = Box::leak(Box::new(Harness {
                    capabilities: Capabilities::declared(&declaration.capabilities),
                    plugin: Box::leak(Box::new(Declared {
                        // Kept, as the harness is, for the worker's life.
                        id: Box::leak(declaration.id.to_string().into_boxed_str()),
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
    let known = known();
    (0..known.len())
        .map(move |index| known[index])
        .filter(|harness| harness.capabilities.launchable)
}

/// Harness `id`, when one is registered or declared.
pub(crate) fn get(id: impl AsRef<str>) -> Option<&'static Harness> {
    let id = id.as_ref();
    known()
        .iter()
        .find(|harness| harness.declaration.id == id)
        .copied()
}

/// The registered harness's id spelled `id`, as a `&'static str`.
pub(crate) fn id_of(id: impl AsRef<str>) -> Option<&'static str> {
    get(id).map(|harness| harness.plugin.id())
}

/// What harness `id` declared it can do; nothing for an unknown one.
pub(crate) fn capabilities(id: impl AsRef<str>) -> Capabilities {
    get(id).map_or_else(Capabilities::default, |harness| harness.capabilities)
}

/// The implementation of harness `id`; with none registered or declared (its
/// plugin is off), the contract's defaults: it supports nothing.
pub(crate) fn plugin(id: impl AsRef<str>) -> &'static dyn Plugin {
    get(id).map_or(&Unsupported, |harness| harness.plugin)
}

/// A harness none serves now: every method its default.
struct Unsupported;

impl Plugin for Unsupported {
    fn id(&self) -> &'static str {
        ""
    }
    fn declaration(&self) -> Declaration {
        unreachable!("an unsupported harness is never registered")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::providers::detect;
    use crate::agents::providers::{resume_arguments, sessions::tests::exited_entry};
    use vendetta_harness::ResumeTarget;
    use vendetta_protocol::Runtime;

    #[test]
    fn each_harness_registers_under_its_own_id_in_order() {
        let ids: Vec<_> = all().iter().map(|harness| harness.id().as_str()).collect();
        assert_eq!(ids, ["omp", BRIDGED, STRICT]);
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
                plugin(crate::agents::providers::registry::id_of(provider).unwrap())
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
            declaration("not-a-provider", &["other-agent"]),
        ]);
        let ids: Vec<_> = declared
            .iter()
            .map(|harness| harness.id().as_str())
            .collect();
        assert_eq!(ids, ["omp", BRIDGED, STRICT, "gemini", "not-a-provider"]);
        let found = detect::harness_in(&declared, "fixture-agent", b"fixture-agent\0").unwrap();
        assert_eq!(found.id().as_str(), "gemini");
        assert_eq!(found.plugin.id(), "gemini");
        assert_eq!(
            found.declaration.pane_title.apply(" Task ", None, "p", "/"),
            "Task"
        );
        assert!(found.plugin.session_roots(None).is_empty());
        // Any harness a plugin declares is identified, whatever its id.
        let other = detect::harness_in(&declared, "other-agent", b"other-agent\0").unwrap();
        assert_eq!(other.plugin.id(), "not-a-provider");
        // The same declaration is the same harness; a changed one is new.
        let again = with_declared(vec![declaration("gemini", &["fixture-agent"])]);
        assert!(std::ptr::eq(again[3], found));
        let changed = with_declared(vec![declaration("gemini", &["renamed"])]);
        assert!(!std::ptr::eq(changed[3], found));
        assert_eq!(with_declared(Vec::new()).len(), all().len());
    }

    #[test]
    fn a_provider_no_harness_serves_supports_nothing() {
        let plugin = plugin("aider");
        assert_eq!(plugin.id(), "");
        assert!(plugin.session_roots(None).is_empty());
        assert!(plugin.usage().is_none());
    }
}
