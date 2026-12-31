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
use vendetta_base::project_identity::without_login;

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
    /// Each value set, and where it comes from: coordinator, or this worker.
    /// With KEY, that key or table alone, its unset keys' defaults too.
    Show {
        /// One key or table, dotted: `auto_delete.after`, `plugins.ntfy`.
        key: Option<String>,
    },
    /// Set one key, and have the worker apply it: `vendetta config set
    /// auto_delete.enabled true`. The rest of the file stays as it is.
    Set {
        /// The key, dotted: `auto_delete.after`, `plugins.ntfy.url`.
        key: String,
        /// Its value; for a list, each entry in turn; `-` to read it from stdin.
        /// Asked for when left out, a password or token unseen.
        #[arg(allow_hyphen_values = true)]
        value: Vec<String>,
    },
    /// Take one key or table out of the config, back to its default, and have
    /// the worker apply it.
    Unset {
        /// The key or table, dotted: `auto_delete.after`, `plugins.ntfy`.
        key: String,
    },
    /// Open the config in your editor ($VISUAL, $EDITOR); it is saved once it
    /// is valid, and the worker applies it.
    Edit,
    /// Print the config file's path.
    Path,
    /// Check the config file without applying it: its values, its keys, and
    /// what the coordinator shares.
    Check,
    /// Have the worker read and apply the config file now; it also does
    /// whenever the file changes.
    Reload,
}

pub(crate) fn command(config: Option<PathBuf>, command: Option<Command>) -> Result<()> {
    use crate::worker::config_edit;
    let path = config.unwrap_or_else(vendetta_base::config::default_path);
    let Some(command) = command else {
        if !crate::interactive::allowed() {
            return crate::subcommand_help("config");
        }
        return crate::interactive::everyday(&path);
    };
    match command {
        Command::Check => check(&path),
        Command::Show { key } => {
            let lines = crate::worker::config_show::lines(&path, key.as_deref())?;
            if lines.is_empty() {
                eprintln!(
                    "{} sets nothing: every key has its default (`vendetta config show TABLE` \
                     lists a table's)",
                    path.display()
                );
            }
            for line in lines {
                println!("{line}");
            }
            Ok(())
        }
        Command::Set { key, value } => set(&path, &key, value),
        Command::Unset { key } => {
            let (parts, _) = config_edit::resolve(&path, &key)?;
            let key = crate::config_keys::dotted(&parts);
            if !config_edit::unset(&path, &parts)? {
                println!("{} does not set {key}", path.display());
                return Ok(());
            }
            println!("{key} is unset");
            applied(&path, &parts);
            Ok(())
        }
        Command::Edit => {
            if config_edit::edit(&path)? {
                println!("Saved {}", path.display());
                applied(&path, &[]);
            } else {
                println!("No change");
            }
            Ok(())
        }
        Command::Path => {
            println!("{}", path.display());
            Ok(())
        }
        Command::Reload => {
            println!("{}", reload()?);
            Ok(())
        }
    }
}

/// Has the running worker apply its config file now; what that changed.
fn reload() -> Result<String> {
    let reply = vendetta_protocol_rt::worker("config-reload")?.call_timeout(
        "config_reload",
        json!({}),
        ASKED_WAIT + Duration::from_secs(5),
    )?;
    Ok(reply["summary"]
        .as_str()
        .unwrap_or("Config reloaded")
        .to_owned())
}

/// What the worker answers a reload that changes nothing.
const UNCHANGED: &str = "Config unchanged";

/// `vendetta config set KEY VALUE...`.
fn set(path: &Path, key: &str, words: Vec<String>) -> Result<()> {
    use crate::{interactive, worker::config_edit};
    let (parts, node) = config_edit::resolve(path, key)?;
    let key = crate::config_keys::dotted(&parts);
    let typed = !words.is_empty() && words != ["-"];
    let words = match words.as_slice() {
        [dash] if dash == "-" => {
            let text = std::io::read_to_string(std::io::stdin()).context("Read the value")?;
            vec![text.trim_end_matches(['\n', '\r']).to_owned()]
        }
        [] => {
            anyhow::ensure!(
                interactive::allowed(),
                "Give {key} a value, or `-` to read it from stdin"
            );
            match interactive::setting(path, &parts)? {
                interactive::Answer::Set(changed) => say(&changed),
                interactive::Answer::Same => println!("No change"),
                interactive::Answer::Left | interactive::Answer::Done => {}
            }
            return Ok(());
        }
        _ => words,
    };
    if config_edit::enables(&parts) {
        return crate::plugins::switch::set(&parts[1], &words, path);
    }
    let value = config_edit::read(&parts, node, &words)?;
    let credential = config_edit::credential(&parts, node, &value);
    anyhow::ensure!(
        !(credential && typed),
        "{key} looks like a password or token, which your shell would keep in its history: \
         run `vendetta config set {key}` and type it there, or pipe it to `vendetta config set {key} -`"
    );
    let changed = config_edit::set(path, &parts, node, &value)?;
    println!("{}", became(&key, &value, credential));
    say(&changed);
    applied(path, &parts);
    Ok(())
}

