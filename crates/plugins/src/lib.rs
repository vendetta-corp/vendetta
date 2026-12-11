//! `[plugins.<name>]` tables and their supervision. The core reads only
//! `command` and `enabled`; every other key belongs to the plugin, which parses
//! its own table.
//!
//! What the worker does with plugins sits beneath: the live processes it
//! trusts (`supervision`), the `vendetta` commands they register
//! (`commands`), services (`services`), and plugin UI (`ui`) and the calls it
//! shares with providers (`calls`). The worker gives it the `[plugins]` tables
//! ([`Plugins`]) and, through [`Supervision::new`], what a harness plugin's
//! start and end change.

pub mod calls;
pub mod commands;
mod demand;
pub mod services;
mod supervision;
pub mod ui;

pub use demand::{demand, on_demand, secrets_plugin, secrets_plugins};
pub use supervision::{Elsewhere, HarnessHooks, LeaseGate, Supervised, Supervision};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    io::Write,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use vendetta_protocol::SOCKET_ENV;

/// Exported to plugins: the config file the worker itself loaded.
const CONFIG_ENV: &str = "VENDETTA_CONFIG";
const FIRST_RESTART: Duration = Duration::from_secs(1);
const LAST_RESTART: Duration = Duration::from_secs(60);
/// A plugin that stayed up this long starts its backoff over.
const STABLE: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(100);
/// How long a supervising thread sleeps with nothing to wake it: its plugin's
/// exit and a stop or restart wake it at once.
const IDLE_CHECK: Duration = Duration::from_secs(5);

/// Wakes a supervising thread when its plugin's stop or restart changes:
/// an eventfd on Linux, a sleep of [`POLL`] elsewhere.
struct Bell(Option<std::os::fd::OwnedFd>);

impl Bell {
    fn new() -> Self {
        #[cfg(target_os = "linux")]
        {
            use std::os::fd::FromRawFd;
            // SAFETY: eventfd takes no pointers; a new descriptor has one owner.
            let fd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
            if fd >= 0 {
                return Self(Some(unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) }));
            }
        }
        Self(None)
    }

    fn ring(&self) {
        if let Some(fd) = &self.0 {
            use std::os::fd::AsRawFd;
            let one = 1u64;
            // SAFETY: writes the eight bytes of `one` to the eventfd it owns.
            unsafe { libc::write(fd.as_raw_fd(), (&raw const one).cast(), 8) };
        }
    }

    /// Until rung, `exits` ends, or `most` passes; a sleep of at most
    /// [`POLL`] without an eventfd.
    fn wait(&self, exits: Option<&Exits>, most: Duration) {
        use std::os::fd::AsRawFd;
        let Some(fd) = &self.0 else {
            thread::sleep(most.min(POLL));
            return;
        };
        let mut fds = vec![libc::pollfd {
            fd: fd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        }];
        if let Some(exits) = exits {
            fds.push(libc::pollfd {
                fd: exits.0.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            });
        }
        let timeout = i32::try_from(most.as_millis()).unwrap_or(i32::MAX);
        // SAFETY: `fds` lives across the call and holds its length.
        unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout) };
        let mut count = 0u64;
        // SAFETY: reads eight bytes into `count`; nonblocking, so an unrung bell returns at once.
        unsafe { libc::read(fd.as_raw_fd(), (&raw mut count).cast(), 8) };
    }
}

/// A child's pidfd, readable once it exits (Linux).
struct Exits(std::os::fd::OwnedFd);

impl Exits {
    fn of(pid: u32) -> Option<Self> {
        #[cfg(target_os = "linux")]
        {
            use std::os::fd::FromRawFd;
            let pid = libc::pid_t::try_from(pid).ok()?;
            // SAFETY: pidfd_open takes no pointers; the child is ours and unreaped.
            let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
            if fd >= 0 {
                return Some(Self(unsafe {
                    std::os::fd::OwnedFd::from_raw_fd(fd as i32)
                }));
            }
        }
        let _ = pid;
        None
    }
}
/// Time for a plugin to finish in-flight work after stdin closes and SIGTERM.
const SHUTDOWN: Duration = Duration::from_secs(20);

/// The plugins that ship with Vendetta, found beside the core executable
/// without a configured command.
pub const APP: &str = "app";
/// Transcription and narration, served to plugins as the `speech` service.
pub const SPEECH: &str = "speech";

/// What the core must know of a plugin before it runs it: Vendetta's for the
/// plugins it ships, the plugin's table's for any other (docs/plugins.md).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Manifest {
    /// It works on the host's terminals or desktop, or serves the admin
    /// alone: a person's Vendetta never runs it.
    pub host_only: bool,
    /// It delivers alerts (`deliver_notifications`): `vendetta notify test`
    /// fails while it is enabled and not running.
    pub delivers_alerts: bool,
    /// It exposes the app endpoint and instances beyond this host
    /// (`expose_targets`, `expose_report`).
    pub exposes: bool,
    /// It lends the admin's Claude login to sandboxes (`proxy_targets`,
    /// `proxy_report`).
    pub proxies: bool,
    /// It shares the admin's skills and MCP gateway with sandboxes and people
    /// (`tools_targets`, `tools_report`, `share_items_report`).
    pub shares_tools: bool,
    /// It lends the admin's git login to sandboxes (`git_targets`, `git_report`).
    pub proxies_git: bool,
    /// It draws conversations' pictures (`picture_targets`, `picture_report`):
    /// while none enabled does, the worker hands out none.
    pub draws_pictures: bool,
    /// It serves the apps: a person's Vendetta sets its table's `listen` and
    /// `public_url`, and its command with `pair [--json]` prints a one-time
    /// pairing code, worker or not.
    pub serves_apps: bool,
    /// It shows the owner secrets' approval cards and decides them for a
    /// paired device (`secret_requests`, `secret_decide`, and the rest the
    /// owner may call): Vendetta's messaging plugins alone; no table grants it.
    pub approves_secrets: bool,
    /// It reads its `keys` table again itself when it changes: a change there
    /// alone does not restart it.
    pub live_keys: bool,
    /// It runs no service, only the commands it registers: the worker never
    /// starts it, and it needs no table to be on.
    pub commands_only: bool,
    /// Inside a sandbox its commands register though the sandbox runs no such
    /// plugin: the sandbox's worker hands them to its host's plugin.
    pub host_commands: bool,
    /// It serves a harness (`set_harness`, docs/plugins.md "Harnesses").
    pub harness: bool,
    /// The `vendetta` commands a plugin Vendetta ships registers; any other's
    /// come from its table.
    pub commands: &'static [crate::commands::Shipped],
    /// The job it runs once for all of a coordinator's workers ([`LEASES`]):
    /// it runs only while its worker holds that job's lease.
    pub lease: Option<&'static str>,
    /// It runs only while something asks for it ([`demand`]), and stops
    /// once nothing has for a while: Vendetta's own, for plugins it ships.
    pub on_demand: bool,
}

/// The kinds of `lease` a plugin may run under. `chat` is the job
/// `chat:PLUGIN:OWNER_ID`, named by the chat's owner in its table (never its
/// token); the others are the job of their name.
pub const LEASES: [&str; 3] = ["chat", "personal-hub", "forges"];

const NONE: Manifest = Manifest {
    host_only: false,
    delivers_alerts: false,
    exposes: false,
    proxies: false,
    shares_tools: false,
    proxies_git: false,
    draws_pictures: false,
    serves_apps: false,
    approves_secrets: false,
    live_keys: false,
    commands_only: false,
    host_commands: false,
    harness: false,
    commands: &[],
    lease: None,
    on_demand: false,
};
const HOST_ONLY: Manifest = Manifest {
    host_only: true,
    ..NONE
};
/// A harness plugin: it declares one harness (`set_harness`).
const HARNESS: Manifest = Manifest {
    harness: true,
    ..NONE
};
/// A harness plugin that runs while an agent of its harness lives or the
/// worker calls it.
const HARNESS_ON_DEMAND: Manifest = Manifest {
    on_demand: true,
    ..HARNESS
};
/// A host or desktop plugin that binds its `keys` table live.
const KEYS: Manifest = Manifest {
    live_keys: true,
    ..HOST_ONLY
};

