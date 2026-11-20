mod config;
mod desktop;
mod toggle;
mod view;

use anyhow::{Result, ensure};
use clap::{Parser, Subcommand};
use config::Loaded;
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use vendetta_protocol::AgentInfo;
use vendetta_ui_common::{
    desktop::{self as hyprland, Connection},
    plugin::{Feed, terminating, watch_termination},
    runtime::runtime_file,
};
use view::{Display, Row};

const TICK: Duration = Duration::from_millis(200);
const CONTROL: Duration = Duration::from_secs(1);

#[derive(Parser)]
#[command(
    name = "vendetta-hud-kitty",
    version,
    about = "Desktop agent panel for Vendetta; started by the notification worker"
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
    #[command(flatten)]
    Toggle(toggle::Command),
    /// Draw the contents of an owned desktop panel.
    #[command(hide = true)]
    View {
        data: PathBuf,
        parent: u32,
        parent_start: String,
    },
}

fn main() {
    if let Err(error) = run() {
        eprintln!("Error: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Some(Command::View {
            data,
            parent,
            parent_start,
        }) => view::view(&data, parent, &parent_start),
        Some(Command::Toggle(command)) => {
            toggle::command(&config::load(cli.config.as_deref())?, command)
        }
        None => serve(cli.config.as_deref()),
    }
}

/// A running panel for one tmux server lifetime. Dropping it closes the panel
/// and removes its data, so the renderer exits.
struct Active {
    _lock: File,
    panel: desktop::Panel,
    data: PathBuf,
    record: PathBuf,
    connection: Option<Connection>,
    connection_read: Instant,
    agents: Vec<AgentInfo>,
    published: Option<(Vec<Row>, String)>,
    displayed: usize,
    last_error: String,
}

impl Active {
    /// `None` while another monitor holds the server's lock or tmux is away.
    fn open(socket: &Path) -> Option<Self> {
        let lock = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(runtime_file(socket, "lock").ok()?)
            .ok()?;
        lock.try_lock().ok()?;
        let data = runtime_file(socket, "display.json").ok()?;
        Some(Self {
            _lock: lock,
            panel: desktop::Panel::new(&data),
            record: hyprland::record_path(socket).ok()?,
            data,
            connection: None,
            connection_read: Instant::now() - CONTROL,
            agents: Vec::new(),
            published: None,
            displayed: 0,
            last_error: String::new(),
        })
    }

    /// The desktop that `vendetta-hud-kitty start` recorded from a local terminal;
    /// otherwise the one this process's own environment resolves.
    fn connection(&mut self) -> Result<Connection> {
        if self.connection_read.elapsed() >= CONTROL {
            self.connection_read = Instant::now();
            if let Some(recorded) = hyprland::load(&self.record) {
                self.connection = Some(recorded);
            }
        }
        if let Some(connection) = &self.connection {
            return Ok(connection.clone());
        }
        let connection = hyprland::check()?;
        self.connection = Some(connection.clone());
        Ok(connection)
    }

    fn tick(&mut self, loaded: &Loaded, feed: &mut Feed) -> Result<()> {
        if feed.dirty() {
            match feed.agents() {
                Ok(agents) => self.agents = agents,
                Err(error) => eprintln!("vendetta HUD: {error:#}"),
            }
        }
        let rows = view::rows(&self.agents, feed.harnesses(), loaded.hud.max_agents);
        self.displayed = rows.len();
        let display = Display {
            rows,
            icons: view::icon_name(loaded.icons).into(),
            updated_ms: chrono::Utc::now().timestamp_millis(),
        };
        if self
            .published
            .as_ref()
            .is_none_or(|(rows, icons)| rows != &display.rows || icons != &display.icons)
        {
            let temporary = self.data.with_extension("tmp");
            fs::write(&temporary, serde_json::to_vec(&display)?)?;
            fs::rename(temporary, &self.data)?;
            self.published = Some((display.rows, display.icons));
        }
        let choosers = feed.take_extra();
        let outcome = self.connection().and_then(|connection| {
            self.panel.update(
                feed.client(),
                &connection,
                &loaded.hud,
                self.displayed,
                choosers,
            )
        });
        match outcome {
            Ok(_) => self.last_error.clear(),
            Err(error) => {
                let message = format!("{error:#}");
                if message != self.last_error {
                    eprintln!("vendetta HUD: {message}");
                }
                self.last_error = message;
            }
        }
        Ok(())
    }
}

fn serve(explicit: Option<&Path>) -> Result<()> {
    vendetta_protocol::exit_on_panic();
    watch_termination()?;
    let mut loaded = config::load(explicit)?;
    let socket = loaded.socket.clone();
    let mut feed = Feed::connect_with("hud-kitty", &[vendetta_protocol::Topic::Choosers])?;
    feed.client().call(
        "set_actions",
        serde_json::json!({ "actions": toggle::actions(&program()?) }),
    )?;
    let mut active: Option<Active> = None;
    let mut checked = Instant::now() - CONTROL;
    let heartbeat = vendetta_protocol::Heartbeat::new("HUD", Duration::from_secs(120));
    while !terminating() {
        heartbeat.beat();
        if checked.elapsed() >= CONTROL {
            checked = Instant::now();
            if let Ok(next) = config::load(explicit) {
                ensure!(
                    next.socket == loaded.socket,
                    "plugins.host-tmux.socket changed; restart the worker"
                );
                loaded = next;
            }
            let wanted = loaded.hud.enabled && toggle::enabled(&socket);
            match (wanted, active.is_some()) {
                (true, false) => {
                    // A panel opened again lists the agents afresh.
                    feed.refresh();
                    active = Active::open(&socket);
                }
                (false, true) => active = None,
                _ => {}
            }
        }
        feed.wait(TICK)?;
        ensure!(!feed.closed(), "Control connection closed");
        if let Some(current) = active.as_mut() {
            current.tick(&loaded, &mut feed)?;
        }
    }
    Ok(())
}

/// This program, which the actions run.
fn program() -> Result<String> {
    let program = std::env::current_exe()?.to_string_lossy().into_owned();
    // A replaced binary's /proc link names the file that was there.
    Ok(program
        .strip_suffix(" (deleted)")
        .map_or(program.clone(), str::to_owned))
}
