//! `[plugins.<name>]` tables and their supervision. The core reads only
//! `command` and `enabled`; every other key belongs to the plugin, which parses
//! its own table.
use crate::{codex, config::Config, control_server::Supervision};
use anyhow::{Context, Result, ensure};
use muxscope_protocol::SOCKET_ENV;
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    io::Write,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// Exported to plugins: the config file the worker itself loaded.
const CONFIG_ENV: &str = "MUXSCOPE_CONFIG";
const FIRST_RESTART: Duration = Duration::from_secs(1);
const LAST_RESTART: Duration = Duration::from_secs(60);
/// A plugin that stayed up this long starts its backoff over.
const STABLE: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(100);
/// Time for a plugin to finish in-flight work after stdin closes and SIGTERM.
const SHUTDOWN: Duration = Duration::from_secs(20);

/// The plugins that ship with Muxscope, found beside the core executable
/// without a configured command.
pub(crate) const MESSAGING: &str = "messaging";
pub(crate) const HUD_KITTY: &str = "hud-kitty";
const DICTATION: &str = "dictation";
const HUD: &str = "hud";
const HOST_KITTY: &str = "host-kitty";
const SHORTCUTS: &str = "shortcuts";
const WEBHOOKS: &str = "webhooks";
const BUILTIN: [&str; 11] = [
    MESSAGING,
    HUD_KITTY,
    DICTATION,
    HUD,
    HOST_KITTY,
    muxscope_protocol::HOST_TMUX,
    SHORTCUTS,
    WEBHOOKS,
    crate::claude_proxy::PLUGIN,
    crate::tailnet::PLUGIN,
    "github",
];

#[derive(Clone, Deserialize)]
pub struct Plugin {
    /// Argv that starts the plugin; defaults to the sibling executable of a
    /// built-in plugin.
    #[serde(default)]
    pub command: Option<Vec<String>>,
    #[serde(default = "enabled")]
    pub enabled: bool,
    #[serde(flatten)]
    settings: toml::Table,
}

fn enabled() -> bool {
    true
}

impl Plugin {
    /// The plugin's own table as `T`.
    pub(crate) fn settings<T: serde::de::DeserializeOwned>(&self) -> Result<T> {
        Ok(toml::Value::Table(self.settings.clone()).try_into()?)
    }

    /// A value from the plugin's own table, by its key path.
    pub(crate) fn setting(&self, path: &[&str]) -> Option<&toml::Value> {
        let (first, rest) = path.split_first()?;
        rest.iter()
            .try_fold(self.settings.get(*first)?, |value, key| value.get(*key))
    }

    /// The argv for this plugin: configured, else `muxscope-<name>` beside the
    /// running executable for built-in plugins.
    fn argv(&self, name: &str) -> Result<Vec<String>> {
        if let Some(command) = &self.command {
            return Ok(command.clone());
        }
        ensure!(
            BUILTIN.contains(&name),
            "plugins.{name}.command is required for a plugin Muxscope does not ship"
        );
        Ok(vec![
            sibling(&format!("muxscope-{name}"))?
                .to_string_lossy()
                .into_owned(),
        ])
    }
}

/// An executable next to this one. A replaced binary's `/proc` link carries a
/// " (deleted)" suffix that is not part of its path.
pub(crate) fn sibling(name: &str) -> Result<PathBuf> {
    let current = std::env::current_exe()?;
    let text = current.to_string_lossy();
    let current = PathBuf::from(text.strip_suffix(" (deleted)").unwrap_or(&text));
    Ok(current.with_file_name(name))
}

pub(crate) fn enabled_plugins(config: &Config) -> impl Iterator<Item = (&String, &Plugin)> {
    config.plugins.iter().filter(|(_, plugin)| plugin.enabled)
}

/// Why `name` cannot run for the tmux server at `socket`, if it cannot: the
/// worker supervises it only when it is enabled and the worker serves that
/// server.
pub(crate) fn require(config: &Config, name: &str, socket: &Path) -> Result<()> {
    let plugin = config.plugins.get(name).with_context(|| {
        format!("Add [plugins.{name}] to your config and restart the notification worker")
    })?;
    ensure!(
        plugin.enabled,
        "The {name} plugin is disabled by plugins.{name}.enabled in your config"
    );
    let served = muxscope_host::canonical_socket(&config.tmux_socket())?;
    ensure!(
        served == socket,
        "The notification worker serves plugins only for its tmux server (plugins.host-tmux.socket, or tmux's default); run this against that server"
    );
    Ok(())
}

