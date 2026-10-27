//! The Hyprland dictation frontend. The `muxscope-dictation` plugin starts it
//! for each session: it captures the focused window and reports its process,
//! shows the recording in a layer-shell overlay that follows Noctalia's theme,
//! and copies and pastes the transcript. Nothing else in Muxscope knows about
//! Hyprland.
mod delivery;
mod overlay;
mod safe_file;
mod settings;
mod theme;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use muxscope_dictation::frontend::{Input, Intent, Outcome, Output, Request, receive, send};
use settings::Settings;
use std::{
    io::BufReader,
    sync::mpsc::{self, Sender},
    thread,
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
    /// Check GTK layer shell and the desktop tools.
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
    // Before the overlay appears.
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
    thread::Builder::new()
        .name("dictation-output".into())
        .spawn(move || {
            let mut stdout = std::io::stdout();
            while let Ok(input) = outgoing.recv() {
                if send(&mut stdout, &input).is_err() {
                    return;
                }
            }
        })?;
    let (events, incoming) = mpsc::channel();
    {
        let (controls, settings) = (controls.clone(), settings.clone());
        // At the end of the session's lines, dropping `events` tells the overlay.
        thread::Builder::new()
            .name("dictation-input".into())
            .spawn(move || {
                let mut reader = BufReader::new(std::io::stdin());
                while let Ok(Some(output)) = receive::<Output>(&mut reader) {
                    let delivered = match output {
                        Output::Event { event } => events.send(event).is_ok(),
                        // The overlay never holds the keyboard.
                        Output::Request {
                            id,
                            request: Request::ReleaseKeyboard,
                        } => controls
                            .send(Input::Response {
                                id,
                                ok: true,
                                outcome: None,
                                error: None,
                            })
                            .is_ok(),
                        Output::Request {
                            id,
                            request: Request::Deliver { transcript, intent },
                        } => {
                            deliver(id, transcript, intent, target.clone(), &settings, &controls);
                            true
                        }
                        // The final event already set the overlay's closing time.
                        Output::Finished { .. } => true,
                    };
                    if !delivered {
                        return;
                    }
                }
            })?;
    }
    overlay::run(
        incoming,
        controls,
        settings.colors_file,
        settings.settings_file,
    )
}

/// Copy, and paste when allowed, beside the overlay, which keeps animating.
fn deliver(
    id: u64,
    transcript: String,
    intent: Intent,
    target: Option<delivery::WindowTarget>,
    settings: &Settings,
    controls: &Sender<Input>,
) {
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
    if let Err(error) = worker {
        eprintln!("muxscope-dictation-hyprland: could not deliver: {error}");
    }
}

fn doctor(settings: &Settings) -> Result<()> {
    gtk4::init().context("GTK could not connect to the Wayland display")?;
    if !gtk4_layer_shell::is_supported() {
        bail!("gtk4-layer-shell is not supported by this compositor");
    }
    for command in [&settings.hyprctl_command, &settings.wl_copy_command] {
        if !delivery::command_exists(command) {
            bail!("required command `{command}` was not found in PATH");
        }
    }
    println!("GTK layer shell and the desktop tools are ready");
    Ok(())
}
