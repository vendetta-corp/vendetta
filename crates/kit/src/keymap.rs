//! Keyboard shortcuts every client lists alike: the actions, their default
//! keys, the owner's own, and the grammar a binding is written in.
//!
//! A binding is its modifiers then its key, joined by "+": "Mod+K",
//! "Alt+Shift+1", "?". "Mod" is ⌘ on a Mac and Ctrl elsewhere, so a binding
//! means the same on both; "Ctrl" on a Mac and "Meta" elsewhere name the other
//! key. Reading a key press stays in each client. Cases: `fixtures/kit/keymap.json`.
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashSet};

/// The actions a key can be bound to, as the clients and kept overrides name them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ActionId {
    Overview,
    Tasks,
    Calendar,
    Schedules,
    Settings,
    Master,
    Chats,
    History,
    Back,
    SearchChats,
    Switcher,
    NewAgent,
    SelectAgents,
    MarkAllRead,
    ToggleListBy,
    TalkToMaster,
    Command,
    NextChat,
    PreviousChat,
    NextWaiting,
    PreviousWaiting,
    ListPages,
    FocusComposer,
    MarkRead,
    SendDraft,
    CloseChat,
    ChatActions,
    CheatSheet,
}

impl ActionId {
    /// Its id on the wire and in kept overrides: `searchChats`.
    pub fn as_str(self) -> &'static str {
        action(self).name
    }

    /// The action an id names, if any.
    pub fn from_name(name: &str) -> Option<Self> {
        ACTIONS.iter().find(|a| a.name == name).map(|a| a.id)
    }
}

/// One action: its id, what Settings and the cheat sheet call it, its group, and its default keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Action {
    pub id: ActionId,
    /// The id as a string: `ActionId::as_str`.
    pub name: &'static str,
    pub label: &'static str,
    /// "Go to", "Chats", "Lists", "This chat", or "Help".
    pub group: &'static str,
    pub keys: &'static [&'static str],
}

const fn a(
    id: ActionId,
    name: &'static str,
    label: &'static str,
    group: &'static str,
    keys: &'static [&'static str],
) -> Action {
    Action {
        id,
        name,
        label,
        group,
        keys,
    }
}

/// Every action, in the order Settings and the cheat sheet list them. Keys
/// without Ctrl, Alt, or ⌘ act whenever no text box has the caret; the digits
/// open the list's rows, and `listPages`' letters, each followed by a digit,
/// the rows past the ninth.
pub const ACTIONS: &[Action] = {
    use ActionId::*;
    &[
        a(Overview, "overview", "Overview", "Go to", &["O"]),
        a(Tasks, "tasks", "Tasks", "Go to", &["T"]),
        a(Calendar, "calendar", "Calendar", "Go to", &["C"]),
        a(Schedules, "schedules", "Schedules", "Go to", &["R"]),
        a(Settings, "settings", "Settings", "Go to", &["S"]),
        a(Master, "master", "Master", "Go to", &["M"]),
        a(Chats, "chats", "Chats", "Go to", &["L"]),
        a(History, "history", "History", "Go to", &["H"]),
        a(
            Back,
            "back",
            "Back",
            "Go to",
            &["Backspace", "Alt+ArrowLeft"],
        ),
        a(SearchChats, "searchChats", "Search chats", "Go to", &["/"]),
        a(
            Switcher,
            "switcher",
            "Jump to a chat by name",
            "Go to",
            &["Mod+K"],
        ),
        a(NewAgent, "newAgent", "New agent", "Chats", &["N"]),
        a(
            SelectAgents,
            "selectAgents",
            "Select agents",
            "Chats",
            &["X"],
        ),
        a(
            MarkAllRead,
            "markAllRead",
            "Mark all as read",
            "Chats",
            &["Shift+R"],
        ),
        a(
            ToggleListBy,
            "toggleListBy",
            "By state / By project",
            "Chats",
            &["Shift+U"],
        ),
        a(
            TalkToMaster,
            "talkToMaster",
            "Talk to Master",
            "Chats",
            &["V"],
        ),
        a(Command, "command", "Command", "Chats", &["K"]),
        a(
            NextChat,
            "nextChat",
            "Next chat",
            "Chats",
            &["Alt+ArrowDown"],
        ),
        a(
            PreviousChat,
            "previousChat",
            "Previous chat",
            "Chats",
            &["Alt+ArrowUp"],
        ),
        a(
            NextWaiting,
            "nextWaiting",
            "Next chat needing you",
            "Chats",
            &["Alt+Shift+ArrowDown"],
        ),
        a(
            PreviousWaiting,
            "previousWaiting",
            "Previous chat needing you",
            "Chats",
            &["Alt+Shift+ArrowUp"],
        ),
        a(
            ListPages,
            "listPages",
            "Rows past the ninth: a letter, then 1–9",
            "Lists",
            &["A", "B", "Q", "W", "Y", "Z"],
        ),
        a(
            FocusComposer,
            "focusComposer",
            "Message box",
            "This chat",
            &["Enter"],
        ),
        a(
            MarkRead,
            "markRead",
            "Mark as read",
            "This chat",
            &["Alt+R"],
        ),
        // Outside the message box, which keeps Shift+Enter for a new line.
        a(
            SendDraft,
            "sendDraft",
            "Send the message, from anywhere but a text box",
            "This chat",
            &["Shift+Enter"],
        ),
        a(
            CloseChat,
            "closeChat",
            "Close the chat",
            "This chat",
            &["Escape"],
        ),
        a(
            ChatActions,
            "chatActions",
            "The chat's actions",
            "This chat",
            &["Alt+."],
        ),
        a(
            CheatSheet,
            "cheatSheet",
            "Keyboard shortcuts",
            "Help",
            &["?"],
        ),
    ]
};

