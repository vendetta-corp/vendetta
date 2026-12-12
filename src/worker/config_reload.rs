//! The worker's config reload: watches `config.toml`, reads a changed file
//! whole, and says what applying it changes. An invalid file changes nothing.
//! `notifications::run` applies the plan; `vendetta config reload` asks for a
//! pass through the control socket (`config_reload`).

use anyhow::{Context, Result};
use serde_json::json;
use std::{
    collections::{BTreeSet, HashSet},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        mpsc::{self, Receiver, Sender, SyncSender},
    },
    time::{Duration, Instant},
};
use vendetta_base::config::Config;

/// A burst of writes ends when the file stays quiet this long.
const DEBOUNCE: Duration = Duration::from_secs(1);
/// A burst that never goes quiet is still read after this long.
const LONGEST_BURST: Duration = Duration::from_secs(5);
/// The file is compared at least this often: a change inotify does not see,
/// such as an edit through a symlink to another directory, is found by then.
const BACKSTOP: Duration = Duration::from_secs(5);
/// How long `config_reload` waits for the worker's loop to apply the file.
pub(super) const ASKED_WAIT: Duration = Duration::from_secs(30);
/// Sections every plugin may read besides its own table: a change to one
/// restarts them all.
const SHARED: [&str; 2] = ["master", "icons"];

#[derive(clap::Subcommand)]
pub(crate) enum Command {
    /// Parse and validate the config file, with the coordinator's shared
    /// layer and, on a coordinator, coordinator.toml's [[shared]], without
    /// applying it.
    Check,
    /// Each value this worker runs with and where it comes from: default,
    /// coordinator, or this worker.
    Show {
        /// One key or table, dotted: `auto_delete.after`, `plugins.ntfy`.
        key: Option<String>,
    },
    /// Have the worker read and apply the config file now; it also does
    /// whenever the file changes.
    Reload,
}

pub(crate) fn command(config: Option<PathBuf>, command: Command) -> Result<()> {
    match command {
        Command::Check => {
            let path = match config {
                Some(path) => path,
                None => vendetta_base::config::default_path(),
            };
            // A coordinator alone: its coordinator.toml is what there is to check.
            if !path.exists() && vendetta_base::settings::coordinator_file::config_path().exists() {
                return check_shared(&path);
            }
            let loaded = Loaded::read(&path)?;
            vendetta_plugins::commands::report(&loaded.config.plugins, &crate::builtin_commands());
            check_tui(&loaded, &path)?;
            let joined = loaded.config.coordinator.is_some();
            if let Some(warning) = vendetta_base::settings::placement::ignored(
                &vendetta_base::settings::placement::own_rules(&path),
                joined,
            ) {
                eprintln!("Warning: {warning}");
            }
            check_shared(&path)?;
            println!("{} is valid", path.display());
            Ok(())
        }
        Command::Show { key } => {
            let path = config.unwrap_or_else(vendetta_base::config::default_path);
            for line in crate::worker::config_show::lines(&path, key.as_deref())? {
                println!("{line}");
            }
            Ok(())
        }
        Command::Reload => {
            let reply = vendetta_protocol::Client::connect(
                &vendetta_protocol::socket_path()?,
                "config-reload",
            )
            .context("The worker applies the config; start it with `vendetta notify start`")?
            .call_timeout(
                "config_reload",
                json!({}),
                ASKED_WAIT + Duration::from_secs(5),
            )?;
            println!("{}", reply["summary"].as_str().unwrap_or("Config reloaded"));
            Ok(())
        }
    }
}

/// The shared layer beside `path`: every key one the coordinator may share
/// (a worker ignores the rest); and, on a coordinator, its `[[shared]]`.
fn check_shared(path: &Path) -> Result<()> {
    let shared = vendetta_protocol::config::shared_path(path);
    if let Ok(text) = std::fs::read_to_string(&shared) {
        let mut table: toml::Table = text
            .parse()
            .with_context(|| format!("Parse {}", shared.display()))?;
        table.remove("placement");
        let worker = vendetta_base::settings::shared::Registry::worker();
        vendetta_base::settings::shared::check_as(&worker, &table)
            .with_context(|| format!("{}", shared.display()))?;
        println!("{} is valid", shared.display());
    }
    let coordinator = vendetta_base::settings::coordinator_file::config_path();
    if coordinator.exists() {
        vendetta_base::settings::coordinator_file::Config::load(&coordinator)?;
        println!("{} is valid", coordinator.display());
    }
    Ok(())
}