/// What `key` is now: nothing of a credential, nor of a URL's login.
fn became(key: &str, value: &toml::Value, credential: bool) -> String {
    match credential {
        true => format!("{key} is set"),
        false => format!("{key} = {}", without_login(&value.to_string())),
    }
}

/// Says what a change did beside what was asked.
pub(crate) fn say(changed: &crate::worker::config_edit::Changed) {
    if !changed.replaced.is_empty() {
        println!("In place of {}", changed.replaced.join(", "));
    }
    if let Some(name) = &changed.left_off {
        println!("The plugin {name} stays off: turn it on with `vendetta plugin enable {name}`");
    }
    if changed.private {
        println!("Only you can read the config file from now on");
    }
    if changed.master {
        println!("This worker runs a Master now");
    }
}

/// Says when a change to the key at `parts` of the config at `path` takes effect,
/// having the worker apply it when it runs on that file.
pub(crate) fn applied(path: &Path, parts: &[String]) {
    let layers = vendetta_base::settings::shared::Layers::read(path).unwrap_or_default();
    let at: Vec<&str> = parts.iter().map(String::as_str).collect();
    if !at.is_empty() {
        match layers.source(&at) {
            vendetta_base::settings::shared::Source::Coordinator => {
                println!("The coordinator's value applies now");
            }
            vendetta_base::settings::shared::Source::CoordinatorFile => {
                println!("The coordinator.toml value applies now");
            }
            _ => {}
        }
    }
    match at.first() {
        Some(&"tui") => {
            println!("The chooser reads it when it next opens");
            return;
        }
        Some(&"owner") => println!("It applies once you confirm it: vendetta owner confirm"),
        Some(&"secrets") => println!("It applies once you confirm it: vendetta secret confirm"),
        _ => {}
    }
    if path != vendetta_base::config::default_path() {
        return;
    }
    let running = vendetta_base::worker_state::Paths::new()
        .and_then(|paths| paths.lock("worker.lock"))
        .is_ok_and(|lock| lock.is_none());
    if !running {
        println!("It applies when the worker starts: vendetta notify start");
        return;
    }
    match reload() {
        // The worker saw the file change before it was asked.
        Ok(summary) if summary == UNCHANGED => println!("The worker applied it"),
        Ok(summary) => println!("{summary}"),
        Err(error) => eprintln!("The worker did not apply it: {error:#}"),
    }
}

/// `vendetta config check`.
fn check(path: &Path) -> Result<()> {
    if !path.exists() {
        // A coordinator alone: its coordinator.toml is what there is to check.
        if !vendetta_base::settings::coordinator_file::config_path().exists() {
            println!("No config at {}: every key has its default", path.display());
        }
        return check_shared(path);
    }
    let loaded = Loaded::read(path)?;
    let mut warnings: Vec<String> = loaded
        .unknown
        .iter()
        .map(|key| {
            let hint = crate::config_keys::parts(key)
                .map(|parts| crate::config_keys::unknown(&parts))
                .unwrap_or_else(|_| format!("{key} is no config key"));
            format!("{hint} (ignored)")
        })
        .collect();
    warnings.extend(crate::worker::config_check::warnings(path)?);
    vendetta_plugins::commands::report(&loaded.config.plugins, &crate::builtin_commands());
    check_tui(path)?;
    let joined = loaded.config.coordinator.is_some();
    warnings.extend(
        vendetta_base::settings::placement::ignored(
            &vendetta_base::settings::placement::own_rules(path),
            joined,
        )
        .map(str::to_owned),
    );
    for warning in &warnings {
        eprintln!("Warning: {warning}");
    }
    check_shared(path)?;
    let broken = crate::worker::config_check::broken(path)?;
    if !broken.is_empty() {
        anyhow::bail!(
            "{} loads, but not all of its plugins work with it:\n  {}",
            path.display(),
            broken.join("\n  ")
        );
    }
    match warnings.len() {
        0 => println!("{} is valid", path.display()),
        1 => println!("{} is valid, with a warning", path.display()),
        count => println!("{} is valid, with {count} warnings", path.display()),
    }
    Ok(())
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
        let worker = vendetta_protocol_rt::shared_keys::worker_registry();
        vendetta_base::settings::shared::check_as(&worker, &table)
            .with_context(|| format!("{}", shared.display()))?;
        println!("{} is valid", shared.display());
    }
    let coordinator = vendetta_base::settings::coordinator_file::config_path();
    if coordinator.exists() {
        let loaded = vendetta_base::settings::coordinator_file::Config::load(&coordinator)?;
        let table = toml::Table::from_iter([(
            "plugins".to_owned(),
            toml::Value::Table(loaded.plugins.clone()),
        )]);
        let mut broken = Vec::new();
        let mut off_warnings = Vec::new();
        for (name, problem) in crate::worker::config_check::plugins(&table) {
            let enabled = loaded
                .plugins
                .get(&name)
                .and_then(toml::Value::as_table)
                .and_then(|t| t.get("enabled"))
                .and_then(toml::Value::as_bool)
                != Some(false);
            if enabled {
                broken.push(format!("{}: {problem}", coordinator.display()));
            } else {
                off_warnings.push(format!("{}: {problem} (it is off)", coordinator.display()));
            }
        }
        for warning in &off_warnings {
            eprintln!("Warning: {warning}");
        }
        if !broken.is_empty() {
            anyhow::bail!(
                "{} loads, but not all of its plugins work with it:\n  {}",
                coordinator.display(),
                broken.join("\n  ")
            );
        }
        println!("{} is valid", coordinator.display());
    }
    Ok(())
}

