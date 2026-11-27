//! The HUD. Started by the notification worker as `[plugins.hud]`, it shows
//! its sections as cards over every window, one column in the top-right
//! corner in the configured order: the built-in agents and to-do sections,
//! and any program's own. A running dictation shows above them all unless
//! the order places it. Each card minimizes to its header, from its button
//! or `vendetta-hud toggle [SECTION]`; dragged by any header, the column
//! keeps its place until a double click or `reset` returns it to the corner.
//! The same settings serve each desktop; `platform` picks which desktop's
//! HUD runs when `auto` guesses wrong.
mod agents;
mod command;
mod config;
// On macOS the app draws its own dictations.
#[cfg_attr(target_os = "macos", allow(dead_code))]
mod dictation;
mod feed;
#[cfg(target_os = "linux")]
mod hyprland;
#[cfg(target_os = "macos")]
mod macos;
mod markdown;
mod notifications;
mod open;
// Serves the macOS app; tested everywhere.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod renderer;
mod section;
mod sources;
mod tasks;
mod todo;

use anyhow::{Result, bail, ensure};
use clap::{Parser, Subcommand};
use config::Platform;
use std::path::{Path, PathBuf};
use vendetta_ui_common::cards;

/// The layers' name, and the start of each card's minimized state and place.
const NAMESPACE: &str = "vendetta-hud";

#[derive(Parser)]
#[command(
    name = "vendetta-hud",
    version,
    about = "The Vendetta HUD; started by the notification worker"
)]
struct Cli {
    /// Config file; defaults to $VENDETTA_CONFIG, then the Vendetta config path.
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Minimize a section to its header, or every section.
    Minimize {
        /// A section, such as agents, notifications, or a command section's name.
        section: Option<String>,
    },
    /// Show a section's rows again, or every section's.
    Restore {
        /// A section, such as agents, notifications, or a command section's name.
        section: Option<String>,
    },
    /// Minimize or restore a section; with none, minimize every section
    /// unless all are minimized already.
    Toggle {
        /// A section, such as agents, notifications, or a command section's name.
        section: Option<String>,
    },
    /// Return the dragged column to the top-right corner.
    Reset,
}

fn main() {
    if let Err(error) = run() {
        eprintln!("vendetta-hud: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        None => serve(cli.config.as_deref()),
        Some(command) => card_command(cli.config.as_deref(), command),
    }
}

fn card_command(explicit: Option<&Path>, command: Command) -> Result<()> {
    if let Command::Reset = command {
        return cards::set_position(&cards::key(NAMESPACE, "stack"), None);
    }
    let loaded = config::load(explicit)?;
    let ids = loaded.hud.order();
    let (section, wanted) = match &command {
        Command::Minimize { section } => (section, Some(true)),
        Command::Restore { section } => (section, Some(false)),
        Command::Toggle { section } => (section, None),
        Command::Reset => unreachable!("the column was reset above"),
    };
    let chosen = match section {
        Some(name) => {
            ensure!(
                ids.contains(&name.as_str()),
                "The HUD has no section {name}; it has {}",
                ids.join(", ")
            );
            vec![name.as_str()]
        }
        None => ids,
    };
    let keys: Vec<(String, bool)> = chosen
        .iter()
        .map(|id| (cards::key(NAMESPACE, id), loaded.hud.hovers(id)))
        .collect();
    let minimized = wanted.unwrap_or_else(|| {
        !keys
            .iter()
            .all(|(key, hover)| cards::minimized(key, *hover))
    });
    for (key, hover) in &keys {
        cards::set_minimized(key, *hover, minimized)?;
    }
    Ok(())
}

fn serve(explicit: Option<&Path>) -> Result<()> {
    vendetta_protocol::exit_on_panic();
    let loaded = config::load(explicit)?;
    match resolve(loaded.hud.platform)? {
        #[cfg(target_os = "linux")]
        Platform::Hyprland => hyprland::serve(loaded),
        #[cfg(target_os = "macos")]
        Platform::Macos => macos::serve(loaded),
        platform => bail!("This build of vendetta-hud has no {platform:?} HUD"),
    }
}

/// The desktop whose HUD runs: the configured one, or the one found here.
fn resolve(platform: Platform) -> Result<Platform> {
    if platform != Platform::Auto {
        return Ok(platform);
    }
    #[cfg(target_os = "macos")]
    return Ok(Platform::Macos);
    #[cfg(target_os = "linux")]
    if hyprland::running() {
        return Ok(Platform::Hyprland);
    }
    #[allow(unreachable_code)]
    {
        bail!("No HUD runs on this desktop; set plugins.hud.platform")
    }
}
