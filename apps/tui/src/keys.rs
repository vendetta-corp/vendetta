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
    Switcher: "Jump to any agent or project by name" => ["Ctrl+k"],
    OtherPlace: "On a member in another project than its manager: from its own project to its manager, from beneath its manager to its own project" => ["'"],
    Help: "Show shortcuts / return" => ["?"],
    Schedule: "Schedules; new for the selection" => ["s"],
    Tasks: "Personal tasks" => ["p"],
    Calendar: "Personal tasks on a week calendar" => ["C"],
    Overview: "Overview: the agents by what they need from you, and the plugins' other pages" => ["w", "Alt+w"],
    Chats: "Switch between the agents and the chats, as the apps show them" => ["Ctrl+g"],
    MarkRead: "Mark the selected agent's chat as read" => ["Alt+r"],
    MarkAllRead: "Mark every chat as read" => ["Alt+R"],
    ByState: "Show the agents by what they need from you (needs you, review, working), or return to the projects" => ["U"],
    Peek: "Peek at the selected agent's question or approval and answer it in place with 1-9" => ["K"],
    ApproveTagged: "Allow the tagged agents' open approvals once, after listing them" => ["B"],
    NextWaiting: "The next agent needing you: a question, an approval or a usage limit, then unread replies" => ["Alt+Shift+Down"],
    PreviousWaiting: "The previous agent needing you" => ["Alt+Shift+Up"],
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
    PreviewChat: "Show the selected agent's chat or its terminal in the preview" => ["Alt+v"],
    CycleView: "Cycle all / agents / each provider" => ["c"],
    Attention: "Toggle needs-you filter" => ["!"],
    Exited: "Hide or show exited conversations; remembered" => ["e"],
    Sort: "Cycle sort" => ["O"],
    Reverse: "Reverse sort" => ["r"],
    Tag: "Tag selected row" => ["t"],
    TagAll: "Tag all visible rows" => ["T"],
    ClearTags: "Clear tags" => ["Ctrl+t"],
    Close: "Close tree selection / delete exited history" => ["x"],
    CloseTagged: "Close the tagged rows" => ["X"],
    Stop: "Stop the selected or tagged agents, or force stop one a Stop did not end; conversations stay restorable" => ["S"],
    Restart: "Restart the selected agent on the installed build of its harness; its conversation resumes" => ["Ctrl+r"],
    SwitchHeadless: "Switch the selected agent between headless and a terminal; its conversation goes on" => ["H"],
    Rename: "Rename the selected agent, or a session, tab, or pane title" => ["R"],
    Absorb: "Make the selected agent the manager of the tagged agents" => ["m"],
    Release: "Release the selected or tagged agents from their manager; a manager's team dissolves" => ["M"],
    Mute: "Mute or unmute the selected or tagged agents; muted, only their own alerts and timers reach you" => ["d"],
    Keep: "Keep the selected or tagged conversations, or stop keeping them; auto-delete never deletes a kept one" => ["P"],
    Pin: "Pin or unpin the selected agent or project; pinned ones list first, on every device" => ["*"],
    TeamChoice: "Team model & effort: what the selected manager's new agents run on, by provider" => ["E"],
    EditProject: "Edit the selected project: its name, colour, and default place" => ["Y"],
    Trust: "Trust the selected project's vendetta.toml, approve what it added, or stop trusting it, after a confirmation listing what it runs" => ["A"],
    Native: "Open native tmux chooser" => ["b"],
    Quit: "Close chooser / return from help" => ["q"],
    Abort: "Close chooser from any mode" => ["Ctrl+c"],
    Prompt: "Send the selected agent a message" => ["i"],
    Actions: "The selected card's actions menu; right-click opens it too" => ["a", "Menu", "Shift+F10"],
    OpenChat: "Open the selected agent's chat, or the chat a page's row names" => ["o"],
    Interrupt: "Interrupt the selected agent's running turn" => ["Ctrl+x"],
    ProjectColor: "Choose the selected card's project color" => ["c"],
    Filter: "Narrow the page by its filters" => ["f"],
    Switch: "Flip the page's switch: on the Overview, all agents or top level" => ["t"],
    Mark: "Mark the selected diff line or file for its agent; again on a line, write the note" => ["m"],
    SendMarks: "Send the page's marks to its agent, with a message" => ["M"],
    GoToPage: "Then a plugin page's letter, as in Chats: open that page" => ["g"],
    NextFile: "The next file of a diff" => ["]"],
    PreviousFile: "The previous file of a diff" => ["["],
}

use Action::*;

/// Keys only the overview's pages take. They may share a key with a tree
/// action, never with one another or with the tree actions the pages also
/// take, and never reserve hint letters.
const PAGE: &[Action] = &[
    Prompt,
    Actions,
    Interrupt,
    ProjectColor,
    Filter,
    Switch,
    Mark,
    SendMarks,
    GoToPage,
    NextFile,
    PreviousFile,
];