/// `[tui]` and its profiles, by the chooser's own `check`, when a plugin
/// registers `vendetta tui`: the worker reads none of it.
fn check_tui(loaded: &Loaded, path: &Path) -> Result<()> {
    let Ok(commands) =
        vendetta_plugins::commands::resolve(&loaded.config.plugins, &crate::builtin_commands())
    else {
        return Ok(());
    };
    let Some((program, leading)) = commands
        .find("tui")
        .and_then(|tui| tui.argv().split_first())
    else {
        return Ok(());
    };
    let output = match vendetta_instance::command(program)
        .args(leading)
        .arg("--config")
        .arg(path)
        .arg("check")
        .stdin(std::process::Stdio::null())
        .output()
    {
        Ok(output) => output,
        Err(error) => {
            eprintln!("[tui] not checked: run {program}: {error}");
            return Ok(());
        }
    };
    anyhow::ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
            .trim()
            .trim_start_matches("Error: ")
    );
    Ok(())
}

/// The config file as read: parsed and validated, and its tables as written.
pub(super) struct Loaded {
    pub(super) config: Config,
    pub(super) raw: toml::Table,
}

impl Loaded {
    /// The file at `path`, or the defaults while there is none.
    pub(super) fn read(path: &Path) -> Result<Self> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => vendetta_protocol::config::layered_text(path, &text)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self {
                    config: Config::default(),
                    raw: toml::Table::new(),
                });
            }
            Err(error) => return Err(error).with_context(|| format!("Read {}", path.display())),
        };
        let config = Config::parse(&text, path)?;
        let raw = text
            .parse::<toml::Table>()
            .with_context(|| format!("Parse {}", path.display()))?;
        Ok(Self { config, raw })
    }
}

/// What applying a new config changes, section by section.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Plan {
    /// Why only a restart of the worker applies it, when that is so.
    pub(super) restart: Option<String>,
    /// A section every plugin reads changed: they all restart.
    pub(super) shared: bool,
    pub(super) master: bool,
    pub(super) harnesses: bool,
    pub(super) launch: bool,
    /// Every top-level section that changed, as written.
    pub(super) sections: BTreeSet<String>,
}

impl Plan {
    pub(super) fn new(old: &Loaded, new: &Loaded) -> Self {
        let sections: BTreeSet<String> = old
            .raw
            .keys()
            .chain(new.raw.keys())
            .filter(|key| old.raw.get(*key) != new.raw.get(*key))
            .cloned()
            .collect();
        let changed = |section: &str| sections.contains(section);
        let restart = if old.config.tmux_socket() != new.config.tmux_socket() {
            Some("plugins.terminal-tmux.socket changed".to_owned())
        } else if changed("person") {
            Some("[person] changed".to_owned())
        } else {
            None
        };
        Self {
            restart,
            shared: SHARED.iter().any(|section| changed(section)),
            master: changed("master"),
            harnesses: changed("harnesses"),
            launch: changed("launch"),
            sections,
        }
    }
}

/// What a reload did, for the log and for `vendetta config reload`.
#[derive(Debug, Default)]
pub(super) struct Outcome {
    pub(super) sections: BTreeSet<String>,
    pub(super) plugins: vendetta_plugins::Changes,
    /// Plugins that could not be started or restarted.
    pub(super) errors: Vec<String>,
    /// Why the worker restarts to apply it.
    pub(super) restart: Option<String>,
}

impl Outcome {
    pub(super) fn summary(&self) -> String {
        if self.sections.is_empty() {
            return "Config unchanged".to_owned();
        }
        let mut parts = vec![format!(
            "changed {}",
            self.sections.iter().cloned().collect::<Vec<_>>().join(", ")
        )];
        for (what, names) in [
            ("started", &self.plugins.started),
            ("stopped", &self.plugins.stopped),
            ("restarted", &self.plugins.restarted),
        ] {
            if !names.is_empty() {
                parts.push(format!("{what} {}", names.join(", ")));
            }
        }
        if !self.errors.is_empty() {
            parts.push(format!("failed: {}", self.errors.join("; ")));
        }
        if let Some(reason) = &self.restart {
            parts.push(format!("{reason}: the worker restarts"));
        }
        format!("Config reloaded: {}", parts.join("; "))
    }

    pub(super) fn answer(&self) -> vendetta_protocol::rpc::plugins::ConfigReloaded {
        vendetta_protocol::rpc::plugins::ConfigReloaded {
            changed: self.sections.iter().cloned().collect(),
            started: self.plugins.started.clone(),
            stopped: self.plugins.stopped.clone(),
            restarted: self.plugins.restarted.clone(),
            errors: self.errors.clone(),
            restart: self.restart.clone(),
            summary: self.summary(),
        }
    }
}

