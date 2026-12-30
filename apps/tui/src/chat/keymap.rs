//! The Chats view's keys: the apps' actions and default keys from the kit,
//! adapted to a terminal (letters lower-case, web's Shift+X upper case, Mod
//! is Ctrl, Shift+Enter also Ctrl+S), the terminal's own actions, and the
//! owner's `[tui.keys.chat]`, by the kit's action IDs. Outside the message
//! box every binding acts; inside it, only Ctrl and Alt chords the box does
//! not read itself.
use anyhow::{Result, bail, ensure};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::collections::BTreeMap;

use vendetta_kit::keymap::{self as kit, ActionId, Chord, Modifier};

/// What a key does in the Chats view.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ChatAction {
    Overview,
    Tasks,
    Calendar,
    Schedules,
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
    /// The next chat needing the owner: a question, an approval or a usage
    /// limit, then unread.
    NextWaiting,
    PreviousWaiting,
    /// A list page's letter: the digit after it opens a row past the ninth.
    ListPage(char),
    /// A digit, 1–9: the list's row, or an open card's button.
    Row(u8),
    FocusComposer,
    MarkRead,
    SendDraft,
    CloseChat,
    /// The open chat's actions menu.
    ChatActions,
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
    /// The transcript a page up or down; in the list, a page of rows.
    ScrollUp,
    ScrollDown,
    /// Half a page up or down.
    HalfPageUp,
    HalfPageDown,
    /// One line up or down.
    LineUp,
    LineDown,
    /// The oldest loaded message.
    Top,
    /// The newest message.
    Bottom,
    SelectPrevious,
    SelectNext,
    /// Try again what failed.
    RetryHistory,
    /// The open chat's queue.
    Queue,
    /// What the open chat's agent runs in the background.
    Jobs,
    /// Attach a file by its path.
    AttachFile,
    /// Attach the clipboard's image or files, else paste its text.
    PasteImage,
    /// The selected message's actions: copy, open a link, read in full, reply.
    MessageActions,
    /// Copy the selected message's text.
    CopyMessage,
    /// Find words in the open chat.
    FindInChat,
    /// `g`: the next letter opens that plugin page.
    GoToPage,
    /// Every chat of the message log in place of the list, and back.
    AllChats,
    /// Pick the computer Chats connects to.
    Connect,
    /// Move the selected chat up one slot among its siblings.
    MoveUp,
    /// Move the selected chat down one slot among its siblings.
    MoveDown,
    /// Always allow the approval card on screen, after reading its rules.
    AlwaysAllow,
}

use ChatAction::*;

impl ChatAction {
    /// Whether it moves through the transcript or the list.
    pub(crate) fn moves(self) -> bool {
        matches!(
            self,
            ScrollUp
                | ScrollDown
                | HalfPageUp
                | HalfPageDown
                | LineUp
                | LineDown
                | Top
                | Bottom
                | SelectPrevious
                | SelectNext
        )
    }
}

/// The kit's actions by ID; `command` (voice) has no place in a terminal, and `toggleListBy` is the chooser's own U.
const KIT: &[(ActionId, ChatAction)] = &[
    (ActionId::Overview, Overview),
    (ActionId::Tasks, Tasks),
    (ActionId::Calendar, Calendar),
    (ActionId::Schedules, Schedules),
    (ActionId::Master, Master),
    (ActionId::Chats, Chats),
    (ActionId::History, History),
    (ActionId::Back, Back),
    (ActionId::SearchChats, SearchChats),
    (ActionId::Switcher, Switcher),
    (ActionId::NewAgent, NewAgent),
    (ActionId::SelectAgents, SelectAgents),
    (ActionId::MarkAllRead, MarkAllRead),
    (ActionId::TalkToMaster, TalkToMaster),
    (ActionId::NextChat, NextChat),
    (ActionId::PreviousChat, PreviousChat),
    (ActionId::NextWaiting, NextWaiting),
    (ActionId::PreviousWaiting, PreviousWaiting),
    (ActionId::FocusComposer, FocusComposer),
    (ActionId::MarkRead, MarkRead),
    (ActionId::SendDraft, SendDraft),
    (ActionId::CloseChat, CloseChat),
    (ActionId::ChatActions, ChatActions),
    (ActionId::CheatSheet, CheatSheet),
];

