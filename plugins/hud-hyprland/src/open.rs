//! What a click does, off the GTK thread. An agent opens in the most
//! recently focused window that shows a client of the worker's tmux server:
//! that client switches to the agent's pane, through `muxscope agent-focus`,
//! and the window takes focus. A command row's argv runs on its own.
use crate::card::{Click, Clicks};
use anyhow::{Context, Result, ensure};
use muxscope_hyprland_ui::hyprland;
use muxscope_ui_common::{desktop::descendant, tmux::Tmux};
use std::{
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
};

/// Carries out clicks; what fails comes back, with its card's index, to
/// show in that card's header.
pub fn clicks(socket: PathBuf) -> Result<(Clicks, Receiver<(usize, String)>)> {
    let (clicks, requests) = mpsc::channel::<(usize, Click)>();
    let (failures, failed) = mpsc::channel();
    thread::Builder::new()
        .name("hud-clicks".into())
        .spawn(move || {
            for (index, click) in requests {
                let result = match &click {
                    Click::Agent(pane) => open(&socket, pane),
                    Click::Command(argv) => run(argv),
                };
                if let Err(error) = result {
                    let error = format!("{error:#}");
                    eprintln!("muxscope-hud-hyprland: {error}");
                    if failures.send((index, error)).is_err() {
                        return;
                    }
                }
            }
        })?;
    Ok((clicks, failed))
}

/// Start `argv` detached from the panel, with nothing on its standard streams.
fn run(argv: &[String]) -> Result<()> {
    let (program, arguments) = argv.split_first().context("An empty command")?;
    let mut child = Command::new(program)
        .args(arguments)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .with_context(|| format!("Could not run {program}"))?;
    thread::Builder::new()
        .name("hud-command".into())
        .spawn(move || {
            let _ = child.wait();
        })?;
    Ok(())
}

fn open(socket: &Path, pane: &str) -> Result<()> {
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
