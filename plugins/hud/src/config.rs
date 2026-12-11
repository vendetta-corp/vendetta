//! The plugin reads the shared `config.toml`: the chooser's `icons` and its
//! own `[plugins.hud]` table with its
//! sections, top to bottom. The same table serves every desktop.
use anyhow::{Result, ensure};
use serde::Deserialize;
use std::{collections::HashSet, path::Path};
use vendetta_ui_common::{icons::Icons, plugin::load_config};

/// A column of cards over every window: your agents, alerts, tasks, a running
/// dictation, and sections of your own.
#[derive(Clone, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Hud {
    /// Read by the worker, which only supervises an enabled plugin.
    #[serde(rename = "enabled")]
    #[schemars(skip)]
    _enabled: Option<bool>,
    #[serde(rename = "command")]
    #[schemars(skip)]
    _command: Option<Vec<String>>,
    /// The column's width in pixels, 200 to 1200.
    pub width_px: u32,
    /// How opaque the cards' background is, from 0 to 1; text stays solid.
    #[schemars(extend("x-shared" = true))]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub opacity: f64,
    /// The rows' text size in pixels, 6 to 36; titles and notes follow it.
    #[schemars(extend("x-shared" = true))]
    #[schemars(range(min = 6.0, max = 36.0))]
    pub font_size: f64,
    /// A connector name such as "DP-2"; the focused monitor otherwise.
    pub monitor: Option<String>,
    /// Where the cards sit among windows: `top` stays under fullscreen windows,
    /// `overlay` above everything.
    #[schemars(extend("x-shared" = true))]
    pub layer: Layer,
    /// Whether cards open only while hovered, unless kept open.
    #[schemars(extend("x-shared" = true))]
    pub collapse: Collapse,
    /// Which desktop's HUD runs: `hyprland` or `macos`; `auto` picks the one it finds.
    pub platform: Platform,
    /// The cards, top to bottom, up to 20; a running dictation's card goes first
    /// unless a `dictation` entry places it.
    #[schemars(extend("default" = [{"type": "agents"}, {"type": "notifications"}]))]
    pub sections: Vec<Section>,
}

/// Where the cards sit among windows: `top` stays under fullscreen windows,
/// `overlay` above everything.
#[derive(
    Clone, Copy, Debug, Default, Deserialize, serde::Serialize, PartialEq, Eq, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Layer {
    /// Under fullscreen windows.
    #[default]
    Top,
    /// Above everything.
    Overlay,
}

/// `manual`: a card shows its rows until its button minimizes it. `hover`:
/// cards show only their headers, a card's rows while the pointer is over
/// it, and its button keeps them open.
#[derive(
    Clone, Copy, Debug, Default, Deserialize, serde::Serialize, PartialEq, Eq, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Collapse {
    /// A card shows its rows until its button minimizes it.
    #[default]
    Manual,
    /// Cards show only their headers, a card's rows while the pointer is over it.
    Hover,
}

/// Which desktop's HUD runs.
#[derive(
    Clone, Copy, Debug, Default, Deserialize, serde::Serialize, PartialEq, Eq, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    /// The desktop it finds.
    #[default]
    Auto,
    /// Hyprland's.
    Hyprland,
    /// The macOS app's.
    Macos,
}

impl Default for Hud {
    fn default() -> Self {
        Self {
            _enabled: None,
            _command: None,
            width_px: 380,
            opacity: 0.75,
            font_size: 15.0,
            monitor: None,
            layer: Layer::Top,
            collapse: Collapse::Manual,
            platform: Platform::Auto,
            sections: vec![
                Section::Agents(Agents::default()),
                Section::Notifications(Notifications::default()),
            ],
        }
    }
}

/// One card: `type` picks it, the other keys are its own.
#[derive(Clone, Debug, Deserialize, PartialEq, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Section {
    /// Your agents, running first, then the most recent.
    Agents(Agents),
    /// The Personal Hub's tasks; needs a plugin serving tasks, such as `personal-hub`.
    Todo(Todo),
    /// A program of your own that prints its section as JSON lines.
    Command(Command),
    /// Where a running dictation's card goes; on top when not listed.
    Dictation(Dictation),
    /// The worker's alerts, each shown for `seconds`, with their history.
    Notifications(Notifications),
}