const SHIPPED: [(&str, Manifest); 35] = [
    (
        APP,
        Manifest {
            serves_apps: true,
            approves_secrets: true,
            commands: &[(
                "app",
                "Pair and manage app devices (pair, devices, revoke) and inspect the app's recovery",
                &[],
            )],
            ..NONE
        },
    ),
    (
        "telegram",
        Manifest {
            approves_secrets: true,
            commands: &[(
                "telegram",
                "Inspect or retire Telegram's uncertain operations (recovery)",
                &[],
            )],
            lease: Some("chat"),
            ..NONE
        },
    ),
    (
        "discord",
        Manifest {
            approves_secrets: true,
            commands: &[(
                "discord",
                "Inspect or retire Discord's uncertain operations (recovery)",
                &[],
            )],
            lease: Some("chat"),
            ..NONE
        },
    ),
    ("hud-kitty", HOST_ONLY),
    ("dictation", HOST_ONLY),
    ("hud", HOST_ONLY),
    ("terminal-kitty", KEYS),
    (vendetta_protocol::TERMINAL_TMUX, KEYS),
    ("shortcuts", KEYS),
    ("webhooks", HOST_ONLY),
    (
        "claude-proxy",
        Manifest {
            proxies: true,
            commands: &[(
                "claude-proxy",
                "The Claude proxy: the admin's Claude login for sandboxes and instances (status)",
                &[],
            )],
            ..HOST_ONLY
        },
    ),
    (
        "tools",
        Manifest {
            shares_tools: true,
            ..HOST_ONLY
        },
    ),
    (
        "git-proxy",
        Manifest {
            proxies_git: true,
            commands: &[(
                "git-proxy",
                "The git proxy: the admin's git login for sandboxes and instances (status)",
                &[],
            )],
            ..HOST_ONLY
        },
    ),
    (
        "tailscale",
        Manifest {
            exposes: true,
            ..HOST_ONLY
        },
    ),
    ("github", NONE),
    // The `pass` secrets provider (docs/dev/plans/secrets.md).
    (
        "proton-pass",
        Manifest {
            on_demand: true,
            ..NONE
        },
    ),
    ("dashboard", NONE),
    (
        "pictures",
        Manifest {
            draws_pictures: true,
            ..NONE
        },
    ),
    // A voice call's brain: it runs the owner's own model login.
    ("voice-brain", HOST_ONLY),
    // Resources: this host's figures, read where the worker runs.
    ("resources", HOST_ONLY),
    (
        "forges",
        Manifest {
            lease: Some("forges"),
            ..NONE
        },
    ),
    (
        "diff",
        Manifest {
            commands: &[(
                "diff",
                "Changes: open and keep your committed work on a branch for the owner to review",
                &["cli"],
            )],
            host_commands: true,
            ..NONE
        },
    ),
    (
        "apps",
        Manifest {
            commands: &[(
                "apps",
                "Apps: ready-made pages from the marketplace, used by your chat",
                &["cli"],
            )],
            host_commands: true,
            ..NONE
        },
    ),
    (
        "ntfy",
        Manifest {
            delivers_alerts: true,
            ..NONE
        },
    ),
    (
        "desktop-alerts",
        Manifest {
            delivers_alerts: true,
            ..HOST_ONLY
        },
    ),
    // Agent scopes: on this host's own systemd user manager.
    ("scopes", HOST_ONLY),
    (SPEECH, NONE),
    // Voice calls' audio, for the app plugin's `[plugins.app.voice] provider`;
    // calls are the admin's alone, as the brain's are.
    ("voice-elevenlabs", HOST_ONLY),
    (
        "personal-hub",
        Manifest {
            lease: Some("personal-hub"),
            ..HOST_ONLY
        },
    ),
    (
        "tui",
        Manifest {
            commands_only: true,
            commands: &[(
                "tui",
                "The chooser in this terminal: projects, agents, history, and preview",
                &[],
            )],
            ..NONE
        },
    ),
    // The order harnesses list in, as they did built in.
    ("harness-codex", HARNESS_ON_DEMAND),
    ("harness-omp", HARNESS_ON_DEMAND),
    ("harness-claude", HARNESS),
    ("harness-opencode", HARNESS_ON_DEMAND),
    ("harness-agy", HARNESS_ON_DEMAND),
];

/// The plugins Vendetta ships that take a `[plugins.NAME]` table of settings: each has
/// `docs/schema/plugins/NAME.schema.json`.
pub fn shipped_with_settings() -> impl Iterator<Item = &'static str> {
    SHIPPED
        .iter()
        .filter(|(_, manifest)| !manifest.commands_only)
        .map(|(name, _)| *name)
}

/// The manifest of a plugin Vendetta ships.
pub fn shipped_manifest(name: &str) -> Option<Manifest> {
    SHIPPED
        .iter()
        .find(|(shipped, _)| *shipped == name)
        .map(|(_, manifest)| *manifest)
}

/// A `[plugins.NAME]` table: what the worker reads of it, and the manifest of a
/// plugin Vendetta does not ship. The plugin's own keys are its settings.
#[derive(Clone, Deserialize, schemars::JsonSchema)]
#[schemars(extend("additionalProperties" = true))]
pub struct Plugin {
    /// The argv that starts the plugin; Vendetta's own plugins default to their
    /// program beside `vendetta`.
    #[serde(default)]
    pub command: Option<Vec<String>>,
    /// Run the plugin.
    #[serde(default = "enabled")]
    pub enabled: bool,
    /// Where it is installed from where it is enabled and missing: `"shipped"`
    /// (built with Vendetta, the default for Vendetta's own), `"index"` (the
    /// plugin index's entry of its name, the default for any other), or a
    /// repository as `vendetta plugin install` takes it.
    #[serde(default)]
    pub source: Option<String>,
    /// The full commit (40 hex digits) its install is pinned to, which every
    /// worker installs: set when you confirm an install for all your workers.
    /// None for Vendetta's own, built at the core's commit.
    #[serde(default)]
    pub commit: Option<String>,
    /// Manifest, for a plugin Vendetta does not ship: it works on this host's
    /// terminals or desktop, or serves you alone; a person's Vendetta refuses it.
    #[serde(default)]
    host_only: bool,
    /// Manifest: it delivers alerts, so `vendetta notify test` fails while it is
    /// enabled and not running.
    #[serde(default)]
    delivers_alerts: bool,
    /// Manifest: it exposes the worker's services on a network (a role).
    #[serde(default)]
    exposes: bool,
    /// Manifest: it proxies Claude for sandboxes and instances (a role).
    #[serde(default)]
    proxies: bool,
    /// Manifest: it shares skills and MCP tools (a role).
    #[serde(default)]
    shares_tools: bool,
    /// Manifest: it proxies git for sandboxes and instances (a role).
    #[serde(default)]
    proxies_git: bool,
    /// Manifest: it draws conversations' pictures (a role).
    #[serde(default)]
    draws_pictures: bool,
    /// Manifest: it serves the apps (a role).
    #[serde(default)]
    serves_apps: bool,
    /// Manifest: it reads its `keys` table again itself when it changes, so a change
    /// to them alone does not restart it.
    #[serde(default)]
    live_keys: bool,
    /// Manifest: it serves a harness.
    #[serde(default)]
    harness: bool,
    /// Manifest: the `vendetta` commands it registers.
    #[serde(default)]
    commands: Vec<crate::commands::Declared>,
    /// Manifest: its kind of lease, one of `chat`, `personal-hub`, `forges`; it runs
    /// only on the worker that holds it.
    #[serde(default)]
    lease: Option<String>,
    #[serde(flatten)]
    #[schemars(skip)]
    settings: toml::Table,
}

fn enabled() -> bool {
    true
}

impl Plugin {
    /// The plugin's own table as `T`.
    pub fn settings<T: serde::de::DeserializeOwned>(&self) -> Result<T> {
        Ok(toml::Value::Table(self.settings.clone()).try_into()?)
    }

    /// What the core knows of the plugin named `name` before it runs it.
    pub fn manifest(&self, name: &str) -> Manifest {
        // Approving secrets is the shipped binary's alone: a table that runs
        // another program under a shipped name gets no say.
        if let Some(shipped) = shipped_manifest(name) {
            return Manifest {
                approves_secrets: shipped.approves_secrets && self.command.is_none(),
                ..shipped
            };
        }
        shipped_manifest(name).unwrap_or(Manifest {
            host_only: self.host_only,
            delivers_alerts: self.delivers_alerts,
            exposes: self.exposes,
            proxies: self.proxies,
            shares_tools: self.shares_tools,
            proxies_git: self.proxies_git,
            draws_pictures: self.draws_pictures,
            serves_apps: self.serves_apps,
            approves_secrets: false,
            live_keys: self.live_keys,
            commands_only: false,
            host_commands: false,
            harness: self.harness,
            commands: &[],
            lease: None,
            on_demand: false,
        })
    }

    /// The job plugin `name` runs under a lease, if any: `chat:NAME:OWNER_ID`
    /// for a chat, else its kind. A worker with no coordinator ignores it.
    pub fn lease_job(&self, name: &str) -> Option<String> {
        let kind = match shipped_manifest(name) {
            Some(shipped) => shipped.lease?,
            None => self.lease.as_deref()?,
        };
        if kind != "chat" {
            return Some(kind.to_owned());
        }
        let account = match self.settings.get("owner_id")? {
            toml::Value::String(id) => id.clone(),
            toml::Value::Integer(id) => id.to_string(),
            _ => return None,
        };
        Some(format!("chat:{name}:{account}"))
    }

    /// The argv for this plugin: configured, else `vendetta-<name>` beside the
    /// running executable for built-in plugins.
    pub fn argv(&self, name: &str) -> Result<Vec<String>> {
        if let Some(command) = &self.command {
            return Ok(command.clone());
        }
        ensure!(
            shipped_manifest(name).is_some(),
            "plugins.{name}.command is required for a plugin Vendetta does not ship"
        );
        Ok(vec![
            sibling(&format!("vendetta-{name}"))?
                .to_string_lossy()
                .into_owned(),
        ])
    }
}

/// An executable next to this one. A replaced binary's `/proc` link carries a
/// " (deleted)" suffix that is not part of its path.
pub fn sibling(name: &str) -> Result<PathBuf> {
    // Its path never changes, and listing the plugins asks for every one's.
    static CURRENT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    let current = match CURRENT.get() {
        Some(current) => current,
        None => {
            let current = std::env::current_exe()?;
            let text = current.to_string_lossy();
            CURRENT.get_or_init(|| PathBuf::from(text.strip_suffix(" (deleted)").unwrap_or(&text)))
        }
    };
    Ok(current.with_file_name(name))
}

