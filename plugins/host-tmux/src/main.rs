//! tmux as a Muxscope host, supervised by the notification worker: serves the
//! host protocol for the worker's tmux server until the worker goes away, and
//! with `tab_labels` titles tmux windows after their agents. `keys` prints the
//! bindings for Muxscope's shortcuts.
mod labels;

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use muxscope_host::keys::{GlobalKeys, tmux_key};
use muxscope_tmux::Tmux;
use muxscope_ui_common::{
    icons::{IconSet, Icons},
    plugin::{load_config, terminating, watch_termination},
};
use serde::Deserialize;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

#[derive(Parser)]
#[command(
    name = "muxscope-host-tmux",
    version,
    about = "tmux as a Muxscope host; started by the notification worker"
)]
struct Cli {
    /// Config file; defaults to $MUXSCOPE_CONFIG, then the Muxscope config path.
    #[arg(long)]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Print the tmux.conf lines for Muxscope's shortcuts.
    Keys,
}

/// `[plugins.host-tmux]`.
#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    /// Read by the worker, which only supervises an enabled plugin.
    #[serde(rename = "enabled")]
    _enabled: bool,
    #[serde(rename = "command")]
    _command: Option<Vec<String>>,
    /// Read by the core, which tells this plugin the server it serves.
    #[serde(rename = "socket")]
    _socket: Option<PathBuf>,
    /// Title windows after the agents in them.
    tab_labels: bool,
    /// The longest title in a label, in columns.
    tab_label_width: u16,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            _enabled: true,
            _command: None,
            _socket: None,
            tab_labels: false,
            tab_label_width: 42,
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Config {
    icons: Option<Icons>,
    global_keys: GlobalKeys,
    plugins: Plugins,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Plugins {
    #[serde(rename = "host-tmux")]
    tmux: Settings,
    #[serde(flatten)]
    _others: toml::Table,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("Error: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    let config: Config = load_config(cli.config.as_deref())?;
    if let Some(Command::Keys) = cli.command {
        print!("{}", keys(&config.global_keys, cli.config.as_deref())?);
        return Ok(());
    }
    let settings = config.plugins.tmux;
    ensure!(
        (8..=200).contains(&settings.tab_label_width),
        "plugins.host-tmux.tab_label_width must be 8..200"
    );
    muxscope_protocol::exit_on_panic();
    watch_termination()?;
    let client = muxscope_protocol::Client::from_env("host-tmux")?;
    // The worker's server, so every Muxscope process agrees on it.
    let socket = client.welcome().tmux_socket.clone();
    let tmux = Tmux::new(Some(socket.clone()))?;
    let path = muxscope_host::rpc::serve(Arc::new(tmux))?;
    client.call("report_health", serde_json::json!({"state": "running"}))?;
    let result = if settings.tab_labels {
        let icons = IconSet::detect(config.icons.unwrap_or(Icons::Auto));
        labels::run(
            &Tmux::new(Some(socket))?,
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
    result.context("Tab labels")
}

/// The tmux.conf lines for every global key.
fn keys(table: &GlobalKeys, config: Option<&Path>) -> Result<String> {
    let program = "\"$HOME/.local/bin/muxscope\"";
    let settings = config
        .map(|path| format!(" --config {}", path.display()))
        .unwrap_or_default();
    let target = format!("--socket #{{q:socket_path}} --client #{{q:client_name}}{settings}");
    let mut lines = String::from("# Muxscope's shortcuts, from `muxscope keys tmux`.\n");
    for (action, key) in table.bindings() {
        let key = tmux_key(key).with_context(|| format!("tmux has no key {key}"))?;
        let popup = |title: &str, extra: &str| {
            format!(
                "bind-key -n {key} run-shell -C 'display-popup -c #{{q:client_name}} -E -w 95% -h 95% -T \" {title} \" -- \"$HOME/.local/bin/muxscope\" {target}{extra}'\n",
            )
        };
        lines.push_str(&match action {
            "chooser" => popup("Muxscope", ""),
            "history" => popup("Muxscope", " --focus history"),
            "overview" => popup("Overview", " --overview"),
            "master" => {
                format!("bind-key -n {key} run-shell -b '{program} {target} master-focus'\n")
            }
            "previous" => {
                format!("bind-key -n {key} run-shell -b '{program} {target} last-agent'\n")
            }
            "agents" => format!("bind-key -n {key} select-window -t :0\n"),
            other => anyhow::bail!("Unknown action {other}"),
        });
    }
    lines.push_str(concat!(
        "# Recently focused panes, recorded in tmux itself, for the previous agent.\n",
        "set-hook -g window-pane-changed[110] 'set -gF @muxscope-focus \"#{pane_id} #{=400:@muxscope-focus}\"'\n",
        "set-hook -g session-window-changed[110] 'set -gF @muxscope-focus \"#{pane_id} #{=400:@muxscope-focus}\"'\n",
        "set-hook -g client-session-changed[110] 'set -gF @muxscope-focus \"#{pane_id} #{=400:@muxscope-focus}\"'\n",
        "# Distinguish Shift+Enter from Enter in apps that request extended keys.\n",
        "set -s extended-keys on\n",
        "set -s extended-keys-format csi-u\n",
    ));
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_belong_to_the_plugin_and_typos_are_refused() {
        let config: Config = toml::from_str(
            "icons = 'text'\n[plugins.host-tmux]\nsocket = '/tmp/x'\nenabled = true\n\
             tab_labels = true\ntab_label_width = 30\n[plugins.other]\nanything = 1\n",
        )
        .unwrap();
        assert!(config.plugins.tmux.tab_labels);
        assert_eq!(config.plugins.tmux.tab_label_width, 30);
        let defaults: Config = toml::from_str("[plugins.host-tmux]\n").unwrap();
        assert!(!defaults.plugins.tmux.tab_labels);
        assert_eq!(defaults.plugins.tmux.tab_label_width, 42);
        assert!(toml::from_str::<Config>("[plugins.host-tmux]\ntab_label = true\n").is_err());
    }

    #[test]
    fn bindings_cover_every_action_from_the_table() {
        let text = keys(&GlobalKeys::default(), None).unwrap();
        for binding in [
            "bind-key -n M-s run-shell -C 'display-popup",
            "bind-key -n M-d ",
            "--focus history",
            "bind-key -n M-w ",
            "--overview",
            "bind-key -n M-A run-shell -b",
            "master-focus",
            "bind-key -n M-D run-shell -b",
            "last-agent",
            "bind-key -n M-a select-window -t :0",
        ] {
            assert!(text.contains(binding), "{binding} missing from:\n{text}");
        }
    }

    #[test]
    fn a_remapped_key_changes_the_binding() {
        let table = GlobalKeys {
            chooser: "alt+x".into(),
            agents: String::new(),
            ..GlobalKeys::default()
        };
        let text = keys(&table, None).unwrap();
        assert!(text.contains("bind-key -n M-x run-shell -C"));
        assert!(!text.contains("bind-key -n M-s"));
        assert!(!text.contains("select-window -t :0"));
    }
}
