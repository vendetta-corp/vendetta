//! The Chats view's keys: the apps' actions and default keys from the kit,
//! adapted to a terminal (letters lower-case, web's Shift+X upper case, Mod
//! is Ctrl, Shift+Enter also Ctrl+S), the terminal's own actions, and the
//! owner's `[tui.keys.chat]`, by the kit's action IDs. Outside the message
//! box every binding acts; inside it, only Ctrl and Alt chords the box does
//! not read itself.
use anyhow::{Result, bail, ensure};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::collections::BTreeMap;

// replaced by vendetta_kit::keymap on merge
mod kit {
    /// One of the apps' actions, as `web/src/kit/keymap.ts` lists it.
    pub struct Action {
        pub id: &'static str,
        pub label: &'static str,
        pub group: &'static str,
        pub keys: &'static [&'static str],
    }

    pub struct Fixed {
        pub label: &'static str,
        pub keys: &'static [&'static str],
    }

    macro_rules! actions {
        ($(($id:literal, $label:literal, $group:literal, [$($key:literal),*])),* $(,)?) => {
            pub const ACTIONS: &[Action] = &[$(Action { id: $id, label: $label, group: $group, keys: &[$($key),*] }),*];
        };
    }

    actions! {
        ("overview", "Overview", "Go to", ["O"]),
        ("tasks", "Tasks", "Go to", ["T"]),
        ("calendar", "Calendar", "Go to", ["C"]),
        ("schedules", "Schedules", "Go to", ["R"]),
        ("sharing", "Sharing", "Go to", ["E"]),
        ("settings", "Settings", "Go to", ["S"]),
        ("master", "Master", "Go to", ["M"]),
        ("chats", "Chats", "Go to", ["L"]),
        ("history", "History", "Go to", ["H"]),
        ("tree", "Tree layout", "Go to", ["U"]),
        ("projects", "Projects layout", "Go to", ["P"]),
        ("back", "Back", "Go to", ["Backspace", "Alt+ArrowLeft"]),
        ("searchChats", "Search chats", "Go to", ["/"]),
        ("switcher", "Jump to a chat by name", "Go to", ["Mod+K"]),
        ("newAgent", "New agent", "Chats", ["N"]),
        ("selectAgents", "Select agents", "Chats", ["X"]),
        ("markAllRead", "Mark all as read", "Chats", ["Shift+R"]),
        ("talkToMaster", "Talk to Master", "Chats", ["V"]),
        ("command", "Command", "Chats", ["K"]),
        ("nextChat", "Next chat", "Chats", ["Alt+ArrowDown"]),
        ("previousChat", "Previous chat", "Chats", ["Alt+ArrowUp"]),
        ("listPages", "Rows past the ninth: a letter, then 1–9", "Lists", ["A", "B", "Q", "W", "Y", "Z"]),
        ("focusComposer", "Message box", "This chat", ["Enter"]),
        ("markRead", "Mark as read", "This chat", ["Alt+R"]),
        ("sendDraft", "Send the message, from anywhere but a text box", "This chat", ["Shift+Enter"]),
        ("closeChat", "Close the chat", "This chat", ["Escape"]),
        ("cheatSheet", "Keyboard shortcuts", "Help", ["?"]),
    }

    pub const FIXED: &[Fixed] = &[
        Fixed {
            label: "Send",
            keys: &["Enter"],
        },
        Fixed {
            label: "New line, in the message box",
            keys: &["Shift+Enter"],
        },
        Fixed {
            label: "Add to queue",
            keys: &["Mod+Enter"],
        },
        Fixed {
            label: "Leave the message box",
            keys: &["Escape"],
        },
    ];
}

/// What a key does in the Chats view.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ChatAction {
    Overview,
    Tasks,
    Calendar,
    Schedules,
    Sharing,
    Settings,
    Master,
    Chats,
    History,
    Tree,
    Projects,
    Back,
    SearchChats,
    Switcher,
    NewAgent,
    SelectAgents,
    MarkAllRead,
    TalkToMaster,
    NextChat,
    PreviousChat,
    /// A list page's letter: the digit after it opens a row past the ninth.
    ListPage(char),
    /// A digit, 1–9: the list's row, or an open card's button.
    Row(u8),
    FocusComposer,
    MarkRead,
    SendDraft,
    CloseChat,
    CheatSheet,
    // The terminal's own.
    /// Flip between the switcher and Chats.
    ToggleView,
    /// The open chat's terminal pane.
    OpenPane,
    /// Reply to (quote) the selected message.
    Reply,
    /// Stop the open chat's agent, or force stop one a Stop did not end.
    Stop,
    ScrollUp,
    ScrollDown,
    /// The oldest loaded message.
    Top,
    /// The newest message.
    Bottom,
    SelectPrevious,
    SelectNext,
}

