//! The harness registry: each harness's implementation of the
//! `vendetta-harness` contract, keyed by its declared id, with its
//! declaration read and checked once. Adding a harness is its crate and one
//! line in `PLUGINS`, or a plugin that declares it (`harness_plugins`).

use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock, Mutex, RwLock};
use vendetta_harness::{Capabilities, Plugin, detect};
use vendetta_protocol::{Declaration, ProviderId};

/// The harnesses of this process: in the worker only [`PROGRAM`], every
/// other its plugins'; its tests' fixtures too, served over loopback sockets.
#[cfg(not(test))]
fn fixtures() -> Vec<&'static dyn Plugin> {
    vec![program()]
}

/// Programs no harness knows that report their own status with OSC 7501
/// (`src/agents/programs.rs`): a declaration alone, every capability absent.
pub(crate) const PROGRAM: &str = "program";

fn program() -> &'static dyn Plugin {
    let declaration = serde_json::from_value(serde_json::json!({
        "id": PROGRAM,
        "name": "Program",
        "icon": {"glyph": "\u{f489}", "fallback": "Program", "color": "#8a8f98"},
        "capabilities": [],
        "detect": {"names": []},
    }))
    .expect("the program declaration");
    Box::leak(Box::new(Declared {
        id: PROGRAM,
        declaration,
    }))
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
        &super::fixture::Fixture,
        Box::leak(Box::new(Declared {
            id: BRIDGED,
            declaration,
        })),
        &Strict,
        program(),
    ]
}

/// The harness the tests of what the worker does for a harness whose
/// transcript header holds the directory a conversation resumes in reach:
/// the fixture's transcripts, declared `transcript_cwd`; it takes a name at launch.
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
        super::fixture::Fixture.session_roots(home)
    }
    fn session_layout(&self, id: &str) -> Option<vendetta_harness::SessionLayout> {
        super::fixture::Fixture.session_layout(id)
    }
    fn session_header(
        &self,
        reader: &mut dyn std::io::BufRead,
        id: &str,
    ) -> Option<(String, String)> {
        super::fixture::Fixture.session_header(reader, id)
    }
    fn resume_arguments<'a>(
        &self,
        target: &vendetta_harness::ResumeTarget<'a>,
    ) -> anyhow::Result<Vec<&'a str>> {
        super::fixture::Fixture.resume_arguments(target)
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
    fixtures()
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

/// The command the worker's config runs each harness through, by id.
type Commands = BTreeMap<String, Vec<String>>;

/// What was last declared and configured: the plugins' declarations, and
/// the commands.
static CURRENT: Mutex<(Vec<Declaration>, Commands)> = Mutex::new((Vec::new(), BTreeMap::new()));

/// The harnesses plugins declare now, after those of this process.
pub(crate) fn declared(declarations: Vec<Declaration>) {
    let mut current = CURRENT.lock().unwrap();
    current.0 = declarations;
    *KNOWN.write().unwrap() = with_declared(current.0.clone(), &current.1);
}

/// The commands the worker's config runs harnesses through, by id: their
/// agents' processes are each harness's too.
pub(crate) fn commands(commands: Commands) {
    let mut current = CURRENT.lock().unwrap();
    if current.1 == commands {
        return;
    }
    current.1 = commands;
    *KNOWN.write().unwrap() = with_declared(current.0.clone(), &current.1);
}

