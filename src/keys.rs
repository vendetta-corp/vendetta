//! Keyboard shortcuts: every chooser action is routed through here, and help and footer keys come from it.

use anyhow::{Result, bail, ensure};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde::{Deserialize, Deserializer, de::Error};
use std::collections::{BTreeMap, HashSet};

impl Action {
    /// The action's name in `[keys]`, as `cycle_view`.
    pub fn key(self) -> String {
        let mut name = String::new();
        for (index, character) in format!("{self:?}").chars().enumerate() {
            if character.is_uppercase() && index > 0 {
                name.push('_');
            }
            name.push(character.to_ascii_lowercase());
        }
        name
    }
}

macro_rules! actions {
    ($($action:ident: $description:literal => [$($key:literal),*]),* $(,)?) => {
        #[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
        #[serde(rename_all = "snake_case")]
        pub enum Action { $($action),* }
        const DEFAULTS: &[(Action, &str, &[&str])] = &[
            $((Action::$action, $description, &[$($key),*])),*
        ];
    };
}

actions! {
    Down: "Move down" => ["Down", "j"],
    Up: "Move up" => ["Up", "k"],
    Collapse: "Collapse / move to parent; from a project's agents, back to the projects" => ["Left", "h"],
    Expand: "Expand / move to child; from the projects, into the project's agents" => ["Right", "l"],
    Confirm: "Open selection / restore exited session / confirm input; on a project, its agents" => ["Enter"],
    Cancel: "Cancel / clear search and filters; shows every project" => ["Esc"],
    Backspace: "Delete the previous input character" => ["Backspace"],
    ClearInput: "Clear the text being typed" => ["Ctrl+u"],
    NextProject: "Next project (session)" => ["Tab"],
    PreviousProject: "Previous project (session)" => ["Shift+Tab"],
    PageDown: "Page down" => ["PageDown"],
    PageUp: "Page up" => ["PageUp"],
    First: "First row" => ["Home"],
    FocusHistory: "Switch between the tree or projects and activity history" => ["g"],
    FocusMaster: "Select the configured Master agent" => ["Alt+A"],
    Last: "Last row" => ["End", "G"],
    ExpandAll: "Expand all branches" => ["+", "="],
    CollapseAll: "Collapse all branches" => ["-"],
    ToggleBranch: "Toggle selected branch" => ["Space"],
    Search: "Search names, paths, commands, agent state" => ["/"],
    Jump: "Enter explicit jump mode" => ["f"],
    Help: "Show shortcuts / return" => ["?"],
    Schedule: "Schedules; new for the selection" => ["s"],
    Tasks: "Personal tasks" => ["p"],
    Calendar: "Personal tasks on a week calendar" => ["C"],
    Overview: "Overview: every agent's live terminal on a board, and what needs you" => ["w", "Alt+w"],
    NewAgent: "Launch a new agent in its project's Agents tab" => ["n"],
    NewSession: "Create and open an ordinary tmux session" => ["N"],
    Preview: "Toggle right preview" => ["v"],
    PreviewEnter: "Toggle preview terminal focus" => ["Shift+Enter"],
    PreviewExit: "Return from terminal to navigation" => ["Alt+q"],
    PreviewUp: "Scroll preview up" => ["Alt+Up"],
    PreviewDown: "Scroll preview down" => ["Alt+Down"],
    PreviewLeft: "Scroll preview left" => ["Alt+Left"],
    PreviewRight: "Scroll preview right" => ["Alt+Right"],
    PreviewFollow: "Follow preview cursor" => ["V"],
    CycleView: "Cycle all / agents / Codex / omp / Claude / OpenCode / Gemini / Aider" => ["c"],
    Attention: "Toggle needs-you filter" => ["!"],
    Exited: "Hide or show exited conversations; on the overview's board, every recently ended agent; remembered" => ["e"],
    Sort: "Cycle sort" => ["O"],
    Reverse: "Reverse sort" => ["r"],
    Tag: "Tag selected row" => ["t"],
    TagAll: "Tag all visible rows" => ["T"],
    ClearTags: "Clear tags" => ["Ctrl+t"],
    Close: "Close tree selection / delete exited history" => ["x"],
    CloseTagged: "Close the tagged rows" => ["X"],
    Stop: "Stop the selected or tagged agents; conversations stay restorable" => ["S"],
    Rename: "Rename the selected agent, or a session, tab, or pane title" => ["R"],
    Absorb: "Make the selected agent the manager of the tagged agents" => ["m"],
    Release: "Release the selected or tagged agents from their manager; a manager's team dissolves" => ["M"],
    Mute: "Mute or unmute the selected or tagged agents; muted, only their own alerts and timers reach you" => ["d"],
    Keep: "Keep the selected or tagged conversations, or stop keeping them; auto-delete never deletes a kept one" => ["P"],
    TeamChoice: "Team model & effort: what the selected manager's new agents run on, by provider" => ["E"],
    Trust: "Trust the selected project's muxscope.toml, approve what it added, or stop trusting it, after a confirmation listing what it runs" => ["A"],
    Native: "Open native tmux chooser" => ["b"],
    Quit: "Close chooser / return from help" => ["q"],
    Abort: "Close chooser from any mode" => ["Ctrl+c"],
    PanLeft: "Pan the board left" => ["Shift+Left", "H"],
    PanDown: "Pan the board down" => ["Shift+Down", "J"],
    PanUp: "Pan the board up" => ["Shift+Up", "K"],
    PanRight: "Pan the board right" => ["Shift+Right", "L"],
    ZoomIn: "Zoom in onto the selected window" => ["+", "="],
    ZoomOut: "Zoom out" => ["-"],
    ZoomFit: "Fit every window; again, the selected one at 100%" => ["z"],
    MoveWindow: "Move the selected window; Enter drops it, Esc puts it back" => ["m"],
    MoveFrame: "Move the selected window's whole project frame" => ["M"],
    Tidy: "Lay every window out again, after a confirmation" => ["T"],
    Undo: "Undo your last move or tidy" => ["u"],
    Redo: "Redo what was undone" => ["U", "Ctrl+r"],
    Panel: "Show or hide the side panel: needs you, coming up, today, ended" => ["o"],
    Prompt: "Send the selected agent a message" => ["i"],
    Actions: "The selected window's actions menu; right-click opens it too" => ["a", "Menu", "Shift+F10"],
    Interrupt: "Interrupt the selected agent's running turn" => [],
    ProjectColor: "Choose the selected window's project color; right-click a frame's header too" => ["c"],
}