pub fn validate(config: &Config) -> Result<()> {
    for (name, plugin) in &config.plugins {
        ensure!(
            !name.is_empty()
                && name.len() <= 64
                && name.starts_with(|c: char| c.is_ascii_lowercase())
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'),
            "plugins.{name}: plugin names are lowercase letters, digits, and hyphens"
        );
        if let Some(command) = &plugin.command {
            ensure!(
                !command.is_empty()
                    && !command[0].is_empty()
                    && command.iter().all(|arg| !arg.contains('\0')),
                "plugins.{name}.command must be a nonempty argv without NUL bytes"
            );
        }
        if plugin.enabled {
            ensure!(
                plugin.command.is_some() || BUILTIN.contains(&name.as_str()),
                "plugins.{name}.command is required for a plugin Muxscope does not ship"
            );
        }
    }
    // A person's Muxscope serves their apps and machines only: nothing that
    // works on the host's terminals or desktop, nor the admin's own services.
    if config.person.is_some() {
        for name in [
            HUD_KITTY,
            DICTATION,
            HUD,
            HOST_KITTY,
            muxscope_protocol::HOST_TMUX,
            SHORTCUTS,
            WEBHOOKS,
            crate::claude_proxy::PLUGIN,
            crate::tailnet::PLUGIN,
        ] {
            ensure!(
                config
                    .plugins
                    .get(name)
                    .is_none_or(|plugin| !plugin.enabled),
                "plugins.{name}: a person's Muxscope runs no {name}"
            );
        }
    }
    if let Some(plugin) = config.plugins.get(muxscope_protocol::HOST_TMUX) {
        plugin
            .settings::<muxscope_protocol::HostTmux>()
            .context("plugins.host-tmux.socket must be a path")?
            .validate()?;
    }
    Ok(())
}

#[derive(Default)]
struct Slot {
    spawned: bool,
    running: bool,
}

struct Entry {
    name: String,
    slot: Arc<Mutex<Slot>>,
    thread: JoinHandle<()>,
}

/// Runs every enabled plugin: restarts it with backoff, tells the control
/// server which live processes it spawned, and ends it with the worker.
pub(crate) struct Supervisor {
    stop: Arc<AtomicBool>,
    supervision: Supervision,
    plugins: Vec<Entry>,
}

impl Supervisor {
    pub(crate) fn start(
        config: &Config,
        control: &Path,
        config_path: Option<&Path>,
        supervision: &Supervision,
    ) -> Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let mut plugins = Vec::new();
        for (name, plugin) in enabled_plugins(config) {
            let launch = Launch {
                name: name.clone(),
                argv: plugin.argv(name)?,
                control: control.to_owned(),
                config: config_path.map(Path::to_owned),
            };
            let slot = Arc::new(Mutex::new(Slot::default()));
            let (stopping, shared, supervision) = (stop.clone(), slot.clone(), supervision.clone());
            let thread = thread::Builder::new()
                .name(format!("plugin-{name}"))
                .spawn(move || supervise(&launch, &supervision, &shared, &stopping))?;
            plugins.push(Entry {
                name: name.clone(),
                slot,
                thread,
            });
        }
        Ok(Self {
            stop,
            supervision: supervision.clone(),
            plugins,
        })
    }

    /// `starting` until the plugin reports, then what it reported; a plugin
    /// that is not running is `unavailable`.
    pub(crate) fn states(&self) -> BTreeMap<String, String> {
        self.plugins
            .iter()
            .map(|plugin| {
                let slot = plugin.slot.lock().unwrap();
                let state = if !slot.spawned {
                    "starting".to_owned()
                } else if !slot.running {
                    "unavailable".to_owned()
                } else {
                    self.supervision
                        .health(&plugin.name)
                        .unwrap_or_else(|| "starting".to_owned())
                };
                (plugin.name.clone(), state)
            })
            .collect()
    }
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        for plugin in self.plugins.drain(..) {
            let _ = plugin.thread.join();
        }
    }
}

struct Launch {
    name: String,
    argv: Vec<String>,
    control: PathBuf,
    config: Option<PathBuf>,
}

