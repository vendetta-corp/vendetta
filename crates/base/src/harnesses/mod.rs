//! The harness registry: each harness's implementation of the
//! `vendetta-harness` contract, keyed by its declared id, with its
//! declaration read and checked once. Adding a harness is its crate and one
//! line in `PLUGINS`, or a plugin that declares it (`harness_plugins`).

#[cfg(any(test, feature = "testing"))]
pub mod fixture;

use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock, Mutex, RwLock};
use vendetta_harness::{Capabilities, Plugin, detect};
use vendetta_protocol::{Declaration, ProviderId};

/// The harnesses of this process: in the worker only [`PROGRAM`], every
/// other its plugins'; its tests' fixtures too, served over loopback sockets.
#[cfg(not(any(test, feature = "testing")))]
fn fixtures() -> Vec<&'static dyn Plugin> {
    vec![program()]
}

/// Programs no harness knows that report their own status with OSC 7501
/// (`crates/agents/src/agents/programs.rs`): a declaration alone, every capability absent.
pub const PROGRAM: &str = "program";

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
#[cfg(any(test, feature = "testing"))]
pub const BRIDGED: &str = "bridged";

#[cfg(any(test, feature = "testing"))]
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
        &fixture::Fixture,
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
#[cfg(any(test, feature = "testing"))]
pub const STRICT: &str = "strict";

#[cfg(any(test, feature = "testing"))]
struct Strict;

#[cfg(any(test, feature = "testing"))]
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
        fixture::Fixture.session_roots(home)
    }
    fn session_layout(&self, id: &str) -> Option<vendetta_harness::SessionLayout> {
        fixture::Fixture.session_layout(id)
    }
    fn session_header(
        &self,
        reader: &mut dyn std::io::BufRead,
        id: &str,
    ) -> Option<(String, String)> {
        fixture::Fixture.session_header(reader, id)
    }
    fn resume_arguments<'a>(
        &self,
        target: &vendetta_harness::ResumeTarget<'a>,
    ) -> anyhow::Result<Vec<&'a str>> {
        fixture::Fixture.resume_arguments(target)
    }
    fn name_arguments(&self, name: &str) -> Vec<String> {
        vec!["--name".into(), name.into()]
    }
}

/// A registered harness: its implementation and what it declared.
pub struct Harness {
    pub plugin: &'static dyn Plugin,
    pub declaration: Declaration,
    pub capabilities: Capabilities,
}

impl Harness {
    pub fn id(&self) -> &ProviderId {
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
pub fn all() -> &'static [Harness] {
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
pub fn declared(declarations: Vec<Declaration>) {
    let mut current = CURRENT.lock().unwrap();
    current.0 = declarations;
    *KNOWN.write().unwrap() = with_declared(current.0.clone(), &current.1);
}

/// The commands the worker's config runs harnesses through, by id: their
/// agents' processes are each harness's too.
pub fn commands(commands: Commands) {
    let mut current = CURRENT.lock().unwrap();
    if current.1 == commands {
        return;
    }
    current.1 = commands;
    *KNOWN.write().unwrap() = with_declared(current.0.clone(), &current.1);
}

/// This process's harnesses, then those of `declarations`, each accepting
/// the processes of the command `commands` runs it through.
pub fn with_declared(
    declarations: Vec<Declaration>,
    commands: &Commands,
) -> Arc<[&'static Harness]> {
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
pub fn known() -> Arc<[&'static Harness]> {
    KNOWN.read().unwrap().clone()
}

/// The harnesses Vendetta starts agents of, in order.
pub fn launchable() -> impl Iterator<Item = &'static Harness> {
    let known = known();
    (0..known.len())
        .map(move |index| known[index])
        .filter(|harness| harness.capabilities.launchable)
}

/// Harness `id`, when one is registered or declared.
pub fn get(id: impl AsRef<str>) -> Option<&'static Harness> {
    let id = id.as_ref();
    known()
        .iter()
        .find(|harness| harness.declaration.id == id)
        .copied()
}

/// The registered harness's id spelled `id`, as a `&'static str`.
pub fn id_of(id: impl AsRef<str>) -> Option<&'static str> {
    get(id).map(|harness| harness.plugin.id())
}

/// What harness `id` declared it can do; nothing for an unknown one.
pub fn capabilities(id: impl AsRef<str>) -> Capabilities {
    get(id).map_or_else(Capabilities::default, |harness| harness.capabilities)
}