use Action::*;

/// Keys only the overview's board takes. They may share a key with a tree
/// action, never with one another or with the tree actions the overview also
/// takes, and never reserve hint letters.
const BOARD: &[Action] = &[
    PanLeft,
    PanDown,
    PanUp,
    PanRight,
    ZoomIn,
    ZoomOut,
    ZoomFit,
    MoveWindow,
    MoveFrame,
    Tidy,
    Undo,
    Redo,
    Panel,
    Prompt,
    Actions,
    Interrupt,
    ProjectColor,
];

/// The tree's actions the overview takes too.
const SHARED: &[Action] = &[
    Down,
    Up,
    Collapse,
    Expand,
    Confirm,
    Cancel,
    Backspace,
    ClearInput,
    NextProject,
    PreviousProject,
    PageDown,
    PageUp,
    First,
    Last,
    FocusHistory,
    FocusMaster,
    Exited,
    Help,
    Overview,
    PreviewEnter,
    PreviewExit,
    Stop,
    Close,
    Rename,
    Schedule,
    Mute,
    Quit,
    Abort,
];

/// An action's description in help.
pub fn description(action: Action) -> &'static str {
    DEFAULTS
        .iter()
        .find(|(a, _, _)| *a == action)
        .map_or("", |(_, description, _)| *description)
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Binding {
    code: KeyCode,
    modifiers: KeyModifiers,
}

