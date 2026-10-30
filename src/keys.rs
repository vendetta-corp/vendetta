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
    Collapse: "Collapse / move to parent" => ["Left", "h"],
    Expand: "Expand / move to child" => ["Right", "l"],
    Confirm: "Open selection / restore exited session / confirm input" => ["Enter"],
    Cancel: "Cancel / clear search and filters; shows every project" => ["Esc"],
    Backspace: "Delete the previous input character" => ["Backspace"],
    ClearInput: "Clear the text being typed" => ["Ctrl+u"],
    NextProject: "Next project (session)" => ["Tab"],
    PreviousProject: "Previous project (session)" => ["Shift+Tab"],
    PageDown: "Page down" => ["PageDown"],
    PageUp: "Page up" => ["PageUp"],
    First: "First row" => ["Home"],
    FocusHistory: "Switch between tree and activity history" => ["g"],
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
    Overview: "Overview: what needs you, runs, ended, and comes up" => ["w", "Alt+w"],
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
    Exited: "Hide or show exited conversations; remembered" => ["e"],
    Sort: "Cycle sort" => ["O"],
    Reverse: "Reverse sort" => ["r"],
    Tag: "Tag selected row" => ["t"],
    TagAll: "Tag all visible rows" => ["T"],
    ClearTags: "Clear tags" => ["Ctrl+t"],
    Close: "Close tree selection / delete exited history" => ["x"],
    CloseTagged: "Close the tagged rows" => ["X"],
    Stop: "Stop the selected or tagged agents; conversations stay restorable" => ["S"],
    Rename: "Rename the selected agent, or a session, tab, or pane title" => ["R"],
    Native: "Open native tmux chooser" => ["b"],
    Quit: "Close chooser / return from help" => ["q"],
    Abort: "Close chooser from any mode" => ["Ctrl+c"],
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
        for (action, values) in &self.bindings {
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

    pub fn action(&self, event: KeyEvent) -> Option<Action> {
        let key = normalize(event.code, event.modifiers);
        self.bindings
            .iter()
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
        use Action::*;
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
                    Native,
                ],
            ),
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
                        let description = DEFAULTS
                            .iter()
                            .find(|(a, _, _)| a == action)
                            .map_or("", |(_, description, _)| *description);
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
        if index < self.digits.len() {
            return self.digits[index..index + 1].to_owned();
        }
        let n = index - self.digits.len();
        let mut suffix_len = 1;
        let mut capacity = self.alphabet.len();
        while count.saturating_sub(self.digits.len()) > self.prefixes.len() * capacity {
            suffix_len += 1;
            capacity *= self.alphabet.len();
        }
        let mut label = vec![self.alphabet.as_bytes()[0]; suffix_len + 1];
        label[0] = self.prefixes.as_bytes()[n / capacity];
        let mut remaining = n % capacity;
        for letter in label[1..].iter_mut().rev() {
            *letter = self.alphabet.as_bytes()[remaining % self.alphabet.len()];
            remaining /= self.alphabet.len();
        }
        String::from_utf8(label).expect("ASCII jump hint")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