use ChatAction::*;

/// The kit's actions by ID; `command` (voice) has no place in a terminal.
const KIT: &[(&str, ChatAction)] = &[
    ("overview", Overview),
    ("tasks", Tasks),
    ("calendar", Calendar),
    ("schedules", Schedules),
    ("sharing", Sharing),
    ("settings", Settings),
    ("master", Master),
    ("chats", Chats),
    ("history", History),
    ("tree", Tree),
    ("projects", Projects),
    ("back", Back),
    ("searchChats", SearchChats),
    ("switcher", Switcher),
    ("newAgent", NewAgent),
    ("selectAgents", SelectAgents),
    ("markAllRead", MarkAllRead),
    ("talkToMaster", TalkToMaster),
    ("nextChat", NextChat),
    ("previousChat", PreviousChat),
    ("focusComposer", FocusComposer),
    ("markRead", MarkRead),
    ("sendDraft", SendDraft),
    ("closeChat", CloseChat),
    ("cheatSheet", CheatSheet),
];

/// Keys a terminal adds to the kit's, in the chooser's syntax.
const ADDED: &[(&str, &[&str])] = &[
    // Without extended keys a terminal sends Shift+Enter as Enter.
    ("sendDraft", &["Ctrl+s"]),
    ("nextChat", &["J"]),
    ("previousChat", &["K"]),
];

/// The terminal's own actions: ID, label, default keys.
const TERMINAL: &[(&str, ChatAction, &str, &[&str])] = &[
    ("toggleView", ToggleView, "Switcher or Chats", &["Ctrl+t"]),
    (
        "openPane",
        OpenPane,
        "The chat's terminal pane",
        &["Ctrl+o"],
    ),
    ("reply", Reply, "Reply to the selected message", &["y"]),
    (
        "stop",
        Stop,
        "Stop the agent; again, Force stop",
        &["Ctrl+x"],
    ),
    (
        "selectPrevious",
        SelectPrevious,
        "Previous message",
        &["Up", "k"],
    ),
    ("selectNext", SelectNext, "Next message", &["Down", "j"]),
    ("scrollUp", ScrollUp, "Scroll up", &["PageUp"]),
    ("scrollDown", ScrollDown, "Scroll down", &["PageDown"]),
    ("top", Top, "Oldest message", &["Home"]),
    ("bottom", Bottom, "Newest message", &["End"]),
];

/// A key as pressed: a typed letter's case is its Shift.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Key {
    code: KeyCode,
    modifiers: KeyModifiers,
}

impl Key {
    fn new(code: KeyCode, mut modifiers: KeyModifiers) -> Key {
        modifiers &= KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SHIFT;
        let code = match code {
            KeyCode::Char(c) if modifiers.contains(KeyModifiers::SHIFT) => {
                modifiers.remove(KeyModifiers::SHIFT);
                KeyCode::Char(c.to_ascii_uppercase())
            }
            KeyCode::BackTab => {
                modifiers.remove(KeyModifiers::SHIFT);
                KeyCode::BackTab
            }
            KeyCode::Tab if modifiers.contains(KeyModifiers::SHIFT) => {
                modifiers.remove(KeyModifiers::SHIFT);
                KeyCode::BackTab
            }
            other => other,
        };
        Key { code, modifiers }
    }

    pub(crate) fn of(event: KeyEvent) -> Key {
        Key::new(event.code, event.modifiers)
    }

    fn chord(&self) -> bool {
        self.modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
    }