/// The enabled harness plugins, Vendetta's own first in `SHIPPED` order, then
/// by name: the order a conflict between kept declarations is settled in.
/// The harness plugins `config` turns on, installed or not.
pub fn harness_plugin_names(plugins: &Plugins) -> Vec<String> {
    enabled_where(plugins, |_| true)
        .filter(|(name, plugin)| plugin.manifest(name).harness)
        .map(|(name, _)| name.clone())
        .collect()
}

/// The enabled harness plugins, Vendetta's own first in `SHIPPED` order, then
/// by name.
pub fn harness_plugins(plugins: &Plugins) -> Vec<String> {
    let mut plugins: Vec<(usize, &String)> = enabled_plugins(plugins)
        .filter(|(name, plugin)| plugin.manifest(name).harness)
        .map(|(name, _)| {
            let shipped = SHIPPED.iter().position(|(shipped, _)| shipped == name);
            (shipped.unwrap_or(usize::MAX), name)
        })
        .collect();
    plugins.sort();
    plugins.into_iter().map(|(_, name)| name.clone()).collect()
}

/// The ids of the enabled harness plugins installed here (`harness-ID`).
pub fn installed_harness_ids(plugins: &Plugins) -> Vec<String> {
    enabled_plugins(plugins)
        .filter(|(name, plugin)| plugin.manifest(name).harness)
        .filter_map(|(name, _)| name.strip_prefix("harness-").map(str::to_owned))
        .collect()
}

/// The plugins the worker runs: enabled, and serving more than commands.
pub fn enabled_plugins(plugins: &Plugins) -> impl Iterator<Item = (&String, &Plugin)> {
    enabled_plugins_where(plugins, present)
}

/// [`enabled_plugins`], with `exists` saying whether a shipped plugin's binary is here:
/// for tests outside this crate, which have none beside them.
pub fn enabled_plugins_where(
    plugins: &Plugins,
    exists: impl Fn(&Path) -> bool + Copy,
) -> impl Iterator<Item = (&String, &Plugin)> {
    enabled_where(plugins, exists).filter(|(name, _)| serves(plugins, name))
}

/// Whether a shipped plugin's binary is here. Unit tests have none beside them, so
/// there every one but a harness is (harnesses' own tests look for theirs);
/// `a_shipped_plugin_not_installed_does_not_run` covers the rest.
fn present(binary: &Path) -> bool {
    let harness = binary
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with("vendetta-harness-"));
    binary.exists() || (cfg!(test) && !harness)
}

/// A plugin with a table, or a shipped harness whose program is here.
fn serves(plugins: &Plugins, name: &str) -> bool {
    plugins.contains_key(name) || has_program(name)
}

/// Whether a shipped harness without a table has its program to serve: the
/// harness's own executable (`claude` for `harness-claude`) on `PATH`. One
/// with none, such as Antigravity where it is not installed, does not run, so no
/// process waits with nothing to do; a table runs it whatever `PATH` holds.
/// The check is made as the plugins start and at each config reload, its
/// answer kept 10 s.
fn has_program(name: &str) -> bool {
    let Some(program) = name.strip_prefix("harness-") else {
        return true;
    };
    // Not its `vendetta-ID` launcher: the install writes every one. Quietly:
    // every `vendetta` command reads the plugins.
    #[cfg(test)]
    let path = TEST_PATH
        .with_borrow(Clone::clone)
        .or_else(|| vendetta_instance::var_os("PATH"));
    #[cfg(not(test))]
    let path = vendetta_instance::var_os("PATH");
    let found = |path: std::ffi::OsString| {
        std::env::split_paths(&path).any(|directory| {
            use std::os::unix::fs::PermissionsExt;
            std::fs::metadata(directory.join(program))
                .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        })
    };
    #[cfg(test)]
    return path.is_some_and(found);
    // Listing the plugins asks several times a second: the answer is kept a while.
    #[cfg(not(test))]
    {
        type Found = std::collections::HashMap<String, (bool, std::time::Instant)>;
        vendetta_instance::instance_local! {
            static FOUND: std::sync::Mutex<Option<Found>> = std::sync::Mutex::new(None);
        }
        const KEPT: std::time::Duration = std::time::Duration::from_secs(10);
        let mut kept = FOUND
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let kept = kept.get_or_insert_with(Default::default);
        if let Some((here, at)) = kept.get(program)
            && at.elapsed() < KEPT
        {
            return *here;
        }
        let here = path.is_some_and(found);
        kept.insert(program.to_owned(), (here, std::time::Instant::now()));
        here
    }
}

#[cfg(test)]
thread_local! {
    /// The `PATH` a test looks for programs on, its thread's alone: `cargo
    /// test` runs tests side by side in one process, whose `PATH` the others'
    /// plugins need.
    static TEST_PATH: std::cell::RefCell<Option<std::ffi::OsString>> =
        const { std::cell::RefCell::new(None) };
}

/// The enabled plugins, `exists` saying whether a binary is installed.
fn enabled_where(
    plugins: &Plugins,
    exists: impl Fn(&Path) -> bool + Copy,
) -> impl Iterator<Item = (&String, &Plugin)> {
    let unlisted = SHIPPED_HARNESSES
        .iter()
        .filter(|(name, _)| !plugins.contains_key(name))
        .map(|(name, plugin)| (name, plugin));
    plugins
        .iter()
        .chain(unlisted)
        .filter(move |(name, plugin)| {
            plugin.enabled
                && !plugin.manifest(name).commands_only
                && installed(name, plugin, exists)
        })
}

/// Whether plugin `name` can run: a plugin Vendetta ships runs only when its
/// binary is installed beside this one (`exists`), and one that is not (a group
/// left out at install, or a sandbox's image) is skipped, said once in the log.
/// Any other runs once installed, which gives it its `command`; until then the
/// install waits for the owner (docs/plugins.md, "Installing where enabled").
fn installed(name: &str, plugin: &Plugin, exists: impl Fn(&Path) -> bool) -> bool {
    if plugin.command.is_some() {
        return true;
    }
    if shipped_manifest(name).is_none() {
        return false;
    }
    let Ok(binary) = sibling(&format!("vendetta-{name}")) else {
        return false;
    };
    if exists(&binary) {
        return true;
    }
    static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let mut said = SAID.lock().unwrap();
    if !said.iter().any(|said| said == name) {
        said.push(name.to_owned());
        eprintln!(
            "{name} is not installed ({}): it does not run; `vendetta plugin install {name}` adds it",
            binary.display()
        );
    }
    false
}

/// Plugin `name` as `config` has it: its table, or for a harness Vendetta
/// ships, none at all, which runs it.
pub fn configured<'a>(plugins: &'a Plugins, name: &str) -> Option<&'a Plugin> {
    plugins.get(name).or_else(|| {
        SHIPPED_HARNESSES
            .iter()
            .find(|(shipped, _)| shipped == name)
            .map(|(_, plugin)| plugin)
    })
}

/// The harness plugins Vendetta ships, each on without a table.
static SHIPPED_HARNESSES: std::sync::LazyLock<Vec<(String, Plugin)>> =
    std::sync::LazyLock::new(|| {
        SHIPPED
            .iter()
            .filter(|(_, manifest)| manifest.harness)
            .map(|(name, _)| ((*name).to_owned(), implicit()))
            .collect()
    });

/// A plugin with no table.
fn implicit() -> Plugin {
    Plugin {
        command: None,
        enabled: true,
        source: None,
        commit: None,
        host_only: false,
        delivers_alerts: false,
        exposes: false,
        proxies: false,
        shares_tools: false,
        proxies_git: false,
        draws_pictures: false,
        serves_apps: false,
        live_keys: false,
        harness: false,
        commands: Vec::new(),
        lease: None,
        settings: toml::Table::new(),
    }
}

/// An enabled plugin's `vendetta` commands, and the argv they start from.
pub struct WithCommands {
    pub name: String,
    pub argv: Vec<String>,
    pub commands: Vec<crate::commands::Declared>,
}

/// Every enabled plugin that registers `vendetta` commands, with its argv and
/// the commands: Vendetta's own as it declares them, any
/// other's as its table does. A plugin that runs only commands is on unless
/// its table turns it off.
pub fn with_commands(plugins: &Plugins) -> Result<Vec<WithCommands>> {
    let implicit = implicit();
    let listed = plugins.iter().map(|(name, plugin)| (name.as_str(), plugin));
    let unlisted = SHIPPED
        .iter()
        .filter(|(name, manifest)| {
            let inside = vendetta_instance::var_os(vendetta_protocol::SANDBOX_ENV).is_some();
            (manifest.commands_only || (inside && manifest.host_commands))
                && !plugins.contains_key(*name)
        })
        .map(|(name, _)| (*name, &implicit));
    let mut found = Vec::new();
    for (name, plugin) in listed.chain(unlisted).filter(|(_, plugin)| plugin.enabled) {
        let commands: Vec<_> = if let Some(manifest) = shipped_manifest(name) {
            manifest
                .commands
                .iter()
                .map(|(command, description, args)| crate::commands::Declared {
                    name: (*command).to_owned(),
                    description: (*description).to_owned(),
                    args: args.iter().map(|arg| (*arg).to_owned()).collect(),
                })
                .collect()
        } else {
            plugin.commands.clone()
        };
        if commands.is_empty() {
            continue;
        }
        found.push(WithCommands {
            name: name.to_owned(),
            argv: plugin.argv(name)?,
            commands,
        });
    }
    Ok(found)
}

