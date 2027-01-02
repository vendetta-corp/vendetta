//! `[plugins.<name>]` table parsing, validation, discovery, and command/role resolution.

use crate::manifest::{
    Keeps, MAX_STATE_FILES, Manifest, Runs, SHIPPED, plain_name, shipped_manifest,
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Mutex,
};
use vendetta_protocol::rpc::coordinator::{PLACES, plugin_job, valid_job};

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
    /// Manifest, for a plugin Vendetta does not ship: where it runs in a fleet
    /// (`once`, on the one computer the coordinator granted it; `every`; or `local`).
    #[serde(default)]
    pub runs: Runs,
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
    /// Manifest: with `runs = "once"`, the files it keeps in `VENDETTA_PLUGIN_STATE`
    /// that go along when it moves to another computer.
    #[serde(default)]
    state: Vec<String>,
    /// Manifest: the `vendetta` commands it registers.
    #[serde(default)]
    commands: Vec<crate::commands::Declared>,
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
            runs: self.runs,
            label: None,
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
            default_on: false,
            library: false,
            joined_only: false,
            commands: &[],
            on_demand: false,
            drain_on_stop: false,
            state: Keeps::default(),
        })
    }

    /// The account its table names as `owner_id`.
    pub fn owner(&self) -> Option<String> {
        match self.settings.get("owner_id")? {
            toml::Value::String(id) => Some(id.clone()),
            toml::Value::Integer(id) => Some(id.to_string()),
            _ => None,
        }
    }

    /// The files its table says go along with its job.
    pub fn state(&self) -> &[String] {
        &self.state
    }

    /// The job plugin `name` runs under when it runs once for the whole fleet: its own, or its
    /// account's where its table names an `owner_id`. A worker with no coordinator ignores it.
    pub fn job(&self, name: &str) -> Option<String> {
        if self.manifest(name).runs != Runs::Once {
            return None;
        }
        let half = (name == crate::SPEECH)
            .then(|| self.speech_half())
            .flatten();
        Some(plugin_job(name, self.owner().as_deref().or(half)))
    }

    /// The half a speech table sets when it sets only one: one computer may transcribe while
    /// another reads aloud, so each half has a job of its own.
    fn speech_half(&self) -> Option<&'static str> {
        let sets = |half: &str| self.settings.contains_key(half);
        match (sets("transcription"), sets("narration")) {
            (true, false) => Some("transcription"),
            (false, true) => Some("narration"),
            _ => None,
        }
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

/// The harness plugins `config` turns on, installed or not.
pub fn harness_plugin_names(plugins: &Plugins) -> Vec<String> {
    enabled_where(plugins, |_| true)
        .filter(|(name, plugin)| plugin.manifest(name).harness)
        .map(|(name, _)| name.clone())
        .collect()
}

/// The harness plugins `config` turns off.
pub fn harness_plugins_off(plugins: &Plugins) -> Vec<String> {
    plugins
        .iter()
        .filter(|(name, plugin)| !plugin.enabled && plugin.manifest(name).harness)
        .map(|(name, _)| name.clone())
        .collect()
}

/// The enabled harness plugins, Vendetta's own first in `SHIPPED` order, then
/// by name: the order a conflict between kept declarations is settled in.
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
pub(crate) fn serves(plugins: &Plugins, name: &str) -> bool {
    plugins.contains_key(name) || has_program(name)
}

/// Whether a shipped harness without a table has its program to serve: the
/// harness's own executable (`claude` for `harness-claude`) on `PATH`. One
/// with none, such as Antigravity where it is not installed, does not run, so no
/// process waits with nothing to do; a table runs it whatever `PATH` holds.
/// The check is made as the plugins start and at each config reload, its
/// answer kept 10 s.
pub(crate) fn has_program(name: &str) -> bool {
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
    pub(crate) static TEST_PATH: std::cell::RefCell<Option<std::ffi::OsString>> =
        const { std::cell::RefCell::new(None) };
}

/// The enabled plugins, `exists` saying whether a binary is installed.
pub(crate) fn enabled_where(
    plugins: &Plugins,
    exists: impl Fn(&Path) -> bool + Copy,
) -> impl Iterator<Item = (&String, &Plugin)> {
    enabled_as(plugins, exists, joined())
}

/// [`enabled_where`] on a worker that `joined` a coordinator or not: the
/// plugins that run with no table are [`runs_untabled`]'s, here and in
/// [`configured`], one rule.
pub(crate) fn enabled_as(
    plugins: &Plugins,
    exists: impl Fn(&Path) -> bool + Copy,
    joined: bool,
) -> impl Iterator<Item = (&String, &Plugin)> {
    let unlisted = SHIPPED_HARNESSES
        .iter()
        .filter(move |(name, _)| !plugins.contains_key(name) && runs_untabled(name, joined))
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
    configured_as(plugins, name, joined())
}

pub(crate) fn configured_as<'a>(
    plugins: &'a Plugins,
    name: &str,
    joined: bool,
) -> Option<&'a Plugin> {
    plugins.get(name).or_else(|| {
        if !runs_untabled(name, joined) {
            return None;
        }
        SHIPPED_HARNESSES
            .iter()
            .find(|(shipped, _)| shipped == name)
            .map(|(_, plugin)| plugin)
    })
}

/// Whether a shipped plugin runs with no table: one for a worker that joined a
/// coordinator (`joined_only`) only there.
fn runs_untabled(name: &str, joined: bool) -> bool {
    joined || shipped_manifest(name).is_none_or(|manifest| !manifest.joined_only)
}