    /// As help shows it: `Ctrl+K`, `Alt+↓`, `R`, `Shift+Enter`.
    pub(crate) fn label(&self) -> String {
        let mut out = String::new();
        for (modifier, name) in [
            (KeyModifiers::CONTROL, "Ctrl+"),
            (KeyModifiers::ALT, "Alt+"),
            (KeyModifiers::SHIFT, "Shift+"),
        ] {
            if self.modifiers.contains(modifier) {
                out.push_str(name);
            }
        }
        let key = match self.code {
            KeyCode::Char(' ') => "Space".to_owned(),
            KeyCode::Char(c) if self.chord() => c.to_ascii_uppercase().to_string(),
            KeyCode::Char(c) => c.to_string(),
            KeyCode::Up => "↑".to_owned(),
            KeyCode::Down => "↓".to_owned(),
            KeyCode::Left => "←".to_owned(),
            KeyCode::Right => "→".to_owned(),
            KeyCode::Enter => "Enter".to_owned(),
            KeyCode::Esc => "Esc".to_owned(),
            KeyCode::Backspace => "Backspace".to_owned(),
            KeyCode::Delete => "Delete".to_owned(),
            KeyCode::PageUp => "PgUp".to_owned(),
            KeyCode::PageDown => "PgDn".to_owned(),
            KeyCode::Home => "Home".to_owned(),
            KeyCode::End => "End".to_owned(),
            KeyCode::Tab => "Tab".to_owned(),
            KeyCode::BackTab => "Shift+Tab".to_owned(),
            KeyCode::F(n) => format!("F{n}"),
            other => format!("{other:?}"),
        };
        out.push_str(&key);
        out
    }
}

fn named(name: &str) -> Option<KeyCode> {
    Some(match name.to_ascii_lowercase().as_str() {
        "enter" | "return" => KeyCode::Enter,
        "esc" | "escape" => KeyCode::Esc,
        "space" => KeyCode::Char(' '),
        "tab" => KeyCode::Tab,
        "backtab" => KeyCode::BackTab,
        "backspace" => KeyCode::Backspace,
        "delete" | "del" => KeyCode::Delete,
        "insert" => KeyCode::Insert,
        "up" | "arrowup" => KeyCode::Up,
        "down" | "arrowdown" => KeyCode::Down,
        "left" | "arrowleft" => KeyCode::Left,
        "right" | "arrowright" => KeyCode::Right,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        "pageup" | "pgup" => KeyCode::PageUp,
        "pagedown" | "pgdn" => KeyCode::PageDown,
        "menu" => KeyCode::Menu,
        other => {
            let n = other.strip_prefix('f')?.parse::<u8>().ok()?;
            return (1..=24).contains(&n).then_some(KeyCode::F(n));
        }
    })
}

/// Modifiers and a key joined by `+`; `kit` reads a letter as the kit
/// writes it (`O` is o, `Shift+R` is R), else as the chooser does (`R` is
/// Shift+r). Mod is Ctrl either way.
fn parse(text: &str, kit: bool) -> Result<Key> {
    let text = text.trim();
    let (mods, key) = match text.strip_suffix("++") {
        Some(rest) => (rest, "+"),
        None if text == "+" => ("", "+"),
        None => text.rsplit_once('+').unwrap_or(("", text)),
    };
    let mut modifiers = KeyModifiers::empty();
    for part in mods.split('+').filter(|part| !part.is_empty()) {
        let modifier = match part.trim().to_ascii_lowercase().as_str() {
            "ctrl" | "control" | "mod" | "cmd" | "command" => KeyModifiers::CONTROL,
            "alt" | "option" | "opt" => KeyModifiers::ALT,
            "shift" => KeyModifiers::SHIFT,
            _ => bail!("Invalid shortcut {text:?}"),
        };
        ensure!(
            !modifiers.contains(modifier),
            "Repeated modifier in {text:?}"
        );
        modifiers.insert(modifier);
    }
    let mut chars = key.chars();
    let code = match (chars.next(), chars.next()) {
        (Some(c), None) => {
            let c = if kit && c.is_ascii_alphabetic() {
                c.to_ascii_lowercase()
            } else {
                c
            };
            // A typed symbol's Shift is its own: `?` is `?`.
            if kit && !c.is_ascii_alphanumeric() {
                modifiers.remove(KeyModifiers::SHIFT);
            }
            KeyCode::Char(c)
        }
        _ => named(key).ok_or_else(|| anyhow::anyhow!("Invalid shortcut {text:?}"))?,
    };
    Ok(Key::new(code, modifiers))
}

