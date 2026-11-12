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
mod tests {
    use super::*;
    #[test]
    fn keep_defaults_to_capital_p_in_the_tree_and_yields_to_a_custom_p() {
        let keys = Keys::default();
        let p = KeyEvent::new(KeyCode::Char('P'), KeyModifiers::SHIFT);
        assert_eq!(keys.action(p), Some(Action::Keep));
        assert_eq!(keys.label(Action::Keep), "P");
        let keys: Keys = toml::from_str("tasks = ['P']").unwrap();
        assert_eq!(keys.label(Action::Keep), "");
        assert_eq!(keys.action(p), Some(Action::Tasks));
        let keys: Keys = toml::from_str("keep = ['Ctrl+k']").unwrap();
        assert_eq!(keys.label(Action::Keep), "Ctrl+k");
        assert!(
            Keys::default()
                .sections()
                .iter()
                .any(|(title, rows)| *title == "Manage"
                    && rows.iter().any(|(keys, _)| keys == "P"))
        );
    }

    #[test]
    fn mute_defaults_to_d_acts_on_the_board_and_yields_to_a_custom_d() {
        let keys = Keys::default();
        let d = KeyEvent::new(KeyCode::Char('d'), KeyModifiers::empty());
        assert_eq!(keys.action(d), Some(Action::Mute));
        assert_eq!(keys.board_action(d), Some(Action::Mute));
        assert!(!keys.prefixes.contains('d'));
        let keys: Keys = toml::from_str("down = ['d']").unwrap();
        assert_eq!(keys.label(Action::Mute), "");
        assert_eq!(keys.action(d), Some(Action::Down));
        let keys: Keys = toml::from_str("mute = ['Ctrl+m']").unwrap();
        assert_eq!(keys.label(Action::Mute), "Ctrl+m");
        assert!(keys.prefixes.contains('d'));
        assert!(
            Keys::default()
                .sections()
                .iter()
                .any(|(title, rows)| *title == "Manage" && rows.iter().any(|(key, _)| key == "d"))
        );
    }