fn normalize(code: KeyCode, mut modifiers: KeyModifiers) -> Binding {
    let code = match code {
        KeyCode::Char(c) => {
            let c = if modifiers.contains(KeyModifiers::SHIFT) {
                c.to_ascii_uppercase()
            } else {
                c
            };
            modifiers.remove(KeyModifiers::SHIFT);
            KeyCode::Char(c)
        }
        KeyCode::Tab if modifiers.contains(KeyModifiers::SHIFT) => KeyCode::BackTab,
        other => other,
    };
    if code == KeyCode::BackTab {
        modifiers.remove(KeyModifiers::SHIFT);
    }
    Binding { code, modifiers }
}

fn parse(value: &str) -> Result<Binding> {
    let mut rest = value;
    let mut modifiers = KeyModifiers::empty();
    while let Some((prefix, tail)) = rest.split_once('+') {
        let modifier = match prefix.to_ascii_lowercase().as_str() {
            "ctrl" => KeyModifiers::CONTROL,
            "alt" => KeyModifiers::ALT,
            "shift" => KeyModifiers::SHIFT,
            _ => break,
        };
        ensure!(
            !modifiers.contains(modifier),
            "Repeated modifier in {value:?}"
        );
        modifiers.insert(modifier);
        rest = tail;
    }
    let code = match rest.to_ascii_lowercase().as_str() {
        "enter" => KeyCode::Enter,
        "esc" | "escape" => KeyCode::Esc,
        "space" => KeyCode::Char(' '),
        "tab" => KeyCode::Tab,
        "backtab" => KeyCode::BackTab,
        "backspace" => KeyCode::Backspace,
        "delete" => KeyCode::Delete,
        "insert" => KeyCode::Insert,
        "up" => KeyCode::Up,
        "down" => KeyCode::Down,
        "left" => KeyCode::Left,
        "right" => KeyCode::Right,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        "pageup" => KeyCode::PageUp,
        "pagedown" => KeyCode::PageDown,
        "menu" => KeyCode::Menu,
        _ if rest.chars().count() == 1 => KeyCode::Char(rest.chars().next().unwrap()),
        _ => {
            let n = rest
                .strip_prefix('F')
                .or_else(|| rest.strip_prefix('f'))
                .and_then(|n| n.parse::<u8>().ok())
                .filter(|n| (1..=24).contains(n));
            let Some(n) = n else {
                bail!("Invalid shortcut {value:?}")
            };
            KeyCode::F(n)
        }
    };
    Ok(normalize(code, modifiers))
}

#[derive(Clone)]
pub struct Keys {
    bindings: BTreeMap<Action, Vec<(String, Binding)>>,
    digits: String,
    alphabet: String,
    prefixes: String,
    /// The digits and first letters of hints on the overview's board, which
    /// takes its own keys too.
    board_digits: String,
    board_prefixes: String,
}

impl Default for Keys {
    fn default() -> Self {
        let mut keys = Self {
            bindings: DEFAULTS
                .iter()
                .map(|(action, _, keys)| {
                    (
                        *action,
                        keys.iter()
                            .map(|key| (key.to_string(), parse(key).unwrap()))
                            .collect(),
                    )
                })
                .collect(),
            digits: "0123456789".into(),
            alphabet: "abcdefghijklmnopqrstuvwxyz".into(),
            prefixes: String::new(),
            board_digits: String::new(),
            board_prefixes: String::new(),
        };
        keys.validate().expect("Valid default shortcuts");
        keys
    }
}