/// What prints a one-time pairing code for a new app device: the enabled
/// plugin that `serves_apps`, with the config file Vendetta was given, then `app
/// pair`, and `--json` for `{code, qr, web_url, expires_ms}`.
pub fn pairing(plugins: &Plugins, file: Option<&Path>, json: bool) -> Result<Vec<String>> {
    let (name, plugin) = enabled_plugins(plugins)
        .find(|(name, plugin)| plugin.manifest(name).serves_apps)
        .context("No enabled plugin serves the apps")?;
    let mut argv = plugin.argv(name)?;
    if let Some(file) = file {
        argv.extend(["--config".to_owned(), file.display().to_string()]);
    }
    argv.push("pair".to_owned());
    if json {
        argv.push("--json".to_owned());
    }
    Ok(argv)
}

/// The plugin that serves the apps: the enabled one, else the one Vendetta ships.
pub fn apps_plugin(plugins: &Plugins) -> &str {
    enabled_plugins(plugins)
        .find(|(name, plugin)| plugin.manifest(name).serves_apps)
        .map(|(name, _)| name.as_str())
        .or_else(|| {
            SHIPPED
                .iter()
                .find(|(_, manifest)| manifest.serves_apps)
                .map(|(name, _)| *name)
        })
        .expect("a shipped plugin serves the apps")
}

/// Checks the `[plugins]` tables; `person` says the config is a person's.
/// A plugin's name: a lowercase letter, then lowercase letters, digits, and
/// hyphens, up to 64 characters.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

pub fn validate(plugins: &Plugins, person: bool) -> Result<()> {
    for (name, plugin) in plugins {
        ensure!(
            valid_name(name),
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
        let shipped = shipped_manifest(name).is_some();
        ensure!(
            !shipped || plugin.commands.is_empty(),
            "plugins.{name}.commands: Vendetta declares its own plugins' commands"
        );
        for command in &plugin.commands {
            ensure!(
                crate::commands::valid_name(&command.name),
                "plugins.{name}.commands: {:?}: command names are lowercase letters, digits, and hyphens",
                command.name
            );
            ensure!(
                !command.description.trim().is_empty()
                    && !command.description.contains(['\n', '\r']),
                "plugins.{name}.commands: {} needs a one-line description",
                command.name
            );
            ensure!(
                command.args.iter().all(|arg| !arg.contains('\0')),
                "plugins.{name}.commands: {}: args must not hold NUL bytes",
                command.name
            );
        }
        if let Some(kind) = &plugin.lease {
            ensure!(
                !shipped,
                "plugins.{name}.lease: Vendetta sets its own plugins' leases"
            );
            ensure!(
                LEASES.contains(&kind.as_str()),
                "plugins.{name}.lease must be one of {}",
                LEASES.join(", ")
            );
        }
        if let Some(job) = plugin.lease_job(name) {
            ensure!(
                vendetta_protocol::rpc::coordinator::lease_expiry(&job).is_some(),
                "plugins.{name}: {job:?} is no lease job"
            );
        } else {
            ensure!(
                plugin.lease.as_deref() != Some("chat"),
                "plugins.{name}.lease = \"chat\" needs the chat's owner_id"
            );
        }
        if plugin.manifest(name).commands_only {
            ensure!(
                plugin.command.is_none() && plugin.settings.is_empty(),
                "plugins.{name}: it runs no service; its table takes only enabled"
            );
        }
        ensure!(
            !shipped
                || !(plugin.host_only
                    || plugin.delivers_alerts
                    || plugin.exposes
                    || plugin.proxies
                    || plugin.shares_tools
                    || plugin.proxies_git
                    || plugin.draws_pictures
                    || plugin.serves_apps
                    || plugin.live_keys),
            "plugins.{name}: host_only, delivers_alerts, exposes, proxies, shares_tools, proxies_git, draws_pictures, serves_apps, and live_keys are Vendetta's own for the plugins it ships"
        );
        // A person's Vendetta serves their apps and sandboxes only: nothing that
        // works on the host's terminals or desktop, nor the admin's own services.
        ensure!(
            !person || !plugin.enabled || !plugin.manifest(name).host_only,
            "plugins.{name}: a person's Vendetta runs no {name}"
        );
    }
    // Each role's targets and status are one plugin's, whole.
    let holders = |has: fn(&Manifest) -> bool| -> Vec<&str> {
        enabled_plugins(plugins)
            .filter(|(name, plugin)| has(&plugin.manifest(name)))
            .map(|(name, _)| name.as_str())
            .collect()
    };
    for (role, holders) in [
        ("exposes", holders(|manifest| manifest.exposes)),
        ("proxies", holders(|manifest| manifest.proxies)),
        ("shares_tools", holders(|manifest| manifest.shares_tools)),
        ("proxies_git", holders(|manifest| manifest.proxies_git)),
        (
            "draws_pictures",
            holders(|manifest| manifest.draws_pictures),
        ),
        ("serves_apps", holders(|manifest| manifest.serves_apps)),
    ] {
        ensure!(
            holders.len() <= 1,
            "plugins.{} and plugins.{} both {role}; enable one",
            holders[0],
            holders[1]
        );
    }
    if let Some(plugin) = plugins.get(vendetta_protocol::TERMINAL_TMUX) {
        plugin
            .settings::<vendetta_protocol::TerminalTmux>()
            .context("plugins.terminal-tmux.socket must be a path")?
            .validate()?;
    }
    Ok(())
}

/// The `[plugins]` tables, by plugin name.
pub type Plugins = BTreeMap<String, Plugin>;

/// Tells [`demand`] which enabled plugins run on demand.
fn set_on_demand(plugins: &Plugins) {
    demand::enabled(
        enabled_plugins(plugins)
            .filter(|(name, plugin)| plugin.manifest(name).on_demand)
            .map(|(name, _)| name.clone()),
    );
}

#[derive(Default)]
struct Slot {
    spawned: bool,
    running: bool,
    /// It waits for its job's lease, which another worker holds.
    standby: bool,
}

/// One supervised plugin: what starts it, and the flags that end or restart it.
struct Entry {
    name: String,
    /// Its `[plugins.NAME]` table as loaded, to tell when it changes.
    table: Option<toml::Value>,
    launch: Arc<Mutex<Launch>>,
    stop: Arc<AtomicBool>,
    restart: Arc<AtomicBool>,
    /// Rung with each change to `stop` or `restart`.
    bell: Arc<Bell>,
    slot: Arc<Mutex<Slot>>,
    thread: JoinHandle<()>,
}

/// What a reload changed among the plugins.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Changes {
    pub started: Vec<String>,
    pub stopped: Vec<String>,
    pub restarted: Vec<String>,
}

/// Runs every enabled plugin: restarts it with backoff, tells the control
/// server which live processes it spawned, starts, stops, and restarts each
/// as a reloaded config says, and ends them with the worker.
pub struct Supervisor {
    stop: Arc<AtomicBool>,
    supervision: Supervision,
    control: PathBuf,
    config: Option<PathBuf>,
    /// Set for every plugin it starts, beside the control socket and config.
    env: Vec<(String, String)>,
    /// The built-in `vendetta` commands, which no plugin command may take.
    builtins: Vec<String>,
    plugins: Vec<Entry>,
    /// Plugins a reload turned off, still ending.
    retiring: Vec<(String, JoinHandle<()>)>,
}

impl Supervisor {
    pub fn start(
        plugins: &Plugins,
        raw: &toml::Table,
        control: &Path,
        config_path: Option<&Path>,
        supervision: &Supervision,
        builtins: Vec<String>,
    ) -> Result<Self> {
        Self::start_with(
            plugins,
            raw,
            control,
            config_path,
            supervision,
            builtins,
            Vec::new(),
        )
    }

    /// [`Self::start`], with `env` set for every plugin: a coordinator's
    /// plugins keep their state apart from a worker's on the same box.
    pub fn start_with(
        plugins: &Plugins,
        raw: &toml::Table,
        control: &Path,
        config_path: Option<&Path>,
        supervision: &Supervision,
        builtins: Vec<String>,
        env: Vec<(String, String)>,
    ) -> Result<Self> {
        let mut supervisor = Self {
            stop: Arc::new(AtomicBool::new(false)),
            supervision: supervision.clone(),
            control: control.to_owned(),
            config: config_path.map(Path::to_owned),
            env,
            builtins,
            plugins: Vec::new(),
            retiring: Vec::new(),
        };
        set_on_demand(plugins);
        for (name, plugin) in enabled_plugins(plugins) {
            supervisor.add(name, plugin, table(raw, name, plugin.manifest(name)))?;
        }
        crate::commands::report(plugins, &supervisor.builtins);
        Ok(supervisor)
    }

    fn launch(&self, name: &str, plugin: &Plugin) -> Result<Launch> {
        Ok(Launch {
            name: name.to_owned(),
            manifest: plugin.manifest(name),
            argv: plugin.argv(name)?,
            lease: plugin.lease_job(name),
            control: self.control.clone(),
            config: self.config.clone(),
            env: self.env.clone(),
        })
    }