    #[test]
    fn focus_master_normalizes_shift_and_remains_rebindable() {
        let keys = Keys::default();
        for (character, modifiers) in [
            ('A', KeyModifiers::ALT),
            ('A', KeyModifiers::ALT | KeyModifiers::SHIFT),
            ('a', KeyModifiers::ALT | KeyModifiers::SHIFT),
        ] {
            assert_eq!(
                keys.action(KeyEvent::new(KeyCode::Char(character), modifiers)),
                Some(Action::FocusMaster)
            );
        }
        assert_eq!(
            keys.action(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::ALT)),
            None
        );
        let keys: Keys = toml::from_str("focus_master = ['Alt+m']").unwrap();
        assert_eq!(keys.label(Action::FocusMaster), "Alt+m");
        assert_eq!(
            keys.action(KeyEvent::new(KeyCode::Char('A'), KeyModifiers::ALT)),
            None
        );
        assert_eq!(
            keys.action(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::ALT)),
            Some(Action::FocusMaster)
        );
        let legacy: Keys = toml::from_str("down = ['Alt+Shift+a']").unwrap();
        assert_eq!(legacy.label(Action::FocusMaster), "");
    }

    #[test]
    fn new_session_is_distinct_configurable_and_reserved_from_hints() {
        let defaults = Keys::default();
        assert_eq!(
            defaults.action(KeyEvent::new(KeyCode::Char('N'), KeyModifiers::empty())),
            Some(Action::NewSession)
        );
        assert_eq!(
            defaults.action(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::empty())),
            Some(Action::NewAgent)
        );
        let keys: Keys = toml::from_str("new_session = ['y']").unwrap();
        assert_eq!(keys.label(Action::NewSession), "y");
        assert!(
            keys.sections()
                .into_iter()
                .flat_map(|(_, rows)| rows)
                .any(|(key, description)| key == "y"
                    && description == "Create and open an ordinary tmux session")
        );
        assert!((10..1000).all(|i| !keys.hint(i, 1000).starts_with('y')));
        let legacy: Keys = toml::from_str("down = ['N']").unwrap();
        assert_eq!(legacy.label(Action::NewSession), "");
        assert_eq!(
            legacy.action(KeyEvent::new(KeyCode::Char('N'), KeyModifiers::empty())),
            Some(Action::Down)
        );
    }

    #[test]
    fn help_sections_list_every_action_once() {
        let keys = Keys::default();
        let listed: Vec<&str> = keys
            .sections()
            .into_iter()
            .flat_map(|(_, rows)| rows.into_iter().map(|(_, description)| description))
            .collect();
        assert_eq!(listed.len(), DEFAULTS.len());
        for (_, description, _) in DEFAULTS {
            assert_eq!(
                listed.iter().filter(|d| *d == description).count(),
                1,
                "{description}"
            );
        }
    }

    #[test]
    fn team_keys_act_in_the_tree_only_and_yield_to_a_custom_binding() {
        let keys = Keys::default();
        let char = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::empty());
        assert_eq!(keys.action(char('m')), Some(Action::Absorb));
        assert_eq!(keys.action(char('M')), Some(Action::Release));
        assert_eq!(keys.board_action(char('M')), Some(Action::MoveFrame));
        assert!((10..1000).all(|i| !keys.hint(i, 1000).starts_with('m')));
        // The example config's board keys keep the tree's.
        let keys: Keys = toml::from_str("move_window = ['m']\nmove_frame = ['M']").unwrap();
        assert_eq!(keys.label(Action::Absorb), "m");
        assert_eq!(keys.label(Action::Release), "M");
        // A tree action already on m or M keeps it.
        let legacy: Keys = toml::from_str("search = ['m']\npreview = ['M']").unwrap();
        assert_eq!(legacy.label(Action::Absorb), "");
        assert_eq!(legacy.label(Action::Release), "");
        assert_eq!(legacy.action(char('m')), Some(Action::Search));
        let keys: Keys = toml::from_str("absorb = ['A']\nrelease = []").unwrap();
        assert_eq!(keys.action(char('A')), Some(Action::Absorb));
        assert_eq!(keys.action(char('M')), None);
    }

    #[test]
    fn team_choice_defaults_to_capital_e_in_the_tree_and_yields_to_a_custom_e() {
        let keys = Keys::default();
        let e = KeyEvent::new(KeyCode::Char('E'), KeyModifiers::SHIFT);
        assert_eq!(keys.action(e), Some(Action::TeamChoice));
        assert_eq!(keys.board_action(e), None);
        assert_eq!(Action::TeamChoice.key(), "team_choice");
        // A capital never starts a hint; the lowercase e stays the exited key.
        assert_eq!(
            keys.action(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::empty())),
            Some(Action::Exited)
        );
        let legacy: Keys = toml::from_str("down = ['E']").unwrap();
        assert_eq!(legacy.label(Action::TeamChoice), "");
        assert_eq!(legacy.action(e), Some(Action::Down));
        let keys: Keys = toml::from_str("team_choice = ['Ctrl+e']").unwrap();
        assert_eq!(keys.label(Action::TeamChoice), "Ctrl+e");
        assert!(
            Keys::default()
                .sections()
                .iter()
                .any(|(title, rows)| *title == "Manage" && rows.iter().any(|(key, _)| key == "E"))
        );
    }

    #[test]
    fn stop_default_yields_to_an_existing_custom_s() {
        let legacy: Keys = toml::from_str("down = ['S']").unwrap();
        assert_eq!(legacy.label(Action::Stop), "");
        assert_eq!(Keys::default().label(Action::Stop), "S");
    }

    #[test]
    fn tasks_default_yields_to_an_existing_custom_p() {
        let defaults = Keys::default();
        assert_eq!(
            defaults.action(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::empty())),
            Some(Action::Tasks)
        );
        assert!((10..1000).all(|i| !defaults.hint(i, 1000).starts_with('p')));
        let legacy: Keys = toml::from_str("down = ['p']").unwrap();
        assert_eq!(legacy.label(Action::Tasks), "");
        assert_eq!(
            legacy.action(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::empty())),
            Some(Action::Down)
        );
    }

    #[test]
    fn board_hints_skip_the_overviews_own_keys() {
        let keys = Keys::default();
        let labels: Vec<_> = (0..400).map(|i| keys.board_hint(i, 400)).collect();
        assert_eq!(labels[0], "0");
        assert_eq!(labels[10], "baa");
        assert_eq!(
            labels.iter().collect::<HashSet<_>>().len(),
            labels.len(),
            "unique"
        );
        for label in &labels[10..] {
            let first = label.chars().next().unwrap();
            let key = KeyEvent::new(KeyCode::Char(first), KeyModifiers::empty());
            assert_eq!(keys.board_action(key), None, "{label}");
        }
        // A tree key the board leaves alone may start a board hint.
        assert!(keys.board_prefixes.contains('n') && !keys.board_prefixes.contains('m'));
        // With every letter the board's, only digits are hints.
        let keys: Keys = toml::from_str("jump_alphabet = 'ab'\nmove_window = ['b']").unwrap();
        assert_eq!(keys.board_hint(3, 20), "3");
        assert_eq!(keys.board_hint(10, 20), "");
    }

    #[test]
    fn remapping_reserves_hints_and_rejects_collisions() {
        let keys: Keys =
            toml::from_str("down = ['n']\nnew_agent = []\njump_digits = '1234567890'").unwrap();
        assert_eq!(
            keys.action(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::empty())),
            Some(Action::Down)
        );
        assert_eq!(
            keys.action(KeyEvent::new(KeyCode::Char('j'), KeyModifiers::empty())),
            None
        );
        assert_eq!(keys.hint(0, 40), "1");
        for i in 10..1000 {
            assert!(!keys.hint(i, 1000).starts_with('n'));
        }
        assert!(toml::from_str::<Keys>("down = ['k']").is_err());
        // The error names the actions as the config does.
        let Err(error) = toml::from_str::<Keys>("overview = ['c']") else {
            panic!("a shortcut bound twice was accepted");
        };
        let error = error.to_string();
        assert!(
            error.contains("keys.overview and keys.cycle_view"),
            "{error}"
        );
        assert!(toml::from_str::<Keys>("down = ['1']").is_err());
        assert!(toml::from_str::<Keys>("typo = ['n']").is_err());
        assert!(toml::from_str::<Keys>("down = ['Control+Nope']").is_err());
        assert!(toml::from_str::<Keys>("jump_alphabet = 'aa'").is_err());
        let keys: Keys = toml::from_str("cancel = ['h']\ncollapse = ['Left']").unwrap();
        assert!((0..1000).all(|i| !keys.hint(i, 1000).contains('h')));
        let keys: Keys = toml::from_str("down = []").unwrap();
        assert_eq!(keys.label(Action::Down), "");
    }

    #[test]
    fn board_keys_share_tree_keys_without_reserving_hints() {
        let keys = Keys::default();
        let char = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::empty());
        // + expands every branch in the tree and zooms in on the board.
        assert_eq!(keys.action(char('+')), Some(Action::ExpandAll));
        assert_eq!(keys.board_action(char('+')), Some(Action::ZoomIn));
        // m makes a manager in the tree and moves a window on the board.
        assert_eq!(keys.action(char('m')), Some(Action::Absorb));
        assert_eq!(keys.board_action(char('m')), Some(Action::MoveWindow));
        // The board takes the tree's shared keys as they are.
        assert_eq!(keys.board_action(char('j')), Some(Action::Down));
        assert_eq!(keys.board_action(char('x')), Some(Action::Close));
        assert_eq!(
            keys.board_action(KeyEvent::new(KeyCode::Left, KeyModifiers::SHIFT)),
            Some(Action::PanLeft)
        );
        // Tree-only keys mean nothing on the board.
        assert_eq!(keys.board_action(char('/')), None);
        // Board letters the tree leaves alone stay hint prefixes there.
        for letter in ['u', 'z', 'o', 'i', 'a'] {
            assert!(keys.prefixes.contains(letter), "{letter}");
        }
        // A board key may reuse a tree-only key, never one the board shares.
        let keys: Keys = toml::from_str("move_window = ['/']").unwrap();
        assert_eq!(keys.board_action(char('/')), Some(Action::MoveWindow));
        assert_eq!(keys.action(char('/')), Some(Action::Search));
        let Err(error) = toml::from_str::<Keys>("move_window = ['x']") else {
            panic!("a board key took the board's close");
        };
        assert!(
            error
                .to_string()
                .contains("keys.close and keys.move_window"),
            "{error}"
        );
        assert!(toml::from_str::<Keys>("undo = ['z']").is_err());
    }

    #[test]
    fn the_actions_menu_key_opens_on_the_board_only_and_is_configurable() {
        let keys = Keys::default();
        let plain = |code| KeyEvent::new(code, KeyModifiers::empty());
        for event in [
            plain(KeyCode::Char('a')),
            plain(KeyCode::Menu),
            KeyEvent::new(KeyCode::F(10), KeyModifiers::SHIFT),
        ] {
            assert_eq!(keys.board_action(event), Some(Action::Actions), "{event:?}");
            assert_eq!(keys.action(event), None, "{event:?}");
        }
        assert_eq!(keys.label(Action::Actions), "a/Menu/Shift+F10");
        assert_eq!(keys.board_action(plain(KeyCode::F(10))), None);
        // `a` still starts tree hints; the board takes the tree's rename.
        assert!(keys.prefixes.contains('a'));
        assert_eq!(
            keys.board_action(plain(KeyCode::Char('R'))),
            Some(Action::Rename)
        );
        // Interrupt has no key until one is configured.
        assert_eq!(keys.label(Action::Interrupt), "");
        let keys: Keys = toml::from_str("actions = ['F2']\ninterrupt = ['I']").unwrap();
        assert_eq!(
            keys.board_action(plain(KeyCode::F(2))),
            Some(Action::Actions)
        );
        assert_eq!(keys.board_action(plain(KeyCode::Char('a'))), None);
        assert_eq!(
            keys.board_action(plain(KeyCode::Char('I'))),
            Some(Action::Interrupt)
        );
        // It never takes a key the overview already acts on.
        for taken in ["x", "R", "i"] {
            assert!(
                toml::from_str::<Keys>(&format!("actions = ['{taken}']")).is_err(),
                "{taken}"
            );
        }
    }

    #[test]
    fn the_project_color_key_reuses_the_trees_view_key_on_the_board_only() {
        let keys = Keys::default();
        let c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::empty());
        // c cycles the tree's view and colors the board's project.
        assert_eq!(keys.action(c), Some(Action::CycleView));
        assert_eq!(keys.board_action(c), Some(Action::ProjectColor));
        assert_eq!(keys.label(Action::ProjectColor), "c");
        assert!(
            keys.sections()
                .into_iter()
                .any(|(title, rows)| title == "Overview" && rows.iter().any(|(key, _)| key == "c"))
        );
        let keys: Keys = toml::from_str("project_color = ['F3']").unwrap();
        assert_eq!(
            keys.board_action(KeyEvent::new(KeyCode::F(3), KeyModifiers::empty())),
            Some(Action::ProjectColor)
        );
        assert_eq!(keys.board_action(c), None);
        // It never takes a key the overview already acts on.
        for taken in ["a", "m", "x", "Enter"] {
            assert!(
                toml::from_str::<Keys>(&format!("project_color = ['{taken}']")).is_err(),
                "{taken}"
            );
        }
    }

    #[test]
    fn terminal_shift_encodings_match_without_ignoring_other_modifiers() {
        let keys = Keys::default();
        for event in [
            KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT),
            KeyEvent::new(KeyCode::Tab, KeyModifiers::SHIFT),
        ] {
            assert_eq!(keys.action(event), Some(Action::PreviousProject));
        }
        assert_eq!(
            keys.action(KeyEvent::new(KeyCode::Char('?'), KeyModifiers::SHIFT)),
            Some(Action::Help)
        );
        assert_eq!(
            keys.action(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL)),
            Some(Action::ClearTags)
        );
        assert_eq!(
            keys.action(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::ALT)),
            Some(Action::PreviewExit)
        );
        assert_eq!(
            keys.action(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT)),
            Some(Action::PreviewEnter)
        );
        assert_eq!(
            keys.action(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL)),
            None
        );
    }
}