impl<'de> Deserialize<'de> for Keys {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Overrides {
            jump_digits: Option<String>,
            jump_alphabet: Option<String>,
            #[serde(flatten)]
            bindings: BTreeMap<Action, Vec<String>>,
        }
        let overrides = Overrides::deserialize(deserializer)?;
        let mut keys = Self::default();
        if let Some(digits) = overrides.jump_digits {
            keys.digits = digits;
        }
        if let Some(alphabet) = overrides.jump_alphabet {
            keys.alphabet = alphabet;
        }
        // A pre-existing custom binding wins over the new scheduling default.
        if !overrides.bindings.contains_key(&Action::Schedule)
            && overrides
                .bindings
                .values()
                .flatten()
                .any(|value| parse(value).ok() == parse("s").ok())
        {
            keys.bindings.insert(Action::Schedule, Vec::new());
        }
        // Preserve an existing explicit use of the newly introduced shortcut.
        if !overrides.bindings.contains_key(&Action::NewSession)
            && overrides
                .bindings
                .values()
                .flatten()
                .any(|value| parse(value).ok() == parse("N").ok())
        {
            keys.bindings.insert(Action::NewSession, Vec::new());
        }
        if !overrides.bindings.contains_key(&Action::Tasks)
            && overrides
                .bindings
                .values()
                .flatten()
                .any(|value| parse(value).ok() == parse("p").ok())
        {
            keys.bindings.insert(Action::Tasks, Vec::new());
        }
        if !overrides.bindings.contains_key(&Action::Calendar)
            && overrides
                .bindings
                .values()
                .flatten()
                .any(|value| parse(value).ok() == parse("C").ok())
        {
            keys.bindings.insert(Action::Calendar, Vec::new());
        }
        if !overrides.bindings.contains_key(&Action::Stop)
            && overrides
                .bindings
                .values()
                .flatten()
                .any(|value| parse(value).ok() == parse("S").ok())
        {
            keys.bindings.insert(Action::Stop, Vec::new());
        }
        if !overrides.bindings.contains_key(&Action::FocusMaster)
            && overrides
                .bindings
                .values()
                .flatten()
                .any(|value| parse(value).ok() == parse("Alt+A").ok())
        {
            keys.bindings.insert(Action::FocusMaster, Vec::new());
        }
        if !overrides.bindings.contains_key(&Action::Keep)
            && overrides
                .bindings
                .iter()
                .filter(|(bound, _)| !BOARD.contains(bound))
                .flat_map(|(_, values)| values)
                .any(|value| parse(value).ok() == parse("P").ok())
        {
            keys.bindings.insert(Action::Keep, Vec::new());
        }
        if !overrides.bindings.contains_key(&Action::Mute)
            && overrides
                .bindings
                .iter()
                .filter(|(bound, _)| !BOARD.contains(bound))
                .flat_map(|(_, values)| values)
                .any(|value| parse(value).ok() == parse("d").ok())
        {
            keys.bindings.insert(Action::Mute, Vec::new());
        }
        // The team keys yield to a tree action already bound to theirs; the
        // board's own keys share them.
        for (action, key) in [
            (Action::Absorb, "m"),
            (Action::Release, "M"),
            (Action::TeamChoice, "E"),
            (Action::Trust, "A"),
        ] {
            if !overrides.bindings.contains_key(&action)
                && overrides
                    .bindings
                    .iter()
                    .filter(|(bound, _)| !BOARD.contains(bound))
                    .flat_map(|(_, values)| values)
                    .any(|value| parse(value).ok() == parse(key).ok())
            {
                keys.bindings.insert(action, Vec::new());
            }
        }
        for (action, values) in overrides.bindings {
            let values = values
                .into_iter()
                .map(|value| {
                    let binding = parse(&value).map_err(D::Error::custom)?;
                    Ok((value, binding))
                })
                .collect::<Result<Vec<_>, D::Error>>()?;
            keys.bindings.insert(action, values);
        }
        keys.validate().map_err(D::Error::custom)?;
        Ok(keys)
    }
}

