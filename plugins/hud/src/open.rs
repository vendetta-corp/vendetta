//! What a click does, off the drawing thread. A command row's argv runs on
//! its own; an agent row opens the way the desktop does it.
use anyhow::{Context, Result};
use std::{
    os::unix::process::CommandExt,
    path::PathBuf,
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
