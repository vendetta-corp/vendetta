//! The shortcuts that work anywhere. Each terminal has its own `keys` table, turns it
//! into its terminal's bindings, and keeps them applied: [`Applied`] renders the
//! bindings again when the config changes and has the terminal load them.
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::SystemTime,
};

/// A terminal's `keys` table: each action's key, as `alt+s` or `alt+shift+a`. An
/// action the table does not name, or names with an empty key, is unbound.
#[derive(Clone, Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct GlobalKeys {
    /// The chooser.
    pub chooser: String,
    /// The chooser with its history in focus.
    pub history: String,
    /// The overview.
    pub overview: String,
    /// Open the Master agent.
    pub master: String,
    /// Open the previously focused agent.
    pub previous: String,
    /// This project's Agents.
    pub agents: String,
    /// This project's Agents: the one in view alone, or all of them side by side.
    pub layout: String,
}

/// A key as a terminal reads it: the combinations it waits for, one after the
/// other, each written one way however the config writes it. `None` when the
/// terminal has no such key.
pub type Read = fn(&str) -> Option<Vec<String>>;

/// Actions and their keys.
pub type Bound<'a> = Vec<(&'static str, &'a str)>;

/// Actions left without their key, and why.
pub type Unbound = Vec<(&'static str, String)>;

impl GlobalKeys {
    /// Every action and its key; an empty key leaves that action unbound.
    pub fn bindings(&self) -> Bound<'_> {
        [
            ("chooser", self.chooser.as_str()),
            ("history", self.history.as_str()),
            ("overview", self.overview.as_str()),
            ("master", self.master.as_str()),
            ("previous", self.previous.as_str()),
            ("agents", self.agents.as_str()),
            ("layout", self.layout.as_str()),
        ]
        .into_iter()
        .filter(|(_, key)| !key.is_empty())
        .collect()
    }

    /// The [`Self::bindings`] a terminal that has the keys `read` does can hold,
    /// and each other action with why not: no such key, or one a later action
    /// takes, alone or as the start of its sequence.
    pub fn split(&self, read: Read) -> (Bound<'_>, Unbound) {
        let all = self.bindings();
        let steps: Vec<_> = all.iter().map(|(_, key)| read(key)).collect();
        let (mut bound, mut unbound) = (Vec::new(), Vec::new());
        for (index, (action, key)) in all.iter().enumerate() {
            let Some(own) = &steps[index] else {
                unbound.push((*action, format!("there is no key {key:?}")));
                continue;
            };
            let taken = (index + 1..all.len()).find(|later| {
                let later = steps[*later].as_ref();
                later.is_some_and(|later| later.starts_with(own) || own.starts_with(later))
            });
            match taken {
                Some(later) => {
                    unbound.push((*action, format!("{} takes {key}", all[later].0)));
                }
                None => bound.push((*action, *key)),
            }
        }
        (bound, unbound)
    }

    /// Refuses a table that leaves an action unbound which the worker's `own`
    /// does not leave so itself: a shared key is at fault, and is the one to go.
    /// The worker's own mistake costs that action alone.
    pub fn check(&self, own: &Self, read: Read) -> Result<()> {
        let known = own.split(read).1;
        for (action, why) in self.split(read).1 {
            ensure!(
                known.iter().any(|(own, _)| *own == action),
                "keys.{action}: {why}"
            );
        }
        Ok(())
    }
}

/// When and what a config file last was, so a change is noticed; `None` when it
/// does not exist.
type Stamp = Option<(SystemTime, u64, u64)>;

fn stamp(path: &Path) -> Stamp {
    let metadata = fs::metadata(path).ok()?;
    Some((metadata.modified().ok()?, metadata.len(), metadata.ino()))
}

/// A terminal's bindings file, kept as the config says: rendered again when the
/// config file or the shared layer beside it changes, and loaded into the
/// terminal until it has them.
pub struct Applied {
    path: PathBuf,
    config: PathBuf,
    /// The config file and the coordinator's shared layer beside it.
    checked: Option<[Stamp; 2]>,
    /// The bindings the config asks for.
    wanted: Option<String>,
    /// The bindings the file holds, read again when a load is due: the wanted
    /// ones once it could be written.
    held: Option<String>,
    /// The bindings the terminal was last given; first, what the file already
    /// held, which a terminal that includes the file has read.
    loaded: Option<String>,
    /// A load is due whatever `loaded` says: one was asked for, or failed, and
    /// none has succeeded since.
    owed: bool,
}