impl Keys {
    fn validate(&mut self) -> Result<()> {
        ensure!(
            !self.bindings[&Action::PreviewExit].is_empty(),
            "keys.preview_exit needs at least one shortcut"
        );
        let mut seen = std::collections::HashMap::new();
        for (action, values) in self
            .bindings
            .iter()
            .filter(|(action, _)| !BOARD.contains(action))
        {
            for (label, binding) in values {
                if let Some(previous) = seen.insert(binding, action) {
                    bail!(
                        "Shortcut {label:?} is bound to both keys.{} and keys.{}; override one with [] or another key",
                        previous.key(),
                        action.key()
                    );
                }
            }
        }
        let mut board: std::collections::HashMap<&Binding, &Action> = seen
            .iter()
            .filter(|(_, action)| SHARED.contains(action))
            .map(|(binding, action)| (*binding, *action))
            .collect();
        for action in BOARD {
            for (label, binding) in &self.bindings[action] {
                if let Some(previous) = board.insert(binding, action) {
                    bail!(
                        "Shortcut {label:?} is bound to both keys.{} and keys.{}, which the overview both takes; override one with [] or another key",
                        previous.key(),
                        action.key()
                    );
                }
            }
        }
        ensure!(
            self.digits.bytes().all(|c| c.is_ascii_digit()),
            "keys.jump_digits must contain only ASCII digits"
        );
        ensure!(
            !self.alphabet.is_empty() && self.alphabet.bytes().all(|c| c.is_ascii_lowercase()),
            "keys.jump_alphabet must contain lowercase ASCII letters"
        );
        for characters in [&self.digits, &self.alphabet] {
            ensure!(
                characters.bytes().collect::<HashSet<_>>().len() == characters.len(),
                "Jump characters must be unique"
            );
        }
        let reserved = |c| {
            seen.contains_key(&Binding {
                code: KeyCode::Char(c),
                modifiers: KeyModifiers::empty(),
            })
        };
        ensure!(
            !self.digits.chars().any(reserved),
            "A shortcut collides with keys.jump_digits; remove that digit from the jump set"
        );
        self.alphabet.retain(|c| {
            let binding = Binding {
                code: KeyCode::Char(c),
                modifiers: KeyModifiers::empty(),
            };
            !matches!(
                seen.get(&binding),
                Some(Action::Abort | Action::Cancel | Action::Backspace | Action::ClearInput)
            )
        });
        self.prefixes = self.alphabet.chars().filter(|c| !reserved(*c)).collect();
        let taken = |c| {
            board.contains_key(&Binding {
                code: KeyCode::Char(c),
                modifiers: KeyModifiers::empty(),
            })
        };
        self.board_digits = self.digits.chars().filter(|c| !taken(*c)).collect();
        self.board_prefixes = self.alphabet.chars().filter(|c| !taken(*c)).collect();
        ensure!(
            !self.prefixes.is_empty(),
            "Leave at least one jump letter unbound for hint prefixes"
        );
        // A one-letter suffix alphabet cannot provide unique labels for a tall list.
        ensure!(
            self.alphabet.len() >= 2,
            "keys.jump_alphabet needs at least two letters"
        );
        Ok(())
    }

    /// The tree's action for a key; the overview's own keys never count.
    pub fn action(&self, event: KeyEvent) -> Option<Action> {
        self.find(event, |action| !BOARD.contains(&action))
    }

    /// The overview's action for a key: its own first, then the tree's
    /// actions it shares.
    pub fn board_action(&self, event: KeyEvent) -> Option<Action> {
        self.find(event, |action| BOARD.contains(&action))
            .or_else(|| self.find(event, |action| SHARED.contains(&action)))
    }

    fn find(&self, event: KeyEvent, wanted: impl Fn(Action) -> bool) -> Option<Action> {
        let key = normalize(event.code, event.modifiers);
        self.bindings
            .iter()
            .filter(|(action, _)| wanted(**action))
            .find(|(_, values)| values.iter().any(|(_, value)| value == &key))
            .map(|(action, _)| *action)
    }

    pub fn label(&self, action: Action) -> String {
        self.bindings[&action]
            .iter()
            .map(|(label, _)| label.as_str())
            .collect::<Vec<_>>()
            .join("/")
    }

    /// The first of `action`'s keys, for a hint with little room.
    pub fn first_label(&self, action: Action) -> String {
        self.bindings[&action]
            .first()
            .map(|(label, _)| label.clone())
            .unwrap_or_default()
    }