/// The message box's own keys.
#[derive(Clone, Debug)]
pub(crate) struct ComposerKeys {
    pub send: Vec<Key>,
    pub newline: Vec<Key>,
    pub queue: Vec<Key>,
    pub leave: Vec<Key>,
    pub stop: Vec<Key>,
}

/// Editing chords the message box reads, which no action takes from it.
const EDITING: &[&str] = &[
    "Ctrl+a",
    "Ctrl+e",
    "Ctrl+u",
    "Ctrl+w",
    "Ctrl+k",
    "Ctrl+d",
    "Ctrl+h",
    "Ctrl+Left",
    "Ctrl+Right",
    "Ctrl+Backspace",
    "Ctrl+Delete",
    "Alt+b",
    "Alt+f",
    "Alt+d",
    "Alt+Left",
    "Alt+Right",
    "Alt+Backspace",
];

/// The Chats view's keys, by action.
#[derive(Clone, Debug)]
pub(crate) struct ChatKeys {
    bindings: Vec<(ChatAction, Vec<Key>)>,
    pages: Vec<char>,
    pub composer: ComposerKeys,
    editing: Vec<Key>,
}

impl Default for ChatKeys {
    fn default() -> Self {
        ChatKeys::new(&BTreeMap::new()).expect("Valid default chat shortcuts")
    }
}

impl ChatKeys {
    /// The defaults with the owner's overrides, by action ID (the kit's, or
    /// the terminal's own): `[]` unbinds one.
    pub(crate) fn new(overrides: &BTreeMap<String, Vec<String>>) -> Result<ChatKeys> {
        let known = |id: &str| {
            id == "listPages"
                || KIT.iter().any(|(kit, _)| *kit == id)
                || TERMINAL.iter().any(|(own, ..)| *own == id)
        };
        for id in overrides.keys() {
            ensure!(known(id), "Unknown chat shortcut keys.chat.{id}");
        }
        let owner = |id: &str| -> Result<Option<Vec<Key>>> {
            overrides
                .get(id)
                .map(|keys| keys.iter().map(|key| parse(key, false)).collect())
                .transpose()
        };
        let mut bindings = Vec::new();
        for action in kit::ACTIONS {
            let Some((_, chat)) = KIT.iter().find(|(id, _)| *id == action.id) else {
                continue;
            };
            let keys = match owner(action.id)? {
                Some(keys) => keys,
                None => {
                    let mut keys: Vec<Key> = action
                        .keys
                        .iter()
                        .map(|key| parse(key, true))
                        .collect::<Result<_>>()?;
                    for (_, added) in ADDED.iter().filter(|(id, _)| *id == action.id) {
                        for key in *added {
                            keys.push(parse(key, false)?);
                        }
                    }
                    keys
                }
            };
            bindings.push((*chat, keys));
        }
        for (id, chat, _, defaults) in TERMINAL {
            let keys = match owner(id)? {
                Some(keys) => keys,
                None => defaults
                    .iter()
                    .map(|key| parse(key, false))
                    .collect::<Result<_>>()?,
            };
            bindings.push((*chat, keys));
        }
        let mut seen: BTreeMap<String, ChatAction> = BTreeMap::new();
        for (action, keys) in &bindings {
            for key in keys {
                if let KeyCode::Char(c) = key.code
                    && key.modifiers.is_empty()
                    && ('1'..='9').contains(&c)
                {
                    bail!(
                        "{} opens a row of the list; keys.chat cannot bind it",
                        key.label()
                    );
                }
                if let Some(other) = seen.insert(format!("{key:?}"), *action) {
                    bail!(
                        "Chat shortcut {:?} is bound to both {} and {}; override one with [] or another key",
                        key.label(),
                        id(other),
                        id(*action)
                    );
                }
            }
        }
        let pages = match overrides.get("listPages") {
            Some(letters) => letters
                .iter()
                .map(|letter| {
                    let key = parse(letter, false)?;
                    match key.code {
                        KeyCode::Char(c) if key.modifiers.is_empty() && c.is_ascii_lowercase() => {
                            Ok(c)
                        }
                        _ => bail!("A list page is a single lower-case letter: {letter:?}"),
                    }
                })
                .collect::<Result<Vec<char>>>()?,
            // The kit's letters, but one another key has: `y` replies here.
            None => kit::ACTIONS
                .iter()
                .find(|action| action.id == "listPages")
                .map(|action| action.keys)
                .unwrap_or_default()
                .iter()
                .filter_map(|letter| letter.chars().next())
                .map(|c| c.to_ascii_lowercase())
                .filter(|c| {
                    !seen.contains_key(&format!(
                        "{:?}",
                        Key::new(KeyCode::Char(*c), KeyModifiers::empty())
                    ))
                })
                .collect(),
        };
        for page in &pages {
            let key = Key::new(KeyCode::Char(*page), KeyModifiers::empty());
            if let Some(other) = seen.get(&format!("{key:?}")) {
                bail!(
                    "List page {page:?} is also {}; override one with [] or another key",
                    id(*other)
                );
            }
        }
        let fixed = |keys: &[&str]| -> Vec<Key> {
            keys.iter()
                .map(|key| parse(key, false).expect("valid"))
                .collect()
        };
        let stop = bindings
            .iter()
            .find(|(action, _)| *action == Stop)
            .map(|(_, keys)| keys.clone())
            .unwrap_or_default();
        let composer = ComposerKeys {
            send: fixed(&["Enter"]),
            newline: fixed(&["Shift+Enter", "Alt+Enter", "Ctrl+j"]),
            queue: fixed(&["Ctrl+Enter", "Alt+q"]),
            leave: fixed(&["Esc"]),
            stop,
        };
        Ok(ChatKeys {
            bindings,
            pages,
            composer,
            editing: fixed(EDITING),
        })
    }

