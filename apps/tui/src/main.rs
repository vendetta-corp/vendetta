//! `vendetta-tui`, run as `vendetta tui`: the chooser in the terminal. A client of the user's worker,
//! through its control socket, and of the terminal terminals, through theirs.

mod approvals;
mod chat;
mod chooser_layout;
mod clipboard;
mod config;
mod dialog;
mod graphics;
mod harnesses;
mod keys;
mod launch_options;
mod launch_ui;
mod pages_ui;
mod plugin_page;
mod preview;
mod project_file_ui;
mod project_ui;
mod sandboxes_ui;
mod scheduling_ui;
mod secrets_ui;
mod select;
mod server;
mod session_ui;
mod tasks_ui;
mod terminal;
mod ui;

#[cfg(test)]
pub(crate) mod test_support {
    /// A temporary directory with a short, canonical path. On macOS the usual
    /// one lies behind the `/var` symlink and is long for a socket's path.
    pub(crate) fn tempdir() -> std::io::Result<tempfile::TempDir> {
        if cfg!(target_os = "macos") {
            tempfile::Builder::new()
                .prefix("mx")
                .tempdir_in("/private/tmp")
        } else {
            tempfile::tempdir()
        }
    }

    /// What `draw` shows on a `width` by `height` screen, row by row.
    pub(crate) fn rows(
        width: u16,
        height: u16,
        draw: impl FnOnce(&mut ratatui::Frame),
    ) -> Vec<String> {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height)).unwrap();
        terminal.draw(draw).unwrap();
        let buffer = terminal.backend().buffer();
        (0..height)
            .map(|y| (0..width).map(|x| buffer[(x, y)].symbol()).collect())
            .collect()
    }

    /// [`rows`], a line each.
    pub(crate) fn screen(
        width: u16,
        height: u16,
        draw: impl FnOnce(&mut ratatui::Frame),
    ) -> String {
        rows(width, height, draw).join("\n")
    }

    /// [`rows`], each without its trailing blanks.
    pub(crate) fn trimmed(
        width: u16,
        height: u16,
        draw: impl FnOnce(&mut ratatui::Frame),
    ) -> Vec<String> {
        rows(width, height, draw)
            .into_iter()
            .map(|row| row.trim_end().to_owned())
            .collect()
    }
}

/// The running chooser's loop, woken as [`background`] work ends.
static WAKE: std::sync::Mutex<Option<std::sync::mpsc::SyncSender<()>>> =
    std::sync::Mutex::new(None);

/// Has [`background`] work wake the loop that `wake` wakes.
pub(crate) fn wake_after_background(wake: std::sync::mpsc::SyncSender<()>) {
    *WAKE.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(wake);
}

/// Wakes the loop as it drops, also when the work panicked.
struct Woken;

impl Drop for Woken {
    fn drop(&mut self) {
        let wake = WAKE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(wake) = &*wake {
            let _ = wake.try_send(());
        }
    }
}

/// Runs `work` on a thread of its own; its answer arrives on the receiver,
/// which reports disconnected if the work panicked. Either wakes the loop.
pub(crate) fn background<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> std::sync::mpsc::Receiver<T> {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        // Dropped after the sender: the loop finds the answer, or its absence.
        let _woken = Woken;
        let sender = sender;
        let _ = sender.send(work());
    });
    receiver
}

#[cfg(test)]
mod background_tests {
    use std::{
        sync::mpsc::{TryRecvError, sync_channel},
        time::Duration,
    };

    #[test]
    fn background_work_wakes_the_loop_once_its_answer_is_there() {
        let (wake, woken) = sync_channel(1);
        super::wake_after_background(wake);
        // Other tests' work wakes it too: until this one's answer came.
        let wait = || woken.recv_timeout(Duration::from_secs(30)).unwrap();
        let answer = super::background(|| 7);
        while answer.try_recv() != Ok(7) {
            wait();
        }
        let panicked = super::background(|| -> u8 { panic!("the work of a test") });
        while panicked.try_recv() != Err(TryRecvError::Disconnected) {
            wait();
        }
    }
}

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use std::path::{Path, PathBuf};
use vendetta_terminal::keys::{ChooserView, chooser_args};

