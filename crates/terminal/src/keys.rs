//! The shortcuts that work anywhere. Each terminal has its own `keys` table, turns it
//! into its terminal's bindings, and keeps them applied: [`Applied`] renders the
//! bindings again when the config changes and has the terminal load them.
use anyhow::{Context, Result};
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

impl GlobalKeys {
    /// Every action and its key; an empty key leaves that action unbound.
    pub fn bindings(&self) -> Vec<(&'static str, &str)> {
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
}

/// When and what a config file last was, so a change is noticed; `None` when it
/// does not exist.
type Stamp = Option<(SystemTime, u64, u64)>;

fn stamp(path: &Path) -> Stamp {
    let metadata = fs::metadata(path).ok()?;
    Some((metadata.modified().ok()?, metadata.len(), metadata.ino()))
}

/// A terminal's bindings file, kept as the config says: rendered again when the
/// config file changes, and loaded into the terminal until it has them.
pub struct Applied {
    path: PathBuf,
    config: PathBuf,
    checked: Option<Stamp>,
    /// The bindings the config asks for.
    wanted: Option<String>,
    /// What the terminal was last given; first, what the file already held,
    /// which a terminal that includes the file has read.
    loaded: Option<String>,
}

impl Applied {
    /// The bindings at `path`, from the config at `config`.
    pub fn new(path: PathBuf, config: PathBuf) -> Self {
        let loaded = fs::read_to_string(&path).ok();
        Self {
            path,
            config,
            checked: None,
            wanted: None,
            loaded,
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

    /// Render the bindings if the config changed since the last call, and load
    /// them if the terminal does not have them yet, or always with `again`, as
    /// after the terminal restarted. `load` gets what the terminal had before,
    /// to undo bindings that are gone. A config that does not render leaves the
    /// bindings as they were; a load that fails is tried again on the next call.
    pub fn refresh(
        &mut self,
        again: bool,
        render: impl FnOnce() -> Result<String>,
        load: impl FnOnce(Option<&str>, &str) -> Result<()>,
    ) -> Result<()> {
        let now = stamp(&self.config);
        if self.checked != Some(now) {
            self.checked = Some(now);
            let text = render()?;
            if self.wanted.as_ref() != Some(&text) {
                if self.loaded.as_ref() != Some(&text) {
                    write(&self.path, &text)?;
                }
                self.wanted = Some(text);
            }
        }
        let Some(wanted) = &self.wanted else {
            return Ok(());
        };
        if !again && self.loaded.as_ref() == Some(wanted) {
            return Ok(());
        }
        load(self.loaded.as_deref(), wanted)?;
        self.loaded = Some(wanted.clone());
        Ok(())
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

/// `alt+shift+a` as tmux writes it: `M-A`. `None` when tmux has no such key.
pub fn tmux_key(key: &str) -> Option<String> {
    let mut parts: Vec<&str> = key.split('+').collect();
    let name = parts.pop()?;
    let (mut ctrl, mut alt, mut shift) = (false, false, false);
    for modifier in parts {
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
        (Some(character), None) if shift => out.extend(character.to_uppercase()),
        (Some(character), None) => out.push(character),
        _ => {
            if shift {
                out.push_str("S-");
            }
            out.push_str(name);
        }
    }
    Some(out)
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
        assert_eq!(tmux_key("super+s"), None);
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