    /// The action `event` is, in the message box or outside it. In the box
    /// only Ctrl and Alt chords count, never one the box reads itself
    /// (editing, send, new line, queue, leave, Stop): `Composer::key` takes those.
    pub(crate) fn action(&self, event: KeyEvent, in_composer: bool) -> Option<ChatAction> {
        let key = Key::of(event);
        if in_composer {
            let composer = &self.composer;
            let reads = [
                &composer.send,
                &composer.newline,
                &composer.queue,
                &composer.leave,
                &composer.stop,
                &self.editing,
            ]
            .iter()
            .any(|keys| keys.contains(&key));
            if !key.chord() || reads {
                return None;
            }
        } else if key.modifiers.is_empty()
            && let KeyCode::Char(c) = key.code
        {
            if let Some(digit) = c.to_digit(10).filter(|d| (1..=9).contains(d)) {
                return Some(Row(digit as u8));
            }
            if self.pages.contains(&c) {
                return Some(ListPage(c));
            }
        }
        self.bindings
            .iter()
            .find(|(_, keys)| keys.contains(&key))
            .map(|(action, _)| *action)
    }

    fn labels(&self, action: ChatAction) -> Vec<String> {
        self.bindings
            .iter()
            .find(|(bound, _)| *bound == action)
            .map(|(_, keys)| keys.iter().map(Key::label).collect())
            .unwrap_or_default()
    }

    /// Every action as help lists it: its group, label, and keys; the
    /// message box's own keys, then the terminal's.
    pub(crate) fn help(&self) -> Vec<(&'static str, String, Vec<String>)> {
        let mut out = Vec::new();
        for action in kit::ACTIONS {
            if action.id == "listPages" {
                out.push((
                    action.group,
                    "Open a row".to_owned(),
                    vec!["1–9".to_owned()],
                ));
                out.push((
                    action.group,
                    action.label.to_owned(),
                    self.pages.iter().map(char::to_string).collect(),
                ));
                continue;
            }
            if let Some((_, chat)) = KIT.iter().find(|(id, _)| *id == action.id) {
                out.push((action.group, action.label.to_owned(), self.labels(*chat)));
            }
        }
        let labels = |keys: &[Key]| keys.iter().map(Key::label).collect::<Vec<_>>();
        let composer = &self.composer;
        for fixed in kit::FIXED {
            let keys = match fixed.keys.first().copied() {
                Some("Enter") => labels(&composer.send),
                Some("Shift+Enter") => labels(&composer.newline),
                Some("Mod+Enter") => labels(&composer.queue),
                _ => labels(&composer.leave),
            };
            out.push(("Message box", fixed.label.to_owned(), keys));
        }
        out.push((
            "Message box",
            "Commands: pick with Tab, ↑ ↓, Enter".to_owned(),
            vec!["/".to_owned()],
        ));
        for (_, chat, label, _) in TERMINAL {
            out.push(("Terminal", (*label).to_owned(), self.labels(*chat)));
        }
        out
    }
}

