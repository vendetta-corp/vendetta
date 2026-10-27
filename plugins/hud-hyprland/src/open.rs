//! Opening an agent from the panel: the most recently focused window that
//! shows a client of the worker's tmux server switches to the agent's pane,
//! through `muxscope agent-focus`, and takes focus.
use anyhow::{Context, Result, ensure};
use muxscope_hyprland_ui::hyprland;
use muxscope_ui_common::{desktop::descendant, tmux::Tmux};
use std::{
    path::{Path, PathBuf},
    process::Command,
};

pub fn open(socket: &Path, pane: &str) -> Result<()> {
    let mut windows: Vec<hyprland::Window> = hyprland::query("clients")?;
    windows.retain(|window| window.pid > 0 && window.focus_history >= 0);
    windows.sort_by_key(|window| window.focus_history);
    let listed = Tmux::new(socket)
        .call(&["list-clients", "-F", "#{client_pid}\x1f#{client_name}"])
        .unwrap_or_default();
    let clients: Vec<(u32, &str)> = listed
        .lines()
        .filter_map(|line| {
            let (pid, name) = line.split_once('\x1f')?;
            Some((pid.parse().ok()?, name))
        })
        .collect();
    let (window, client) = windows
        .iter()
        .find_map(|window| {
            let pid = u32::try_from(window.pid).ok()?;
            clients
                .iter()
                .find(|(client, _)| descendant(*client, pid))
                .map(|(_, name)| (window, *name))
        })
        .context("No terminal window shows Muxscope's tmux")?;
    let output = Command::new(muxscope())
        .arg("--socket")
        .arg(socket)
        .args(["--client", client, "agent-focus", pane])
        .output()
        .context("Could not run muxscope")?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
            .trim()
            .trim_start_matches("Error: ")
    );
    ensure!(
        hyprland::valid_address(&window.address),
        "Hyprland named an invalid window"
    );
    hyprland::dispatch(&format!(
        "hl.dsp.focus({{ window = \"address:{}\" }})",
        window.address
    ))
}

/// The core beside this plugin, as the worker starts it, else on PATH.
fn muxscope() -> PathBuf {
    std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name("muxscope"))
        .filter(|core| core.is_file())
        .unwrap_or_else(|| PathBuf::from("muxscope"))
}