/// Keys a terminal adds to the kit's, in the chooser's syntax.
const ADDED: &[(ActionId, &[&str])] = &[
    // Without extended keys a terminal sends Shift+Enter as Enter.
    (ActionId::SendDraft, &["Ctrl+s"]),
    (ActionId::NextChat, &["J"]),
    (ActionId::PreviousChat, &["K"]),
    (ActionId::NextWaiting, &["Tab"]),
    (ActionId::PreviousWaiting, &["Shift+Tab"]),
];

/// The terminal's own actions: ID, label, default keys.
const TERMINAL: &[(&str, ChatAction, &str, &[&str])] = &[
    ("toggleView", ToggleView, "Switcher or Chats", &["Ctrl+g"]),
    ("tree", Tree, "Tree layout", &["u"]),
    ("projects", Projects, "Projects layout", &["p"]),
    (
        "openPane",
        OpenPane,
        "The chat's terminal pane",
        &["Ctrl+o"],
    ),
    (
        "connect",
        Connect,
        "Connect to the coordinator or another computer",
        &["Ctrl+t"],
    ),
    (
        "allChats",
        AllChats,
        "Every chat of any age, to read; again, back",
        &["A"],
    ),
    ("reply", Reply, "Reply to the selected message", &["y"]),
    (
        "stop",
        Stop,
        "Stop the agent; again, Force stop",
        &["Ctrl+x"],
    ),
    (
        "queue",
        Queue,
        "The chat's queue: edit, move, remove",
        &["Q"],
    ),
    (
        "jobs",
        Jobs,
        "What the agent runs in the background",
        &["B"],
    ),
    (
        "selectPrevious",
        SelectPrevious,
        "Previous message",
        &["Up", "k"],
    ),
    ("selectNext", SelectNext, "Next message", &["Down", "j"]),
    ("scrollUp", ScrollUp, "Scroll up a page", &["PageUp"]),
    (
        "scrollDown",
        ScrollDown,
        "Scroll down a page",
        &["PageDown"],
    ),
    ("halfPageUp", HalfPageUp, "Scroll up half a page", &[]),
    ("halfPageDown", HalfPageDown, "Scroll down half a page", &[]),
    ("lineUp", LineUp, "Scroll up a line", &[]),
    ("lineDown", LineDown, "Scroll down a line", &[]),
    ("top", Top, "Oldest message", &["Home"]),
    ("bottom", Bottom, "Newest message", &["End"]),
    (
        "retryHistory",
        RetryHistory,
        "Try again what failed: a start, or Chats' link",
        &["Ctrl+r"],
    ),
    ("attachFile", AttachFile, "Attach a file", &["Ctrl+f"]),
    (
        "pasteImage",
        PasteImage,
        "Attach the clipboard's image or files, else paste its text",
        &["Ctrl+v"],
    ),
    (
        "messageActions",
        MessageActions,
        "The message's actions: copy, open a link, read in full",
        &["."],
    ),
    ("copyMessage", CopyMessage, "Copy the message", &["C"]),
    ("findInChat", FindInChat, "Find in this chat", &["f"]),
    (
        "goToPage",
        GoToPage,
        "A plugin page: then its letter",
        &["g"],
    ),
    (
        "moveUp",
        MoveUp,
        "Move the chat up in its list",
        &["Shift+Up", "Alt+k"],
    ),
    (
        "moveDown",
        MoveDown,
        "Move the chat down in its list",
        &["Shift+Down", "Alt+j"],
    ),
    (
        "alwaysAllow",
        AlwaysAllow,
        "Always allow the approval on screen",
        &["Alt+a"],
    ),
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

    /// As pressed (`Alt+a` stays small `a`, distinct from `Alt+A`).
    pub(crate) fn exact_label(&self) -> String {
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
            KeyCode::Char(c) => c.to_string(),
            _ => return self.label(),
        };
        out.push_str(&key);
        out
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

/// A key as the kit writes it (`O` is o, `Shift+R` is R, `Mod+K` is
/// Ctrl+k, `Alt+ArrowDown`), read with the kit's grammar.
fn from_kit(text: &str) -> Result<Key> {
    let Chord { mods, key } =
        kit::parse(text, false).ok_or_else(|| anyhow::anyhow!("Invalid kit shortcut {text:?}"))?;
    let mut modifiers = KeyModifiers::empty();
    for modifier in &mods {
        modifiers |= match modifier {
            Modifier::Mod | Modifier::Ctrl => KeyModifiers::CONTROL,
            Modifier::Alt => KeyModifiers::ALT,
            Modifier::Shift => KeyModifiers::SHIFT,
            Modifier::Meta => KeyModifiers::SUPER,
        };
    }
    let mut chars = key.chars();
    let code = match (chars.next(), chars.next()) {
        // A letter is lower-case unless Shift makes it upper case.
        (Some(c), None) => KeyCode::Char(c.to_ascii_lowercase()),
        _ => named(&key).ok_or_else(|| anyhow::anyhow!("Invalid kit shortcut {text:?}"))?,
    };
    Ok(Key::new(code, modifiers))
}

/// Modifiers and a key joined by `+`, as the chooser reads its own keys: a
/// letter's case is its Shift (`R` is Shift+r); Mod is Ctrl.
fn parse(text: &str) -> Result<Key> {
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
        (Some(c), None) => KeyCode::Char(c),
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
            id == ActionId::ListPages.as_str()
                || KIT.iter().any(|(kit, _)| kit.as_str() == id)
                || TERMINAL.iter().any(|(own, ..)| *own == id)
        };
        for id in overrides.keys() {
            ensure!(known(id), "Unknown chat shortcut keys.chat.{id}");
        }
        let owner = |id: &str| -> Result<Option<Vec<Key>>> {
            overrides
                .get(id)
                .map(|keys| keys.iter().map(|key| parse(key)).collect())
                .transpose()
        };
        let mut bindings = Vec::new();
        for action in kit::ACTIONS {
            let Some((_, chat)) = KIT.iter().find(|(id, _)| *id == action.id) else {
                continue;
            };
            let keys = match owner(action.name)? {
                Some(keys) => keys,
                None => {
                    let mut keys: Vec<Key> = action
                        .keys
                        .iter()
                        .map(|key| from_kit(key))
                        .collect::<Result<_>>()?;
                    for (_, added) in ADDED.iter().filter(|(id, _)| *id == action.id) {
                        for key in *added {
                            keys.push(parse(key)?);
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
                    .map(|key| parse(key))
                    .collect::<Result<_>>()?,
            };
            bindings.push((*chat, keys));
        }
        // Their defaults give way to a key the owner gave another action.
        for gives in [Connect, AllChats, AlwaysAllow] {
            if overrides.contains_key(id(gives)) {
                continue;
            }
            let taken: Vec<Key> = (bindings.iter())
                .filter(|(action, _)| *action != gives)
                .flat_map(|(_, keys)| keys.clone())
                .collect();
            if let Some((_, keys)) = bindings.iter_mut().find(|(action, _)| *action == gives) {
                keys.retain(|key| !taken.contains(key));
            }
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
        let pages = match overrides.get(ActionId::ListPages.as_str()) {
            Some(letters) => letters
                .iter()
                .map(|letter| {
                    let key = parse(letter)?;
                    match key.code {
                        KeyCode::Char(c) if key.modifiers.is_empty() && c.is_ascii_lowercase() => {
                            Ok(c)
                        }
                        _ => bail!("A list page is a single lower-case letter: {letter:?}"),
                    }
                })
                .collect::<Result<Vec<char>>>()?,
            // The kit's letters, but one another key has: `y` replies here.
            None => kit::action(ActionId::ListPages)
                .keys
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
            keys.iter().map(|key| parse(key).expect("valid")).collect()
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
            // Moving through the transcript is for outside the box, whose
            // keys (Ctrl+U, Ctrl+D) keep their editing meaning there.
            .filter(|action| !(in_composer && action.moves()))
    }

    /// The keys of `up` and `down` as the footer shows them: `↑↓`, `PgUp/PgDn`;
    /// none while either is unbound.
    pub(crate) fn pair(&self, up: ChatAction, down: ChatAction) -> Option<String> {
        let (up, down) = (self.label(up)?, self.label(down)?);
        let arrows = |key: &str| key.chars().count() == 1;
        Some(if arrows(&up) && arrows(&down) {
            format!("{up}{down}")
        } else {
            format!("{up}/{down}")
        })
    }

    /// The action's first key, as help shows it.
    pub(crate) fn label(&self, action: ChatAction) -> Option<String> {
        self.labels(action).into_iter().next()
    }

    pub(crate) fn labels(&self, action: ChatAction) -> Vec<String> {
        self.bindings
            .iter()
            .find(|(bound, _)| *bound == action)
            .map(|(_, keys)| {
                keys.iter()
                    .map(|key| {
                        if action == AlwaysAllow {
                            key.exact_label()
                        } else {
                            key.label()
                        }
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Every action as help lists it: its group, label, and keys; the
    /// message box's own keys, then the terminal's.
    pub(crate) fn help(&self) -> Vec<(&'static str, String, Vec<String>)> {
        let mut out = Vec::new();
        for action in kit::ACTIONS {
            if action.id == ActionId::ListPages {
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
        out.push((
            "Message box",
            "Name an agent or task: pick with Tab, ↑ ↓, Enter".to_owned(),
            vec!["@".to_owned()],
        ));
        out.push((
            "Message box",
            "In an empty box: what you sent here, older and newer".to_owned(),
            vec!["↑".to_owned(), "↓".to_owned()],
        ));
        out.push(("Message box", "Undo".to_owned(), vec!["Ctrl+Z".to_owned()]));
        out.push((
            "Message box",
            "The box at full height, and back".to_owned(),
            vec!["Alt+E".to_owned()],
        ));
        out.push((
            "Message box",
            "Write it in your editor ($VISUAL, $EDITOR)".to_owned(),
            vec!["Alt+Shift+E".to_owned()],
        ));
        out.push((
            "Message box",
            "Drop the reply, before leaving".to_owned(),
            labels(&composer.leave),
        ));
        out.push((
            "Message box",
            "Clear it; Ctrl+Z brings it back".to_owned(),
            vec!["Ctrl+C".to_owned()],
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
        .map(|(id, _)| id.as_str())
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
    fn docs_list_every_terminal_key() {
        let docs = include_str!("../../../../docs/chooser.md");
        for (id, _, _, keys) in TERMINAL {
            let named = format!("`{id}`");
            let row = docs
                .lines()
                .find(|line| {
                    let first = line.split('|').nth(1).unwrap_or_default();
                    first.split(',').any(|name| name.trim() == named)
                })
                .unwrap_or_else(|| panic!("docs/chooser.md lacks {id}"));
            for key in *keys {
                assert!(row.contains(key), "docs/chooser.md's {id} row lacks {key}");
            }
        }
    }

    #[test]
    fn defaults_follow_the_kits_table() {
        let keys = ChatKeys::default();
        // Every kit action has its keys but voice's command and the screens
        // a terminal has none of.
        for action in kit::ACTIONS
            .iter()
            .filter(|a| !["command", "listPages", "settings", "toggleListBy"].contains(&a.name))
        {
            let (_, chat) = KIT.iter().find(|(id, _)| *id == action.id).unwrap();
            assert!(
                keys.labels(*chat).len() >= action.keys.len(),
                "{}",
                action.name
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
            at(press(KeyCode::Char('g'), KeyModifiers::CONTROL)),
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
            typing(press(KeyCode::Char('g'), KeyModifiers::CONTROL)),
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
    fn movement_keys_bind_outside_the_message_box_only() {
        let ctrl = |c| press(KeyCode::Char(c), KeyModifiers::CONTROL);
        // Unbound by default; PgUp and PgDn page as before.
        let defaults = ChatKeys::default();
        assert_eq!(defaults.action(ctrl('u'), false), None);
        assert_eq!(
            defaults.action(press(KeyCode::PageUp, KeyModifiers::empty()), false),
            Some(ScrollUp)
        );
        assert_eq!(
            defaults.pair(ScrollUp, ScrollDown).as_deref(),
            Some("PgUp/PgDn")
        );
        assert_eq!(
            defaults.pair(SelectPrevious, SelectNext).as_deref(),
            Some("↑↓")
        );
        assert_eq!(defaults.pair(HalfPageUp, HalfPageDown), None);
        let keys = ChatKeys::new(&overrides(&[
            ("halfPageUp", &["Ctrl+u"]),
            ("halfPageDown", &["Ctrl+d"]),
            ("lineUp", &["Ctrl+y"]),
            ("lineDown", &["Ctrl+e"]),
            ("scrollUp", &["PageUp", "Ctrl+b"]),
        ]))
        .unwrap();
        assert_eq!(keys.action(ctrl('u'), false), Some(HalfPageUp));
        assert_eq!(keys.action(ctrl('d'), false), Some(HalfPageDown));
        assert_eq!(keys.action(ctrl('y'), false), Some(LineUp));
        assert_eq!(keys.action(ctrl('b'), false), Some(ScrollUp));
        assert_eq!(
            keys.pair(HalfPageUp, HalfPageDown).as_deref(),
            Some("Ctrl+U/Ctrl+D")
        );
        // In the message box Ctrl+U deletes the line and Ctrl+B is the box's too.
        for c in ['u', 'd', 'y', 'e', 'b'] {
            assert_eq!(keys.action(ctrl(c), true), None, "Ctrl+{c}");
        }
        // Help lists them with the owner's keys.
        let help = keys.help();
        assert!(
            help.iter()
                .any(|(_, label, bound)| label == "Scroll up half a page"
                    && bound == &["Ctrl+U".to_owned()])
        );
        // A key another chat action takes outside the box is refused.
        let clash = ChatKeys::new(&overrides(&[("halfPageDown", &["y"])])).unwrap_err();
        assert!(
            clash.to_string().contains("reply and halfPageDown"),
            "{clash}"
        );
        let clash = ChatKeys::new(&overrides(&[("lineDown", &["Ctrl+o"])])).unwrap_err();
        assert!(clash.to_string().contains("openPane"), "{clash}");
    }

    #[test]
    fn a_key_the_owner_gave_another_action_is_not_connects() {
        let keys = ChatKeys::new(&overrides(&[("newAgent", &["Ctrl+t"])])).unwrap();
        let ctrl_t = press(KeyCode::Char('t'), KeyModifiers::CONTROL);
        assert_eq!(keys.action(ctrl_t, false), Some(NewAgent));
        assert_eq!(keys.label(Connect), None);
        // Named for both, it is refused as any other.
        let both = overrides(&[("newAgent", &["Ctrl+t"]), ("connect", &["Ctrl+t"])]);
        assert!(ChatKeys::new(&both).is_err());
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

    #[test]
    fn always_allow_shows_small_a_and_gives_way_to_existing_owner_binding() {
        let keys = ChatKeys::default();
        assert_eq!(keys.label(AlwaysAllow).as_deref(), Some("Alt+a"));
        let taken = ChatKeys::new(&overrides(&[("findInChat", &["Alt+a"])])).unwrap();
        assert_eq!(taken.label(AlwaysAllow), None);
    }
}