/// The plugins Vendetta ships that run without a table: the harnesses, `tools`,
/// `local-secrets` and, on a joined worker, `claude-proxy`.
static SHIPPED_HARNESSES: std::sync::LazyLock<Vec<(String, Plugin)>> =
    std::sync::LazyLock::new(|| {
        SHIPPED
            .iter()
            .filter(|(_, manifest)| manifest.harness || manifest.default_on)
            .map(|(name, _)| ((*name).to_owned(), implicit()))
            .collect()
    });

/// Whether this worker joined a coordinator (`coordinator/enrollment.json`).
fn joined() -> bool {
    vendetta_protocol_rt::state_directory()
        .join("coordinator/enrollment.json")
        .is_file()
}

/// A person's Vendetta runs no host plugin: each one that would run
/// without a table is turned off here.
pub fn without_host_plugins(plugins: &mut Plugins) {
    for (name, plugin) in SHIPPED_HARNESSES.iter() {
        if shipped_manifest(name).is_some_and(|manifest| manifest.host_only) {
            plugins.entry(name.clone()).or_insert_with(|| Plugin {
                enabled: false,
                ..plugin.clone()
            });
        }
    }
}

/// `plugins` with a table for each shipped harness of `ids` without one: those whose
/// program the config names, which run whatever `PATH` holds.
pub fn with_harnesses<'a>(plugins: &mut Plugins, ids: impl Iterator<Item = &'a str>) {
    for id in ids {
        let name = format!("harness-{id}");
        if shipped_manifest(&name).is_some_and(|manifest| manifest.harness) {
            plugins.entry(name).or_insert_with(implicit);
        }
    }
}

/// `plugins` with a table for each shipped plugin that runs without one, but a joined
/// worker's alone.
pub fn with_defaults(plugins: &mut Plugins) {
    for (name, plugin) in SHIPPED_HARNESSES.iter() {
        if shipped_manifest(name).is_some_and(|m| m.default_on && !m.joined_only) {
            plugins
                .entry(name.clone())
                .or_insert_with(|| plugin.clone());
        }
    }
}

/// Every plugin Vendetta ships that may run with no table.
pub fn untabled() -> impl Iterator<Item = &'static str> {
    SHIPPED_HARNESSES.iter().map(|(name, _)| name.as_str())
}

/// A plugin with no table.
pub(crate) fn implicit() -> Plugin {
    Plugin {
        command: None,
        enabled: true,
        source: None,
        commit: None,
        runs: Runs::default(),
        host_only: false,
        delivers_alerts: false,
        exposes: false,
        proxies: false,
        shares_tools: false,
        proxies_git: false,
        draws_pictures: false,
        serves_apps: false,
        live_keys: false,
        state: Vec::new(),
        harness: false,
        commands: Vec::new(),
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
/// hyphens, up to 64 characters; not `group`, a group chat's harness in the message log.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name != vendetta_protocol::rpc::group_chats::HARNESS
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
            "plugins.{name}: plugin names are lowercase letters, digits, and hyphens, and not \"group\""
        );
        // A worker names the coordinator's plugins relayed to it so: one of
        // its own by such a name would read what the owner confirmed for those.
        ensure!(
            !name.starts_with("coordinator-"),
            "plugins.{name}: names starting with coordinator- are the coordinator's plugins"
        );
        if let Some(command) = &plugin.command {
            ensure!(
                !command.is_empty()
                    && !command[0].is_empty()
                    && command.iter().all(|arg| !arg.contains('\0')),
                "plugins.{name}.command must be a nonempty argv without NUL bytes"
            );
        }
        // The owner's own program: Vendetta ships none, and one computer serves it.
        if name == PLACES && plugin.enabled {
            ensure!(
                plugin.command.is_some() && plugin.runs == Runs::Once,
                "plugins.{PLACES} needs command and runs = \"once\": a program of your own, which one computer serves"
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
        if let Some(job) = plugin.job(name) {
            ensure!(
                valid_job(&job),
                "plugins.{name}.owner_id: 1 to 128 characters, no colon"
            );
        }
        if !plugin.state.is_empty() {
            ensure!(
                !shipped,
                "plugins.{name}.state: Vendetta declares what its own plugins keep"
            );
            ensure!(
                plugin.runs == Runs::Once,
                "plugins.{name}.state: only a plugin with runs = \"once\" takes files along"
            );
            ensure!(
                plugin.state.len() <= MAX_STATE_FILES
                    && plugin.state.iter().all(|file| plain_name(file)),
                "plugins.{name}.state: at most {MAX_STATE_FILES} file names, without paths or a leading dot"
            );
            // It names the owner's own folder.
            ensure!(
                plugin
                    .owner()
                    .is_none_or(|owner| plain_name(&owner) && !plugin.state.contains(&owner)),
                "plugins.{name}.owner_id: with state, a folder's name that is none of its files"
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
    if let Some(plugin) = plugins.get(vendetta_protocol_rt::TERMINAL_TMUX) {
        plugin
            .settings::<vendetta_protocol_rt::TerminalTmux>()
            .context("plugins.terminal-tmux.socket must be a path")?
            .validate()?;
    }
    Ok(())
}

/// The `[plugins]` tables, by plugin name.
pub type Plugins = BTreeMap<String, Plugin>;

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