impl Section {
    /// Names the card for minimizing.
    pub fn id(&self) -> &str {
        match self {
            Self::Agents(_) => "agents",
            Self::Todo(_) => "todo",
            Self::Command(command) => &command.name,
            Self::Dictation(_) => crate::dictation::ID,
            Self::Notifications(_) => crate::notifications::ID,
        }
    }

    /// The card's own text size, when it has one.
    // Drawn here on Hyprland; the macOS app reads it from the section.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub fn font_size(&self) -> Option<f64> {
        match self {
            Self::Notifications(notifications) => notifications.font_size,
            _ => None,
        }
    }
}

impl Hud {
    /// The cards' IDs top to bottom: the dictation's first unless placed.
    pub fn order(&self) -> Vec<&str> {
        let listed = self
            .sections
            .iter()
            .any(|section| matches!(section, Section::Dictation(_)));
        (!listed)
            .then_some(crate::dictation::ID)
            .into_iter()
            .chain(self.sections.iter().map(Section::id))
            .collect()
    }

    /// Whether the card `id` opens on hover; a running dictation always
    /// shows, and notifications show only fresh ones until hovered.
    pub fn hovers(&self, id: &str) -> bool {
        id == crate::notifications::ID
            || (self.collapse == Collapse::Hover && id != crate::dictation::ID)
    }

    /// The sections that show rows, without the dictation's place.
    pub fn shown(&self) -> impl Iterator<Item = &Section> {
        self.sections
            .iter()
            .filter(|section| !matches!(section, Section::Dictation(_)))
    }
}

/// Where a running dictation's card goes.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Dictation {}

/// The worker's alerts: each shows for `seconds`; hovering shows the
/// newest `max`, `visible` rows tall before they scroll.
#[derive(Clone, Debug, Deserialize, PartialEq, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Notifications {
    /// How long each alert shows while the card is folded, in seconds, 1 to 3600.
    pub seconds: u64,
    /// How many alerts the history keeps, 1 to 100.
    pub max: usize,
    /// History rows shown before the rest scroll, 1 to 50.
    pub visible: usize,
    /// How many lines of what an agent said each shows, 1 to 50.
    pub lines: usize,
    /// The card's own text size, 6 to 36, instead of the HUD's.
    pub font_size: Option<f64>,
}

impl Default for Notifications {
    fn default() -> Self {
        Self {
            seconds: 10,
            max: 50,
            visible: 8,
            lines: 6,
            font_size: None,
        }
    }
}

/// Your agents, running first, then the most recent.
#[derive(Clone, Debug, Deserialize, PartialEq, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Agents {
    /// The most rows it shows, 1 to 50.
    pub max: usize,
}

impl Default for Agents {
    fn default() -> Self {
        Self { max: 8 }
    }
}

/// The Personal Hub's tasks; needs `[plugins.personal-hub]`.
#[derive(Clone, Debug, Deserialize, PartialEq, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Todo {
    /// The most rows it shows, 1 to 50.
    pub max: usize,
}

impl Default for Todo {
    fn default() -> Self {
        Self { max: 10 }
    }
}

/// A program that prints its section as JSON lines; see docs/hud-sections.md.
#[derive(Clone, Debug, Deserialize, PartialEq, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Command {
    /// Names the card, for `toggle` and the program's `VENDETTA_HUD_SECTION`:
    /// lowercase letters, digits, and hyphens.
    pub name: String,
    /// The program and its arguments, never a shell line.
    pub command: Vec<String>,
    /// How long after the program exits it runs again, in seconds, 1 to 86400.
    #[serde(default = "interval")]
    pub interval_seconds: u64,
}