/// The action's entry in `ACTIONS`.
pub fn action(id: ActionId) -> &'static Action {
    ACTIONS
        .iter()
        .find(|a| a.id == id)
        .expect("every action is listed")
}

/// Keys the message box itself reads: listed beside the actions, never rebound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fixed {
    pub label: &'static str,
    pub keys: &'static [&'static str],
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

/// A modifier, in the order a binding writes them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
pub enum Modifier {
    Mod,
    Ctrl,
    Alt,
    Shift,
    Meta,
}

impl Modifier {
    pub const ALL: [Modifier; 5] = [
        Modifier::Mod,
        Modifier::Ctrl,
        Modifier::Alt,
        Modifier::Shift,
        Modifier::Meta,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Modifier::Mod => "Mod",
            Modifier::Ctrl => "Ctrl",
            Modifier::Alt => "Alt",
            Modifier::Shift => "Shift",
            Modifier::Meta => "Meta",
        }
    }

    fn named(name: &str) -> Option<Self> {
        Some(match name.to_lowercase().as_str() {
            "mod" | "cmd" | "command" => Modifier::Mod,
            "ctrl" | "control" => Modifier::Ctrl,
            "alt" | "option" | "opt" => Modifier::Alt,
            "shift" => Modifier::Shift,
            "meta" | "super" | "win" => Modifier::Meta,
            _ => return None,
        })
    }
}

/// One key with its modifiers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Chord {
    pub mods: BTreeSet<Modifier>,
    /// One character upper-cased ("K", "?"), or a named key ("Escape", "ArrowDown", "F5").
    pub key: String,
}

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// A key's own name: one character upper-cased, or a named key; none for what is not a key.
fn key_name(text: &str) -> Option<String> {
    if utf16_len(text) == 1 {
        return Some(if text == " " {
            "Space".into()
        } else {
            text.to_uppercase()
        });
    }
    let named = match text.to_lowercase().as_str() {
        "esc" | "escape" => "Escape",
        "enter" | "return" => "Enter",
        "tab" => "Tab",
        "space" => "Space",
        "backspace" => "Backspace",
        "delete" | "del" => "Delete",
        "home" => "Home",
        "end" => "End",
        "pageup" => "PageUp",
        "pagedown" => "PageDown",
        "up" | "arrowup" => "ArrowUp",
        "down" | "arrowdown" => "ArrowDown",
        "left" | "arrowleft" => "ArrowLeft",
        "right" | "arrowright" => "ArrowRight",
        _ => "",
    };
    if !named.is_empty() {
        return Some(named.into());
    }
    let function = text
        .strip_prefix(['f', 'F'])
        .filter(|n| !n.starts_with('0') && n.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|n| n.parse::<u8>().ok())
        .filter(|n| (1..=24).contains(n));
    function.map(|n| format!("F{n}"))
}