/// This process's harnesses, then those of `declarations`, each accepting
/// the processes of the command `commands` runs it through.
fn with_declared(declarations: Vec<Declaration>, commands: &Commands) -> Arc<[&'static Harness]> {
    let mut kept = DECLARED.lock().unwrap();
    let mut known: Vec<&'static Harness> = Vec::new();
    for harness in HARNESSES.iter() {
        let Some(command) = commands.get(harness.id().as_str()) else {
            known.push(harness);
            continue;
        };
        let mut declaration = harness.declaration.clone();
        declaration.detect = detect::accepting(&declaration.detect, command);
        let configured = match kept.iter().find(|kept| kept.declaration == declaration) {
            Some(kept) => *kept,
            None => {
                let configured: &'static Harness = Box::leak(Box::new(Harness {
                    plugin: harness.plugin,
                    capabilities: harness.capabilities,
                    declaration,
                }));
                kept.push(configured);
                configured
            }
        };
        known.push(configured);
    }
    for mut declaration in declarations {
        if let Some(command) = commands.get(declaration.id.as_str()) {
            declaration.detect = detect::accepting(&declaration.detect, command);
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::harness::detect;
    use crate::agents::harness::{resume_arguments, sessions::tests::exited_entry};
    use vendetta_harness::ResumeTarget;
    use vendetta_protocol::Runtime;

    #[test]
    fn each_harness_registers_under_its_own_id_in_order() {
        let ids: Vec<_> = all().iter().map(|harness| harness.id().as_str()).collect();
        assert_eq!(ids, ["fixture", BRIDGED, STRICT, PROGRAM]);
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
        let session = dir.path().join("fixture session.jsonl");
        std::fs::write(&session, b"").unwrap();
        for (provider, file) in [
            ("fixture", String::new()),
            ("fixture", session.to_string_lossy().into_owned()),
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
                get(provider)
                    .unwrap()
                    .plugin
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
        let declared = with_declared(
            vec![
                declaration("gemini", &["fixture-agent"]),
                declaration("not-a-provider", &["other-agent"]),
            ],
            &BTreeMap::new(),
        );
        let ids: Vec<_> = declared
            .iter()
            .map(|harness| harness.id().as_str())
            .collect();
        assert_eq!(
            ids,
            [
                "fixture",
                BRIDGED,
                STRICT,
                PROGRAM,
                "gemini",
                "not-a-provider"
            ]
        );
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
        let again = with_declared(
            vec![declaration("gemini", &["fixture-agent"])],
            &BTreeMap::new(),
        );
        assert!(std::ptr::eq(again[all().len()], found));
        let changed = with_declared(vec![declaration("gemini", &["renamed"])], &BTreeMap::new());
        assert!(!std::ptr::eq(changed[all().len()], found));
        assert_eq!(
            with_declared(Vec::new(), &BTreeMap::new()).len(),
            all().len()
        );
    }

    #[test]
    fn a_configured_command_is_its_harness_and_its_own_name_still_is() {
        let commands = BTreeMap::from([
            ("gemini".to_owned(), vec!["/opt/b/gemini-b".to_owned()]),
            (
                "fixture".to_owned(),
                vec!["fixture-b".to_owned(), "--x".to_owned()],
            ),
        ]);
        let declared = with_declared(vec![declaration("gemini", &["gemini"])], &commands);
        let id = |name: &str, line: &[u8]| {
            detect::harness_in(&declared, name, line).map(|harness| harness.id().as_str())
        };
        assert_eq!(id("gemini-b", b"/opt/b/gemini-b\0"), Some("gemini"));
        assert_eq!(id("gemini", b"gemini\0"), Some("gemini"));
        assert_eq!(id("fixture-b", b"fixture-b\0--x\0"), Some("fixture"));
        assert_eq!(id("fixture", b"fixture\0"), Some("fixture"));
        // A configured name keeps the harness's service rules.
        assert_eq!(id("fixture-b", b"fixture-b\0browser-relay\0"), None);
        assert_eq!(id("other-b", b"other-b\0"), None);
        // A configured in-process harness answers as its own plugin.
        let fixture = detect::harness_in(&declared, "fixture-b", b"fixture-b\0").unwrap();
        assert_eq!(fixture.plugin.id(), "fixture");
        assert!(fixture.capabilities.launchable);
        // Unchanged commands give the same harnesses; with none, the declared.
        let again = with_declared(vec![declaration("gemini", &["gemini"])], &commands);
        assert!(
            again
                .iter()
                .zip(declared.iter())
                .all(|(a, b)| std::ptr::eq(*a, *b))
        );
        let plain = with_declared(vec![declaration("gemini", &["gemini"])], &BTreeMap::new());
        assert!(detect::harness_in(&plain, "gemini-b", b"gemini-b\0").is_none());
    }
}
