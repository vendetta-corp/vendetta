//! `muxscope keys`: the bindings a terminal or multiplexer needs for the global
//! keys, from one table. Muxscope never edits a terminal's config; the owner
//! includes what this prints.
use crate::config::Config;
use anyhow::{Context, Result, ensure};
use muxscope_host::keys::tmux_key;
use std::{os::unix::process::CommandExt, path::Path, process::Command};

pub(crate) fn command(host: &str, config: &Config, path: Option<&Path>) -> Result<()> {
    if host == muxscope_host::TMUX {
        print!("{}", tmux(config, path)?);
        return Ok(());
    }
    ensure!(
        !host.is_empty()
            && host
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte == b'-'),
        "Name a host, such as tmux or kitty"
    );
    let program = std::env::current_exe()?.with_file_name(format!("muxscope-host-{host}"));
    let mut plugin = Command::new(&program);
    if let Some(path) = path {
        plugin.arg("--config").arg(path);
    }
    Err(plugin.arg("keys").exec()).with_context(|| format!("Run {}", program.display()))
}

/// The action's command line after `muxscope`, for tmux's own bindings.
fn tmux(config: &Config, path: Option<&Path>) -> Result<String> {
    let program = "\"$HOME/.local/bin/muxscope\"";
    let settings = path
        .map(|path| format!(" --config {}", path.display()))
        .unwrap_or_default();
    let target = format!("--socket #{{q:socket_path}} --client #{{q:client_name}}{settings}");
    let mut lines = String::from("# Muxscope's shortcuts, from `muxscope keys tmux`.\n");
    for (action, key) in config.global_keys.bindings() {
        let key = tmux_key(key).with_context(|| format!("tmux has no key {key}"))?;
        let popup = |title: &str, extra: &str| {
            format!(
                "bind-key -n {key} run-shell -C 'display-popup -c #{{q:client_name}} -E -w 95% -h 95% -T \" {title} \" -- \"{}\" {target}{extra}'\n",
                "$HOME/.local/bin/muxscope"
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
    fn tmux_bindings_cover_every_action_from_the_table() {
        let text = tmux(&Config::default(), None).unwrap();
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
        let mut config = Config::default();
        config.global_keys.chooser = "alt+x".into();
        config.global_keys.agents = String::new();
        let text = tmux(&config, None).unwrap();
        assert!(text.contains("bind-key -n M-x run-shell -C"));
        assert!(!text.contains("bind-key -n M-s"));
        assert!(!text.contains("select-window -t :0"));
    }
}