/// Whether a key types a character Shift already chose, such as "?": its Shift is not its own.
fn typed(key: &str) -> bool {
    utf16_len(key) == 1
        && !key
            .chars()
            .any(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
}

/// Reads a binding on this platform: "Mod" and the platform's own name for it
/// are one key. None for text that is not one key with modifiers, or only modifiers.
pub fn parse(text: &str, mac: bool) -> Option<Chord> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    // "+" alone, or last, is the key itself.
    let parts: Vec<&str> = if trimmed == "+" {
        vec!["+"]
    } else if let Some(rest) = trimmed.strip_suffix("++") {
        rest.split('+').chain(["+"]).collect()
    } else {
        trimmed.split('+').collect()
    };
    let (last, mods_text) = parts.split_last()?;
    let mut mods = BTreeSet::new();
    for part in mods_text {
        mods.insert(Modifier::named(part.trim())?);
    }
    let key = key_name(if last.trim().is_empty() {
        last
    } else {
        last.trim()
    })?;
    // One key, one name: ⌘ is Mod on a Mac, Ctrl is Mod elsewhere.
    if mac && mods.remove(&Modifier::Meta) {
        mods.insert(Modifier::Mod);
    }
    if !mac && mods.remove(&Modifier::Ctrl) {
        mods.insert(Modifier::Mod);
    }
    if typed(&key) {
        mods.remove(&Modifier::Shift);
    }
    Some(Chord { mods, key })
}

/// A chord written in its one spelling: modifiers in a fixed order, then the key.
pub fn format(chord: &Chord) -> String {
    chord
        .mods
        .iter()
        .map(|m| m.as_str())
        .chain([chord.key.as_str()])
        .collect::<Vec<_>>()
        .join("+")
}

/// A binding in its one spelling on this platform, or none when it is none.
pub fn normalize(text: &str, mac: bool) -> Option<String> {
    parse(text, mac).map(|chord| format(&chord))
}

/// A binding as the keys read on this platform: "⌘K" on a Mac, "Ctrl K" elsewhere.
pub fn label(binding: &str, mac: bool) -> String {
    let Some(chord) = parse(binding, mac) else {
        return binding.to_owned();
    };
    let mut parts: Vec<&str> = chord
        .mods
        .iter()
        .map(|m| match (mac, m) {
            (true, Modifier::Mod | Modifier::Meta) => "⌘",
            (true, Modifier::Ctrl) => "⌃",
            (true, Modifier::Alt) => "⌥",
            (true, Modifier::Shift) => "⇧",
            (false, Modifier::Mod | Modifier::Ctrl) => "Ctrl",
            (false, Modifier::Alt) => "Alt",
            (false, Modifier::Shift) => "Shift",
            (false, Modifier::Meta) => "Win",
        })
        .collect();
    // ⌫ is a Mac's name for it; elsewhere the key says Backspace.
    let key = match chord.key.as_str() {
        "ArrowUp" => "↑",
        "ArrowDown" => "↓",
        "ArrowLeft" => "←",
        "ArrowRight" => "→",
        "Escape" => "Esc",
        "Backspace" if mac => "⌫",
        key => key,
    };
    parts.push(key);
    parts.join(if mac { "" } else { " " })
}

/// A binding as a key hint beside its control: "⌥⇧1" on a Mac, "Alt+Shift+1" elsewhere.
pub fn hint(binding: &str, mac: bool) -> String {
    if mac {
        label(binding, mac)
    } else {
        label(binding, mac).split(' ').collect::<Vec<_>>().join("+")
    }
}

/// Whether an id names something a key can be bound to: an action, or a
/// plugin's screen (`nav:PLUGIN/ID`).
pub fn bindable(id: &str) -> bool {
    ActionId::from_name(id).is_some() || id.strip_prefix("nav:").is_some_and(|r| !r.is_empty())
}

/// The owner's own keys, by action or plugin screen id: an empty list unbinds
/// it. Only those that differ from the defaults are kept.
pub type Overrides = BTreeMap<String, Vec<String>>;

/// Each action's keys, then each plugin screen's, in order, by id.
pub type Keys = Vec<(String, Vec<String>)>;