fn interval() -> u64 {
    30
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct File {
    icons: Option<Icons>,
    plugins: Plugins,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Plugins {
    #[serde(rename = "hud")]
    hud: Hud,
    #[serde(flatten)]
    _others: toml::Table,
}

pub struct Loaded {
    pub icons: Icons,
    pub hud: Hud,
}

pub fn load(explicit: Option<&Path>) -> Result<Loaded> {
    let file: File = load_config(explicit)?;
    let hud = file.plugins.hud;
    ensure!(
        (200..=1200).contains(&hud.width_px),
        "plugins.hud.width_px must be 200..1200"
    );
    ensure!(
        (0.0..=1.0).contains(&hud.opacity),
        "plugins.hud.opacity must be 0..1"
    );
    ensure!(
        (6.0..=36.0).contains(&hud.font_size),
        "plugins.hud.font_size must be 6..36"
    );
    ensure!(
        hud.monitor
            .as_deref()
            .is_none_or(|monitor| !monitor.trim().is_empty()),
        "plugins.hud.monitor must name a monitor"
    );
    ensure!(
        (1..=20).contains(&hud.shown().count()) && hud.sections.len() <= 21,
        "plugins.hud needs 1 to 20 sections"
    );
    let mut ids = HashSet::new();
    for section in &hud.sections {
        ensure!(
            ids.insert(section.id()),
            "plugins.hud has two sections named {}",
            section.id()
        );
        let max = match section {
            Section::Dictation(_) => continue,
            Section::Notifications(notifications) => {
                ensure!(
                    (1..=3600).contains(&notifications.seconds)
                        && (1..=100).contains(&notifications.max)
                        && (1..=50).contains(&notifications.visible)
                        && (1..=50).contains(&notifications.lines),
                    "plugins.hud notifications show for 1 to 3600 seconds, keep 1 to 100, \
                     show 1 to 50 rows before scrolling, and 1 to 50 lines of each"
                );
                ensure!(
                    notifications
                        .font_size
                        .is_none_or(|size| (6.0..=36.0).contains(&size)),
                    "plugins.hud notifications font_size must be 6..36"
                );
                continue;
            }
            Section::Agents(agents) => agents.max,
            Section::Todo(todo) => todo.max,
            Section::Command(command) => {
                ensure!(
                    !command.name.is_empty()
                        && command.name.len() <= 32
                        && command.name.bytes().all(|byte| {
                            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'
                        }),
                    "plugins.hud command section names are lowercase letters, digits, and hyphens"
                );
                ensure!(
                    command
                        .command
                        .first()
                        .is_some_and(|program| !program.is_empty())
                        && command
                            .command
                            .iter()
                            .all(|argument| !argument.contains('\0')),
                    "plugins.hud section {} needs a command argv",
                    command.name
                );
                ensure!(
                    (1..=86_400).contains(&command.interval_seconds),
                    "plugins.hud section {} must run every 1 to 86400 seconds",
                    command.name
                );
                continue;
            }
        };
        ensure!(
            (1..=50).contains(&max),
            "plugins.hud section {} must show 1 to 50 rows",
            section.id()
        );
    }
    Ok(Loaded {
        icons: file.icons.unwrap_or(Icons::Auto),
        hud,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_schema_is_current() {
        vendetta_protocol::plugin_settings::check_settings_schema::<Hud>(
            "hud",
            env!("CARGO_MANIFEST_DIR"),
        );
    }

    #[test]
    fn sections_come_in_order_and_once() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        std::fs::write(
            &path,
            "icons = 'text'\n[plugins.terminal-tmux]\nsocket = '/tmp/tmux.sock'\n\
             [plugins.hud]\nmonitor = 'DP-2'\nlayer = 'overlay'\nplatform = 'hyprland'\nopacity = 0.8\nfont_size = 15\n\
             collapse = 'hover'\n\
             [[plugins.hud.sections]]\ntype = 'todo'\nmax = 4\n\
             [[plugins.hud.sections]]\ntype = 'agents'\n\
             [[plugins.hud.sections]]\ntype = 'command'\nname = 'ci'\n\
             command = ['/bin/ci-hud', '--short']\n\
             [plugins.hud-kitty]\nmax_agents = 3\n",
        )
        .unwrap();
        let loaded = load(Some(&path)).unwrap();
        assert_eq!(
            loaded.hud.sections,
            [
                Section::Todo(Todo { max: 4 }),
                Section::Agents(Agents { max: 8 }),
                Section::Command(Command {
                    name: "ci".into(),
                    command: vec!["/bin/ci-hud".into(), "--short".into()],
                    interval_seconds: 30,
                })
            ]
        );
        assert_eq!(loaded.hud.monitor.as_deref(), Some("DP-2"));
        assert_eq!(
            (loaded.hud.layer, loaded.hud.platform),
            (Layer::Overlay, Platform::Hyprland)
        );
        assert_eq!((loaded.hud.opacity, loaded.hud.font_size), (0.8, 15.0));
        assert_eq!(loaded.icons, Icons::Text);
        assert_eq!(loaded.hud.order(), ["dictation", "todo", "agents", "ci"]);
        assert!(loaded.hud.hovers("todo") && !loaded.hud.hovers("dictation"));
        std::fs::write(&path, "[plugins.hud]\n").unwrap();
        let defaults = load(Some(&path)).unwrap().hud;
        assert_eq!(
            defaults.sections,
            [
                Section::Agents(Agents::default()),
                Section::Notifications(Notifications::default())
            ]
        );
        // Notifications show only fresh ones until hovered, whatever collapse says.
        assert!(defaults.hovers("notifications") && !defaults.hovers("agents"));
        std::fs::write(
            &path,
            "[[plugins.hud.sections]]\ntype = 'notifications'\nseconds = 5\nmax = 20\nvisible = 4\nlines = 3\n\
             font_size = 17\n",
        )
        .unwrap();
        assert_eq!(
            load(Some(&path)).unwrap().hud.sections,
            [Section::Notifications(Notifications {
                seconds: 5,
                max: 20,
                visible: 4,
                lines: 3,
                font_size: Some(17.0),
            })]
        );
        // The dictation's card goes where it is listed.
        std::fs::write(
            &path,
            "[[plugins.hud.sections]]\ntype = 'agents'\n\
             [[plugins.hud.sections]]\ntype = 'dictation'\n\
             [[plugins.hud.sections]]\ntype = 'todo'\n",
        )
        .unwrap();
        let loaded = load(Some(&path)).unwrap();
        assert_eq!(loaded.hud.order(), ["agents", "dictation", "todo"]);
        assert!(!loaded.hud.hovers("agents"));
        assert_eq!(loaded.hud.shown().count(), 2);
        for bad in [
            "[plugins.hud]\nwidth_px = 50\n",
            "[plugins.hud]\nmonitor = ' '\n",
            "[plugins.hud]\nlayer = 'bottom'\n",
            "[plugins.hud]\nplatform = 'windows'\n",
            "[plugins.hud]\ncollapse = 'always'\n",
            "[plugins.hud]\nopacity = 1.5\n",
            "[plugins.hud]\nfont_size = 80\n",
            "[plugins.hud]\nsections = []\n",
            "[[plugins.hud.sections]]\ntype = 'dictation'\n",
            "[[plugins.hud.sections]]\ntype = 'notifications'\nseconds = 0\n",
            "[[plugins.hud.sections]]\ntype = 'notifications'\nvisible = 80\n",
            "[[plugins.hud.sections]]\ntype = 'dictation'\n[[plugins.hud.sections]]\ntype = 'dictation'\n\
             [[plugins.hud.sections]]\ntype = 'agents'\n",
            "[[plugins.hud.sections]]\ntype = 'dictation'\nmax = 3\n[[plugins.hud.sections]]\ntype = 'agents'\n",
            "[[plugins.hud.sections]]\ntype = 'agents'\n[[plugins.hud.sections]]\ntype = 'agents'\n",
            "[[plugins.hud.sections]]\ntype = 'agents'\nmax = 0\n",
            "[[plugins.hud.sections]]\ntype = 'agents'\nlimit = 3\n",
            "[[plugins.hud.sections]]\ntype = 'weather'\n",
            "[[plugins.hud.sections]]\ntype = 'command'\nname = 'CI'\ncommand = ['x']\n",
            "[[plugins.hud.sections]]\ntype = 'command'\nname = 'agents'\ncommand = ['x']\n\
             [[plugins.hud.sections]]\ntype = 'agents'\n",
            "[[plugins.hud.sections]]\ntype = 'command'\nname = 'ci'\ncommand = []\n",
            "[[plugins.hud.sections]]\ntype = 'command'\nname = 'ci'\ncommand = ['x']\ninterval_seconds = 0\n",
            "[[plugins.hud.sections]]\ntype = 'command'\nname = 'ci'\ncommand = ['x']\nmax = 3\n",
        ] {
            std::fs::write(&path, bad).unwrap();
            assert!(load(Some(&path)).is_err(), "{bad}");
        }
        // The error names what is wrong.
        std::fs::write(
            &path,
            "[[plugins.hud.sections]]\ntype = 'notifications'\nfont_size = 40\n",
        )
        .unwrap();
        assert_eq!(
            load(Some(&path)).err().unwrap().to_string(),
            "plugins.hud notifications font_size must be 6..36"
        );
    }
}
