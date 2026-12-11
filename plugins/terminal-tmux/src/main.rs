//! tmux as a Vendetta terminal, supervised by the notification worker: serves the
//! terminal protocol for the worker's tmux server until the worker goes away, keeps
//! Vendetta's shortcuts bound there from its `keys` table, and with `tab_labels`
//! titles tmux windows after their agents.
mod labels;
mod programs;

use anyhow::{Context, Result, bail, ensure};
use clap::Parser;
use serde::Deserialize;
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use vendetta_protocol::Heartbeat;
use vendetta_terminal::keys::{Applied, GlobalKeys, tmux_key};
use vendetta_tmux::Tmux;
use vendetta_ui_common::{
    icons::{IconSet, Icons},
    plugin::{load_config, terminating},
};

/// How often the config and the tmux server are checked for the shortcuts.
const SHORTCUTS: Duration = Duration::from_secs(1);

#[derive(Parser)]
#[command(
    name = "vendetta-terminal-tmux",
    version,
    about = "tmux as a Vendetta terminal; started by the notification worker"
)]
struct Cli {
    /// Config file; defaults to $VENDETTA_CONFIG, then the Vendetta config path.
    #[arg(long)]
    config: Option<PathBuf>,
}

/// tmux as a terminal: the server Vendetta uses, window titles, and shortcuts.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    /// Read by the worker, which only supervises an enabled plugin.
    #[serde(rename = "enabled")]
    #[schemars(skip)]
    _enabled: bool,
    #[serde(rename = "command")]
    #[schemars(skip)]
    _command: Option<Vec<String>>,
    /// The tmux server's socket, an absolute path; tmux's default server when unset.
    #[serde(rename = "socket")]
    _socket: Option<PathBuf>,
    /// Title windows after the agents in them.
    #[schemars(extend("x-shared" = true))]
    tab_labels: bool,
    /// The longest title in a label, in columns.
    #[schemars(extend("x-shared" = true))]
    #[schemars(range(min = 8, max = 200))]
    tab_label_width: u16,
    /// Vendetta's shortcuts in tmux.
    #[schemars(extend("x-shared" = true))]
    keys: GlobalKeys,
    /// Read the status programs report with OSC 7501 from each pane's output.
    #[schemars(extend("x-shared" = true))]
    program_status: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            _enabled: true,
            _command: None,
            _socket: None,
            tab_labels: false,
            tab_label_width: 42,
            keys: GlobalKeys::default(),
            program_status: true,
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Config {
    icons: Option<Icons>,
    plugins: Plugins,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Plugins {
    #[serde(rename = "terminal-tmux")]
    tmux: Settings,
    #[serde(flatten)]
    _others: toml::Table,
}

fn main() {
    // tmux's pipe for a pane: no config, no worker, gone in a moment.
    let args: Vec<String> = std::env::args().collect();
    if let [_, tap, socket, pane] = &args[..]
        && tap == "tap"
    {
        if let Err(error) = programs::tap(socket, pane) {
            eprintln!("vendetta-terminal-tmux tap: {error:#}");
            std::process::exit(1);
        }
        return;
    }
    vendetta_protocol::run_main("Error", run);
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    let config: Config = load_config(cli.config.as_deref())?;
    let settings = config.plugins.tmux;
    ensure!(
        (8..=200).contains(&settings.tab_label_width),
        "plugins.terminal-tmux.tab_label_width must be 8..200"
    );
    vendetta_protocol::supervise()?;
    let client = vendetta_protocol::Client::from_env("terminal-tmux")?;
    // The worker's server, so every Vendetta process agrees on it.
    let socket = client.welcome().tmux_socket.clone();
    let tmux = Tmux::new(Some(socket.clone()))?;
    // Without it the terminal serves on, its panes carrying no program status.
    let taps = settings
        .program_status
        .then(|| programs::start(Tmux::new(Some(socket.clone()))?))
        .transpose()
        .inspect_err(|error| eprintln!("vendetta-terminal-tmux: program status: {error:#}"))
        .ok()
        .flatten();
    // Off, it leaves no hooks an earlier run set to pipe new panes.
    if !settings.program_status {
        programs::unhook(&Tmux::new(Some(socket.clone()))?);
    }
    let programs = taps
        .clone()
        .map(|taps| taps as Arc<dyn vendetta_terminal::program::Programs>);
    let path = vendetta_terminal::rpc::serve_with(Arc::new(tmux), programs)?;
    client.call("report_health", serde_json::json!({"state": "running"}))?;
    let shortcuts = Shortcuts::new(Tmux::new(Some(socket.clone()))?, cli.config)?;
    std::thread::Builder::new()
        .name("shortcuts".into())
        .spawn(move || shortcuts.run())?;
    let result = if settings.tab_labels {
        let icons = IconSet::detect(config.icons.unwrap_or(Icons::Auto));
        labels::run(
            &Tmux::new(Some(socket.clone()))?,
            &icons,
            settings.tab_label_width.into(),
        )
    } else {
        while !terminating() {
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(())
    };
    let _ = fs::remove_file(path);
    if let Some(taps) = taps {
        taps.close(&Tmux::new(Some(socket))?);
        let _ = fs::remove_file(programs::socket()?);
    }
    result.context("Tab labels")
}

/// The shortcuts of `[plugins.terminal-tmux.keys]`, kept bound in the server: in a
/// file Vendetta writes, which the server reads again whenever the table
/// changes and whenever the server restarts.
struct Shortcuts {
    tmux: Tmux,
    explicit: Option<PathBuf>,
    applied: Applied,
    /// The `vendetta` the bindings run, with the config this plugin reads.
    program: Vec<String>,
}

impl Shortcuts {
    fn new(tmux: Tmux, explicit: Option<PathBuf>) -> Result<Self> {
        let (config, named) = vendetta_protocol::config_path(explicit.clone());
        let mut program = vec![
            std::env::current_exe()?
                .with_file_name("vendetta")
                .to_string_lossy()
                .into_owned(),
        ];
        if named {
            program.extend(["--config".to_owned(), config.to_string_lossy().into_owned()]);
        }
        let path = vendetta_protocol::state_directory().join("tmux/vendetta.conf");
        Ok(Self {
            tmux,
            explicit,
            applied: Applied::new(path, config),
            program,
        })
    }

    fn run(mut self) {
        let heartbeat = Heartbeat::new("Shortcuts", Duration::from_secs(120));
        let mut server = None;
        let mut reported = String::new();
        while !terminating() {
            heartbeat.beat();
            // A server that started again has only its own config.
            let now = self.tmux.server_key().ok();
            let again = now != server;
            server = now;
            let (tmux, path, explicit, program) = (
                &self.tmux,
                self.applied.path().to_owned(),
                &self.explicit,
                &self.program,
            );
            let outcome = self.applied.refresh(
                again,
                || {
                    let config: Config = load_config(explicit.as_deref())?;
                    keys(&config.plugins.tmux.keys, program)
                },
                |previous, text| load(tmux, &path, previous, text),
            );
            let message = outcome
                .err()
                .map(|error| format!("{error:#}"))
                .unwrap_or_default();
            if !message.is_empty() && message != reported {
                eprintln!("vendetta-terminal-tmux: shortcuts: {message}");
            }
            reported = message;
            std::thread::sleep(SHORTCUTS);
        }
    }
}

/// The hooks that record recently focused panes, which the previous agent reads.
const HOOKS: [&str; 3] = [
    "window-pane-changed[110]",
    "session-window-changed[110]",
    "client-session-changed[110]",
];

/// What a server with Vendetta's keys also gets.
const SERVER: &str = concat!(
    "# Recently focused panes, recorded in tmux itself, for the previous agent.\n",
    "set-hook -g window-pane-changed[110] 'set -gF @vendetta-focus \"#{pane_id} #{=400:@vendetta-focus}\"'\n",
    "set-hook -g session-window-changed[110] 'set -gF @vendetta-focus \"#{pane_id} #{=400:@vendetta-focus}\"'\n",
    "set-hook -g client-session-changed[110] 'set -gF @vendetta-focus \"#{pane_id} #{=400:@vendetta-focus}\"'\n",
    "# Distinguish Shift+Enter from Enter in apps that request extended keys.\n",
    "set -s extended-keys on\n",
    "set -s extended-keys-format csi-u\n",
);

/// The keys `text` binds in the root table.
fn bound(text: &str) -> BTreeSet<&str> {
    text.lines()
        .filter_map(|line| line.strip_prefix("bind-key -n "))
        .filter_map(|rest| rest.split_whitespace().next())
        .collect()
}

/// Have the server read `text` at `path`, after unbinding what `previous` bound
/// and `text` no longer does. A server that is not running reads it once it starts.
fn load(tmux: &Tmux, path: &Path, previous: Option<&str>, text: &str) -> Result<()> {
    if !tmux.server_running()? {
        return Ok(());
    }
    let keeps = bound(text);
    let previous = previous.unwrap_or_default();
    for key in bound(previous).difference(&keeps) {
        let _ = tmux.call(&["unbind-key", "-n", key]);
    }
    // The last key gone: the focus hooks go with it. The extended keys stay as
    // they are, since the server's own config may want them too.
    if previous.contains(SERVER) && !text.contains(SERVER) {
        for hook in HOOKS {
            let _ = tmux.call(&["set-hook", "-gu", hook]);
        }
    }
    let path = path.to_str().context("Non-UTF8 state directory")?;
    tmux.call(&["source-file", path])?;
    Ok(())
}

/// A word for tmux and the shell both, in double quotes.
fn quoted(word: &str) -> Result<String> {
    if word
        .chars()
        .any(|c| c.is_control() || matches!(c, '"' | '\'' | '\\' | '$' | '`' | '#' | ';'))
    {
        bail!("Vendetta's shortcuts cannot name {word}");
    }
    Ok(format!("\"{word}\""))
}

/// The tmux lines for every key of `table`, each running `program`, or the
/// chooser beside it for the chooser's popups.
fn keys(table: &GlobalKeys, program: &[String]) -> Result<String> {
    let words = |program: &[String]| -> Result<String> {
        Ok(program
            .iter()
            .map(|word| quoted(word))
            .collect::<Result<Vec<_>>>()?
            .join(" "))
    };
    // The chooser's popups run `vendetta tui`; navigation `vendetta` commands.
    use vendetta_terminal::keys::{ChooserView, chooser_command};
    let chooser = |view| words(&chooser_command(program, view, None, None));
    let program = words(program)?;
    let target = "--socket #{q:socket_path} --client #{q:client_name}";
    let mut lines = String::from(
        "# Vendetta's shortcuts, kept by vendetta-terminal-tmux from [plugins.terminal-tmux.keys].\n",
    );
    for (action, key) in table.bindings() {
        let key = tmux_key(key).with_context(|| format!("tmux has no key {key}"))?;
        let popup = |view: ChooserView| -> Result<String> {
            Ok(format!(
                "bind-key -n {key} run-shell -C 'display-popup -c #{{q:client_name}} -E -w 95% -h 95% -T \"{}\" -- {} {target}'\n",
                view.title(),
                chooser(view)?,
            ))
        };
        lines.push_str(&match action {
            "chooser" | "history" | "overview" => {
                popup(ChooserView::of_action(action).expect("a chooser's action"))?
            }
            "master" => {
                format!("bind-key -n {key} run-shell -b '{program} {target} master-focus'\n")
            }
            "previous" => {
                format!("bind-key -n {key} run-shell -b '{program} {target} last-agent'\n")
            }
            "agents" => format!("bind-key -n {key} select-window -t :0\n"),
            // tmux drops a job's stderr; its output is what tmux shows.
            "layout" => format!(
                "bind-key -n {key} run-shell -b '{program} {target} agents-layout 2>&1 || :'\n"
            ),
            other => bail!("Unknown action {other}"),
        });
    }
    // Server-wide settings only for a server that has some of Vendetta's keys.
    if !table.bindings().is_empty() {
        lines.push_str(SERVER);
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_schema_is_current() {
        vendetta_protocol::plugin_settings::check_settings_schema::<Settings>(
            "terminal-tmux",
            env!("CARGO_MANIFEST_DIR"),
        );
    }

    #[test]
    fn settings_belong_to_the_plugin_and_typos_are_refused() {
        let config: Config = toml::from_str(
            "icons = 'text'\n[plugins.terminal-tmux]\nsocket = '/tmp/x'\nenabled = true\n\
             tab_labels = true\ntab_label_width = 30\n[plugins.other]\nanything = 1\n",
        )
        .unwrap();
        assert!(config.plugins.tmux.tab_labels);
        assert_eq!(config.plugins.tmux.tab_label_width, 30);
        let defaults: Config = toml::from_str("[plugins.terminal-tmux]\n").unwrap();
        assert!(!defaults.plugins.tmux.tab_labels);
        assert_eq!(defaults.plugins.tmux.tab_label_width, 42);
        assert!(toml::from_str::<Config>("[plugins.terminal-tmux]\ntab_label = true\n").is_err());
    }

    /// Every action with a key.
    fn all() -> GlobalKeys {
        GlobalKeys {
            chooser: "alt+s".into(),
            history: "alt+d".into(),
            overview: "alt+w".into(),
            master: "alt+shift+a".into(),
            previous: "alt+shift+d".into(),
            agents: "alt+a".into(),
            layout: "alt+z".into(),
        }
    }

    fn program() -> Vec<String> {
        vec!["/home/me/.local/bin/vendetta".into()]
    }

    #[test]
    fn keys_belong_to_the_plugin_table() {
        let config: Config =
            toml::from_str("[plugins.terminal-tmux.keys]\nchooser = 'alt+x'\nagents = ''\n")
                .unwrap();
        assert_eq!(config.plugins.tmux.keys.chooser, "alt+x");
        assert_eq!(config.plugins.tmux.keys.history, "");
        assert!(
            toml::from_str::<Config>("[plugins.terminal-tmux.keys]\nchoser = 'alt+x'\n").is_err()
        );
    }

    #[test]
    fn a_key_no_longer_bound_is_found() {
        let before = keys(&all(), &program()).unwrap();
        let table = GlobalKeys {
            chooser: "alt+x".into(),
            agents: String::new(),
            ..all()
        };
        let after = keys(&table, &program()).unwrap();
        let gone: Vec<_> = bound(&before).difference(&bound(&after)).copied().collect();
        assert_eq!(gone, ["M-a", "M-s"]);
        assert!(bound(&after).contains("M-x"));
    }

    #[test]
    fn paths_tmux_or_the_shell_would_read_are_refused() {
        assert!(keys(&all(), &["/tmp/a#{b}/vendetta".into()]).is_err());
        assert!(keys(&all(), &["/tmp/a'b/vendetta".into()]).is_err());
        let spaced = keys(
            &all(),
            &[
                "/tmp/a b/vendetta".into(),
                "--config".into(),
                "/tmp/c.toml".into(),
            ],
        )
        .unwrap();
        assert!(
            spaced
                .contains("-- \"/tmp/a b/vendetta\" \"--config\" \"/tmp/c.toml\" \"tui\" \"--picker\" --socket"),
            "{spaced}"
        );
    }

    #[test]
    fn bindings_cover_every_action_from_the_table() {
        let text = keys(&all(), &program()).unwrap();
        for binding in [
            "bind-key -n M-s run-shell -C 'display-popup",
            "bind-key -n M-d ",
            "\"tui\" \"--focus\" \"history\" \"--picker\" --socket",
            "bind-key -n M-w ",
            "\"tui\" \"--overview\" \"--picker\" --socket",
            "bind-key -n M-A run-shell -b",
            "master-focus",
            "bind-key -n M-D run-shell -b",
            "last-agent",
            "bind-key -n M-a select-window -t :0",
            "bind-key -n M-z run-shell -b",
            "agents-layout",
        ] {
            assert!(text.contains(binding), "{binding} missing from:\n{text}");
        }
        assert!(
            text.contains("-- \"/home/me/.local/bin/vendetta\" \"tui\" \"--picker\" --socket"),
            "{text}"
        );
        assert!(
            text.contains("'\"/home/me/.local/bin/vendetta\" --socket"),
            "{text}"
        );
    }

    #[test]
    fn a_remapped_key_changes_the_binding() {
        let table = GlobalKeys {
            chooser: "alt+x".into(),
            agents: String::new(),
            ..all()
        };
        let text = keys(&table, &program()).unwrap();
        assert!(text.contains("bind-key -n M-x run-shell -C"));
        assert!(!text.contains("bind-key -n M-s"));
        assert!(!text.contains("select-window -t :0"));
    }

    #[test]
    fn no_keys_leave_the_server_alone() {
        let text = keys(&GlobalKeys::default(), &program()).unwrap();
        assert!(bound(&text).is_empty(), "{text}");
        assert!(
            !text.contains("set-hook") && !text.contains("extended-keys"),
            "{text}"
        );
        let one = GlobalKeys {
            chooser: "alt+s".into(),
            ..GlobalKeys::default()
        };
        assert!(keys(&one, &program()).unwrap().contains(SERVER));
    }
}
