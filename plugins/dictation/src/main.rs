//! Push-to-talk dictation. Started by the notification worker as
//! `[plugins.dictation]`, it records when a shortcut runs
//! `muxscope-dictation toggle`, shows the session through a desktop frontend,
//! transcribes through the worker, and submits the transcript to an agent or
//! has the frontend paste it. `session` runs one dictation over stdin and
//! stdout with its own transcription, for frontends that start it.
mod agent;
mod config;
mod frontend;
mod plugin;
mod trigger;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use muxscope_dictation::{Paste, Session, Status, frontend::Control, recorder::Microphone};
use std::{
    io::BufReader,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

#[derive(Parser)]
#[command(
    name = "muxscope-dictation",
    version,
    about = "Push-to-talk dictation for Muxscope; runs as a plugin of the notification worker"
)]
struct Cli {
    /// The Muxscope config; with `session`, the session's own settings file.
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Start recording, or stop and transcribe the running recording.
    Toggle {
        /// Send a recording this starts to Master, whatever has focus.
        #[arg(long)]
        master: bool,
    },
    /// Start recording (hold to talk: bind `stop` to the key's release).
    Start {
        /// Send the recording to Master, whatever has focus.
        #[arg(long)]
        master: bool,
    },
    /// Stop and transcribe the running recording.
    Stop,
    /// Discard the running recording.
    Cancel,
    /// Show the plugin's state as JSON.
    Status,
    /// List the microphones `[plugins.dictation.recording] device` can name.
    Devices,
    /// Run one session over stdin and stdout, transcribing with the
    /// `[transcription]` and `[recording]` of the file `--config` names.
    Session,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("muxscope-dictation: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    let control = |control, master| {
        trigger::call(&trigger::Request::Control {
            control,
            environment: trigger::environment(),
            master,
        })
        .map(|_| ())
    };
    match cli.command {
        None => plugin::serve(cli.config.as_deref()),
        Some(Command::Toggle { master }) => control(Control::Toggle, master),
        Some(Command::Start { master }) => control(Control::Start, master),
        Some(Command::Stop) => control(Control::Stop, false),
        Some(Command::Cancel) => control(Control::Cancel, false),
        Some(Command::Status) => {
            let reply = trigger::call(&trigger::Request::Status)?;
            println!(
                "{}",
                serde_json::json!({"status": reply.status, "transcription": reply.transcription})
            );
            Ok(())
        }
        Some(Command::Devices) => {
            for device in muxscope_dictation::recorder::devices()? {
                let default = if device.default { " (default)" } else { "" };
                println!("{}\t{}{default}", device.id, device.name);
            }
            Ok(())
        }
        Some(Command::Session) => standalone(
            cli.config
                .as_deref()
                .context("session needs --config with [transcription]")?,
        ),
    }
}

fn standalone(path: &Path) -> Result<()> {
    muxscope_protocol::exit_on_panic();
    let config = config::Standalone::load(path)?;
    let transcriber = Arc::from(muxscope_transcription::create(&config.transcription)?);
    let (messages, inputs) = mpsc::channel();
    frontend::read(BufReader::new(std::io::stdin()), messages)?;
    let mut stdout = frontend::Stdout::new();
    let mut recorder = Microphone::new(
        config.recording.device.clone(),
        Duration::from_secs(config.recording.max_seconds),
    );
    let status = Mutex::new(Status::default());
    Session {
        recording: &config.recording,
        recorder: &mut recorder,
        transcriber,
        recipient: &mut Paste,
        output: &mut |line| stdout.send(line),
        inputs: &inputs,
        status: &status,
    }
    .run()?;
    Ok(())
}