/// A plugin's screen as the sidebar lists it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, Serialize)]
pub struct NavEntry {
    /// `nav:PLUGIN/ID`.
    pub id: String,
    pub title: String,
    /// The letter its plugin asks for, taken ahead of the title's when free.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

fn unique(keys: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for k in keys {
        if !out.contains(&k) {
            out.push(k);
        }
    }
    out
}

fn normalized<S: AsRef<str>>(keys: &[S], mac: bool) -> Vec<String> {
    unique(keys.iter().filter_map(|k| normalize(k.as_ref(), mac)))
}

/// Each action's keys, then each plugin screen's: the owner's where they set
/// them, else the defaults; a plugin screen's default is the letter
/// `nav_letters` gave it.
pub fn resolve(
    overrides: &Overrides,
    mac: bool,
    navs: &[NavEntry],
    letters: &BTreeMap<String, String>,
) -> Keys {
    let mut out: Keys = ACTIONS
        .iter()
        .map(|action| {
            let keys = match overrides.get(action.name) {
                Some(own) => normalized(own, mac),
                None => normalized(action.keys, mac),
            };
            (action.name.to_owned(), keys)
        })
        .collect();
    for nav in navs {
        let keys = match overrides.get(&nav.id) {
            Some(own) => normalized(own, mac),
            None => normalized(
                &letters
                    .get(&nav.id)
                    .map(|l| vec![l.to_uppercase()])
                    .unwrap_or_default(),
                mac,
            ),
        };
        match out.iter_mut().find(|(id, _)| *id == nav.id) {
            Some(entry) => entry.1 = keys,
            None => out.push((nav.id.clone(), keys)),
        }
    }
    out
}

/// The binding pressed, as an action or screen id, or none; the first listed
/// wins a conflict. The list pages' letters are no action of their own.
pub fn matching<'a>(keys: &'a Keys, pressed: &str) -> Option<&'a str> {
    keys.iter()
        .find(|(id, bound)| id != "listPages" && bound.iter().any(|k| k == pressed))
        .map(|(id, _)| id.as_str())
}

/// Every binding two or more actions share, with those actions in list order;
/// bindings in the order they first appear.
pub fn conflicts(keys: &Keys) -> Vec<(String, Vec<String>)> {
    let mut by: Vec<(String, Vec<String>)> = Vec::new();
    for (id, bound) in keys {
        for k in bound {
            match by.iter_mut().find(|(b, _)| b == k) {
                Some(entry) => entry.1.push(id.clone()),
                None => by.push((k.clone(), vec![id.clone()])),
            }
        }
    }
    by.retain(|(_, ids)| ids.len() >= 2);
    by
}

/// What setting one action's keys does: the overrides kept, defaults pruned.
/// `None` resets it.
pub fn rebind<S: AsRef<str>>(
    overrides: &Overrides,
    id: &str,
    keys: Option<&[S]>,
    mac: bool,
) -> Overrides {
    let mut next = overrides.clone();
    if !bindable(id) {
        return next;
    }
    let normal = keys.map(|keys| normalized(keys, mac));
    let defaults = ActionId::from_name(id).map(|a| normalized(action(a).keys, mac));
    match normal {
        Some(normal) if defaults.as_ref() != Some(&normal) => {
            next.insert(id.to_owned(), normal);
        }
        _ => {
            next.remove(id);
        }
    }
    next
}

/// Overrides as kept, read back: unknown actions and keys that are not keys are dropped.
pub fn read_overrides(raw: &serde_json::Value, mac: bool) -> Overrides {
    let mut out = Overrides::new();
    let Some(object) = raw.as_object() else {
        return out;
    };
    for (id, keys) in object {
        let (true, Some(keys)) = (bindable(id), keys.as_array()) else {
            continue;
        };
        let keys: Vec<&str> = keys.iter().filter_map(|k| k.as_str()).collect();
        out = rebind(&out, id, Some(&keys), mac);
    }
    out
}

/// Each row's key in a list: 1–9, then each page's letter with 1–9, in the
/// pages' order; none past the last page.
pub fn row_key<S: AsRef<str>>(index: usize, pages: &[S]) -> Option<String> {
    if index < 9 {
        return Some((index + 1).to_string());
    }
    let page = pages.get((index - 9) / 9)?;
    Some(format!("{}{}", page.as_ref(), (index - 9) % 9 + 1))
}

/// Which row a key opens, or none for one no row has.
pub fn row_index<S: AsRef<str>>(key: &str, pages: &[S]) -> Option<usize> {
    let key = key.to_uppercase();
    let bytes = key.as_bytes();
    let (letter, digit) = match bytes {
        [d] => (None, *d),
        [l, d] if l.is_ascii_uppercase() => (Some(&key[..1]), *d),
        _ => return None,
    };
    if !(b'1'..=b'9').contains(&digit) {
        return None;
    }
    let n = usize::from(digit - b'0');
    match letter {
        None => Some(n - 1),
        Some(l) => {
            let page = pages.iter().position(|p| p.as_ref() == l)?;
            Some(9 + page * 9 + n - 1)
        }
    }
}

