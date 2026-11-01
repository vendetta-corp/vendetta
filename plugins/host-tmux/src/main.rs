//! tmux as a Muxscope host. A Muxscope process needing a tmux server starts this
//! beside it and talks to it over the host protocol until it closes stdin; no
//! worker is needed, and a machine without this program has no tmux host. `keys`
//! prints the bindings for Muxscope's shortcuts.
use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use muxscope_host::keys::{GlobalKeys, tmux_key};
use muxscope_tmux::Tmux;
use serde::Deserialize;
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Parser)]
#[command(
    name = "muxscope-host-tmux",
    version,
    about = "tmux as a Muxscope host"
)]
struct Cli {
    /// Config file; defaults to $MUXSCOPE_CONFIG, then the Muxscope config path.
    #[arg(long)]
    config: Option<PathBuf>,
    /// The tmux server's socket.
    #[arg(long)]
    socket: Option<PathBuf>,
    /// Serve the host protocol here until stdin closes.
    #[arg(long)]
    serve: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Print the tmux.conf lines for Muxscope's shortcuts.
    Keys,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Config {
    global_keys: GlobalKeys,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("Error: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    if let Some(Command::Keys) = cli.command {
        let (path, _) = muxscope_protocol::config_path(cli.config.clone());
        let config: Config = match fs::read_to_string(&path) {
            Ok(text) => {
                toml::from_str(&text).with_context(|| format!("Read {}", path.display()))?
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Config::default(),
            Err(error) => return Err(error.into()),
        };
        print!("{}", keys(&config.global_keys, cli.config.as_deref())?);
        return Ok(());
    }
    let path = cli.serve.context("Say where to serve with --serve")?;
    let tmux = Tmux::new(cli.socket)?;
    muxscope_host::rpc::serve_at(&path, Arc::new(tmux))?;
    // The process that started this holds the other end of stdin.
    let _ = std::io::stdin().read_to_end(&mut Vec::new());
    let _ = fs::remove_file(path);
    Ok(())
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