/// The tree's actions the overview takes too.
const SHARED: &[Action] = &[
    OpenChat,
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
    FocusMaster,
    Help,
    Overview,
    Search,
    ToggleBranch,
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

/// A key without Ctrl or Alt: one that types, or a plain command key.
pub(crate) fn plain(key: &KeyEvent) -> bool {
    !key.modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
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
    /// The Chats view's keys, `[tui.keys.chat]` by the apps' action IDs.
    pub(crate) chat: crate::chat::keymap::ChatKeys,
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
            chat: crate::chat::keymap::ChatKeys::default(),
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
            #[serde(default)]
            chat: BTreeMap<String, Vec<String>>,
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
        keys.chat =
            crate::chat::keymap::ChatKeys::new(&overrides.chat).map_err(D::Error::custom)?;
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
        if !overrides.bindings.contains_key(&Action::Restart)
            && overrides
                .bindings
                .values()
                .flatten()
                .any(|value| parse(value).ok() == parse("Ctrl+r").ok())
        {
            keys.bindings.insert(Action::Restart, Vec::new());
        }
        if !overrides.bindings.contains_key(&Action::SwitchHeadless)
            && overrides
                .bindings
                .values()
                .flatten()
                .any(|value| parse(value).ok() == parse("H").ok())
        {
            keys.bindings.insert(Action::SwitchHeadless, Vec::new());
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
        if !overrides.bindings.contains_key(&Action::Switcher)
            && overrides
                .bindings
                .values()
                .flatten()
                .any(|value| parse(value).ok() == parse("Ctrl+k").ok())
        {
            keys.bindings.insert(Action::Switcher, Vec::new());
        }
        // The view switch and the agent's chat yield to a binding the owner already has on their keys.
        for (action, key) in [(Action::Chats, "Ctrl+g"), (Action::OpenChat, "o")] {
            if !overrides.bindings.contains_key(&action)
                && overrides
                    .bindings
                    .iter()
                    .filter(|(bound, _)| !PAGE.contains(bound))
                    .flat_map(|(_, values)| values)
                    .any(|value| parse(value).ok() == parse(key).ok())
            {
                keys.bindings.insert(action, Vec::new());
            }
        }
        if !overrides.bindings.contains_key(&Action::Keep)
            && overrides
                .bindings
                .iter()
                .filter(|(bound, _)| !PAGE.contains(bound))
                .flat_map(|(_, values)| values)
                .any(|value| parse(value).ok() == parse("P").ok())
        {
            keys.bindings.insert(Action::Keep, Vec::new());
        }
        if !overrides.bindings.contains_key(&Action::Mute)
            && overrides
                .bindings
                .iter()
                .filter(|(bound, _)| !PAGE.contains(bound))
                .flat_map(|(_, values)| values)
                .any(|value| parse(value).ok() == parse("d").ok())
        {
            keys.bindings.insert(Action::Mute, Vec::new());
        }
        // The pages' newer keys yield to another page action, or one the
        // pages share, already bound to theirs.
        for (action, key) in [
            (Action::Mark, "m"),
            (Action::SendMarks, "M"),
            (Action::GoToPage, "g"),
            (Action::NextFile, "]"),
            (Action::PreviousFile, "["),
        ] {
            if !overrides.bindings.contains_key(&action)
                && overrides
                    .bindings
                    .iter()
                    .filter(|(bound, _)| PAGE.contains(bound) || SHARED.contains(bound))
                    .flat_map(|(_, values)| values)
                    .any(|value| parse(value).ok() == parse(key).ok())
            {
                keys.bindings.insert(action, Vec::new());
            }
        }
        // The team keys yield to a tree action already bound to theirs; the
        // pages' own keys share them.
        for (action, key) in [
            (Action::Absorb, "m"),
            (Action::Release, "M"),
            (Action::TeamChoice, "E"),
            (Action::Trust, "A"),
            (Action::EditProject, "Y"),
            (Action::OtherPlace, "'"),
            (Action::ByState, "U"),
            (Action::Peek, "K"),
            (Action::ApproveTagged, "B"),
        ] {
            if !overrides.bindings.contains_key(&action)
                && overrides
                    .bindings
                    .iter()
                    .filter(|(bound, _)| !PAGE.contains(bound))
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
            .filter(|(action, _)| !PAGE.contains(action))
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
        let mut page: std::collections::HashMap<&Binding, &Action> = seen
            .iter()
            .filter(|(_, action)| SHARED.contains(action))
            .map(|(binding, action)| (*binding, *action))
            .collect();
        for action in PAGE {
            for (label, binding) in &self.bindings[action] {
                if let Some(previous) = page.insert(binding, action) {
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
        self.find(event, |action| !PAGE.contains(&action))
    }

    /// The overview's action for a key: its own first, then the tree's
    /// actions its pages share.
    pub fn page_action(&self, event: KeyEvent) -> Option<Action> {
        self.find(event, |action| PAGE.contains(&action))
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

    /// Two actions' keys as one hint: the first's, a slash, the second's.
    pub fn pair(&self, first: Action, second: Action) -> String {
        format!("{}/{}", self.label(first), self.label(second))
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
                    Switcher,
                    OpenChat,
                    OtherPlace,
                    FocusHistory,
                    FocusMaster,
                    NextWaiting,
                    PreviousWaiting,
                    Peek,
                ],
            ),
            ("Create", &[NewAgent, NewSession, Schedule, Tasks, Calendar]),
            (
                "View",
                &[
                    Overview,
                    ByState,
                    Chats,
                    MarkRead,
                    MarkAllRead,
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
                    PreviewChat,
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
                    ApproveTagged,
                    Stop,
                    Restart,
                    SwitchHeadless,
                    Rename,
                    EditProject,
                    Absorb,
                    Release,
                    Mute,
                    Keep,
                    Pin,
                    TeamChoice,
                    Trust,
                    Native,
                ],
            ),
            ("Overview", PAGE),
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