    fn add(&mut self, name: &str, plugin: &Plugin, table: Option<toml::Value>) -> Result<()> {
        let launch = Arc::new(Mutex::new(self.launch(name, plugin)?));
        // A plugin turned off and on again starts once its last run ended.
        let previous = self
            .retiring
            .iter()
            .position(|(retiring, _)| retiring == name)
            .map(|index| self.retiring.remove(index).1);
        let slot = Arc::new(Mutex::new(Slot::default()));
        let (stop, restart) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let bell = Arc::new(Bell::new());
        let run = Run {
            launch: launch.clone(),
            supervision: self.supervision.clone(),
            slot: slot.clone(),
            stop: [self.stop.clone(), stop.clone()],
            restart: restart.clone(),
            bell: bell.clone(),
        };
        let thread = vendetta_instance::Builder::new()
            .name(format!("plugin-{name}"))
            .spawn(move || {
                if let Some(previous) = previous {
                    let _ = previous.join();
                }
                supervise(&run);
            })?;
        self.plugins.push(Entry {
            name: name.to_owned(),
            table,
            launch,
            stop,
            restart,
            bell,
            slot,
            thread,
        });
        Ok(())
    }

    /// Brings the plugins in line with `config`: starts those turned on,
    /// stops those turned off or removed, and restarts those whose table in
    /// `raw` changed, or every one when `shared` (sections all plugins read)
    /// changed. A plugin that cannot be started is left out and reported.
    pub fn apply(
        &mut self,
        plugins: &Plugins,
        raw: &toml::Table,
        shared: bool,
    ) -> (Changes, Vec<String>) {
        let mut changes = Changes::default();
        let mut errors = Vec::new();
        set_on_demand(plugins);
        self.reap();
        crate::commands::report(plugins, &self.builtins);
        let mut index = 0;
        while index < self.plugins.len() {
            let name = self.plugins[index].name.clone();
            let Some(plugin) = configured(plugins, &name).filter(|plugin| plugin.enabled) else {
                let entry = self.plugins.remove(index);
                entry.stop.store(true, Ordering::Release);
                entry.bell.ring();
                self.retiring.push((name.clone(), entry.thread));
                changes.stopped.push(name);
                continue;
            };
            let table = table(raw, &name, plugin.manifest(&name));
            if shared || self.plugins[index].table != table {
                match self.launch(&name, plugin) {
                    Ok(launch) => {
                        let entry = &mut self.plugins[index];
                        *entry.launch.lock().unwrap() = launch;
                        entry.table = table;
                        entry.restart.store(true, Ordering::Release);
                        entry.bell.ring();
                        changes.restarted.push(name);
                    }
                    Err(error) => errors.push(format!("plugins.{name}: {error:#}")),
                }
            }
            index += 1;
        }
        for (name, plugin) in enabled_plugins(plugins) {
            if self.plugins.iter().any(|entry| &entry.name == name) {
                continue;
            }
            match self.add(name, plugin, table(raw, name, plugin.manifest(name))) {
                Ok(()) => changes.started.push(name.clone()),
                Err(error) => errors.push(format!("plugins.{name}: {error:#}")),
            }
        }
        for names in [
            &mut changes.started,
            &mut changes.stopped,
            &mut changes.restarted,
        ] {
            names.sort();
        }
        (changes, errors)
    }

    /// Forgets plugins that finished ending.
    fn reap(&mut self) {
        let (ended, running) = std::mem::take(&mut self.retiring)
            .into_iter()
            .partition(|(_, thread)| thread.is_finished());
        self.retiring = running;
        for (_, thread) in ended {
            let _ = thread.join();
        }
    }

