//! The harness registry: each harness's implementation of the
//! `vendetta-harness` contract, keyed by its declared id, with its
//! declaration read and checked once. Adding a harness is its crate and one
//! line in `PLUGINS`, or a plugin that declares it (`harness_plugins`).

use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock, Mutex, OnceLock, RwLock};
use vendetta_harness::{Capabilities, Plugin, detect};
use vendetta_protocol::{Declaration, ProviderId};

/// The harnesses of this process: those a test process serves itself
/// ([`serve_in_process`]), then [`PROGRAM`]; every other is its plugin's.
fn own() -> Vec<&'static dyn Plugin> {
    let mut own: Vec<_> = IN_PROCESS.get().into_iter().flatten().copied().collect();
    own.push(program());
    own
}

/// What a test process serves itself in place of the owner's plugins.
static IN_PROCESS: OnceLock<Vec<&'static dyn Plugin>> = OnceLock::new();

/// Makes this a test process: it serves `harnesses` itself, over loopback
/// sockets as plugins serve theirs, reaches tmux in-process, never the
/// owner's terminals, and calls no plugin. Only tests call it, once, before
/// anything reads the registry.
pub fn serve_in_process(harnesses: Vec<&'static dyn Plugin>) {
    assert!(
        LazyLock::get(&HARNESSES).is_none(),
        "the harness registry was read before the test harnesses were served"
    );
    assert!(
        IN_PROCESS.set(harnesses).is_ok(),
        "the test harnesses were served twice"
    );
}

/// Whether this is a test process ([`serve_in_process`]).
pub fn in_process() -> bool {
    IN_PROCESS.get().is_some()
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
    own()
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

vendetta_instance::instance_local! {
    /// Every harness whose agents are identified: those in this process, then
    /// those plugins declared, running or kept. Rebuilt only when a plugin's
    /// declaration changes, so a scan reads it without building anything.
    static KNOWN: LazyLock<RwLock<Arc<[&'static Harness]>>> =
        LazyLock::new(|| RwLock::new(HARNESSES.iter().collect()));
}

vendetta_instance::instance_local! {
    /// A plugin-declared harness, kept for the worker's life while its
    /// declaration stays the same: what a scan holds stays valid after a change.
    static DECLARED: Mutex<Vec<&'static Harness>> = Mutex::new(Vec::new());
}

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

vendetta_instance::instance_local! {
    /// What was last declared and configured: the plugins' declarations, and
    /// the commands.
    static CURRENT: Mutex<(Vec<Declaration>, Commands)> = Mutex::new((Vec::new(), BTreeMap::new()));
}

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

/// Whether each terminal of harness `id` records the conversation it shows,
/// and journals how its turns end, itself.
pub fn terminals_record(id: impl AsRef<str>) -> bool {
    get(id)
        .and_then(|harness| harness.declaration.detect.shared_server.as_ref())
        .is_some_and(|server| server.recorded)
}
