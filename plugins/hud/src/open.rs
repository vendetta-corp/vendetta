//! What a click does, off the drawing thread. A command row's argv runs on
//! its own; an agent row opens through the worker's `focus_agent`, which
//! shows the agent where the owner is and brings its window forward.
use anyhow::{Context, Result};
use muxscope_protocol::{Client, rpc::desktop::FocusAgent};
use muxscope_ui_common::plugin::control_socket;
use std::{
    os::unix::process::CommandExt,
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::Duration,
};

/// How long the worker has to open an agent.
const FOCUS: Duration = Duration::from_secs(15);

/// What a row's click asks for.
pub enum Click {
    /// Open the agent with this process key.
    Agent(String),
    Command(Vec<String>),
}

/// Clicks go out with the index of the card they came from.
pub type Clicks = Sender<(usize, Click)>;

/// Carries out clicks; what fails comes back, with its card's index, to show
/// in that card's header.
pub fn clicks() -> Result<(Clicks, Receiver<(usize, String)>)> {
    let (clicks, requests) = mpsc::channel::<(usize, Click)>();
    let (failures, failed) = mpsc::channel();
    thread::Builder::new()
        .name("hud-clicks".into())
        .spawn(move || {
            let mut worker = None;
            for (index, click) in requests {
                let result = match &click {
                    Click::Agent(key) => focus(&mut worker, key),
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

/// Opens the agent with process key `key` through the worker, on a
/// connection of the clicks' own.
fn focus(worker: &mut Option<Client>, key: &str) -> Result<()> {
    if worker.as_ref().is_none_or(Client::closed) {
        *worker = Some(Client::connect(&control_socket()?, "hud-clicks")?);
    }
    let worker = worker.as_ref().context("No worker connection")?;
    worker.request_timeout(
        &FocusAgent {
            process_key: Some(key.to_owned()),
            ..FocusAgent::default()
        },
        FOCUS,
    )?;
    Ok(())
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
