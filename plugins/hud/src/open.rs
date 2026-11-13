//! What a click does, off the drawing thread. A command row's argv runs on
//! its own; an agent row opens the way the desktop does it.
use anyhow::{Context, Result, ensure};
use muxscope_tmux::Tmux;
use std::{
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, Sender},
    thread,
};

/// What a row's click asks for.
pub enum Click {
    /// Open the agent in this tmux pane.
    Agent(String),
    Command(Vec<String>),
}

/// Clicks go out with the index of the card they came from.
pub type Clicks = Sender<(usize, Click)>;

/// Carries out clicks, opening agents with `agent`; what fails comes back,
/// with its card's index, to show in that card's header.
pub fn clicks(
    agent: impl Fn(&str) -> Result<()> + Send + 'static,
) -> Result<(Clicks, Receiver<(usize, String)>)> {
    let (clicks, requests) = mpsc::channel::<(usize, Click)>();
    let (failures, failed) = mpsc::channel();
    thread::Builder::new()
        .name("hud-clicks".into())
        .spawn(move || {
            for (index, click) in requests {
                let result = match &click {
                    Click::Agent(pane) => agent(pane),
                    Click::Command(argv) => run(argv),
                };
                if let Err(error) = result {
                    let error = format!("{error:#}");
                    eprintln!("muxscope-hud: {error}");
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

/// The core beside this plugin, as the worker starts it, else on PATH.
pub fn muxscope() -> PathBuf {
    std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name("muxscope"))
        .filter(|core| core.is_file())
        .unwrap_or_else(|| PathBuf::from("muxscope"))
}

/// Whether `pane` is a tmux pane, which a tmux client can show; any other is
/// its own host's to show.
pub fn tmux_pane(pane: &str) -> bool {
    pane.strip_prefix('%').is_some_and(|number| {
        !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
    })
}

/// Open an agent through its own host, with no tmux client to choose.
pub fn agent_anywhere(socket: &Path, pane: &str) -> Result<()> {
    let output = Command::new(muxscope())
        .arg("--socket")
        .arg(socket)
        .args(["agent-focus", pane])
        .output()
        .context("Could not run muxscope")?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
            .trim()
            .trim_start_matches("Error: ")
    );
    Ok(())
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
/// Open an agent in the tmux client used most recently: that client switches
/// to the agent's pane, through `muxscope agent-focus`. The client's process
/// and its ancestors come back, so the desktop can bring its terminal forward.
/// An agent no tmux client shows opens through its own host, and nothing comes
/// back to bring forward.
pub fn agent_in_latest_client(socket: &Path, pane: &str) -> Result<Vec<u32>> {
    let listed = if tmux_pane(pane) {
        Tmux::exact(socket)
            .call(&[
                "list-clients",
                "-F",
                "#{client_activity}\t#{client_pid}\t#{client_name}",
            ])
            .unwrap_or_default()
    } else {
        String::new()
    };
    let latest = listed
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            let activity: u64 = fields.next()?.parse().ok()?;
            let pid: u32 = fields.next()?.parse().ok()?;
            Some((activity, pid, fields.next()?))
        })
        .max_by_key(|(activity, _, _)| *activity);
    let Some((_, pid, client)) = latest else {
        agent_anywhere(socket, pane)?;
        return Ok(Vec::new());
    };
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
    let mut pids = vec![pid];
    while let Some((parent, _)) = muxscope_protocol::process::info(*pids.last().unwrap_or(&1))
        && parent > 1
        && pids.len() < 64
    {
        pids.push(parent);
    }
    Ok(pids)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_numbered_panes_are_tmux_panes() {
        assert!(tmux_pane("%12"));
        assert!(!tmux_pane("%k123_4"));
        assert!(!tmux_pane("%"));
        assert!(!tmux_pane(""));
        assert!(!tmux_pane("12"));
    }
}