#[derive(Parser)]
#[command(version, about, bin_name = "vendetta tui")]
struct Cli {
    /// The tmux server to show: the one this runs in, else the worker's.
    #[arg(long, global = true)]
    socket: Option<PathBuf>,
    /// Originating tmux client (set by the popup binding).
    #[arg(long, global = true)]
    client: Option<String>,
    /// Override ~/.config/vendetta/config.toml.
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    /// Initially focus the tree (the projects, in the projects view) or activity history (overrides [tui] focus).
    #[arg(long, value_enum, global = true)]
    focus: Option<config::Focus>,
    /// Open on the overview dashboard; leaving it closes the chooser.
    #[arg(long, global = true)]
    overview: bool,
    /// Open on the Chats view (overrides [tui] start).
    #[arg(long, global = true)]
    chats: bool,
    /// Run as a picker, as the popup binding does: Enter on an agent does
    /// [tui] picker_enter, not [tui] enter.
    #[arg(long, global = true)]
    picker: bool,
    /// Apply [tui.profiles.NAME] over [tui] (overrides [tui] profile).
    #[arg(long, global = true)]
    profile: Option<String>,
    /// Open Chats connected to this computer of yours, by its name, or to
    /// `coordinator`; without it, to the one picked last.
    #[arg(long, global = true, value_name = "NAME")]
    host: Option<String>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Open the chooser in a popup on the explicit originating tmux client.
    Popup,
    /// Check [tui] and every profile, as `vendetta config check` does.
    Check,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    if let Some(Command::Check) = cli.command {
        config::Config::load(cli.config.clone(), cli.profile.as_deref())?;
        return Ok(());
    }
    let socket = match cli.socket.clone() {
        Some(socket) => Some(socket),
        // Outside tmux, the worker's own tmux server, whether or not it runs.
        None if std::env::var_os("TMUX").is_none() => worker_tmux_socket(),
        None => None,
    };
    let terminals = terminal::terminals(vendetta_terminal::client::resolve_socket(socket)?);
    if let Some(Command::Popup) = cli.command {
        let client = cli.client.as_deref().context("popup requires --client")?;
        return popup(&terminals, client, &cli);
    }
    let mut config = config::Config::load(cli.config.clone(), cli.profile.as_deref())?;
    if let Some(focus) = cli.focus {
        config.focus = focus;
    }
    if cli.picker {
        config.enter = config.picker_enter;
    }
    let chats = cli.chats || cli.host.is_some() || config.start == config::Start::Chats;
    config.host = cli
        .host
        .map(chat::hosts::Chosen::named)
        .or_else(chat::hosts::Chosen::remembered);
    ui::run(terminals, cli.client, config, cli.overview, chats)
}

/// The tmux server the worker serves, when one runs.
fn worker_tmux_socket() -> Option<PathBuf> {
    let socket = vendetta_protocol_rt::socket_path().ok()?;
    let worker = vendetta_protocol_rt::Client::connect(&socket, "chooser").ok()?;
    Some(worker.welcome().tmux_socket.clone())
}

/// Show the chooser in a popup over `viewport`.
fn popup(terminals: &terminal::Terminals, viewport: &str, cli: &Cli) -> Result<()> {
    let view = if cli.overview {
        ChooserView::Overview
    } else if cli.focus == Some(config::Focus::History) {
        ChooserView::History
    } else {
        ChooserView::Tree
    };
    let mut command = vec![std::env::current_exe()?.to_string_lossy().into_owned()];
    command.extend(chooser_args(
        view,
        Some(&terminals.socket().to_string_lossy()),
        Some(viewport),
        cli.config.as_deref().map(Path::to_string_lossy).as_deref(),
    ));
    command.extend(passed_on(cli));
    let command: Vec<&str> = command.iter().map(String::as_str).collect();
    terminals.popup(viewport, view.title(), &command)
}

/// The options [`popup`]'s chooser is started with, beside its view's.
fn passed_on(cli: &Cli) -> Vec<String> {
    let mut command = Vec::new();
    // The tree asked for by name, over a config that opens on history.
    if cli.focus == Some(config::Focus::Tree) {
        command.extend(["--focus".to_owned(), "tree".to_owned()]);
    }
    if let Some(profile) = &cli.profile {
        command.extend(["--profile".to_owned(), profile.clone()]);
    }
    if cli.chats {
        command.push("--chats".to_owned());
    }
    if let Some(host) = &cli.host {
        command.extend(["--host".to_owned(), host.clone()]);
    }
    command
}

#[cfg(test)]
mod cli_tests {
    #[test]
    fn the_command_line_is_consistent() {
        use clap::CommandFactory;
        super::Cli::command().debug_assert();
    }

    #[test]
    fn a_named_computer_opens_chats_and_reaches_the_popup() {
        use clap::Parser;
        let cli = super::Cli::parse_from(["tui", "popup", "--client", "c", "--host", "pi"]);
        let passed = super::passed_on(&cli);
        assert_eq!(passed, ["--host", "pi"]);
        let again = super::Cli::parse_from(["tui".to_owned()].into_iter().chain(passed));
        assert_eq!(again.host.as_deref(), Some("pi"));
    }
}