/// An action's ID, as `[tui.keys.chat]` names it.
pub(crate) fn id(action: ChatAction) -> &'static str {
    KIT.iter()
        .find(|(_, chat)| *chat == action)
        .map(|(id, _)| *id)
        .or_else(|| {
            TERMINAL
                .iter()
                .find(|(_, chat, ..)| *chat == action)
                .map(|(id, ..)| *id)
        })
        .unwrap_or(match action {
            ListPage(_) => "listPages",
            _ => "row",
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    fn ch(c: char) -> KeyEvent {
        let shift = if c.is_ascii_uppercase() {
            KeyModifiers::SHIFT
        } else {
            KeyModifiers::empty()
        };
        press(KeyCode::Char(c), shift)
    }

    #[test]
    fn defaults_follow_the_kits_table() {
        let keys = ChatKeys::default();
        // Every kit action but voice's command has its keys.
        for action in kit::ACTIONS
            .iter()
            .filter(|a| !["command", "listPages"].contains(&a.id))
        {
            let (_, chat) = KIT.iter().find(|(id, _)| *id == action.id).unwrap();
            assert!(
                keys.labels(*chat).len() >= action.keys.len(),
                "{}",
                action.id
            );
        }
        let help = keys.help();
        let row = |label: &str| {
            help.iter()
                .find(|(_, l, _)| l == label)
                .unwrap_or_else(|| panic!("no {label}"))
                .2
                .clone()
        };
        assert_eq!(row("Overview"), ["o"]);
        assert_eq!(row("Mark all as read"), ["R"]);
        assert_eq!(row("Jump to a chat by name"), ["Ctrl+K"]);
        assert_eq!(row("Next chat"), ["Alt+↓", "J"]);
        assert_eq!(row("Back"), ["Backspace", "Alt+←"]);
        assert_eq!(
            row("Send the message, from anywhere but a text box"),
            ["Shift+Enter", "Ctrl+S"]
        );
        assert_eq!(row("Close the chat"), ["Esc"]);
        assert_eq!(row("Keyboard shortcuts"), ["?"]);
        assert_eq!(row("Search chats"), ["/"]);
        assert_eq!(row("Add to queue"), ["Ctrl+Enter", "Alt+Q"]);
        assert_eq!(
            row("New line, in the message box"),
            ["Shift+Enter", "Alt+Enter", "Ctrl+J"]
        );
        assert_eq!(row("Reply to the selected message"), ["y"]);
        // `y` replies, so the list pages leave it out.
        assert_eq!(
            row("Rows past the ninth: a letter, then 1–9"),
            ["a", "b", "q", "w", "z"]
        );
        assert!(!help.iter().any(|(_, label, _)| label == "Command"));
    }

    #[test]
    fn terminal_keys_outside_the_message_box() {
        let keys = ChatKeys::default();
        let at = |event| keys.action(event, false);
        assert_eq!(at(ch('o')), Some(Overview));
        assert_eq!(at(ch('O')), None);
        assert_eq!(at(ch('R')), Some(MarkAllRead));
        assert_eq!(at(ch('r')), Some(Schedules));
        assert_eq!(at(ch('n')), Some(NewAgent));
        assert_eq!(at(ch('/')), Some(SearchChats));
        assert_eq!(
            at(press(KeyCode::Char('?'), KeyModifiers::SHIFT)),
            Some(CheatSheet)
        );
        assert_eq!(
            at(press(KeyCode::Char('k'), KeyModifiers::CONTROL)),
            Some(Switcher)
        );
        assert_eq!(at(press(KeyCode::Down, KeyModifiers::ALT)), Some(NextChat));
        assert_eq!(at(ch('K')), Some(PreviousChat));
        assert_eq!(
            at(press(KeyCode::Char('r'), KeyModifiers::ALT)),
            Some(MarkRead)
        );
        assert_eq!(
            at(press(KeyCode::Enter, KeyModifiers::empty())),
            Some(FocusComposer)
        );
        assert_eq!(
            at(press(KeyCode::Enter, KeyModifiers::SHIFT)),
            Some(SendDraft)
        );
        assert_eq!(
            at(press(KeyCode::Char('s'), KeyModifiers::CONTROL)),
            Some(SendDraft)
        );
        assert_eq!(
            at(press(KeyCode::Esc, KeyModifiers::empty())),
            Some(CloseChat)
        );
        assert_eq!(at(press(KeyCode::Left, KeyModifiers::ALT)), Some(Back));
        assert_eq!(at(ch('3')), Some(Row(3)));
        assert_eq!(at(ch('0')), None);
        assert_eq!(at(ch('q')), Some(ListPage('q')));
        assert_eq!(at(ch('y')), Some(Reply));
        assert_eq!(
            at(press(KeyCode::Char('t'), KeyModifiers::CONTROL)),
            Some(ToggleView)
        );
        assert_eq!(
            at(press(KeyCode::Char('o'), KeyModifiers::CONTROL)),
            Some(OpenPane)
        );
        assert_eq!(
            at(press(KeyCode::Char('x'), KeyModifiers::CONTROL)),
            Some(Stop)
        );
        assert_eq!(
            at(press(KeyCode::PageUp, KeyModifiers::empty())),
            Some(ScrollUp)
        );
        assert_eq!(at(press(KeyCode::End, KeyModifiers::empty())), Some(Bottom));
        assert_eq!(at(ch('j')), Some(SelectNext));
    }

    #[test]
    fn the_message_box_keeps_typing_and_its_own_chords() {
        let keys = ChatKeys::default();
        let typing = |event| keys.action(event, true);
        assert_eq!(typing(ch('o')), None);
        assert_eq!(typing(ch('3')), None);
        assert_eq!(typing(ch('R')), None);
        assert_eq!(typing(press(KeyCode::Enter, KeyModifiers::empty())), None);
        // Its editing and sending chords are its own.
        assert_eq!(
            typing(press(KeyCode::Char('k'), KeyModifiers::CONTROL)),
            None
        );
        assert_eq!(
            typing(press(KeyCode::Char('s'), KeyModifiers::CONTROL)),
            Some(SendDraft)
        );
        assert_eq!(
            typing(press(KeyCode::Char('x'), KeyModifiers::CONTROL)),
            None
        );
        assert_eq!(typing(press(KeyCode::Left, KeyModifiers::ALT)), None);
        // Chords that leave it alone act.
        assert_eq!(
            typing(press(KeyCode::Char('t'), KeyModifiers::CONTROL)),
            Some(ToggleView)
        );
        assert_eq!(
            typing(press(KeyCode::Down, KeyModifiers::ALT)),
            Some(NextChat)
        );
        assert_eq!(
            typing(press(KeyCode::Char('r'), KeyModifiers::ALT)),
            Some(MarkRead)
        );
    }

    fn overrides(pairs: &[(&str, &[&str])]) -> BTreeMap<String, Vec<String>> {
        pairs
            .iter()
            .map(|(id, keys)| {
                (
                    (*id).to_owned(),
                    keys.iter().map(|k| (*k).to_owned()).collect(),
                )
            })
            .collect()
    }

    #[test]
    fn the_owners_keys_replace_the_defaults() {
        let keys = ChatKeys::new(&overrides(&[
            ("newAgent", &["Ctrl+n"]),
            ("reply", &[]),
            ("listPages", &["y", "z"]),
            ("switcher", &["Mod+P"]),
        ]))
        .unwrap();
        assert_eq!(keys.action(ch('n'), false), None);
        assert_eq!(
            keys.action(press(KeyCode::Char('n'), KeyModifiers::CONTROL), false),
            Some(NewAgent)
        );
        assert_eq!(keys.action(ch('y'), false), Some(ListPage('y')));
        assert_eq!(keys.action(ch('a'), false), None);
        // The chooser's syntax: upper case is Shift.
        assert_eq!(
            keys.action(
                press(
                    KeyCode::Char('P'),
                    KeyModifiers::CONTROL | KeyModifiers::SHIFT
                ),
                false
            ),
            Some(Switcher)
        );
        let clash = ChatKeys::new(&overrides(&[("newAgent", &["o"])])).unwrap_err();
        assert!(
            clash.to_string().contains("overview and newAgent"),
            "{clash}"
        );
        assert!(ChatKeys::new(&overrides(&[("nope", &["o"])])).is_err());
        assert!(ChatKeys::new(&overrides(&[("tasks", &["4"])])).is_err());
        assert!(ChatKeys::new(&overrides(&[("listPages", &["o"])])).is_err());
    }
}
