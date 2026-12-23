//! The shortcuts of `[plugins.terminal-kitty.keys]`, kept in Kitty: a file Vendetta
//! writes, which kitty.conf includes and every running Kitty reloads whenever the
//! table changes.
use crate::{Settings, kitty::Kitty, load, rc, write_kitten};
use anyhow::{Context, Result};
use serde_json::json;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use vendetta_protocol_rt::Heartbeat;
use vendetta_terminal::keys::Applied;

/// How often the config is checked.
const CHECK: Duration = Duration::from_secs(1);

pub struct Shortcuts {
    kitty: Arc<Kitty>,
    explicit: Option<PathBuf>,
    applied: Applied,
    program: Vec<String>,
}

impl Shortcuts {
    pub fn new(kitty: Arc<Kitty>, explicit: Option<PathBuf>) -> Result<Self> {
        let (config, named) = vendetta_protocol_rt::config_path(explicit.clone());
        let mut program = vec![
            std::env::current_exe()?
                .with_file_name("vendetta")
                .to_string_lossy()
                .into_owned(),
        ];
        if named {
            program.extend(["--config".to_owned(), config.to_string_lossy().into_owned()]);
        }
        Ok(Self {
            kitty,
            explicit,
            applied: Applied::new(path(), config),
            program,
        })
    }

    pub fn run(mut self) {
        let heartbeat = Heartbeat::new("Shortcuts", Duration::from_secs(120));
        let mut reported = String::new();
        // A Kitty reads the file once its config includes it.
        let mut again = match include(&kitty_conf(), self.applied.path()) {
            Ok(added) => added,
            Err(error) => {
                eprintln!("vendetta-terminal-kitty: shortcuts: {error:#}");
                false
            }
        };
        // The process ends when the worker goes away.
        loop {
            heartbeat.beat();
            let (kitty, explicit, program) = (&self.kitty, &self.explicit, &self.program);
            let outcome = self.applied.refresh(
                again,
                || keys(&load(explicit.as_deref())?, program),
                |_, _| {
                    reload(kitty);
                    Ok(())
                },
            );
            again = false;
            let message = outcome
                .err()
                .map(|error| format!("{error:#}"))
                .unwrap_or_default();
            if !message.is_empty() && message != reported {
                eprintln!("vendetta-terminal-kitty: shortcuts: {message}");
            }
            reported = message;
            std::thread::sleep(CHECK);
        }
    }
}

/// The file the shortcuts are in, beside the kitten.
fn path() -> PathBuf {
    vendetta_protocol_rt::state_directory().join("kitty/vendetta.conf")
}

/// The kitty.conf Kitty reads: in `KITTY_CONFIG_DIRECTORY`, else Kitty's folder
/// of the XDG config directory.
fn kitty_conf() -> PathBuf {
    let directory = std::env::var_os("KITTY_CONFIG_DIRECTORY")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("XDG_CONFIG_HOME").map(|home| PathBuf::from(home).join("kitty"))
        })
        .unwrap_or_else(|| home().join(".config/kitty"));
    directory.join("kitty.conf")
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

/// `path` as an include line writes it: under the home folder with `~`, so a
/// kitty.conf shared between hosts names it on each.
fn written(path: &Path) -> String {
    match path.strip_prefix(home()) {
        Ok(rest) if !home().as_os_str().is_empty() => format!("~/{}", rest.display()),
        _ => path.display().to_string(),
    }
}

/// The file an include line of `conf` names.
fn named(conf: &Path, line: &str) -> Option<PathBuf> {
    let value = line.trim().strip_prefix("include")?;
    if !value.starts_with(char::is_whitespace) {
        return None;
    }
    let value = value.trim();
    let home = home();
    let expanded = if let Some(rest) = value.strip_prefix("~/") {
        home.join(rest)
    } else if let Some(rest) = value
        .strip_prefix("$HOME/")
        .or_else(|| value.strip_prefix("${HOME}/"))
    {
        home.join(rest)
    } else {
        PathBuf::from(value)
    };
    Some(if expanded.is_absolute() {
        expanded
    } else {
        conf.parent()?.join(expanded)
    })
}

/// Have `conf` include `file`, last, unless a line includes it already; true
/// when it did not.
fn include(conf: &Path, file: &Path) -> Result<bool> {
    let text = match fs::read_to_string(conf) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error).with_context(|| format!("Read {}", conf.display())),
    };
    let same = |other: &Path| {
        other == file
            || fs::canonicalize(other).ok() == fs::canonicalize(file).ok() && other.exists()
    };
    if text
        .lines()
        .filter_map(|line| named(conf, line))
        .any(|other| same(&other))
    {
        return Ok(false);
    }
    fs::create_dir_all(conf.parent().context("kitty.conf needs a folder")?)?;
    let mut out = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(conf)?;
    let gap = if text.is_empty() || text.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    write!(
        out,
        "{gap}# Vendetta's shortcuts, kept by vendetta-terminal-kitty from [plugins.terminal-kitty.keys].\ninclude {}\n",
        written(file)
    )?;
    Ok(true)
}