/// The owner's alert text for a file that was not applied: one line, short
/// enough for an alert.
pub(super) fn alert_text(error: &anyhow::Error) -> String {
    let flat = format!("{error:#}")
        .split(|character: char| character.is_whitespace() || character.is_control())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let text = format!("config.toml was not applied, the worker keeps the last good one: {flat}");
    if text.chars().count() <= 280 {
        return text;
    }
    text.chars().take(279).chain(['…']).collect()
}

/// Why the worker's loop reads the file again.
pub(super) enum Trigger {
    /// The file changed and then stayed quiet.
    Changed,
    /// `config_reload` asked; the reply is the outcome or the error.
    Asked(SyncSender<Result<vendetta_protocol::rpc::plugins::ConfigReloaded, String>>),
    /// A plugin's binaries arrived (`rescan`): start what the config runs and
    /// now can, the file unchanged.
    Rescan,
}

vendetta_instance::instance_local! {
    static ASKS: Mutex<Option<Asks>> = Mutex::new(None);
}

/// Where triggers go, and what wakes the loop for them.
#[derive(Clone)]
struct Asks {
    sender: Sender<Trigger>,
    nudge: vendetta_base::file_wake::Nudge,
}

impl Asks {
    fn send(&self, trigger: Trigger) -> bool {
        let sent = self.sender.send(trigger).is_ok();
        self.nudge.wake();
        sent
    }
}

/// Watches `path` and takes `config_reload` requests; the loop receives both,
/// woken by `nudge` for each.
pub(super) fn start(
    path: PathBuf,
    nudge: vendetta_base::file_wake::Nudge,
) -> Result<Receiver<Trigger>> {
    let (sender, receiver) = mpsc::channel();
    let asks = Asks { sender, nudge };
    *ASKS.lock().unwrap() = Some(asks.clone());
    vendetta_instance::Builder::new()
        .name("config-watch".into())
        .spawn(move || watch(&path, &asks))?;
    Ok(receiver)
}

/// Has the worker's loop start the plugins the config runs whose binaries
/// arrived since it last looked; nothing waits for it.
pub(crate) fn rescan() {
    if let Some(asks) = ASKS.lock().unwrap().clone() {
        asks.send(Trigger::Rescan);
    }
}

/// The worker itself wrote the config (a plugin installed, the coordinator's
/// shared layer): its loop reads it now, with no burst to wait out. The
/// watcher's own pass after it finds nothing new.
pub(crate) fn written() {
    if let Some(asks) = ASKS.lock().unwrap().clone() {
        asks.send(Trigger::Changed);
    }
}

/// `config_reload`: has the worker's loop read and apply the file now.
pub(crate) fn ask() -> Result<vendetta_protocol::rpc::plugins::ConfigReloaded> {
    let asks = ASKS
        .lock()
        .unwrap()
        .clone()
        .context("This worker does not reload its config")?;
    let (reply, answer) = mpsc::sync_channel(1);
    asks.send(Trigger::Asked(reply))
        .then_some(())
        .context("The worker's loop has ended")?;
    answer
        .recv_timeout(ASKED_WAIT)
        .context("The worker did not apply its config in time")?
        .map_err(|error| anyhow::anyhow!(error))
}