const LETTERS: &str = "abcdefghijklmnopqrstuvwxyz";

fn letter(text: &str) -> Option<char> {
    let mut chars = text.chars();
    let c = chars.next()?;
    (chars.next().is_none() && c.is_ascii_lowercase()).then_some(c)
}

/// Plugin screens' letters, by id: the letter the plugin asks for (`key`)
/// when it is free, else the first free letter of the title, else the
/// alphabet's last free letter, decided once and kept, as `kept` says, when
/// more arrive; asked-for letters go before any title's. New ones go in id
/// order, so which wins a letter never depends on where an entry is listed.
/// `taken` holds the letters bound elsewhere. None once every letter is taken.
pub fn nav_letters(
    navs: &[NavEntry],
    taken: &BTreeSet<String>,
    kept: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut used: HashSet<char> = taken
        .iter()
        .flat_map(|l| l.to_lowercase().chars().collect::<Vec<_>>())
        .collect();
    let mut sorted: Vec<&NavEntry> = navs.iter().collect();
    sorted.sort_by(|a, b| a.id.cmp(&b.id));
    for n in &sorted {
        if let Some(k) = kept.get(&n.id).and_then(|k| letter(k))
            && !used.contains(&k)
        {
            out.insert(n.id.clone(), k.to_string());
            used.insert(k);
        }
    }
    // Letters kept for entries not here now stay theirs, should they come back.
    for (id, k) in kept {
        if !navs.iter().any(|n| &n.id == id) {
            used.extend(k.chars());
        }
    }
    for n in &sorted {
        let Some(k) = n.key.as_deref().and_then(|k| letter(&k.to_lowercase())) else {
            continue;
        };
        if out.contains_key(&n.id) || used.contains(&k) {
            continue;
        }
        out.insert(n.id.clone(), k.to_string());
        used.insert(k);
    }
    for n in &sorted {
        if out.contains_key(&n.id) {
            continue;
        }
        let free = n
            .title
            .to_lowercase()
            .chars()
            .find(|l| l.is_ascii_lowercase() && !used.contains(l))
            .or_else(|| LETTERS.chars().rev().find(|l| !used.contains(l)));
        let Some(l) = free else { continue };
        out.insert(n.id.clone(), l.to_string());
        used.insert(l);
    }
    out
}