fn supervise(launch: &Launch, supervision: &Supervision, slot: &Mutex<Slot>, stop: &AtomicBool) {
    let mut delay = FIRST_RESTART;
    while !stop.load(Ordering::Acquire) {
        let started = Instant::now();
        match spawn(launch, supervision) {
            Ok((mut child, stdin, pid, start)) => {
                {
                    let mut slot = slot.lock().unwrap();
                    slot.spawned = true;
                    slot.running = true;
                }
                let deliberate = wait(&mut child, stdin, stop);
                supervision.revoke(pid, &start);
                supervision.forget_health(&launch.name);
                slot.lock().unwrap().running = false;
                if !deliberate {
                    eprintln!("Plugin {} exited; restarting", launch.name);
                }
            }
            Err(error) => {
                slot.lock().unwrap().spawned = true;
                eprintln!("Plugin {} did not start: {error:#}", launch.name);
            }
        }
        if started.elapsed() >= STABLE {
            delay = FIRST_RESTART;
        }
        let until = Instant::now() + delay;
        while Instant::now() < until && !stop.load(Ordering::Acquire) {
            thread::sleep(POLL);
        }
        delay = (delay * 2).min(LAST_RESTART);
    }
}

/// Start the plugin and trust exactly that process before it can act.
///
/// The shell only holds the process at a barrier: it reads one line from the
/// stdin pipe, then replaces itself with the plugin (same pid and start time),
/// so the worker can register that identity before any request. The argv is
/// passed as positional parameters, never parsed by the shell.
fn spawn(launch: &Launch, supervision: &Supervision) -> Result<(Child, ChildStdin, u32, String)> {
    let mut command = Command::new("/bin/sh");
    command
        .args(["-c", "read -r _ && exec \"$0\" \"$@\""])
        .args(&launch.argv)
        .env(SOCKET_ENV, &launch.control)
        .stdin(Stdio::piped());
    if let Some(config) = &launch.config {
        command.env(CONFIG_ENV, config);
    }
    let mut child = command.spawn().context("Start plugin")?;
    let pid = child.id();
    let start = codex::process_start(pid);
    let mut stdin = child.stdin.take().context("Missing plugin stdin")?;
    let released = if start.is_empty() {
        Err(anyhow::anyhow!("Plugin exited before it was registered"))
    } else {
        supervision.trust(&launch.name, pid, start.clone());
        stdin.write_all(b"\n").context("Release plugin")
    };
    if let Err(error) = released {
        supervision.revoke(pid, &start);
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    Ok((child, stdin, pid, start))
}

/// Wait for the plugin to exit. On shutdown, close its stdin, ask it to
/// terminate, and kill it only after the grace period. Returns whether the
/// plugin was stopped on purpose.
fn wait(child: &mut Child, stdin: ChildStdin, stop: &AtomicBool) -> bool {
    loop {
        if matches!(child.try_wait(), Ok(Some(_)) | Err(_)) {
            return false;
        }
        if stop.load(Ordering::Acquire) {
            break;
        }
        thread::sleep(POLL);
    }
    drop(stdin);
    unsafe extern "C" {
        fn kill(pid: i32, signal: i32) -> i32;
    }
    // The child is ours and not yet reaped, so its pid cannot name another process.
    unsafe { kill(child.id() as i32, 15) };
    let deadline = Instant::now() + SHUTDOWN;
    while Instant::now() < deadline {
        if matches!(child.try_wait(), Ok(Some(_)) | Err(_)) {
            return true;
        }
        thread::sleep(POLL);
    }
    let _ = child.kill();
    let _ = child.wait();
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn load(source: &str) -> Result<Config> {
        let file = tempfile::NamedTempFile::new()?;
        std::fs::write(file.path(), source)?;
        Config::load(Some(file.path().into()))
    }

    #[test]
    fn plugin_tables_are_opaque_except_command_and_enabled() {
        let config = load(
            "[plugins.host-tmux]\nsocket = '/tmp/muxscope-plugin-test.sock'\n\
             [plugins.messaging]\ntelegram = { owner_id = 1 }\nanything = [1, 2]\n\
             [plugins.other]\ncommand = ['other-plugin', '--flag']\nenabled = false\n",
        )
        .unwrap();
        assert!(config.plugins["messaging"].enabled);
        assert_eq!(config.plugins["messaging"].command, None);
        assert!(!config.plugins["other"].enabled);
        assert_eq!(
            enabled_plugins(&config)
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>(),
            ["host-tmux", "messaging"]
        );
        assert_eq!(
            config.tmux_socket(),
            PathBuf::from("/tmp/muxscope-plugin-test.sock")
        );
        assert!(
            config.plugins["messaging"].argv("messaging").unwrap()[0]
                .ends_with("muxscope-messaging")
        );
        assert_eq!(
            config.plugins["other"].argv("other").unwrap(),
            ["other-plugin", "--flag"]
        );
    }

    #[test]
    fn enabled_plugins_need_a_command_and_the_tmux_socket_must_be_absolute() {
        load("[plugins.messaging]\n").unwrap();
        assert!(load("[plugins.host-tmux]\nsocket = 'relative'\n[plugins.messaging]\n").is_err());
        assert!(load("[plugins.host-tmux]\nsocket = '/tmp/x.sock'\n[plugins.unknown]\n").is_err());
        assert!(
            load("[plugins.host-tmux]\nsocket = '/tmp/x.sock'\n[plugins.unknown]\ncommand = []\n")
                .is_err()
        );
        assert!(load("[plugins.Bad_Name]\nenabled = false\n").is_err());
        load("[plugins.unknown]\nenabled = false\n").unwrap();
        load("[plugins.host-tmux]\nsocket = '/tmp/x.sock'\n[plugins.unknown]\ncommand = ['x']\n")
            .unwrap();
        load("").unwrap();
    }

    fn supervised_config(directory: &Path, script: &str) -> Config {
        load(&format!(
            "[plugins.host-tmux]\nsocket = '{}'\n[plugins.fake]\ncommand = ['/bin/sh', '-c', '{}', 'fake']\n",
            directory.join("tmux.sock").display(),
            script.replace('\'', "'\\''")
        ))
        .unwrap()
    }

    fn wait_for(description: &str, condition: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !condition() {
            assert!(Instant::now() < deadline, "{description}");
            thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn a_plugin_is_trusted_by_pid_and_start_time_and_receives_its_environment() {
        let directory = crate::test_support::tempdir().unwrap();
        let record = directory.path().join("record");
        let config = supervised_config(
            directory.path(),
            &format!(
                "echo $$ > {0}.pid; echo \"$MUXSCOPE_CONTROL_SOCKET|$MUXSCOPE_CONFIG\" > {0}; cat >/dev/null",
                record.display()
            ),
        );
        let supervision = Supervision::default();
        let control = directory.path().join("control.sock");
        let config_file = directory.path().join("config.toml");
        let supervisor =
            Supervisor::start(&config, &control, Some(&config_file), &supervision).unwrap();
        assert_eq!(supervisor.states()["fake"], "starting");
        wait_for("plugin did not start", || record.exists());
        let pid: u32 = fs::read_to_string(record.with_extension("pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert_eq!(supervision.plugin(pid).as_deref(), Some("fake"));
        assert_eq!(supervision.plugin(std::process::id()), None);
        assert_eq!(
            fs::read_to_string(&record).unwrap().trim(),
            format!("{}|{}", control.display(), config_file.display())
        );
        supervision.report("fake", "running").unwrap();
        assert_eq!(supervisor.states()["fake"], "running");
        drop(supervisor);
        assert_eq!(supervision.plugin(pid), None);
        assert!(!muxscope_protocol::process::alive(pid));
    }

    #[test]
    fn an_exited_plugin_is_unavailable_and_restarts_with_backoff() {
        let directory = crate::test_support::tempdir().unwrap();
        let runs = directory.path().join("runs");
        let config =
            supervised_config(directory.path(), &format!("echo run >> {}", runs.display()));
        let supervision = Supervision::default();
        let supervisor = Supervisor::start(
            &config,
            &directory.path().join("control.sock"),
            None,
            &supervision,
        )
        .unwrap();
        let count = || fs::read_to_string(&runs).map_or(0, |text| text.lines().count());
        wait_for("plugin did not start", || count() >= 1);
        wait_for("plugin was not reported unavailable", || {
            supervisor.states()["fake"] == "unavailable"
        });
        // The first restart waits about a second; it is not immediate.
        assert_eq!(count(), 1);
        wait_for("plugin was not restarted", || count() >= 2);
    }

    #[test]
    fn a_plugin_that_cannot_be_executed_never_registers() {
        let directory = crate::test_support::tempdir().unwrap();
        let config = load(&format!(
            "[plugins.host-tmux]\nsocket = '{}'\n[plugins.fake]\ncommand = ['{}']\n",
            directory.path().join("tmux.sock").display(),
            directory.path().join("missing-plugin").display()
        ))
        .unwrap();
        let supervision = Supervision::default();
        let supervisor = Supervisor::start(
            &config,
            &directory.path().join("control.sock"),
            None,
            &supervision,
        )
        .unwrap();
        wait_for("failure was not reported", || {
            supervisor.states()["fake"] == "unavailable"
        });
        assert_eq!(supervision.health("fake"), None);
    }

    #[test]
    fn a_replaced_executable_keeps_its_directory() {
        assert!(sibling("muxscope-messaging").unwrap().is_absolute());
    }
}