fn watch(path: &Path, asks: &Asks) {
    let directory = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .to_owned();
    // The config and the coordinator's shared layer beside it.
    let shared = vendetta_protocol::config::shared_path(path);
    let read = || (std::fs::read(path).ok(), std::fs::read(&shared).ok());
    let mut wake = vendetta_base::file_wake::Wake::new();
    let mut last = read();
    loop {
        wake.watch(&HashSet::from([directory.clone()]));
        if wake.sleep(Instant::now(), Instant::now() + BACKSTOP) {
            // A burst of writes, an editor's temporary file and rename, is one
            // change: read once the file stayed quiet a whole DEBOUNCE.
            let longest = Instant::now() + LONGEST_BURST;
            let mut quiet = Instant::now() + DEBOUNCE;
            while Instant::now() < quiet.min(longest) {
                if wake.sleep(Instant::now(), quiet.min(longest)) {
                    quiet = Instant::now() + DEBOUNCE;
                }
            }
        }
        let now = read();
        if now != last {
            last = now;
            if !asks.send(Trigger::Changed) {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loaded(text: &str) -> Loaded {
        let directory = vendetta_layers_testing::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        std::fs::write(&path, text).unwrap();
        Loaded::read(&path).unwrap()
    }

    #[test]
    fn a_plan_names_what_changed_and_what_needs_a_restart() {
        let old = loaded("tui.view = 'all'\n[notifications]\nlabel = 'a'\n[plugins.hud]\n");
        let same = Plan::new(&old, &old);
        assert_eq!(same, Plan::default());

        let new = loaded(
            "tui.view = 'agents'\n[notifications]\nlabel = 'b'\n\
             [plugins.hud]\nenabled = false\n[harnesses]\ndefault = 'omp'\n",
        );
        let plan = Plan::new(&old, &new);
        assert_eq!(
            plan.sections,
            BTreeSet::from(["harnesses", "notifications", "plugins", "tui"].map(str::to_owned))
        );
        assert!(plan.harnesses);
        assert!(!plan.master && !plan.launch && !plan.shared);
        assert_eq!(plan.restart, None);

        let plan = Plan::new(
            &old,
            &loaded(
                "tui.view = 'all'\n[master.start]\nharness = 'claude'\n[notifications]\nlabel = 'a'\n[plugins.hud]\n",
            ),
        );
        assert!(plan.master && plan.shared);

        let socket = loaded("[plugins.terminal-tmux]\nsocket = '/tmp/another.sock'\n");
        assert!(Plan::new(&old, &socket).restart.is_some());
        let person = loaded("[person]\nname = 'ana'\nadmin = 'admin'\nroot = '/r'\nlinks = '/l'\n");
        assert!(Plan::new(&loaded(""), &person).restart.is_some());
    }

    #[test]
    fn turning_the_master_off_and_on_applies_live() {
        let on = loaded("[master.start]\nharness = 'claude'\n");
        let off = loaded("[master]\n");
        for (from, to) in [(&on, &off), (&off, &on)] {
            let plan = Plan::new(from, to);
            assert!(plan.master && plan.shared && plan.restart.is_none());
            // What the worker's reload does with it: the only test that sets it.
            vendetta_agents::agents::master_start::configure(&to.config.master, None, None)
                .unwrap();
            assert_eq!(
                vendetta_agents::agents::master_start::on(),
                to.config.master.on()
            );
        }
    }

    #[test]
    fn an_invalid_file_is_an_error_and_a_missing_one_the_defaults() {
        let directory = vendetta_layers_testing::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        assert!(Loaded::read(&path).unwrap().raw.is_empty());
        for invalid in ["refresh_ms = 1", "[plugins.hud\n", "typo = 1"] {
            std::fs::write(&path, invalid).unwrap();
            assert!(Loaded::read(&path).is_err(), "{invalid}");
        }
    }

    #[test]
    fn an_alert_is_one_short_line() {
        let error = anyhow::anyhow!("line one\nline\ttwo {}", "x".repeat(400));
        let text = alert_text(&error);
        assert!(text.chars().count() <= 280);
        assert!(crate::worker::alerts::text(&text).is_ok());
        assert!(text.contains("line one line two"));
    }

    #[test]
    fn a_burst_of_writes_is_one_change_and_an_untouched_file_none() {
        let directory = vendetta_layers_testing::tempdir().unwrap();
        let path = directory.path().join("config.toml");
        std::fs::write(&path, "tui.view = 'all'\n").unwrap();
        let (sender, receiver) = mpsc::channel();
        let watched = path.clone();
        let asks = Asks {
            sender,
            nudge: Default::default(),
        };
        vendetta_instance::spawn(move || watch(&watched, &asks));
        // An editor's atomic save: a temporary file renamed over it.
        let save = |text: &str| {
            let temporary = directory.path().join(".config.toml.tmp");
            std::fs::write(&temporary, text).unwrap();
            std::fs::rename(&temporary, &path).unwrap();
        };
        // However late the watcher starts on a loaded host: it reads the file
        // when it starts, so saves go on until one is told, and whatever else it
        // tells of them is drained before the burst.
        let seen = BACKSTOP + DEBOUNCE + Duration::from_secs(3);
        let started = std::time::Instant::now();
        for attempt in 0.. {
            save(&format!("tui.view = 'all'\n# start {attempt}\n"));
            if matches!(receiver.recv_timeout(DEBOUNCE * 3), Ok(Trigger::Changed)) {
                break;
            }
            assert!(
                started.elapsed() < seen * 2,
                "the watcher never told of a change"
            );
        }
        while receiver.recv_timeout(DEBOUNCE * 2).is_ok() {}
        // The burst's writes are far closer than DEBOUNCE, whatever the load.
        for index in 0..5 {
            save(&format!("tui.view = 'all'\n# {index}\n"));
            // sleep-ok: the burst's writes are spread out, each well within DEBOUNCE.
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(matches!(receiver.recv_timeout(seen), Ok(Trigger::Changed)));
        assert!(receiver.recv_timeout(Duration::from_millis(1500)).is_err());
        // Saving it unchanged is no change.
        save("tui.view = 'all'\n# 4\n");
        assert!(receiver.recv_timeout(Duration::from_millis(2500)).is_err());
    }
}