/// The bare letters bound now, lower-cased, a plugin screen's own aside: what its letter keeps clear of.
pub fn bound_letters(overrides: &Overrides, mac: bool) -> BTreeSet<String> {
    let single = |k: &str| {
        let mut chars = k.chars();
        chars
            .next()
            .filter(|c| c.is_ascii_alphabetic() && chars.next().is_none())
    };
    let mut out = BTreeSet::new();
    for (_, keys) in resolve(overrides, mac, &[], &BTreeMap::new()) {
        for k in keys {
            if let Some(c) = single(&k).filter(|c| c.is_ascii_uppercase()) {
                out.insert(c.to_ascii_lowercase().to_string());
            }
        }
    }
    for (id, keys) in overrides {
        if id.starts_with("nav:") {
            for k in keys {
                if let Some(c) = single(k) {
                    out.insert(c.to_ascii_lowercase().to_string());
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none() -> BTreeMap<String, String> {
        BTreeMap::new()
    }

    fn keys(overrides: &Overrides) -> Keys {
        resolve(overrides, false, &[], &none())
    }

    #[test]
    fn a_binding_has_one_spelling() {
        assert_eq!(normalize("shift+alt+k", false).unwrap(), "Alt+Shift+K");
        assert_eq!(normalize("Ctrl+K", false).unwrap(), "Mod+K");
        assert_eq!(normalize("Cmd+K", true).unwrap(), "Mod+K");
        assert_eq!(normalize("Meta+K", true).unwrap(), "Mod+K");
        assert_eq!(normalize("Ctrl+K", true).unwrap(), "Ctrl+K");
        assert_eq!(normalize("alt+down", false).unwrap(), "Alt+ArrowDown");
        assert_eq!(normalize("esc", false).unwrap(), "Escape");
        assert_eq!(normalize("Mod++", false).unwrap(), "Mod++");
        assert_eq!(normalize("+", false).unwrap(), "+");
        assert_eq!(normalize("f5", false).unwrap(), "F5");
        assert_eq!(normalize("F24", false).unwrap(), "F24");
        assert_eq!(normalize("F25", false), None);
        assert_eq!(normalize("Shift+?", false).unwrap(), "?");
        assert_eq!(normalize("Shift+1", false).unwrap(), "Shift+1");
    }

    #[test]
    fn what_is_no_binding_is_refused() {
        for text in ["", "  ", "Ctrl+", "Hyper+K", "Ctrl+Banana", "++"] {
            assert_eq!(parse(text, false), None, "{text:?}");
        }
    }

    #[test]
    fn a_chord_formats_in_modifier_order() {
        let chord = parse("meta+shift+ctrl+alt+x", false).unwrap();
        assert_eq!(format(&chord), "Mod+Alt+Shift+Meta+X");
        assert_eq!(chord.key, "X");
    }

    #[test]
    fn labels_and_hints_read_as_the_platform_writes_keys() {
        assert_eq!(label("Mod+K", true), "⌘K");
        assert_eq!(label("Mod+K", false), "Ctrl K");
        assert_eq!(label("Alt+Shift+1", true), "⌥⇧1");
        assert_eq!(label("Alt+ArrowDown", false), "Alt ↓");
        assert_eq!(label("Backspace", true), "⌫");
        assert_eq!(label("Backspace", false), "Backspace");
        assert_eq!(hint("Ctrl+Alt+J", true), "⌃⌥J");
        assert_eq!(hint("Mod+Shift+K", false), "Ctrl+Shift+K");
        assert_eq!(hint("Meta+J", false), "Win+J");
        assert_eq!(hint("Mod++", false), "Ctrl++");
        assert_eq!(hint("Escape", false), "Esc");
    }

    #[test]
    fn the_table_binds_every_action_without_conflicts() {
        assert_eq!(ACTIONS.len(), 28);
        for (i, a) in ACTIONS.iter().enumerate() {
            assert_eq!(ActionId::from_name(a.name), Some(a.id));
            assert_eq!(a.id.as_str(), a.name);
            assert_eq!(
                serde_json::to_value(a.id).unwrap(),
                serde_json::json!(a.name)
            );
            assert!(ACTIONS[..i].iter().all(|b| b.id != a.id));
            for k in a.keys {
                assert_eq!(normalize(k, false).as_deref(), Some(*k));
            }
        }
        for mac in [false, true] {
            let keys = resolve(&Overrides::new(), mac, &[], &none());
            assert_eq!(keys.len(), ACTIONS.len());
            assert!(conflicts(&keys).is_empty());
        }
        let keys = keys(&Overrides::new());
        assert_eq!(matching(&keys, "Mod+K"), Some("switcher"));
        assert_eq!(matching(&keys, "?"), Some("cheatSheet"));
        assert_eq!(matching(&keys, "Backspace"), Some("back"));
        assert_eq!(matching(&keys, "Alt+Shift+ArrowDown"), Some("nextWaiting"));
        assert_eq!(matching(&keys, "Shift+U"), Some("toggleListBy"));
        assert_eq!(matching(&keys, "U"), None);
        assert_eq!(matching(&keys, "A"), None);
        assert_eq!(matching(&keys, "Mod+Y"), None);
    }

    #[test]
    fn overrides_keep_only_what_differs() {
        let o = rebind(&Overrides::new(), "switcher", Some(&["Alt+R"]), false);
        assert_eq!(
            conflicts(&keys(&o)),
            vec![("Alt+R".into(), vec!["switcher".into(), "markRead".into()])]
        );
        assert_eq!(matching(&keys(&o), "Alt+R"), Some("switcher"));
        let o = rebind(&Overrides::new(), "switcher", Some(&["Alt+P"]), false);
        let o = rebind(&o, "markRead", Some::<&[&str]>(&[]), false);
        assert_eq!(o.len(), 2);
        assert_eq!(o["markRead"], Vec::<String>::new());
        let back = rebind(&o, "switcher", Some(&["ctrl+k"]), false);
        assert!(!back.contains_key("switcher"));
        let reset = rebind::<&str>(&o, "markRead", None, false);
        assert!(!reset.contains_key("markRead"));
        assert_eq!(rebind(&o, "nope", Some(&["J"]), false), o);
    }

    #[test]
    fn overrides_read_back_only_actions_screens_and_keys() {
        let raw = serde_json::json!({
            "nope": ["Alt+P"], "switcher": ["Ctrl+Nonsense", 4, "alt+p"], "overview": "Alt+O",
            "nav:diff/changes": ["J"],
        });
        let read = read_overrides(&raw, false);
        assert_eq!(read.len(), 2);
        assert_eq!(read["switcher"], vec!["Alt+P".to_string()]);
        assert_eq!(read["nav:diff/changes"], vec!["J".to_string()]);
        assert!(read_overrides(&serde_json::json!([]), false).is_empty());
    }

    #[test]
    fn rows_are_digits_then_page_letters() {
        let pages = ["A", "B", "Q"];
        assert_eq!(row_key(0, &pages).unwrap(), "1");
        assert_eq!(row_key(9, &pages).unwrap(), "A1");
        assert_eq!(row_key(18, &pages).unwrap(), "B1");
        assert_eq!(row_key(35, &pages).unwrap(), "Q9");
        assert_eq!(row_key(36, &pages), None);
        for i in 0..36 {
            assert_eq!(row_index(&row_key(i, &pages).unwrap(), &pages), Some(i));
        }
        assert_eq!(row_index("a3", &pages), Some(11));
        assert_eq!(row_index("0", &pages), None);
        assert_eq!(row_index("C1", &pages), None);
        assert_eq!(row_index("A10", &pages), None);
    }

    fn nav(id: &str, title: &str, key: Option<&str>) -> NavEntry {
        NavEntry {
            id: id.into(),
            title: title.into(),
            key: key.map(Into::into),
        }
    }

    #[test]
    fn shift_u_toggles_the_list_and_leaves_plain_u_to_a_plugin_screen() {
        let navs = [nav("nav:usage/usage", "Usage", Some("u"))];
        let taken = bound_letters(&Overrides::new(), false);
        assert!(!taken.contains("u"));
        let letters = nav_letters(&navs, &taken, &none());
        assert_eq!(letters["nav:usage/usage"], "u");
        let keys = resolve(&Overrides::new(), false, &navs, &letters);
        assert_eq!(matching(&keys, "U"), Some("nav:usage/usage"));
        assert_eq!(matching(&keys, "Shift+U"), Some("toggleListBy"));
        assert!(conflicts(&keys).is_empty());
    }

    #[test]
    fn plugin_screens_take_free_letters_and_keep_them() {
        let taken = bound_letters(&Overrides::new(), false);
        assert_eq!(
            taken.iter().map(String::as_str).collect::<String>(),
            "abchklmnoqrstvwxyz"
        );
        let first = nav_letters(&[nav("nav:diff/changes", "Changes", None)], &taken, &none());
        assert_eq!(first["nav:diff/changes"], "g");
        let more = nav_letters(
            &[
                nav("nav:aaa/graphs", "Graphs", None),
                nav("nav:diff/changes", "Changes", None),
            ],
            &taken,
            &first,
        );
        assert_eq!(more["nav:diff/changes"], "g");
        assert_ne!(more["nav:aaa/graphs"], "g");
        let both = nav_letters(
            &[nav("nav:z/b", "Gi", None), nav("nav:a/a", "Ga", None)],
            &taken,
            &none(),
        );
        assert_eq!(
            (both["nav:a/a"].as_str(), both["nav:z/b"].as_str()),
            ("g", "i")
        );
        let last = nav_letters(&[nav("nav:x/y", "Ochstr", None)], &taken, &none());
        assert_eq!(last["nav:x/y"], "u");
        let asked = nav_letters(
            &[
                nav("nav:a/files", "Files", None),
                nav("nav:resources/resources", "Resources", Some("f")),
            ],
            &taken,
            &none(),
        );
        assert_eq!(asked["nav:a/files"], "i");
        assert_eq!(asked["nav:resources/resources"], "f");
        let navs = [nav("nav:diff/changes", "Changes", None)];
        let letters = BTreeMap::from([("nav:diff/changes".to_string(), "g".to_string())]);
        let keys = resolve(&Overrides::new(), false, &navs, &letters);
        assert_eq!(keys.last().unwrap().1, vec!["G".to_string()]);
    }
}