/// Every running Kitty reads its config again, the shortcuts included.
fn reload(kitty: &Kitty) {
    for instance in kitty.instances() {
        let payload = json!({"paths": [], "override": [], "ignore_overrides": false});
        if let Err(error) = rc::act(&instance.socket, "load-config", payload) {
            eprintln!(
                "vendetta-terminal-kitty: shortcuts: {} did not reload: {error:#}",
                instance.socket
            );
        }
    }
}

/// The kitty.conf lines for every key of the table, each running `program`.
pub fn keys(settings: &Settings, program: &[String]) -> Result<String> {
    let kitten = write_kitten()?;
    let kitten = kitten.to_str().context("Non-UTF8 state directory")?;
    let style = settings.popup.as_str();
    let mut lines = String::from(
        "# Vendetta's shortcuts, kept by vendetta-terminal-kitty from [plugins.terminal-kitty.keys].\n\
         allow_remote_control socket-only\n\
         # The plugin needs a socket. Uncomment this unless your kitty.conf sets one:\n\
         # listen_on unix:/tmp/kitty-vendetta.sock\n\
         # Forward Shift+Enter distinctly through tmux.\n\
         map shift+enter send_text normal,application \\x1b[13;2u\n",
    );
    for (action, key) in settings.keys.bindings() {
        // A chooser's popup runs its finished command line, as terminal-kitty's own
        // shortcut sends it; the kitten adds only the viewport.
        let command = match vendetta_terminal::keys::ChooserView::of_action(action) {
            Some(view) => vendetta_terminal::keys::chooser_command(program, view, None, None),
            None => program.to_vec(),
        };
        lines.push_str(&format!(
            "map --allow-fallback=shifted,ascii {key} kitten {kitten} route {key} {action} {style} {}\n",
            command.join(" "),
        ));
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_include_is_added_once_and_last() {
        let directory = tempfile::tempdir().unwrap();
        let conf = directory.path().join("kitty/kitty.conf");
        let file = directory.path().join("state/vendetta.conf");
        fs::create_dir_all(conf.parent().unwrap()).unwrap();
        fs::write(&conf, "font_size 12").unwrap();
        assert!(include(&conf, &file).unwrap());
        assert!(!include(&conf, &file).unwrap());
        let text = fs::read_to_string(&conf).unwrap();
        assert!(text.starts_with("font_size 12\n# Vendetta's"), "{text}");
        assert!(
            text.ends_with(&format!("include {}\n", file.display())),
            "{text}"
        );
        assert_eq!(text.matches("include ").count(), 1);
    }

    #[test]
    fn an_include_written_another_way_counts() {
        let directory = tempfile::tempdir().unwrap();
        let conf = directory.path().join("kitty.conf");
        let file = directory.path().join("vendetta.conf");
        fs::write(&file, "").unwrap();
        fs::write(&conf, "include ./vendetta.conf\n").unwrap();
        assert!(!include(&conf, &file).unwrap());
        // A missing kitty.conf is created with the include alone.
        let fresh = directory.path().join("new/kitty.conf");
        assert!(include(&fresh, &file).unwrap());
        assert!(fs::read_to_string(&fresh).unwrap().contains("include "));
    }

    #[test]
    fn names_resolve_as_kitty_reads_them() {
        let conf = Path::new("/etc/kitty/kitty.conf");
        assert_eq!(
            named(conf, "include vendetta.conf"),
            Some("/etc/kitty/vendetta.conf".into())
        );
        assert_eq!(
            named(conf, "  include   /a/b.conf "),
            Some("/a/b.conf".into())
        );
        assert_eq!(named(conf, "includes x"), None);
        assert_eq!(named(conf, "# include x"), None);
        assert_eq!(named(conf, "include ~/x.conf"), Some(home().join("x.conf")));
    }

    #[test]
    fn a_remapped_key_changes_its_line() {
        let config = crate::tests::parse(
            "[plugins.terminal-kitty]\npopup = 'overlay'\n[plugins.terminal-kitty.keys]\nchooser = 'alt+x'\nhistory = 'alt+d'\nmaster = 'alt+shift+a'\nagents = ''\n",
        )
        .unwrap();
        let text = keys(&config, &["/bin/vendetta".into()]).unwrap();
        assert!(text.contains(" alt+x kitten "), "{text}");
        assert!(
            text.contains(" route alt+x chooser overlay /bin/vendetta tui --picker\n"),
            "{text}"
        );
        assert!(
            text.contains(
                " route alt+d history overlay /bin/vendetta tui --focus history --picker\n"
            ),
            "{text}"
        );
        assert!(
            text.contains(" route alt+shift+a master overlay /bin/vendetta\n"),
            "{text}"
        );
        assert!(!text.contains(" agents "), "{text}");
        assert!(crate::tests::parse("[plugins.terminal-kitty.keys]\nchoser = 'x'\n").is_err());
    }
}