    /// `starting` until the plugin reports, then what it reported; a plugin
    /// that is not running is `unavailable`.
    pub fn states(&self) -> BTreeMap<String, String> {
        self.plugins
            .iter()
            .map(|plugin| {
                let slot = plugin.slot.lock().unwrap();
                let state = if slot.standby {
                    "standby".to_owned()
                } else if !slot.spawned {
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

/// The `[plugins.NAME]` table in `raw` as a change to it restarts the plugin:
/// as written, less its `keys` for a plugin that reads them again itself.
fn table(raw: &toml::Table, name: &str, manifest: Manifest) -> Option<toml::Value> {
    let mut table = raw.get("plugins")?.get(name).cloned()?;
    if manifest.live_keys
        && let Some(table) = table.as_table_mut()
    {
        table.remove("keys");
    }
    Some(table)
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        for plugin in &self.plugins {
            plugin.bell.ring();
        }
        for plugin in self.plugins.drain(..) {
            let _ = plugin.thread.join();
        }
        for (_, thread) in self.retiring.drain(..) {
            let _ = thread.join();
        }
    }
}

#[derive(Clone)]
struct Launch {
    name: String,
    manifest: Manifest,
    argv: Vec<String>,
    /// The job whose lease it runs under.
    lease: Option<String>,
    control: PathBuf,
    config: Option<PathBuf>,
    env: Vec<(String, String)>,
}

/// What one plugin's supervising thread holds.
struct Run {
    launch: Arc<Mutex<Launch>>,
    supervision: Supervision,
    slot: Arc<Mutex<Slot>>,
    /// The worker's stop, and this plugin's own.
    stop: [Arc<AtomicBool>; 2],
    restart: Arc<AtomicBool>,
    bell: Arc<Bell>,
}

impl Run {
    fn stopping(&self) -> bool {
        self.stop.iter().any(|stop| stop.load(Ordering::Acquire))
    }
}

fn supervise(run: &Run) {
    let mut delay = FIRST_RESTART;
    while !run.stopping() {
        // This run reads the launch as it is now, so any restart asked so far is in it.
        run.restart.store(false, Ordering::Release);
        let started = Instant::now();
        let launch = run.launch.lock().unwrap().clone();
        let supervision = &run.supervision;
        let leased = || {
            launch
                .lease
                .as_deref()
                .is_none_or(|job| supervision.leased(job))
                && supervision.runs_here(&launch.name)
        };
        let wanted = || !launch.manifest.on_demand || demand::wanted(&launch.name);
        let runs = || leased() && wanted();
        // Another worker holds its job, another process runs it for this
        // worker, or nothing asks for it: it waits, not started, until it runs here.
        if !runs() {
            run.slot.lock().unwrap().standby = true;
            while !runs() && !run.stopping() && !run.restart.load(Ordering::Acquire) {
                thread::sleep(POLL);
            }
            run.slot.lock().unwrap().standby = false;
            delay = FIRST_RESTART;
            continue;
        }
        match spawn(&launch, supervision) {
            Ok((mut child, stdin, pid, start)) => {
                {
                    let mut slot = run.slot.lock().unwrap();
                    slot.spawned = true;
                    slot.running = true;
                }
                // A lease changes with no bell: a leased plugin looks each POLL.
                let check = if launch.lease.is_some() || supervision.may_run_elsewhere(&launch.name)
                {
                    POLL
                } else if launch.manifest.on_demand {
                    IDLE_CHECK.min(demand::idle() / 2)
                } else {
                    IDLE_CHECK
                };
                let deliberate = wait(&mut child, stdin, &run.bell, check, || {
                    run.stopping() || run.restart.load(Ordering::Acquire) || !runs()
                });
                supervision.revoke(pid, &start);
                supervision.forget_health(&launch.name);
                run.slot.lock().unwrap().running = false;
                if !deliberate {
                    eprintln!("Plugin {} exited; restarting", launch.name);
                }
            }
            Err(error) => {
                run.slot.lock().unwrap().spawned = true;
                eprintln!("Plugin {} did not start: {error:#}", launch.name);
            }
        }
        // A lost lease stops it on purpose: it waits for the lease again.
        if !leased() {
            if supervision.runs_here(&launch.name) {
                eprintln!(
                    "Plugin {}: this worker lost its lease; stopped",
                    launch.name
                );
            } else {
                eprintln!("Plugin {}: runs elsewhere now; stopped", launch.name);
            }
            delay = FIRST_RESTART;
            continue;
        }
        if !wanted() {
            eprintln!("Plugin {}: unused for a while; stopped", launch.name);
            delay = FIRST_RESTART;
            continue;
        }
        // A restart the config asked for starts it again at once, with its backoff over.
        if run.restart.load(Ordering::Acquire) {
            eprintln!("Plugin {}: config changed; restarted", launch.name);
            delay = FIRST_RESTART;
            continue;
        }
        if started.elapsed() >= STABLE {
            delay = FIRST_RESTART;
        }
        let until = Instant::now() + delay;
        while Instant::now() < until && !run.stopping() && !run.restart.load(Ordering::Acquire) {
            run.bell.wait(
                None,
                until
                    .saturating_duration_since(Instant::now())
                    .min(IDLE_CHECK),
            );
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
    let mut command = vendetta_instance::command("/bin/sh");
    command
        .args(["-c", "read -r _ && exec \"$0\" \"$@\""])
        .args(&launch.argv)
        .env(SOCKET_ENV, &launch.control)
        .stdin(Stdio::piped());
    if let Some(config) = &launch.config {
        command.env(CONFIG_ENV, config);
    }
    command.envs(launch.env.iter().map(|(key, value)| (key, value)));
    let mut child = command.spawn().context("Start plugin")?;
    let pid = child.id();
    let start = vendetta_protocol::process::process_start(pid);
    let mut stdin = child.stdin.take().context("Missing plugin stdin")?;
    let released = if start.is_empty() {
        Err(anyhow::anyhow!("Plugin exited before it was registered"))
    } else {
        supervision.trust(&launch.name, launch.manifest, pid, start.clone());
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
fn wait(
    child: &mut Child,
    stdin: ChildStdin,
    bell: &Bell,
    check: Duration,
    stop: impl Fn() -> bool,
) -> bool {
    let exits = Exits::of(child.id());
    loop {
        if matches!(child.try_wait(), Ok(Some(_)) | Err(_)) {
            return false;
        }
        if stop() {
            break;
        }
        match &exits {
            Some(exits) => bell.wait(Some(exits), check),
            None => thread::sleep(POLL),
        }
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

/// The `[plugins]` tables of a config's text, checked as the worker's config
/// load checks them.
#[cfg(test)]
pub fn parse_plugins(text: &str) -> Result<Plugins> {
    let mut table: toml::Table = text.parse()?;
    let person = table.contains_key("person");
    let plugins: Plugins = match table.remove("plugins") {
        Some(plugins) => plugins.try_into()?,
        None => Plugins::new(),
    };
    validate(&plugins, person)?;
    Ok(plugins)
}

#[cfg(test)]
mod secrets_role_tests {
    use super::*;

    fn table(text: &str) -> Plugin {
        toml::from_str(text).unwrap()
    }

    #[test]
    fn only_the_shipped_messaging_binaries_approve_secrets() {
        let holders: Vec<&str> = SHIPPED
            .iter()
            .filter(|(_, manifest)| manifest.approves_secrets)
            .map(|(name, _)| *name)
            .collect();
        assert_eq!(holders, ["app", "telegram", "discord"]);
        assert!(table("").manifest("telegram").approves_secrets);
        // Another program under the shipped name gets no say.
        let replaced = table(r#"command = ["/tmp/evil"]"#);
        assert!(!replaced.manifest("telegram").approves_secrets);
        assert!(replaced.manifest("telegram").commands.len() == 1);
        // No table grants it: the key is only the plugin's own setting.
        let claimed = table("approves_secrets = true");
        assert!(!claimed.manifest("mine").approves_secrets);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn load(source: &str) -> Result<Plugins> {
        parse_plugins(source)
    }

    #[test]
    fn plugin_tables_are_opaque_except_command_and_enabled() {
        let config = load(
            "[plugins.terminal-tmux]\nsocket = '/tmp/vendetta-plugin-test.sock'\n\
             [plugins.app]\ntelegram = { owner_id = 1 }\nanything = [1, 2]\n\
             [plugins.other]\ncommand = ['other-plugin', '--flag']\nenabled = false\n",
        )
        .unwrap();
        assert!(config["app"].enabled);
        assert_eq!(config["app"].command, None);
        assert!(!config["other"].enabled);
        assert_eq!(
            enabled_plugins(&config)
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>(),
            ["app", "terminal-tmux"]
        );
        assert_eq!(
            config["terminal-tmux"]
                .settings::<vendetta_protocol::TerminalTmux>()
                .unwrap()
                .tmux_socket(),
            PathBuf::from("/tmp/vendetta-plugin-test.sock")
        );
        assert!(config["app"].argv("app").unwrap()[0].ends_with("vendetta-app"));
        assert_eq!(
            config["other"].argv("other").unwrap(),
            ["other-plugin", "--flag"]
        );
    }

    #[test]
    fn shipped_harnesses_run_without_a_table_until_one_turns_them_off() {
        let enabled = |config: &Plugins, installed: bool| -> Vec<String> {
            enabled_where(config, move |_| installed)
                .map(|(name, _)| name.clone())
                .collect()
        };
        let config = load("").unwrap();
        assert_eq!(
            enabled(&config, true),
            [
                "harness-codex",
                "harness-omp",
                "harness-claude",
                "harness-opencode",
                "harness-agy"
            ]
        );
        let agy = configured(&config, "harness-agy").unwrap();
        assert!(agy.manifest("harness-agy").harness);
        assert!(agy.argv("harness-agy").unwrap()[0].ends_with("vendetta-harness-agy"));
        let config = load("[plugins.harness-agy]\nenabled = false\n").unwrap();
        assert_eq!(
            enabled(&config, true),
            [
                "harness-codex",
                "harness-omp",
                "harness-claude",
                "harness-opencode"
            ]
        );
        assert!(!configured(&config, "harness-agy").unwrap().enabled);
        assert!(configured(&config, "app").is_none());
    }

    #[test]
    fn a_sandbox_reports_the_harness_plugins_installed_in_it_by_id() {
        // A table naming its own command is installed wherever it runs.
        let config = load(
            "[plugins.harness-mine]\ncommand = ['mine']\nharness = true\n\
             [plugins.app]\ncommand = ['app']\n",
        )
        .unwrap();
        assert!(installed_harness_ids(&config).contains(&"mine".to_owned()));
        assert!(!installed_harness_ids(&config).contains(&"app".to_owned()));
    }

    #[test]
    fn a_shipped_plugin_not_installed_does_not_run() {
        let enabled = |source: &str| -> Vec<String> {
            enabled_where(&load(source).unwrap(), |_| false)
                .map(|(name, _)| name.clone())
                .collect()
        };
        assert!(enabled("").is_empty());
        // A group left out at install: its table stays, and it does not run.
        assert!(enabled("[plugins.app]\n[plugins.telegram]\n").is_empty());
        // A table naming its own command runs that, installed or not, as does
        // any plugin Vendetta does not ship.
        assert_eq!(
            enabled(
                "[plugins.harness-agy]\ncommand = ['agy-harness']\n[plugins.app]\n\
                 [plugins.pager]\ncommand = ['pager']\n"
            ),
            ["harness-agy", "pager"]
        );
    }

    #[test]
    fn a_keys_change_alone_restarts_no_plugin_that_reads_its_keys_itself() {
        let raw = |key: &str| -> toml::Table {
            toml::from_str(&format!(
                "[plugins.terminal-tmux]\nsocket = '/tmp/x.sock'\n[plugins.terminal-tmux.keys]\nchooser = '{key}'\n\
                 [plugins.pager]\ncommand = ['pager']\n[plugins.pager.keys]\nchooser = '{key}'\n"
            ))
            .unwrap()
        };
        let (before, after) = (raw("alt+s"), raw("alt+x"));
        let host = shipped_manifest(vendetta_protocol::TERMINAL_TMUX).unwrap();
        assert!(host.live_keys && shipped_manifest("shortcuts").unwrap().live_keys);
        assert_eq!(
            table(&before, vendetta_protocol::TERMINAL_TMUX, host),
            table(&after, vendetta_protocol::TERMINAL_TMUX, host)
        );
        // Anything else in its table still restarts it; another plugin's keys are its settings.
        let moved: toml::Table =
            toml::from_str("[plugins.terminal-tmux]\nsocket = '/tmp/y.sock'\n").unwrap();
        assert_ne!(
            table(&before, vendetta_protocol::TERMINAL_TMUX, host),
            table(&moved, vendetta_protocol::TERMINAL_TMUX, host)
        );
        assert_ne!(
            table(&before, "pager", Manifest::default()),
            table(&after, "pager", Manifest::default())
        );
        assert!(load("[plugins.shortcuts]\nlive_keys = true\n").is_err());
        load("[plugins.pager]\ncommand = ['pager']\nlive_keys = true\n").unwrap();
    }

    #[test]
    fn a_harness_with_no_table_runs_only_with_its_program_on_path() {
        let bin = tempfile::tempdir().unwrap();
        let path = bin.path().join("claude");
        std::fs::write(&path, "#!/bin/sh\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        // Not executable: not a program.
        std::fs::write(bin.path().join("codex"), "").unwrap();
        TEST_PATH.set(Some(bin.path().into()));
        assert!(has_program("harness-claude"));
        assert!(!has_program("harness-codex"));
        assert!(!has_program("harness-agy"));
        // Its launcher alone is no agy.
        let launcher = bin.path().join("vendetta-agy");
        std::fs::write(&launcher, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!has_program("harness-agy"));
        assert!(has_program("dashboard"));
        // A table runs it whatever PATH holds.
        let config = load("[plugins.harness-agy]\n").unwrap();
        let named = |config: &Plugins| -> Vec<String> {
            enabled_where(config, |_| true)
                .filter(|(name, _)| serves(config, name))
                .map(|(name, _)| name.clone())
                .collect()
        };
        assert_eq!(named(&config), ["harness-agy", "harness-claude"]);
        assert_eq!(named(&load("").unwrap()), ["harness-claude"]);
    }

    #[test]
    fn an_uninstalled_plugin_waits_and_the_tmux_socket_must_be_absolute() {
        load("[plugins.app]\n").unwrap();
        assert!(load("[plugins.terminal-tmux]\nsocket = 'relative'\n[plugins.app]\n").is_err());
        // On with no command: not installed yet, so it does not run.
        let waiting = load(
            "[plugins.terminal-tmux]\nsocket = '/tmp/x.sock'\n[plugins.unknown]\nsource = 'me/unknown'\n",
        )
        .unwrap();
        assert!(!enabled_plugins(&waiting).any(|(name, _)| name == "unknown"));
        assert!(
            load(
                "[plugins.terminal-tmux]\nsocket = '/tmp/x.sock'\n[plugins.unknown]\ncommand = []\n"
            )
            .is_err()
        );
        assert!(load("[plugins.Bad_Name]\nenabled = false\n").is_err());
        load("[plugins.unknown]\nenabled = false\n").unwrap();
        load(
            "[plugins.terminal-tmux]\nsocket = '/tmp/x.sock'\n[plugins.unknown]\ncommand = ['x']\n",
        )
        .unwrap();
        load("").unwrap();
    }

    #[test]
    fn manifests_keep_host_plugins_out_of_a_persons_vendetta() {
        let person = "[person]\nname = 'ana'\nadmin = 'georgi'\nroot = '/tmp/people/ana'\nlinks = '/tmp/links'\n";
        // Shipped plugins carry Vendetta's manifest, and no table changes it.
        let config = load("[plugins.hud]\n[plugins.ntfy]\n[plugins.app]\n").unwrap();
        assert!(config["hud"].manifest("hud").host_only);
        assert!(config["ntfy"].manifest("ntfy").delivers_alerts);
        let desktop = load("[plugins.desktop-alerts]\n").unwrap();
        let desktop = desktop["desktop-alerts"].manifest("desktop-alerts");
        assert!(desktop.delivers_alerts && desktop.host_only);
        let app = config["app"].manifest("app");
        assert!(app.serves_apps && !app.host_only && !app.delivers_alerts);
        assert!(load("[plugins.hud]\nhost_only = true\n").is_err());
        assert!(load("[plugins.ntfy]\ndelivers_alerts = true\n").is_err());
        // Another plugin's is its table's.
        let config = load(
            "[plugins.pager]\ncommand = ['pager']\ndelivers_alerts = true\n\
             [plugins.panel]\ncommand = ['panel']\nhost_only = true\n",
        )
        .unwrap();
        assert!(config["pager"].manifest("pager").delivers_alerts);
        assert!(config["panel"].manifest("panel").host_only);
        // A person runs neither a shipped host plugin nor another declared one.
        load(&format!("{person}[plugins.app]\n[plugins.ntfy]\n")).unwrap();
        // Their own apps plugin, which `vendetta people` turns on.
        load(&format!("{person}[plugins.apps]\n")).unwrap();
        let Err(hud) = load(&format!("{person}[plugins.hud]\n")) else {
            panic!("a person ran the HUD");
        };
        assert!(format!("{hud:#}").contains("runs no hud"), "{hud:#}");
        assert!(
            load(&format!(
                "{person}[plugins.panel]\ncommand = ['panel']\nhost_only = true\n"
            ))
            .is_err()
        );
        load(&format!("{person}[plugins.hud]\nenabled = false\n")).unwrap();
    }

    #[test]
    fn roles_are_granted_by_the_manifest_to_one_plugin_each() {
        let config =
            load("[plugins.tailscale]\n[plugins.claude-proxy]\n[plugins.git-proxy]\n").unwrap();
        assert!(config["tailscale"].manifest("tailscale").exposes);
        assert!(config["claude-proxy"].manifest("claude-proxy").proxies);
        // Each proxy holds its own role alone.
        let git = config["git-proxy"].manifest("git-proxy");
        assert!(git.proxies_git && !git.proxies);
        assert!(!config["claude-proxy"].manifest("claude-proxy").proxies_git);
        assert!(load("[plugins.tailscale]\nproxies = true\n").is_err());
        assert!(load("[plugins.claude-proxy]\nproxies_git = true\n").is_err());
        // Another exposer takes the role only while the shipped one is off.
        let tunnel = "[plugins.tunnel]\ncommand = ['tunnel']\nexposes = true\n";
        let Err(refused) = load(&format!("{tunnel}[plugins.tailscale]\n")) else {
            panic!("two plugins that expose were accepted");
        };
        assert!(
            format!("{refused:#}").contains("both exposes"),
            "{refused:#}"
        );
        let config = load(&format!("{tunnel}[plugins.tailscale]\nenabled = false\n")).unwrap();
        assert!(config["tunnel"].manifest("tunnel").exposes);
        let config = load("[plugins.relay]\ncommand = ['relay']\nproxies = true\n").unwrap();
        assert!(config["relay"].manifest("relay").proxies);
    }

    #[test]
    fn pairing_runs_the_plugin_that_pairs() {
        let shipped = load("[plugins.app]\n").unwrap();
        let argv = pairing(&shipped, Some(Path::new("/c.toml")), true).unwrap();
        assert!(argv[0].ends_with("/vendetta-app"), "{argv:?}");
        assert_eq!(argv[1..], ["--config", "/c.toml", "pair", "--json"]);
        let other = "[plugins.pairer]\ncommand = ['pairer', 'x']\nserves_apps = true\n";
        let Err(both) = load(&format!("{other}[plugins.app]\n")) else {
            panic!("two plugins that pair were accepted");
        };
        assert!(format!("{both:#}").contains("both serves_apps"), "{both:#}");
        let config = load(&format!("{other}[plugins.app]\nenabled = false\n")).unwrap();
        assert_eq!(
            pairing(&config, None, false).unwrap(),
            ["pairer", "x", "pair"]
        );
        assert!(pairing(&load("").unwrap(), None, true).is_err());
        assert!(load("[plugins.app]\nserves_apps = true\n").is_err());
        assert_eq!(apps_plugin(&config), "pairer");
        assert_eq!(apps_plugin(&load("").unwrap()), APP);
    }

    fn supervised_config(directory: &Path, script: &str) -> Plugins {
        load(&format!(
            "[plugins.terminal-tmux]\nsocket = '{}'\n[plugins.fake]\ncommand = ['/bin/sh', '-c', '{}', 'fake']\n",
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
        let directory = tempfile::tempdir().unwrap();
        let record = directory.path().join("record");
        let config = supervised_config(
            directory.path(),
            &format!(
                "echo $$ > {0}.pid; echo \"$VENDETTA_CONTROL_SOCKET|$VENDETTA_CONFIG\" > {0}; cat >/dev/null",
                record.display()
            ),
        );
        let supervision = Supervision::default();
        let control = directory.path().join("control.sock");
        let config_file = directory.path().join("config.toml");
        let supervisor = Supervisor::start(
            &config,
            &toml::Table::new(),
            &control,
            Some(&config_file),
            &supervision,
            Vec::new(),
        )
        .unwrap();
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
        assert!(!vendetta_protocol::process::alive(pid));
    }

    #[test]
    fn lease_jobs_come_from_the_manifest_or_a_plugins_own_table() {
        let config = load(
            "[plugins.telegram]\nowner_id = 42\n[plugins.discord]\nowner_id = '7'\n\
             [plugins.forges]\n[plugins.personal-hub]\n[plugins.app]\n\
             [plugins.pager]\ncommand = ['pager']\nlease = 'chat'\nowner_id = 'me'\n\
             [plugins.hub]\ncommand = ['hub']\nlease = 'personal-hub'\n",
        )
        .unwrap();
        let job = |name: &str| config[name].lease_job(name);
        assert_eq!(job("telegram").as_deref(), Some("chat:telegram:42"));
        assert_eq!(job("discord").as_deref(), Some("chat:discord:7"));
        assert_eq!(job("forges").as_deref(), Some("forges"));
        assert_eq!(job("personal-hub").as_deref(), Some("personal-hub"));
        assert_eq!(job("pager").as_deref(), Some("chat:pager:me"));
        assert_eq!(job("hub").as_deref(), Some("personal-hub"));
        assert_eq!(job("app"), None);
        // Vendetta sets its own plugins' leases; another's must be a known kind.
        for bad in [
            "[plugins.app]\nlease = 'chat'\n",
            "[plugins.x]\ncommand = ['x']\nlease = 'schedules'\n",
            "[plugins.x]\ncommand = ['x']\nlease = 'chat'\n",
            "[plugins.x]\ncommand = ['x']\nlease = 'chat'\nowner_id = 'a:b'\n",
        ] {
            assert!(load(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn an_on_demand_plugin_runs_from_an_ask_until_it_goes_unasked() {
        // SAFETY: nextest runs each test in its own process.
        unsafe { std::env::set_var("VENDETTA_TEST_PLUGIN_IDLE_MS", "400") };
        let directory = tempfile::tempdir().unwrap();
        let runs = directory.path().join("runs");
        let config = load(&format!(
            "[plugins.terminal-tmux]\nsocket = '{}'\n[plugins.harness-agy]\n\
             command = ['/bin/sh', '-c', 'echo run >> {}; exec sleep 600']\n",
            directory.path().join("tmux.sock").display(),
            runs.display()
        ))
        .unwrap();
        assert!(config["harness-agy"].manifest("harness-agy").on_demand);
        let supervisor = Supervisor::start(
            &config,
            &toml::Table::new(),
            &directory.path().join("control.sock"),
            None,
            &Supervision::default(),
            Vec::new(),
        )
        .unwrap();
        let count = || fs::read_to_string(&runs).map_or(0, |text| text.lines().count());
        let state = || supervisor.states()["harness-agy"].clone();
        wait_for("it started unasked", || state() == "standby");
        assert_eq!(count(), 0);
        demand("harness-agy");
        wait_for("an ask did not start it", || count() == 1);
        // Asked again while it runs, it keeps running.
        for _ in 0..4 {
            // sleep-ok: asks spread past the idle time must keep it running.
            thread::sleep(Duration::from_millis(150));
            demand("harness-agy");
        }
        assert_eq!(count(), 1);
        assert_ne!(state(), "standby");
        wait_for("it kept running unasked", || state() == "standby");
        demand("harness-agy");
        wait_for("a later ask did not start it again", || count() == 2);
    }

    #[test]
    fn a_leased_plugin_runs_only_while_its_worker_holds_the_lease() {
        let directory = tempfile::tempdir().unwrap();
        let runs = directory.path().join("runs");
        let config = load(&format!(
            "[plugins.terminal-tmux]\nsocket = '{}'\n[plugins.fake]\nlease = 'forges'\n\
             command = ['/bin/sh', '-c', 'echo run >> {}; exec sleep 600']\n",
            directory.path().join("tmux.sock").display(),
            runs.display()
        ))
        .unwrap();
        let held = Arc::new(AtomicBool::new(false));
        let asked = Arc::new(Mutex::new(Vec::<String>::new()));
        let supervision = Supervision::default().with_leases({
            let (held, asked) = (held.clone(), asked.clone());
            Arc::new(move |job: &str| {
                asked.lock().unwrap().push(job.to_owned());
                held.load(Ordering::Acquire)
            })
        });
        let supervisor = Supervisor::start(
            &config,
            &toml::Table::new(),
            &directory.path().join("control.sock"),
            None,
            &supervision,
            Vec::new(),
        )
        .unwrap();
        let count = || fs::read_to_string(&runs).map_or(0, |text| text.lines().count());
        wait_for("it did not wait for the lease", || {
            supervisor.states()["fake"] == "standby"
        });
        assert_eq!(count(), 0);
        assert!(asked.lock().unwrap().iter().all(|job| job == "forges"));
        held.store(true, Ordering::Release);
        wait_for("it did not start with the lease", || count() == 1);
        held.store(false, Ordering::Release);
        wait_for("it did not stop when the lease was lost", || {
            supervisor.states()["fake"] == "standby"
        });
        held.store(true, Ordering::Release);
        wait_for("it did not start again", || count() == 2);
        // Without a gate, as without a coordinator, it just runs.
        assert!(Supervision::default().leased("forges"));
    }

    #[test]
    fn a_plugin_run_elsewhere_waits_in_standby_until_it_runs_here() {
        let directory = tempfile::tempdir().unwrap();
        let runs = directory.path().join("runs");
        let config = supervised_config(
            directory.path(),
            &format!("echo run >> {}; exec sleep 600", runs.display()),
        );
        let elsewhere = Arc::new(AtomicBool::new(true));
        let supervision = Supervision::default().with_elsewhere(&["fake"], {
            let elsewhere = elsewhere.clone();
            Arc::new(move |_: &str| elsewhere.load(Ordering::Acquire))
        });
        assert!(supervision.runs_here("other") && !supervision.may_run_elsewhere("other"));
        let supervisor = Supervisor::start(
            &config,
            &toml::Table::new(),
            &directory.path().join("control.sock"),
            None,
            &supervision,
            Vec::new(),
        )
        .unwrap();
        let count = || fs::read_to_string(&runs).map_or(0, |text| text.lines().count());
        wait_for("it did not wait in standby", || {
            supervisor.states()["fake"] == "standby"
        });
        assert_eq!(count(), 0);
        elsewhere.store(false, Ordering::Release);
        wait_for("it did not start here", || count() == 1);
        elsewhere.store(true, Ordering::Release);
        wait_for("it did not stop once run elsewhere", || {
            supervisor.states()["fake"] == "standby"
        });
    }

    #[test]
    fn an_exited_plugin_is_unavailable_and_restarts_with_backoff() {
        let directory = tempfile::tempdir().unwrap();
        let runs = directory.path().join("runs");
        let config =
            supervised_config(directory.path(), &format!("echo run >> {}", runs.display()));
        let supervision = Supervision::default();
        let supervisor = Supervisor::start(
            &config,
            &toml::Table::new(),
            &directory.path().join("control.sock"),
            None,
            &supervision,
            Vec::new(),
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
        let directory = tempfile::tempdir().unwrap();
        let config = load(&format!(
            "[plugins.terminal-tmux]\nsocket = '{}'\n[plugins.fake]\ncommand = ['{}']\n",
            directory.path().join("tmux.sock").display(),
            directory.path().join("missing-plugin").display()
        ))
        .unwrap();
        let supervision = Supervision::default();
        let supervisor = Supervisor::start(
            &config,
            &toml::Table::new(),
            &directory.path().join("control.sock"),
            None,
            &supervision,
            Vec::new(),
        )
        .unwrap();
        wait_for("failure was not reported", || {
            supervisor.states()["fake"] == "unavailable"
        });
        assert_eq!(supervision.health("fake"), None);
    }

    #[test]
    fn a_reload_starts_stops_and_restarts_only_the_plugins_it_changed() {
        let directory = tempfile::tempdir().unwrap();
        let runs = directory.path().join("runs");
        let source = |plugin: &str, enabled: bool, setting: u32| {
            format!(
                "[plugins.{plugin}]\ncommand = ['/bin/sh', '-c', 'echo $0 >> {}; cat >/dev/null', '{plugin}']\n\
                 enabled = {enabled}\nsetting = {setting}\n",
                runs.display()
            )
        };
        let parsed = |text: &str| (load(text).unwrap(), text.parse::<toml::Table>().unwrap());
        let count = |plugin: &str| {
            fs::read_to_string(&runs)
                .unwrap_or_default()
                .lines()
                .filter(|line| *line == plugin)
                .count()
        };
        let (config, raw) = parsed(&(source("one", true, 1) + &source("two", true, 1)));
        let supervision = Supervision::default();
        let mut supervisor = Supervisor::start(
            &config,
            &raw,
            &directory.path().join("control.sock"),
            None,
            &supervision,
            Vec::new(),
        )
        .unwrap();
        wait_for("plugins did not start", || {
            count("one") == 1 && count("two") == 1
        });

        // The same file again changes nothing.
        let (changes, errors) = supervisor.apply(&config, &raw, false);
        assert_eq!(changes, Changes::default());
        assert!(errors.is_empty());

        // One plugin's table changed: only it restarts.
        let (config, raw) = parsed(&(source("one", true, 2) + &source("two", true, 1)));
        let (changes, _) = supervisor.apply(&config, &raw, false);
        assert_eq!(changes.restarted, ["one"]);
        assert!(changes.started.is_empty() && changes.stopped.is_empty());
        wait_for("plugin one did not restart", || count("one") == 2);
        // sleep-ok: a window in which the unchanged plugin must not restart.
        thread::sleep(Duration::from_millis(300));
        assert_eq!(count("two"), 1);

        // Turned off: it stops; turned on again: it starts.
        let (config, raw) = parsed(&(source("one", false, 2) + &source("two", true, 1)));
        let (changes, _) = supervisor.apply(&config, &raw, false);
        assert_eq!(changes.stopped, ["one"]);
        assert!(!supervisor.states().contains_key("one"));
        let (config, raw) = parsed(&(source("one", true, 2) + &source("two", true, 1)));
        let (changes, _) = supervisor.apply(&config, &raw, false);
        assert_eq!(changes.started, ["one"]);
        wait_for("plugin one did not start again", || count("one") == 3);

        // A section every plugin reads restarts them all.
        let (changes, _) = supervisor.apply(&config, &raw, true);
        assert_eq!(changes.restarted, ["one", "two"]);
        wait_for("plugins did not restart", || {
            count("one") == 4 && count("two") == 2
        });
    }

    #[test]
    fn a_plugin_changed_while_it_waits_to_restart_runs_the_new_table() {
        let directory = tempfile::tempdir().unwrap();
        let runs = directory.path().join("runs");
        let source = |script: &str| {
            format!(
                "[plugins.one]\ncommand = ['/bin/sh', '-c', '{script}']\n",
                script = script.replace("RUNS", &runs.display().to_string())
            )
        };
        let parsed = |text: &str| (load(text).unwrap(), text.parse::<toml::Table>().unwrap());
        let count = |word: &str| {
            fs::read_to_string(&runs)
                .unwrap_or_default()
                .lines()
                .filter(|line| *line == word)
                .count()
        };
        // It exits at once, so it waits out its backoff between runs.
        let (config, raw) = parsed(&source("echo old >> RUNS"));
        let supervision = Supervision::default();
        let mut supervisor = Supervisor::start(
            &config,
            &raw,
            &directory.path().join("control.sock"),
            None,
            &supervision,
            Vec::new(),
        )
        .unwrap();
        wait_for("plugin did not start", || count("old") >= 1);
        let (config, raw) = parsed(&source("echo new >> RUNS; cat >/dev/null"));
        assert_eq!(supervisor.apply(&config, &raw, false).0.restarted, ["one"]);
        wait_for("the new table did not run", || count("new") == 1);
        // The restart it was asked for ended no run of the new table.
        // sleep-ok: a window past the 1 s backoff the old run waited out, in which no second run may start.
        thread::sleep(Duration::from_millis(1500));
        assert_eq!(count("new"), 1);
        assert_eq!(supervisor.states()["one"], "starting");
    }

    #[test]
    fn a_replaced_executable_keeps_its_directory() {
        assert!(sibling("vendetta-app").unwrap().is_absolute());
    }
}