impl Applied {
    /// The bindings at `path`, from the config at `config`.
    pub fn new(path: PathBuf, config: PathBuf) -> Self {
        let held = fs::read_to_string(&path).ok();
        Self {
            path,
            config,
            checked: None,
            wanted: None,
            loaded: held.clone(),
            held,
            owed: false,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Render again on the next refresh, as when something besides the config
    /// file changes what the bindings say.
    pub fn stale(&mut self) {
        self.checked = None;
    }

    /// Render the bindings if the config changed since the last call, write them
    /// until the file holds them, and load what it holds until the terminal has
    /// it, or always with `again`, as after the terminal restarted. `load` gets
    /// what the terminal had before, to undo bindings that are gone. A config
    /// that does not render, or a file that cannot be written, leaves the
    /// bindings as they were, and a load asked for meanwhile stays owed.
    pub fn refresh(
        &mut self,
        again: bool,
        render: impl FnOnce() -> Result<String>,
        load: impl FnOnce(Option<&str>, &str) -> Result<()>,
    ) -> Result<()> {
        self.owed |= again;
        let shared = vendetta_protocol::config::shared_path(&self.config);
        let now = [stamp(&self.config), stamp(&shared)];
        if self.checked != Some(now) {
            self.checked = Some(now);
            self.wanted = Some(render()?);
        }
        let Some(wanted) = &self.wanted else {
            return Ok(());
        };
        if self.owed || self.loaded != self.wanted {
            // Someone else may have changed or removed the file since.
            self.held = fs::read_to_string(&self.path).ok();
        }
        let mut written = Ok(());
        if self.held != self.wanted {
            written = write(&self.path, wanted);
            if written.is_ok() {
                self.held.clone_from(&self.wanted);
            }
        }
        if let Some(held) = &self.held
            && (self.owed || self.loaded != self.held)
        {
            self.owed = true;
            let loaded = load(self.loaded.as_deref(), held);
            if loaded.is_ok() {
                self.owed = false;
                self.loaded.clone_from(&self.held);
            }
            return written.and(loaded);
        }
        written
    }
}

/// Replace `path` with `text` in one step.
fn write(path: &Path, text: &str) -> Result<()> {
    let directory = path.parent().context("Bindings need a directory")?;
    fs::create_dir_all(directory)?;
    let temporary = path.with_extension("tmp");
    fs::write(&temporary, text)?;
    fs::rename(&temporary, path).with_context(|| format!("Write {}", path.display()))
}

/// A combination's modifiers, as written, none when it has none, and its key.
/// The last `+` of `ctrl++` is the key, as a lone `+` is; `+s` has an empty
/// modifier, which is none that exists.
pub fn split_key(combination: &str) -> (Option<&str>, &str) {
    match combination.strip_suffix("++") {
        Some(modifiers) if !modifiers.is_empty() => (Some(modifiers), "+"),
        _ if combination == "+" => (None, "+"),
        _ => match combination.rsplit_once('+') {
            Some((modifiers, name)) => (Some(modifiers), name),
            None => (None, combination),
        },
    }
}

/// One combination, written one way: its modifiers in one order, and one name
/// for a key Kitty, Hyprland (X's names) or macOS has several for. Kitty's
/// `kitty_mod` is its default.
pub fn combination(key: &str) -> String {
    let (modifiers, name) = split_key(key);
    let mut held: Vec<String> = Vec::new();
    for modifier in modifiers.into_iter().flat_map(|held| held.split('+')) {
        held.extend(match modifier.to_uppercase().as_str() {
            "KITTY_MOD" => vec!["CONTROL".to_owned(), "SHIFT".to_owned()],
            "CTRL" | "⌃" => vec!["CONTROL".to_owned()],
            "OPT" | "OPTION" | "⌥" => vec!["ALT".to_owned()],
            "CMD" | "COMMAND" | "⌘" => vec!["SUPER".to_owned()],
            "⇧" => vec!["SHIFT".to_owned()],
            // `+s` is no `s`.
            "" => vec!["NO MODIFIER".to_owned()],
            other => vec![other.to_owned()],
        });
    }
    held.sort();
    held.dedup();
    let upper = name.to_uppercase();
    // X's `u0061`, and the number Kitty and X take.
    let code = upper.strip_prefix("0X").or_else(|| upper.strip_prefix('U'));
    let code = code
        .filter(|digits| digits.len() > 1 && digits.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .and_then(|digits| u32::from_str_radix(digits, 16).ok())
        .and_then(char::from_u32)
        .filter(|seen| *seen == ' ' || seen.is_ascii_graphic())
        .map(|seen| seen.to_ascii_uppercase().to_string());
    let name = match upper.as_str() {
        "SPC" | "SPACE" => " ",
        "EXCLAM" => "!",
        "QUOTEDBL" => "\"",
        "NUMBERSIGN" => "#",
        "DOLLAR" => "$",
        "PERCENT" => "%",
        "AMPERSAND" => "&",
        "APOSTROPHE" | "QUOTERIGHT" | "QUOTE" => "'",
        "PARENLEFT" => "(",
        "PARENRIGHT" => ")",
        "STAR" | "MULTIPLY" | "ASTERISK" => "*",
        "PLUS" => "+",
        "COMMA" => ",",
        "MINUS" | "HYPHEN" => "-",
        "PERIOD" | "DOT" => ".",
        "SLASH" => "/",
        "COLON" => ":",
        "SEMICOLON" => ";",
        "LESS" => "<",
        "EQUAL" | "EQUALS" => "=",
        "GREATER" => ">",
        "QUESTION" => "?",
        "AT" => "@",
        "LEFT_BRACKET" | "BRACKETLEFT" => "[",
        "BACKSLASH" => "\\",
        "RIGHT_BRACKET" | "BRACKETRIGHT" => "]",
        "ASCIICIRCUM" => "^",
        "UNDERSCORE" => "_",
        "GRAVE" | "GRAVE_ACCENT" | "QUOTELEFT" => "`",
        "BRACELEFT" => "{",
        "BAR" | "PIPE" => "|",
        "BRACERIGHT" => "}",
        "TILDE" | "ASCIITILDE" => "~",
        "ESC" => "ESCAPE",
        "RETURN" => "ENTER",
        "PGUP" | "PAGEUP" | "PRIOR" => "PAGE_UP",
        "PGDN" | "PAGEDOWN" | "NEXT" => "PAGE_DOWN",
        "KP_PRIOR" => "KP_PAGE_UP",
        "KP_NEXT" => "KP_PAGE_DOWN",
        "KP_PLUS" => "KP_ADD",
        "KP_MINUS" => "KP_SUBTRACT",
        "ARROWUP" | "ARROW_UP" => "UP",
        "ARROWDOWN" | "ARROW_DOWN" => "DOWN",
        "ARROWLEFT" | "ARROW_LEFT" => "LEFT",
        "ARROWRIGHT" | "ARROW_RIGHT" => "RIGHT",
        "DEL" => "DELETE",
        "FORWARDDELETE" => "FORWARD_DELETE",
        // Only the ASCII letters are one key in both cases.
        _ if name.chars().count() == 1 && !name.is_ascii() => name,
        _ => code.as_deref().unwrap_or(&upper),
    };
    format!("{}+{name}", held.join("+"))
}

/// The keys tmux names, in lowercase; it reads them in any case. Those on one
/// line are one key.
const TMUX_KEYS: &[&[&str]] = &[
    &["ic", "insert"],
    &["dc", "delete"],
    &["npage", "pagedown", "pgdn"],
    &["ppage", "pageup", "pgup"],
    &["f1"],
    &["f2"],
    &["f3"],
    &["f4"],
    &["f5"],
    &["f6"],
    &["f7"],
    &["f8"],
    &["f9"],
    &["f10"],
    &["f11"],
    &["f12"],
    &["home"],
    &["end"],
    &["btab"],
    &["tab"],
    &["space"],
    &["bspace"],
    &["enter"],
    &["escape"],
    &["up"],
    &["down"],
    &["left"],
    &["right"],
    &["kp/"],
    &["kp*"],
    &["kp-"],
    &["kp+"],
    &["kp."],
    &["kpenter"],
    &["kp0"],
    &["kp1"],
    &["kp2"],
    &["kp3"],
    &["kp4"],
    &["kp5"],
    &["kp6"],
    &["kp7"],
    &["kp8"],
    &["kp9"],
];

/// tmux's mouse keys, in lowercase: what the mouse does, with a button and
/// where, as `mousedown3status`; the wheel has no button.
const TMUX_MOUSE: &[&str] = &[
    "mousedown",
    "mouseup",
    "mousedrag",
    "mousedragend",
    "secondclick",
    "doubleclick",
    "tripleclick",
];
const TMUX_WHEEL: &[&str] = &["wheelup", "wheeldown"];
const TMUX_BUTTONS: &[&str] = &["1", "2", "3", "6", "7", "8", "9", "10", "11"];
const TMUX_PLACES: &[&str] = &[
    "pane",
    "status",
    "statusleft",
    "statusright",
    "statusdefault",
    "border",
    "empty",
    "scrollbarup",
    "scrollbarslider",
    "scrollbardown",
    "control0",
    "control1",
    "control2",
    "control3",
    "control4",
    "control5",
    "control6",
    "control7",
    "control8",
    "control9",
];

/// Whether `name`, in lowercase, is one of tmux's mouse keys.
fn tmux_mouse(name: &str) -> bool {
    let place = |rest: &str| TMUX_PLACES.contains(&rest);
    let after = |starts: &[&str], rest: &dyn Fn(&str) -> bool| {
        let mut rests = starts.iter().filter_map(|start| name.strip_prefix(start));
        rests.any(rest)
    };
    let buttoned = |rest: &str| {
        let mut rests = TMUX_BUTTONS.iter().filter_map(|b| rest.strip_prefix(b));
        rests.any(place)
    };
    after(TMUX_WHEEL, &place) || after(TMUX_MOUSE, &buttoned)
}

/// The number of tmux's `User` key `name`, one of its `user-keys`; that name
/// alone keeps its case, and tmux reads three digits of it.
fn tmux_user(name: &str) -> Option<u16> {
    let number = name.strip_prefix("User")?;
    let digits = number.bytes().all(|byte| byte.is_ascii_digit());
    (digits && number.len() <= 3).then(|| number.parse().ok())?
}

/// The character tmux's `0x41` names: one that is seen, never a control code.
fn tmux_code(name: &str) -> Option<char> {
    let digits = name.strip_prefix("0x")?;
    let hex = digits.len() <= 8 && digits.bytes().all(|byte| byte.is_ascii_hexdigit());
    let code = u32::from_str_radix(digits, 16).ok().filter(|_| hex)?;
    char::from_u32(code).filter(|seen| !seen.is_control() && !seen.is_whitespace())
}

/// Whether tmux reads `character` in a config line as the key itself: these end
/// or quote the word they are in; the second set only does when it starts it.
fn tmux_character(character: char, first: bool) -> bool {
    !character.is_whitespace()
        && !character.is_control()
        && !matches!(character, ';' | '\'' | '"' | '\\' | '}')
        && !(first && matches!(character, '#' | '~' | '{'))
}

/// [`split_key`], and tmux's own `KP+`.
fn tmux_split(key: &str) -> (Option<&str>, &str) {
    let keypad = key
        .len()
        .checked_sub(3)
        .and_then(|at| key.split_at_checked(at));
    match keypad {
        Some((before, name)) if name.eq_ignore_ascii_case("kp+") => match before {
            "" => (None, name),
            _ => match before.strip_suffix('+') {
                Some(before) => (Some(before), name),
                None => (None, key),
            },
        },
        _ => split_key(key),
    }
}

/// `alt+shift+a` as tmux writes it: `M-A`. tmux's own `^a` and `0x41` are keys
/// too, alone. `None` when tmux has no such key, or none a config line can hold.
pub fn tmux_key(key: &str) -> Option<String> {
    if let Some(name) = key.strip_prefix('^').filter(|name| !name.is_empty()) {
        // tmux reads an ASCII letter here in any case, and no other key's modifiers.
        let bare = tmux_split(name).0.is_none();
        let one = name.chars().count() == 1;
        let name = if one {
            &name.to_ascii_lowercase()
        } else {
            name
        };
        return bare.then(|| tmux_key(&format!("ctrl+{name}")))?;
    }
    if tmux_code(key).is_some() || key.eq_ignore_ascii_case("any") {
        return Some(key.to_owned());
    }
    let (modifiers, name) = tmux_split(key);
    let (mut ctrl, mut alt, mut shift) = (false, false, false);
    for modifier in modifiers.into_iter().flat_map(|held| held.split('+')) {
        match modifier {
            "ctrl" => ctrl = true,
            "alt" => alt = true,
            "shift" => shift = true,
            _ => return None,
        }
    }
    let mut out = String::new();
    if ctrl {
        out.push_str("C-");
    }
    if alt {
        out.push_str("M-");
    }
    let mut characters = name.chars();
    match (characters.next(), characters.next()) {
        (Some(character), None) if !tmux_character(character, out.is_empty()) => return None,
        (Some(character), None) if shift => {
            // A capital of several letters, as ß has, is no key.
            let mut capital = character.to_uppercase();
            out.push(capital.next().filter(|_| capital.next().is_none())?);
        }
        (Some(character), None) => out.push(character),
        _ => {
            let lower = name.to_ascii_lowercase();
            let known = TMUX_KEYS
                .iter()
                .any(|names| names.contains(&lower.as_str()));
            if !known && !tmux_mouse(&lower) && tmux_user(name).is_none() {
                return None;
            }
            if shift {
                out.push_str("S-");
            }
            out.push_str(name);
        }
    }
    Some(out)
}

/// `key` as tmux takes it, for [`GlobalKeys::split`].
pub fn tmux_steps(key: &str) -> Option<Vec<String>> {
    let written = tmux_key(key)?;
    let mut name = written.as_str();
    for modifier in ["C-", "M-", "S-"] {
        name = name
            .strip_prefix(modifier)
            .filter(|rest| !rest.is_empty())
            .unwrap_or(name);
    }
    let modifiers = &written[..written.len() - name.len()];
    let lower = name.to_ascii_lowercase();
    let name = if name.chars().count() == 1 {
        name.to_owned()
    } else if let Some(character) = tmux_code(name) {
        character.to_string()
    } else if let Some(number) = tmux_user(name) {
        format!("User{number}")
    } else {
        let same = TMUX_KEYS
            .iter()
            .find(|names| names.contains(&lower.as_str()));
        same.map_or(lower, |names| names[0].to_owned())
    };
    Some(vec![format!("{modifiers}{name}")])
}

/// What the chooser opens on (docs/terminals.md, "The chooser's command line").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChooserView {
    Tree,
    History,
    Overview,
}

impl ChooserView {
    /// The view a terminal key's action opens: `chooser`, `history`, or
    /// `overview`; none for another action.
    pub fn of_action(action: &str) -> Option<Self> {
        Some(match action {
            "chooser" => Self::Tree,
            "history" => Self::History,
            "overview" => Self::Overview,
            _ => return None,
        })
    }

    /// A popup's title for it.
    pub fn title(self) -> &'static str {
        match self {
            Self::Overview => " Overview ",
            Self::Tree | Self::History => " Vendetta ",
        }
    }
}

/// The chooser's own arguments: the tmux socket, the viewport it opens for,
/// its config, and the view. The chooser takes them in any order after its
/// command.
pub fn chooser_args(
    view: ChooserView,
    socket: Option<&str>,
    client: Option<&str>,
    config: Option<&str>,
) -> Vec<String> {
    let mut args = Vec::new();
    for (flag, value) in [
        ("--socket", socket),
        ("--client", client),
        ("--config", config),
    ] {
        if let Some(value) = value {
            args.extend([flag.to_owned(), value.to_owned()]);
        }
    }
    match view {
        ChooserView::Tree => {}
        ChooserView::History => args.extend(["--focus".to_owned(), "history".to_owned()]),
        ChooserView::Overview => args.push("--overview".to_owned()),
    }
    // Opened by a binding: Enter does what a picker's does.
    args.push("--picker".to_owned());
    args
}

/// The chooser's argv from a `vendetta` argv: its `tui` command, after the
/// same arguments, such as `--config`, then [`chooser_args`].
pub fn chooser_command(
    program: &[String],
    view: ChooserView,
    socket: Option<&str>,
    client: Option<&str>,
) -> Vec<String> {
    let mut chooser = program.to_vec();
    chooser.push("tui".to_owned());
    chooser.extend(chooser_args(view, socket, client, None));
    chooser
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn the_choosers_command_line_comes_from_one_place() {
        let program = [
            "/bin/vendetta".to_owned(),
            "--config".to_owned(),
            "/c".to_owned(),
        ];
        assert_eq!(
            chooser_command(
                &program,
                ChooserView::History,
                Some("/s"),
                Some("/dev/pts/1")
            ),
            [
                "/bin/vendetta",
                "--config",
                "/c",
                "tui",
                "--socket",
                "/s",
                "--client",
                "/dev/pts/1",
                "--focus",
                "history",
                "--picker"
            ]
        );
        assert_eq!(
            chooser_command(&program, ChooserView::Overview, None, None),
            [
                "/bin/vendetta",
                "--config",
                "/c",
                "tui",
                "--overview",
                "--picker"
            ]
        );
        assert_eq!(
            chooser_args(ChooserView::Tree, None, None, Some("/c")),
            ["--config", "/c", "--picker"]
        );
        assert_eq!(
            ChooserView::of_action("history"),
            Some(ChooserView::History)
        );
        assert_eq!(ChooserView::of_action("master"), None);
    }

    /// The coordinator's shared layer changes a key as an edit of the config does.
    #[test]
    fn bindings_follow_the_shared_layer_beside_the_config() {
        let directory = tempfile::tempdir().unwrap();
        let config = directory.path().join("config.toml");
        fs::write(&config, "").unwrap();
        let mut applied = Applied::new(directory.path().join("keys.conf"), config);
        let mut rendered = 0;
        for shared in [None, None, Some("alt+s"), Some("alt+s"), Some("alt+long")] {
            if let Some(shared) = shared {
                let path = directory.path().join("shared.toml");
                if fs::read_to_string(&path).ok().as_deref() != Some(shared) {
                    fs::write(&path, shared).unwrap();
                }
            }
            let render = || {
                rendered += 1;
                Ok(String::new())
            };
            applied.refresh(false, render, |_, _| Ok(())).unwrap();
        }
        assert_eq!(rendered, 3);
    }

    #[test]
    fn bindings_already_in_the_file_load_only_when_asked_again() {
        let directory = tempfile::tempdir().unwrap();
        let (config, path) = (directory.path().join("c"), directory.path().join("k"));
        fs::write(&config, "alt+s").unwrap();
        fs::write(&path, "alt+s").unwrap();
        let mut applied = Applied::new(path, config.clone());
        let render = || Ok(fs::read_to_string(&config)?);
        applied
            .refresh(false, render, |_, _| panic!("loaded what the terminal has"))
            .unwrap();
        let mut loads = 0;
        applied
            .refresh(true, render, |_, _| {
                loads += 1;
                Ok(())
            })
            .unwrap();
        assert_eq!(loads, 1);
    }

    /// One refresh that renders the config file, refusing "broken"; whether it
    /// loaded, and what.
    fn refreshed(applied: &mut Applied, again: bool, answers: bool) -> Option<String> {
        let config = applied.config.clone();
        let mut given = None;
        let _ = applied.refresh(
            again,
            || {
                let text = fs::read_to_string(&config)?;
                ensure!(text != "broken", "does not render");
                Ok(text)
            },
            |_, text| {
                given = Some(text.to_owned());
                ensure!(answers, "no answer");
                Ok(())
            },
        );
        given
    }

    #[test]
    fn a_load_asked_for_stays_owed_until_one_succeeds() {
        let directory = tempfile::tempdir().unwrap();
        let (config, path) = (directory.path().join("c"), directory.path().join("k"));
        fs::write(&config, "alt+s").unwrap();
        let mut applied = Applied::new(path, config.clone());
        let keys = Some("alt+s".to_owned());
        assert_eq!(refreshed(&mut applied, true, true), keys);
        assert_eq!(refreshed(&mut applied, false, true), None);

        // A second server does not answer the first time.
        assert_eq!(refreshed(&mut applied, true, false), keys);
        assert_eq!(refreshed(&mut applied, false, false), keys);
        assert_eq!(refreshed(&mut applied, false, true), keys);
        assert_eq!(refreshed(&mut applied, false, true), None);

        // A third is seen while the config does not render.
        fs::write(&config, "broken").unwrap();
        assert_eq!(refreshed(&mut applied, true, true), None);
        assert_eq!(refreshed(&mut applied, false, true), keys);
        assert_eq!(refreshed(&mut applied, false, true), None);
    }

    #[test]
    fn a_load_owed_at_the_start_does_not_count_on_the_saved_file() {
        let keys = Some("alt+s".to_owned());
        let start = || {
            let directory = tempfile::tempdir().unwrap();
            let (config, path) = (directory.path().join("c"), directory.path().join("k"));
            fs::write(&config, "alt+s").unwrap();
            fs::write(&path, "alt+s").unwrap();
            (directory, Applied::new(path, config.clone()), config)
        };
        let (_kept, mut applied, _) = start();
        assert_eq!(refreshed(&mut applied, true, false), keys);
        assert_eq!(refreshed(&mut applied, false, true), keys);
        assert_eq!(refreshed(&mut applied, false, true), None);

        let (_kept, mut applied, config) = start();
        fs::write(&config, "broken").unwrap();
        assert_eq!(refreshed(&mut applied, true, true), None);
        fs::write(&config, "alt+s").unwrap();
        assert_eq!(refreshed(&mut applied, false, true), keys);
        assert_eq!(refreshed(&mut applied, false, true), None);
    }

    #[test]
    fn bindings_taken_back_after_a_failed_load_are_written_and_loaded() {
        let directory = tempfile::tempdir().unwrap();
        let (config, path) = (directory.path().join("c"), directory.path().join("k"));
        fs::write(&config, "alt+s").unwrap();
        let mut applied = Applied::new(path.clone(), config.clone());
        refreshed(&mut applied, false, true);
        fs::write(&config, "alt+shift+t").unwrap();
        refreshed(&mut applied, false, false);
        fs::write(&config, "alt+s").unwrap();
        // The failed load may have taken some of it.
        let given = refreshed(&mut applied, false, true);
        assert_eq!(given.as_deref(), Some("alt+s"));
        assert_eq!(fs::read_to_string(&path).unwrap(), "alt+s");
    }

    #[test]
    fn a_file_that_cannot_be_written_costs_no_load_and_no_render() {
        let directory = tempfile::tempdir().unwrap();
        let (config, path) = (directory.path().join("c"), directory.path().join("k"));
        fs::write(&config, "alt+s").unwrap();
        let mut applied = Applied::new(path.clone(), config.clone());
        let renders = std::cell::Cell::new(0);
        // What was loaded, and whether the refresh went well.
        let mut pass = |again| {
            let mut given = None;
            let outcome = applied.refresh(
                again,
                || {
                    renders.set(renders.get() + 1);
                    Ok(fs::read_to_string(&config)?)
                },
                |_, text| {
                    given = Some(text.to_owned());
                    Ok(())
                },
            );
            (given, outcome.is_ok())
        };
        let (before, after) = (Some("alt+s".to_owned()), Some("alt+shift+x".to_owned()));
        assert_eq!(pass(true), (before.clone(), true));

        // The keys change while the file cannot be written.
        let blocked = path.with_extension("tmp");
        fs::create_dir(&blocked).unwrap();
        fs::write(&config, "alt+shift+x").unwrap();
        assert_eq!(pass(false), (None, false));
        // The server restarts: it gets what the file still holds, once.
        assert_eq!(pass(true), (before, false));
        assert_eq!(pass(false), (None, false));
        assert_eq!(fs::read_to_string(&path).unwrap(), "alt+s");

        // The file can be written again.
        fs::remove_dir(&blocked).unwrap();
        assert_eq!(pass(false), (after, true));
        assert_eq!(pass(false), (None, true));
        assert_eq!(fs::read_to_string(&path).unwrap(), "alt+shift+x");
        assert_eq!(renders.get(), 2);
    }

    #[test]
    fn a_file_someone_else_changed_is_written_again_before_a_load() {
        let directory = tempfile::tempdir().unwrap();
        let (config, path) = (directory.path().join("c"), directory.path().join("k"));
        fs::write(&config, "alt+s").unwrap();
        let mut applied = Applied::new(path.clone(), config);
        let keys = Some("alt+s".to_owned());
        assert_eq!(refreshed(&mut applied, true, true), keys);

        fs::remove_file(&path).unwrap();
        assert_eq!(refreshed(&mut applied, true, true), keys);
        assert_eq!(fs::read_to_string(&path).unwrap(), "alt+s");

        fs::write(&path, "alt+shift+t").unwrap();
        // Nothing is due, so nobody looks.
        assert_eq!(refreshed(&mut applied, false, true), None);
        assert_eq!(fs::read_to_string(&path).unwrap(), "alt+shift+t");
        assert_eq!(refreshed(&mut applied, true, true), keys);
        assert_eq!(fs::read_to_string(&path).unwrap(), "alt+s");
    }

    #[test]
    fn bindings_that_could_not_be_written_are_written_later() {
        let directory = tempfile::tempdir().unwrap();
        let config = directory.path().join("c");
        let place = directory.path().join("terminal");
        fs::write(&config, "alt+s").unwrap();
        fs::write(&place, "a file where the directory goes").unwrap();
        let mut applied = Applied::new(place.join("k"), config);
        assert_eq!(refreshed(&mut applied, false, true), None);
        fs::remove_file(&place).unwrap();
        let given = refreshed(&mut applied, false, true);
        assert_eq!(given.as_deref(), Some("alt+s"));
    }

    #[test]
    fn bindings_follow_the_config_and_load_only_when_they_change() {
        let directory = tempfile::tempdir().unwrap();
        let config = directory.path().join("config.toml");
        let path = directory.path().join("terminal/keys.conf");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "before").unwrap();
        fs::write(&config, "alt+s").unwrap();
        let loads = RefCell::new(Vec::new());
        let mut applied = Applied::new(path.clone(), config.clone());
        let render = || Ok(fs::read_to_string(&config)?);
        let load = |previous: Option<&str>, text: &str| {
            loads
                .borrow_mut()
                .push((previous.map(str::to_owned), text.to_owned()));
            Ok(())
        };
        applied.refresh(false, render, load).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "alt+s");
        // Nothing changed: nothing renders or loads.
        applied
            .refresh(false, || panic!("rendered unchanged"), load)
            .unwrap();
        // The terminal restarted: the same bindings load again.
        applied.refresh(true, render, load).unwrap();
        // A config that does not render keeps the bindings. (Each write
        // changes the file's length, so its stamp, however close in time.)
        fs::write(&config, "alt+x!").unwrap();
        assert!(
            applied
                .refresh(false, || anyhow::bail!("bad key"), load)
                .is_err()
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "alt+s");
        fs::write(&config, "alt+x").unwrap();
        applied.refresh(false, render, load).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "alt+x");
        // A load that fails is tried again, with nothing changed.
        fs::write(&config, "alt+yy").unwrap();
        assert!(
            applied
                .refresh(false, render, |_, _| anyhow::bail!("tmux is busy"))
                .is_err()
        );
        applied.refresh(false, render, load).unwrap();
        assert_eq!(
            *loads.borrow(),
            [
                (Some("before".into()), "alt+s".into()),
                (Some("alt+s".into()), "alt+s".into()),
                (Some("alt+s".into()), "alt+x".into()),
                (Some("alt+x".into()), "alt+yy".into()),
            ]
        );
    }

    #[test]
    fn keys_read_as_tmux_writes_them() {
        assert_eq!(tmux_key("alt+s").as_deref(), Some("M-s"));
        assert_eq!(tmux_key("alt+shift+a").as_deref(), Some("M-A"));
        assert_eq!(tmux_key("ctrl+alt+x").as_deref(), Some("C-M-x"));
        assert_eq!(tmux_key("ctrl+f12").as_deref(), Some("C-f12"));
        assert_eq!(tmux_key("alt+shift+Up").as_deref(), Some("M-S-Up"));
        assert_eq!(tmux_key("alt+#").as_deref(), Some("M-#"));
        for bad in [
            "super+s",
            "nonsense",
            "alt+nonsense",
            "alt+",
            "alt+;",
            "alt+'",
            "#",
            "f13",
            "alt+a b",
            "a\nb",
        ] {
            assert_eq!(tmux_key(bad), None, "{bad}");
        }
    }

    /// What tmux 3.8a binds besides its named keys, and what it refuses.
    #[test]
    fn tmux_binds_its_user_and_mouse_keys() {
        for (key, written) in [
            ("User0", "User0"),
            ("alt+User12", "M-User12"),
            ("Any", "Any"),
            ("MouseDown3Status", "MouseDown3Status"),
            ("alt+mousedragend1border", "M-mousedragend1border"),
            ("ctrl+WheelUpPane", "C-WheelUpPane"),
            ("MouseDown11ScrollbarUp", "MouseDown11ScrollbarUp"),
            ("^a", "C-a"),
            ("^A", "C-a"),
            ("^F1", "C-F1"),
            ("^~", "C-~"),
            ("^", "^"),
            ("^É", "C-É"),
            ("^^", "C-^"),
            ("+", "+"),
            ("ctrl++", "C-+"),
            ("ctrl+alt++", "C-M-+"),
            ("^+", "C-+"),
            ("KP+", "KP+"),
            ("alt+shift+kp+", "M-S-kp+"),
            ("^KP+", "C-KP+"),
            ("alt+ß", "M-ß"),
            ("alt+shift+é", "M-É"),
            ("0x41", "0x41"),
            ("0x23", "0x23"),
        ] {
            assert_eq!(tmux_key(key).as_deref(), Some(written), "{key}");
        }
        for bad in [
            "user0",
            "User",
            "User1000",
            "alt+Any",
            "MouseDown4Pane",
            "MouseDownPane",
            "WheelUp1Pane",
            "MouseDown1Control10",
            "FocusIn",
            "alt+^a",
            "alt+shift+ß",
            "alt+shift+ŉ",
            "shift+ǰ",
            "shift+ﬁ",
            "^İb",
            "alt+",
            "++",
            "alt+++",
            "+s",
            "+f1",
            "+kp+",
            "+User0",
            "^+s",
            "alt++s",
            "^++",
            "xkp+",
            "super+kp+",
            "^;",
            "^}",
            "^alt+a",
            "^ab",
            "alt+0x41",
            "0X41",
            "0x",
            "0x+1",
            "0x1b",
            "0xa",
            "0x110000",
        ] {
            assert_eq!(tmux_key(bad), None, "{bad}");
        }
    }

    #[test]
    fn one_tmux_key_has_one_spelling() {
        for same in [
            ["ctrl+a", "^a"],
            ["0x41", "shift+a"],
            ["alt+PageUp", "alt+ppage"],
            ["alt+ctrl+x", "ctrl+alt+x"],
            ["User0", "User00"],
            ["ctrl++", "^+"],
            ["0x2b", "+"],
            ["alt+KP+", "alt+kp+"],
            ["mousedown1pane", "MouseDown1Pane"],
        ] {
            assert_eq!(tmux_steps(same[0]), tmux_steps(same[1]), "{same:?}");
            assert!(tmux_steps(same[0]).is_some(), "{same:?}");
        }
        assert_ne!(tmux_steps("alt+a"), tmux_steps("alt+shift+a"));
    }

    #[test]
    fn one_combination_has_one_spelling() {
        for (one, other) in [
            ("super+shift+g", "shift+super+g"),
            ("kitty_mod+s", "ctrl+shift+s"),
            ("shift+kitty_mod+s", "ctrl+shift+s"),
            ("cmd+opt+A", "alt+super+a"),
            ("ctrl++", "ctrl+plus"),
            ("return", "enter"),
            ("esc", "escape"),
            ("prior", "page_up"),
            ("alt+quoteleft", "alt+grave"),
            ("alt+asciitilde", "alt+tilde"),
            ("alt+0x61", "alt+a"),
            ("alt+u0061", "alt+a"),
        ] {
            assert_eq!(combination(one), combination(other), "{one} {other}");
        }
        for (one, other) in [
            ("alt+s", "alt+shift+s"),
            ("up", "u"),
            ("backspace", "delete"),
            ("+s", "s"),
            ("alt+é", "alt+É"),
            ("kp_enter", "enter"),
            ("f1", "f11"),
            ("alt+a", "alt+0x62"),
        ] {
            assert_ne!(combination(one), combination(other), "{one} {other}");
        }
    }

    /// A shared key gives way to the worker's own, whichever action comes
    /// first; the worker's own mistakes cost those actions alone.
    #[test]
    fn a_table_is_refused_only_for_what_the_own_one_does_not_get_wrong() {
        let keys = |chooser: &str, history: &str, master: &str| GlobalKeys {
            chooser: chooser.into(),
            history: history.into(),
            master: master.into(),
            ..GlobalKeys::default()
        };
        let own = keys("alt+s", "", "nonsense");
        assert!(own.check(&own, tmux_steps).is_ok());
        assert!(
            keys("alt+s", "alt+d", "nonsense")
                .check(&own, tmux_steps)
                .is_ok()
        );
        assert!(
            keys("alt+s", "alt+s", "nonsense")
                .check(&own, tmux_steps)
                .is_err()
        );
        assert!(
            keys("alt+s", "bogus", "nonsense")
                .check(&own, tmux_steps)
                .is_err()
        );
        let last = keys("", "", "alt+s");
        assert!(keys("alt+s", "", "alt+s").check(&last, tmux_steps).is_err());
        // Of two of its own on one key, the later has it, as in tmux.
        let twice = keys("alt+s", "alt+s", "");
        assert_eq!(twice.split(tmux_steps).0, [("history", "alt+s")]);
        assert!(
            keys("alt+s", "alt+s", "alt+s")
                .check(&twice, tmux_steps)
                .is_err()
        );
    }

    #[test]
    fn an_empty_key_is_unbound() {
        let keys = GlobalKeys {
            chooser: "alt+s".into(),
            history: "alt+d".into(),
            ..GlobalKeys::default()
        };
        assert_eq!(keys.bindings().len(), 2);
        assert!(
            !keys
                .bindings()
                .iter()
                .any(|(action, _)| *action == "agents")
        );
    }
}