    /// The keys for `action` that still act while text is typed: every one
    /// but a plain character, which types itself.
    pub fn typing_label(&self, action: Action) -> String {
        self.bindings[&action]
            .iter()
            .filter(|(_, key)| {
                !matches!(key.code, KeyCode::Char(_))
                    || key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            })
            .map(|(label, _)| label.as_str())
            .collect::<Vec<_>>()
            .join("/")
    }

    /// Help grouped by purpose: each section's title and its keys with descriptions.
    pub fn sections(&self) -> Vec<(&'static str, Vec<(String, &'static str)>)> {
        const SECTIONS: &[(&str, &[Action])] = &[
            (
                "Navigate",
                &[
                    Down,
                    Up,
                    Collapse,
                    Expand,
                    NextProject,
                    PreviousProject,
                    PageDown,
                    PageUp,
                    First,
                    Last,
                    Confirm,
                    Search,
                    Jump,
                    FocusHistory,
                    FocusMaster,
                ],
            ),
            ("Create", &[NewAgent, NewSession, Schedule, Tasks, Calendar]),
            (
                "View",
                &[
                    Overview,
                    CycleView,
                    Attention,
                    Exited,
                    Sort,
                    Reverse,
                    ExpandAll,
                    CollapseAll,
                    ToggleBranch,
                ],
            ),
            (
                "Preview",
                &[
                    Preview,
                    PreviewEnter,
                    PreviewExit,
                    PreviewUp,
                    PreviewDown,
                    PreviewLeft,
                    PreviewRight,
                    PreviewFollow,
                ],
            ),
            (
                "Manage",
                &[
                    Tag,
                    TagAll,
                    ClearTags,
                    Close,
                    CloseTagged,
                    Stop,
                    Rename,
                    Absorb,
                    Release,
                    Mute,
                    Keep,
                    TeamChoice,
                    Trust,
                    Native,
                ],
            ),
            ("Overview", BOARD),
            (
                "General",
                &[Cancel, Backspace, ClearInput, Help, Quit, Abort],
            ),
        ];
        SECTIONS
            .iter()
            .map(|(title, actions)| {
                let rows = actions
                    .iter()
                    .map(|action| {
                        let label = self.label(*action);
                        let description = description(*action);
                        (
                            if label.is_empty() {
                                "(unbound)".to_owned()
                            } else {
                                label
                            },
                            description,
                        )
                    })
                    .collect();
                (*title, rows)
            })
            .collect()
    }

    pub fn hint(&self, index: usize, count: usize) -> String {
        hint(&self.digits, &self.prefixes, &self.alphabet, index, count)
    }

    /// A hint on the overview's board, whose own keys start none; empty
    /// when every letter is a board key and the digits ran out.
    pub fn board_hint(&self, index: usize, count: usize) -> String {
        hint(
            &self.board_digits,
            &self.board_prefixes,
            &self.alphabet,
            index,
            count,
        )
    }
}

/// The `index`th of `count` hints: a digit each, then a prefix letter and
/// as many letters as the rest need.
fn hint(digits: &str, prefixes: &str, alphabet: &str, index: usize, count: usize) -> String {
    if index < digits.len() {
        return digits[index..index + 1].to_owned();
    }
    if prefixes.is_empty() {
        return String::new();
    }
    let n = index - digits.len();
    let mut suffix_len = 1;
    let mut capacity = alphabet.len();
    while count.saturating_sub(digits.len()) > prefixes.len() * capacity {
        suffix_len += 1;
        capacity *= alphabet.len();
    }
    let mut label = vec![alphabet.as_bytes()[0]; suffix_len + 1];
    label[0] = prefixes.as_bytes()[n / capacity];
    let mut remaining = n % capacity;
    for letter in label[1..].iter_mut().rev() {
        *letter = alphabet.as_bytes()[remaining % alphabet.len()];
        remaining /= alphabet.len();
    }
    String::from_utf8(label).expect("ASCII jump hint")
}

#[cfg(test)]
mod tests;
