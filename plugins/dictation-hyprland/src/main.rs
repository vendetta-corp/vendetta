//! The Hyprland dictation frontend. The `muxscope-dictation` plugin starts it
//! for each session: it captures the focused window and reports its process,
//! binds the cancel key while the session records or transcribes, and copies
//! and pastes the transcript. The HUD shows the session. Nothing else in
//! Muxscope knows about Hyprland.
mod cancel;
mod delivery;
mod settings;

use anyhow::{Result, bail};
use cancel::Cancel;
use clap::{Parser, Subcommand};
use muxscope_dictation::frontend::{Event, Input, Intent, Outcome, Output, Request, receive, send};
use settings::Settings;
use std::{
    io::BufReader,
    sync::mpsc::{self, Sender},
    thread::{self, JoinHandle},
};

#[derive(Parser)]
#[command(
    name = "muxscope-dictation-hyprland",
    version,
    about = "Hyprland frontend for muxscope-dictation; the plugin starts it for each session"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Check the desktop tools.
    Doctor,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("muxscope-dictation-hyprland: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    let settings = Settings::load()?;
    if let Some(Command::Doctor) = cli.command {
        return doctor(&settings);
    }
    // Before the session starts recording.
    let target = delivery::capture_target(&settings).ok();
    let (controls, outgoing) = mpsc::channel::<Input>();
    // The session submits to the agent shown in this window, if there is one.
    if let Some(pid) = target
        .as_ref()
        .map(|target| target.pid)
        .filter(|pid| *pid > 0)
    {
        controls.send(Input::Focus { pid })?;
    }
    let writer = thread::Builder::new()
        .name("dictation-output".into())
        .spawn(move || {
            let mut stdout = std::io::stdout();
            while let Ok(input) = outgoing.recv() {
                if send(&mut stdout, &input).is_err() {
                    return;
                }
            }
        })?;
    // Until the session ends; Hyprland drops the bind should this process die.
    let mut cancel = (!settings.cancel_key.is_empty())
        .then(|| Cancel::bind(&settings.cancel_key))
        .and_then(|bound| {
            bound
                .inspect_err(|error| eprintln!("muxscope-dictation-hyprland: {error:#}"))
                .ok()
        });
    let mut deliveries = Vec::new();
    let mut reader = BufReader::new(std::io::stdin());
    while let Ok(Some(output)) = receive::<Output>(&mut reader) {
        match output {
            Output::Event { event } => {
                // Nothing cancels a transcript on its way to an agent.
                if event.ended() || matches!(event, Event::Sending { .. }) {
                    cancel.take();
                }
            }
            // Nothing here holds the keyboard.
            Output::Request {
                id,
                request: Request::ReleaseKeyboard,
            } => controls.send(Input::Response {
                id,
                ok: true,
                outcome: None,
                error: None,
            })?,
            Output::Request {
                id,
                request: Request::Deliver { transcript, intent },
            } => deliveries.extend(deliver(
                id,
                transcript,
                intent,
                target.clone(),
                &settings,
                &controls,
            )),
            Output::Finished { .. } => break,
        }
    }
    drop(cancel);
    for delivery in deliveries {
        let _ = delivery.join();
    }
    drop(controls);
    let _ = writer.join();
    Ok(())
}

/// Copy, and paste when allowed, while the session's lines keep coming.
fn deliver(
    id: u64,
    transcript: String,
    intent: Intent,
    target: Option<delivery::WindowTarget>,
    settings: &Settings,
    controls: &Sender<Input>,
) -> Option<JoinHandle<()>> {
    let (settings, controls) = (settings.clone(), controls.clone());
    let worker = thread::Builder::new()
        .name("dictation-delivery".into())
        .spawn(move || {
            let outcome = match (intent, &target) {
                (Intent::CapturedTarget, Some(target)) => {
                    delivery::deliver(&transcript, target, &settings)
                }
                (Intent::CapturedTarget, None) => {
                    delivery::copy_only(&transcript, &settings).map(|_| Outcome::TargetUnavailable)
                }
                (Intent::ClipboardOnly, _) => delivery::copy_only(&transcript, &settings),
            };
            let _ = controls.send(match outcome {
                Ok(outcome) => Input::Response {
                    id,
                    ok: true,
                    outcome: Some(outcome),
                    error: None,
                },
                Err(error) => Input::Response {
                    id,
                    ok: false,
                    outcome: None,
                    error: Some(format!("{error:#}")),
                },
            });
        });
    worker
        .inspect_err(|error| eprintln!("muxscope-dictation-hyprland: could not deliver: {error}"))
        .ok()
}

fn doctor(settings: &Settings) -> Result<()> {
    for command in [&settings.hyprctl_command, &settings.wl_copy_command] {
        if !delivery::command_exists(command) {
            bail!("required command `{command}` was not found in PATH");
        }
    }
    println!("The desktop tools are ready");
    Ok(())
}