/// `[tui]` and its profiles, by the chooser's own `check`, when a plugin
/// registers `vendetta tui`: the worker reads none of it.
pub(super) fn check_tui(path: &Path) -> Result<()> {
    let Ok(commands) =
        vendetta_base::config::Config::load(Some(path.to_owned())).and_then(|config| {
            vendetta_plugins::commands::resolve(&config.plugins, &crate::builtin_commands())
        })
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

/// The config file as read: parsed and validated, its tables as written, and
/// any unknown keys or tables that were ignored.
pub(super) struct Loaded {
    pub(super) config: Config,
    pub(super) raw: toml::Table,
    pub(super) unknown: Vec<String>,
}

impl Loaded {
    /// The file at `path`, or the defaults while there is none.
    pub(super) fn read(path: &Path) -> Result<Self> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => vendetta_base::config::layered_with_unknown(path, &text)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self {
                    config: Config::default(),
                    raw: toml::Table::new(),
                    unknown: Vec::new(),
                });
            }
            Err(error) => return Err(error).with_context(|| format!("Read {}", path.display())),
        };
        let (text, config, unknown) = text;
        let raw = text
            .parse::<toml::Table>()
            .with_context(|| format!("Parse {}", path.display()))?;
        Ok(Self {
            config,
            raw,
            unknown,
        })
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
        } else if changed("features") {
            Some("[features] changed".to_owned())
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
            return UNCHANGED.to_owned();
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

vendetta_instance::instance_local! {
    static WARNED_UNKNOWN: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
}

/// Logs each unknown key or table in `unknown` once per worker instance.
pub(super) fn warn_unknown(path: &Path, unknown: &[String]) {
    if unknown.is_empty() {
        return;
    }
    let mut seen = WARNED_UNKNOWN.lock().unwrap();
    for key in unknown {
        if seen.insert(key.clone()) {
            eprintln!("Warning: {}: unknown key `{key}` ignored", path.display());
        }
    }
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
    // The config, the coordinator's shared layer, and (on the coordinator's
    // computer) coordinator.toml beside it. Enrollment is tracked by the
    // boolean `same_host_coordinator()` result so unrelated writes to
    // workers.json reload nothing and restart no plugin.
    let shared = vendetta_protocol::config::shared_path(path);
    let coordinator = vendetta_protocol::config::coordinator_path(path);
    let read = || {
        let same_host = vendetta_protocol_rt::config::same_host_coordinator();
        (
            std::fs::read(path).ok(),
            std::fs::read(&shared).ok(),
            same_host,
            same_host
                .then(|| std::fs::read(&coordinator).ok())
                .flatten(),
        )
    };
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
    fn a_change_is_said_without_a_credential_or_a_urls_login() {
        let source = "https://me:pw@h.dev/o/notes".into();
        assert_eq!(
            became("plugins.notes.source", &source, false),
            "plugins.notes.source = \"https://h.dev/o/notes\""
        );
        assert_eq!(
            became("plugins.notes.token", &"pw".into(), true),
            "plugins.notes.token is set"
        );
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
        let groups = loaded("[features]\ngroups = false\n");
        assert!(
            Plan::new(&loaded("[features]\n"), &groups)
                .restart
                .is_some()
        );
        assert!(Plan::new(&groups, &groups).restart.is_none());
        assert!(!groups.config.has_groups());
        assert!(loaded("").config.has_groups() && loaded("[features]\n").config.has_groups());
        assert!(!person.config.has_groups(), "a person's are the host's");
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
        for invalid in [
            "icons = 1",
            "[plugins.hud\n",
            "[schedules]\nkeep_finished = \"x\"",
            "[secrets]\nyolo = 1",
        ] {
            std::fs::write(&path, invalid).unwrap();
            // Not even a worker's start goes on from it.
            assert!(Loaded::read(&path).is_err(), "{invalid}");
        }
        std::fs::write(
            &path,
            "[future_table]\na = 1\n[worker]\nunknown_key = 'v'\ntags = ['gpu']\n",
        )
        .unwrap();
        let read = Loaded::read(&path).unwrap();
        assert_eq!(read.config.worker.tags, ["gpu"]);
        assert_eq!(read.unknown, ["future_table", "worker.unknown_key"]);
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
