//! Configuration: `config.toml`, its defaults, and validation (`config.example.toml` shows every key).

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{path::PathBuf, sync::RwLock};

/// Settings the worker swaps when its config is reloaded. A reader gets the
/// value current when it asked, for as long as it runs: each replaced value
/// stays allocated, which a reload's few hundred bytes allow.
pub struct Live<T: 'static>(RwLock<Option<&'static T>>);

impl<T> Default for Live<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Live<T> {
    pub const fn new() -> Self {
        Self(RwLock::new(None))
    }

    pub fn set(&self, value: T) {
        *self.0.write().unwrap() = Some(Box::leak(Box::new(value)));
    }

    pub fn get(&self) -> Option<&'static T> {
        *self.0.read().unwrap()
    }
}

#[derive(Clone, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct Config {
    /// Glyphs for the chooser and HUD: `auto` checks the installed fonts per
    /// glyph, `nerd` or `text` force one. Use `nerd` or `text` when the
    /// terminal runs on another host.
    pub icons: Icons,
    /// The chooser: start view, layout, preview, profiles, keys. `vendetta tui`
    /// reads it, the worker does not.
    ///
    /// Guide: [Chooser settings](chooser.md#settings)
    #[schemars(with = "serde_json::Map<String, serde_json::Value>")]
    pub tui: toml::Table,
    /// Deploy round settings: checkout, hosts, roles, probes, TestFlight, and
    /// people updates. `scripts/deploy/` reads it, the worker does not.
    ///
    /// Guide: [Deploy](deploy.md)
    #[schemars(with = "serde_json::Map<String, serde_json::Value>")]
    pub deploy: toml::Table,
    /// What desktop and ntfy alerts show.
    ///
    /// Guide: [Notifications](notifications.md)
    pub notifications: crate::settings::notifications::Settings,
    /// The Master: how it starts, and session profiles. No Master without `[master.start]`.
    ///
    /// Guide: [Master](master.md)
    pub master: vendetta_protocol::Master,
    /// Turn a plugin on and set it: `enabled`, `command`, and the plugin's own keys.
    ///
    /// Guide: [Plugins](plugins.md)
    pub plugins: std::collections::BTreeMap<String, vendetta_plugins::Plugin>,
    /// How many finished one-time schedules the scheduler keeps.
    ///
    /// Guide: [Schedules](scheduling.md)
    pub schedules: Schedules,
    /// Deleting stopped conversations from Vendetta after a while.
    ///
    /// Guide: [Auto-delete](agents.md#auto-delete)
    pub auto_delete: crate::settings::auto_delete::Settings,
    /// What a manager hears of its team: reminders, held turns, idle members.
    ///
    /// Guide: [Managers](master.md#managers)
    pub teams: crate::settings::teams::Settings,
    /// Parts that can be turned off.
    ///
    /// Guide: [Group chats](groups.md#turn-groups-off)
    pub features: crate::settings::features::Settings,
    /// How this host launches each harness (`[harnesses.NAME]`).
    ///
    /// Guide: [Harnesses](configuration.md#harnesses)
    #[schemars(with = "crate::settings::harnesses::Configuration")]
    pub harnesses: crate::settings::harnesses::Settings,
    /// Where launches go: the terminal, and the window for agents outside one.
    ///
    /// Guide: [Terminals](terminals.md)
    pub launch: crate::settings::launch::Settings,
    /// Sandbox projects' runtime, image, and limits.
    ///
    /// Guide: [Sandboxes](sandboxes.md#configuration)
    pub sandboxes: crate::settings::sandboxes::Settings,
    /// SSH hosts that run sandboxes.
    ///
    /// Guide: [Sandboxes](sandboxes.md#on-another-host)
    pub hosts: std::collections::BTreeMap<String, crate::settings::sandboxes::HostSettings>,
    /// The VM folder, its budget, and VMs' default sizes, for VM sandboxes and hosts.
    ///
    /// Guide: [Hosts](hosts.md#the-vm-folder)
    pub vms: vendetta_provision::vm_settings::VmSettings,
    /// What people you add see you called.
    ///
    /// Guide: [People](people.md)
    pub instances: Instances,
    /// Written by the admin into a person's config; do not edit.
    ///
    /// Guide: [People](people.md)
    pub person: Option<crate::settings::person::Settings>,
    /// Limits on each person's sandboxes, and whether they get a Master.
    ///
    /// Guide: [People](people.md#what-add-makes)
    pub people: crate::settings::person::Limits,
    /// What agents see of your password manager, and what they read without
    /// asking. It applies as far as you confirmed it (`vendetta secret confirm`).
    ///
    /// Guide: [Secrets](secrets.md#in-your-config)
    pub secrets: vendetta_protocol::secrets::Policy,
    /// This host as a place agents run: its tags.
    ///
    /// Guide: [Places](projects.md#places)
    pub worker: Worker,
    /// The coordinator this worker joined; `vendetta coordinator join` writes it.
    /// Without it, the worker works alone.
    ///
    /// Guide: [Coordinator](coordinator.md)
    pub coordinator: Option<crate::settings::coordinator::Settings>,
    /// Release keys this worker trusts besides its own.
    ///
    /// Guide: [Coordinator](coordinator.md#update-every-host)
    pub updates: Updates,
    /// Where targets' Claude login comes from by default.
    ///
    /// Guide: [Coordinator](coordinator.md#where-each-claude-login-comes-from)
    pub claude: crate::settings::claude::Settings,
    /// Installed workflows: where each comes from, where it applies, your text and team settings.
    ///
    /// Guide: [Workflows](workflows.md)
    pub workflows: std::collections::BTreeMap<String, crate::settings::workflows::Configured>,
    /// What agents may do in the owner's place (`[owner]`).
    pub owner: crate::settings::owner::Settings,
    /// Which harness, with which logins, may start on which place
    /// (`[[placement]]`); a joined worker takes its coordinator's instead.
    ///
    /// Guide: [Placement](configuration.md#placement)
    pub placement: Vec<crate::settings::placement::Rule>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Updates {
    /// The Ed25519 keys (base64) whose releases this worker installs, beside
    /// its own (`vendetta release key` on the host that publishes them).
    pub release_keys: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(default)]
pub struct Worker {
    /// What a project's agents select this worker by, beside its OS.
    pub tags: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(default)]
pub struct Instances {
    /// What other people see this person called; the login name when absent.
    pub display_name: Option<String>,
}

pub use vendetta_protocol::Icons;
pub use vendetta_protocol_rt::config::{table, unread};

#[derive(Clone, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct Schedules {
    /// Completed one-time schedules kept for browsing; older ones are removed.
    pub keep_finished: usize,
}

impl Default for Schedules {
    fn default() -> Self {
        Self { keep_finished: 20 }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            icons: Icons::Auto,
            tui: toml::Table::new(),
            deploy: toml::Table::new(),
            notifications: crate::settings::notifications::Settings::default(),
            master: vendetta_protocol::Master::default(),
            plugins: std::collections::BTreeMap::new(),
            schedules: Schedules::default(),
            auto_delete: crate::settings::auto_delete::Settings::default(),
            teams: crate::settings::teams::Settings::default(),
            features: crate::settings::features::Settings::default(),
            harnesses: crate::settings::harnesses::Settings::default(),
            launch: crate::settings::launch::Settings::default(),
            sandboxes: crate::settings::sandboxes::Settings::default(),
            hosts: std::collections::BTreeMap::new(),
            vms: vendetta_provision::vm_settings::VmSettings::default(),
            instances: Instances::default(),
            person: None,
            people: crate::settings::person::Limits::default(),
            secrets: vendetta_protocol::secrets::Policy::default(),
            coordinator: None,
            worker: Worker::default(),
            updates: Updates::default(),
            claude: crate::settings::claude::Settings::default(),
            workflows: std::collections::BTreeMap::new(),
            owner: crate::settings::owner::Settings::default(),
            placement: Vec::new(),
        }
    }
}

/// The coordinator's shared layer this worker applies (`shared.toml` beside
/// the config it runs with).
pub fn shared_path() -> PathBuf {
    vendetta_protocol::config::shared_path(running().unwrap_or(&default_path()))
}

pub fn default_path() -> PathBuf {
    vendetta_protocol_rt::dirs::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(vendetta_protocol_rt::dirs::var_os("HOME").unwrap_or_default())
                .join(".config")
        })
        .join("vendetta/config.toml")
}

/// The absolute config file a worker passes to its plugins: the explicit
/// path, else the default location when it exists, else none.
pub fn path(explicit: Option<PathBuf>) -> Result<Option<PathBuf>> {
    let Some(path) = explicit.or_else(|| Some(default_path()).filter(|path| path.exists())) else {
        return Ok(None);
    };
    Ok(Some(std::path::absolute(path)?))
}

/// `raw`, the config file at `path`, with the shared layer beside it, as
/// text ([`vendetta_protocol_rt::config::layered_text`]), and that text parsed.
/// The layer was checked against the config as it was when written: a shared
/// setting the config as it is now doesn't load with is left out and logged,
/// so a later edit of the config never stops it loading. A config that
/// doesn't load on its own is no measure of the layer: its own error is
/// returned, and no shared setting is blamed. The text is parsed once when
/// the layer fits.
pub fn layered(path: &std::path::Path, raw: &str) -> Result<(String, Config)> {
    let (text, config, _) = layered_with_unknown(path, raw)?;
    Ok((text, config))
}

/// [`layered`], with any unknown keys or tables that were ignored.
pub fn layered_with_unknown(
    path: &std::path::Path,
    raw: &str,
) -> Result<(String, Config, Vec<String>)> {
    let (text, mut coord_problem) =
        vendetta_protocol_rt::config::layered_text_with_problem(path, raw)?;
    let error = match Config::parse_with_unknown(&text, path) {
        Ok((config, unknown)) => {
            vendetta_protocol_rt::config::report_coordinator_problem(coord_problem);
            return Ok((text, config, unknown));
        }
        Err(error) => error,
    };
    if text == raw {
        return Err(error);
    }
    // The owner's file broken on its own: its error as that file reads, with
    // its own line numbers, not the merged text's.
    let own_error = || match Config::parse(raw, path) {
        Err(own) => own,
        Ok(_) => error,
    };
    let Ok(own) = toml::from_str::<toml::Table>(raw) else {
        return Err(own_error());
    };
    if loads(&own, &toml::Table::new()).is_err() {
        return Err(own_error());
    }
    let coord = match vendetta_protocol_rt::config::read_local_coordinator_plugins(path, &own) {
        Ok(Some(coord_table)) => {
            let coord_path = vendetta_protocol::config::coordinator_path(path);
            let mut kept = toml::Table::new();
            let mut bad = Vec::new();
            if let Some(plugins) = coord_table.get("plugins").and_then(toml::Value::as_table) {
                for (name, value) in plugins {
                    let mut candidate = kept.clone();
                    candidate.insert(name.clone(), value.clone());
                    let wrapped = toml::Table::from_iter([(
                        "plugins".to_owned(),
                        toml::Value::Table(candidate),
                    )]);
                    let merged = vendetta_protocol_rt::config::layered_with_coordinator(
                        own.clone(),
                        Some(wrapped),
                        None,
                    );
                    match toml::to_string(&merged)
                        .map_err(anyhow::Error::from)
                        .and_then(|text| Config::parse(&text, &coord_path))
                    {
                        Ok(_) => {
                            kept.insert(name.clone(), value.clone());
                        }
                        Err(err) => {
                            bad.push(format!("[plugins.{name}]: {err:#}"));
                        }
                    }
                }
            }
            if !bad.is_empty() {
                coord_problem = Some(format!(
                    "{} ignored: {}",
                    coord_path.display(),
                    bad.join("; ")
                ));
            }
            (!kept.is_empty())
                .then(|| toml::Table::from_iter([("plugins".to_owned(), toml::Value::Table(kept))]))
        }
        Ok(None) => None,
        Err(reason) => {
            coord_problem = Some(reason);
            None
        }
    };
    vendetta_protocol_rt::config::report_coordinator_problem(coord_problem);
    let shared_path = vendetta_protocol::config::shared_path(path);
    let shared = match std::fs::read_to_string(&shared_path) {
        Ok(shared) => shared
            .parse::<toml::Table>()
            .with_context(|| format!("Parse {}", shared_path.display()))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => toml::Table::new(),
        Err(error) => {
            return Err(error).with_context(|| format!("Read {}", shared_path.display()));
        }
    };
    let (kept, ignored) = fitting_with_coordinator(
        &own,
        coord.as_ref(),
        vendetta_protocol_rt::config::shareable(shared),
    );
    for reason in ignored {
        eprintln!(
            "{}: a shared setting ignored: {reason}",
            shared_path.display()
        );
    }
    let text = toml::to_string(&vendetta_protocol_rt::config::layered_with_coordinator(
        own,
        coord,
        Some(kept),
    ))?;
    let (config, unknown) = Config::parse_with_unknown(&text, path)?;
    Ok((text, config, unknown))
}

/// What of the shared `layer` the config `own`, which loads alone, loads under,
/// and why each other setting was left out ([`vendetta_protocol_rt::config::fitting`]).
pub fn fitting(own: &toml::Table, layer: toml::Table) -> (toml::Table, Vec<String>) {
    fitting_with_coordinator(own, None, layer)
}

fn fitting_with_coordinator(
    own: &toml::Table,
    coord: Option<&toml::Table>,
    layer: toml::Table,
) -> (toml::Table, Vec<String>) {
    if loads_with_coordinator(own, coord, &layer).is_ok() {
        return (layer, Vec::new());
    }
    let mut found = Vec::new();
    vendetta_protocol::shared_keys::leaves(&layer, &mut Vec::new(), &mut found);
    let found = found
        .into_iter()
        .map(|(path, value)| (path, value.clone()))
        .collect();
    vendetta_protocol_rt::config::fitting(toml::Table::new(), found, |layer| {
        loads_with_coordinator(own, coord, layer)
    })
    .unwrap_or_default()
}

/// Whether the config `own` loads under the shared `layer`.
pub fn loads(own: &toml::Table, layer: &toml::Table) -> Result<()> {
    loads_with_coordinator(own, None, layer)
}

fn loads_with_coordinator(
    own: &toml::Table,
    coord: Option<&toml::Table>,
    layer: &toml::Table,
) -> Result<()> {
    let merged = vendetta_protocol_rt::config::layered_with_coordinator(
        own.clone(),
        coord.cloned(),
        Some(layer.clone()),
    );
    Config::parse(
        &toml::to_string(&merged)?,
        std::path::Path::new(vendetta_protocol::config::SHARED_FILE),
    )
    .map(drop)
}

impl Config {
    /// What the core reads of `[plugins.terminal-tmux]`, which `load` validated.
    pub fn terminal_tmux(&self) -> vendetta_protocol_rt::TerminalTmux {
        self.plugins
            .get(vendetta_protocol_rt::TERMINAL_TMUX)
            .and_then(|plugin| plugin.settings().ok())
            .unwrap_or_default()
    }

    /// The tmux server Vendetta uses: `[plugins.terminal-tmux] socket`, else tmux's default.
    pub fn tmux_socket(&self) -> PathBuf {
        self.terminal_tmux().tmux_socket()
    }

    /// Whether this worker's owner has group chats: a person's are the host's, and a sandbox's agents
    /// are in those of its owner.
    pub fn has_groups(&self) -> bool {
        self.features.groups
            && self.person.is_none()
            && vendetta_instance::var_os(vendetta_protocol::SANDBOX_ENV).is_none()
    }

    pub fn load(path: Option<PathBuf>) -> Result<Self> {
        Ok(Self::load_with_unknown(path)?.0)
    }

    /// [`Config::load`], with any unknown keys or tables that were ignored.
    pub fn load_with_unknown(path: Option<PathBuf>) -> Result<(Self, Vec<String>)> {
        let explicit = path.is_some();
        let path = path.unwrap_or_else(default_path);
        if !explicit && !path.exists() {
            return Ok((Self::default(), Vec::new()));
        }
        let raw =
            std::fs::read_to_string(&path).with_context(|| format!("Read {}", path.display()))?;
        let (_, config, unknown) = layered_with_unknown(&path, &raw)?;
        Ok((config, unknown))
    }

    /// The configuration `raw`, read from `path`, parsed and validated whole.
    pub fn parse(raw: &str, path: &std::path::Path) -> Result<Self> {
        Ok(Self::parse_with_unknown(raw, path)?.0)
    }

    /// [`Config::parse`], returning the dotted paths of any unknown keys or
    /// tables that were ignored.
    pub fn parse_with_unknown(raw: &str, path: &std::path::Path) -> Result<(Self, Vec<String>)> {
        let mut unknown = Vec::new();
        let deserializer = toml::Deserializer::parse(raw)
            .map_err(|error| unread(&error, raw))
            .with_context(|| format!("Parse {}", path.display()))?;
        let mut config: Self = serde_ignored::deserialize(deserializer, |ignored| {
            let key = ignored.to_string();
            if !unknown.contains(&key) {
                unknown.push(key);
            }
        })
        .map_err(|error| unread(&error, raw))
        .with_context(|| format!("Parse {}", path.display()))?;
        config.sandboxes.hosts = config.hosts.clone();
        crate::settings::sandboxes::validate_vms(&config.vms)?;
        config.sandboxes.vms = config.vms.clone();
        ensure!(
            config.schedules.keep_finished <= 1000,
            "schedules.keep_finished must be 0..1000"
        );
        crate::settings::notifications::validate(&config.notifications)?;
        config.master.validate()?;
        if let Some(person) = &config.person {
            person.validate()?;
        }
        config.people.validate()?;
        vendetta_plugins::validate(&config.plugins, config.person.is_some())?;
        if config.person.is_some() {
            vendetta_plugins::without_host_plugins(&mut config.plugins);
        }
        vendetta_plugins::with_harnesses(
            &mut config.plugins,
            config.harnesses.commands().keys().map(String::as_str),
        );
        crate::settings::harnesses::validate(
            &config.harnesses,
            &vendetta_plugins::harness_plugin_names(&config.plugins),
            &vendetta_plugins::harness_plugins_off(&config.plugins),
        )?;
        crate::settings::launch::validate(&config.launch)?;
        crate::settings::auto_delete::validate(&config.auto_delete)?;
        crate::settings::teams::validate(&config.teams)?;
        crate::settings::sandboxes::validate(&config.sandboxes)?;
        crate::settings::sandboxes::validate_tags("worker.tags", &config.worker.tags)?;
        crate::settings::coordinator::validate(&config.coordinator)?;
        crate::settings::workflows::validate(&config.workflows)?;
        crate::settings::owner::validate(&config.owner)?;
        // A joined worker's rules are its coordinator's: a harness unknown
        // here never matches.
        if config.coordinator.is_some() {
            crate::settings::placement::shape(&config.placement)?;
        } else {
            let plugins = vendetta_plugins::harness_plugin_names(&config.plugins);
            crate::settings::placement::validate(&config.placement, &plugins)?;
        }
        Ok((config, unknown))
    }
}

vendetta_instance::instance_local! {
    /// The config file the worker runs with, as its command line chose it: set
    /// at start and on each reload; none for the default location.
    static RUNNING: Live<Option<PathBuf>> = Live::new();
}

pub fn set_running(path: Option<PathBuf>) {
    RUNNING.set(path);
}

/// The config file the worker runs with, when its command line chose one.
pub fn running() -> Option<&'static std::path::Path> {
    RUNNING.get().and_then(Option::as_deref)
}

type FileStamp = (u64, u64, i64, i64);

fn file_stamp(path: &std::path::Path) -> Option<FileStamp> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::metadata(path).ok()?;
        Some((meta.ino(), meta.len(), meta.mtime(), meta.mtime_nsec()))
    }
    #[cfg(not(unix))]
    {
        let meta = std::fs::metadata(path).ok()?;
        let mtime = meta
            .modified()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?;
        Some((
            0,
            meta.len(),
            mtime.as_secs() as i64,
            mtime.subsec_nanos() as i64,
        ))
    }
}

struct CachedConfig {
    path: PathBuf,
    own: Option<FileStamp>,
    shared: Option<FileStamp>,
    same_host: bool,
    coordinator: Option<FileStamp>,
    config: Config,
}

vendetta_instance::instance_local! {
    static CURRENT_CACHE: std::sync::Mutex<Option<CachedConfig>> = std::sync::Mutex::new(None);
}

/// The configuration the worker and its commands run with now, cached until
/// `config.toml`, `shared.toml`, or (on the coordinator's computer)
/// `coordinator.toml` changes.
pub fn load_current() -> Result<Config> {
    let explicit = running().map(ToOwned::to_owned);
    let path = explicit.clone().unwrap_or_else(default_path);
    let own = file_stamp(&path);
    let shared = file_stamp(&vendetta_protocol::config::shared_path(&path));
    let same_host = vendetta_protocol_rt::config::same_host_coordinator();
    let coordinator = same_host
        .then(|| file_stamp(&vendetta_protocol::config::coordinator_path(&path)))
        .flatten();
    if let Some(cached) = CURRENT_CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .as_ref()
        && cached.path == path
        && cached.own == own
        && cached.shared == shared
        && cached.same_host == same_host
        && cached.coordinator == coordinator
    {
        return Ok(cached.config.clone());
    }
    let config = Config::load(explicit)?;
    *CURRENT_CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(CachedConfig {
        path,
        own,
        shared,
        same_host,
        coordinator,
        config: config.clone(),
    });
    Ok(config)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(source: &str) -> Result<Config> {
        Config::parse(source, std::path::Path::new("config.toml"))
    }

    #[test]
    fn the_worker_is_tagged_as_a_place() {
        assert_eq!(
            parse("[worker]\ntags = [\"gpu\"]").unwrap().worker.tags,
            ["gpu"]
        );
        assert!(parse("[worker]\ntags = [\"GPU\"]").is_err());
        let (config, unknown) = Config::parse_with_unknown(
            "[worker]\nname = \"x\"\ntags = [\"gpu\"]",
            std::path::Path::new("config.toml"),
        )
        .unwrap();
        assert_eq!(config.worker.tags, ["gpu"]);
        assert_eq!(unknown, ["worker.name"]);
    }

    #[test]
    fn a_harness_keeps_its_table_while_its_plugin_is_off_but_is_no_default() {
        let off = "[plugins.harness-codex]\nenabled = false\n";
        let set = "[harnesses.codex]\ncommand = ['/opt/codex']\n";
        assert!(!parse(&format!("{set}{off}")).unwrap().plugins["harness-codex"].enabled);
        assert!(parse(set).unwrap().plugins["harness-codex"].enabled);
        // Its arguments alone name no program.
        let arguments = parse("[harnesses.codex]\nargs = ['-x']\n").unwrap();
        assert!(!arguments.plugins.contains_key("harness-codex"));
        let refused = |text: &str| format!("{:#}", parse(text).err().unwrap());
        let default = refused(&format!("[harnesses]\ndefault = 'codex'\n{off}"));
        assert!(default.contains("harness-codex is off"), "{default}");
        assert!(refused("[harnesses.nobody]\n").contains("unknown harness nobody"));
    }

    #[test]
    fn unknown_tables_and_keys_are_ignored_while_type_errors_fail() {
        let (config, unknown) = Config::parse_with_unknown(
            "[future_section]\nfoo = 1\nbar = 2\n\
             [schedules]\nkeep_finished = 42\nextra = true\n\
             [plugins.hud]\ncustom_key = 'hello'\n",
            std::path::Path::new("config.toml"),
        )
        .unwrap();
        assert_eq!(config.schedules.keep_finished, 42);
        assert!(config.plugins.contains_key("hud"));
        assert_eq!(unknown, ["future_section", "schedules.extra"]);

        // Strict sections, type errors, and bad syntax are still rejected.
        assert!(
            parse("[[secrets.allow]]\nitem = \"pass://Agents/x\"\naccess = [\"read\"]\n").is_err()
        );
        assert!(parse("icons = 123").is_err());
        assert!(parse("[schedules]\nkeep_finished = \"abc\"").is_err());
        assert!(parse("[broken\n").is_err());
    }

    #[test]
    fn example_config_is_valid_and_tui_settings_live_under_tui() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), include_str!("../../../config.example.toml")).unwrap();
        let config = Config::load(Some(file.path().into())).unwrap();
        assert!(config.tui.contains_key("layout"));
        for (source, expected_unknown) in [
            ("[preview]\nfps = 30", "preview"),
            ("refresh_ms = 1000", "refresh_ms"),
            ("[keys]\nup = ['k']", "keys"),
        ] {
            std::fs::write(file.path(), source).unwrap();
            let (config, unknown) = Config::load_with_unknown(Some(file.path().into())).unwrap();
            assert!(config.tui.is_empty());
            assert_eq!(unknown, [expected_unknown]);
        }
    }

    #[test]
    fn bad_coordinator_table_is_logged_once_and_stays_reported_until_fixed() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let cfg = dir.path().join("config");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(&cfg).unwrap();

        let instance = vendetta_instance::Instance::new("coord-problem-test");
        instance.set_var("XDG_STATE_HOME", &state);
        instance.set_var("XDG_CONFIG_HOME", &cfg);
        instance.run(|| {
            let token = "a";
            let digest = "ca978112ca1bbdcafac231b39a23dc4da786eff8147c4e72b9807785afee48bb";
            let worker_coord = state.join("vendetta").join("coordinator");
            let coord_state = state.join("vendetta-coordinator");
            std::fs::create_dir_all(&worker_coord).unwrap();
            std::fs::create_dir_all(&coord_state).unwrap();
            std::fs::write(
                worker_coord.join("enrollment.json"),
                format!(r#"{{"worker_id":"0011223344556677","token":"{token}"}}"#),
            )
            .unwrap();
            std::fs::write(
                coord_state.join("workers.json"),
                format!(
                    r#"{{"workers":[{{"id":"0011223344556677","name":"here","token_sha256":"{digest}"}}]}}"#
                ),
            )
            .unwrap();

            let config_path = cfg.join("config.toml");
            let coord_path = cfg.join("coordinator.toml");
            let own = "[coordinator]\nurl = 'http://127.0.0.1:8760'\n";
            std::fs::write(&config_path, own).unwrap();
            std::fs::write(
                &coord_path,
                "[plugins.speech]\nenabled = true\n[plugins.telegram]\nenabled = 'nope'\n",
            )
            .unwrap();

            let before = vendetta_protocol_rt::config::coordinator_problem_logs();
            for _ in 0..10 {
                let (_, config, _) = layered_with_unknown(&config_path, own).unwrap();
                assert!(config.plugins.get("speech").is_some_and(|p| p.enabled));
                assert!(!config.plugins.contains_key("telegram"));
                assert!(
                    vendetta_protocol_rt::config::coordinator_problem()
                        .as_deref()
                        .is_some_and(|msg| msg.contains("telegram")),
                    "problem must stay reported on every read"
                );
                // Reading a single good plugin must not clear the whole-read problem.
                let _: toml::Table = vendetta_protocol_rt::config::read_plugin(
                    &config_path,
                    own,
                    "speech",
                    |text| Ok(toml::from_str(text)?),
                )
                .unwrap();
                assert!(
                    vendetta_protocol_rt::config::coordinator_problem().is_some(),
                    "read_plugin for a good plugin must not clear coordinator_problem"
                );
            }
            assert_eq!(
                vendetta_protocol_rt::config::coordinator_problem_logs() - before,
                1,
                "bad coordinator.toml table must be logged once, not on every read"
            );

            // Once fixed, the next full read clears the problem.
            std::fs::write(
                &coord_path,
                "[plugins.speech]\nenabled = true\n[plugins.telegram]\nenabled = true\n",
            )
            .unwrap();
            let (_, config, _) = layered_with_unknown(&config_path, own).unwrap();
            assert!(config.plugins.get("telegram").is_some_and(|p| p.enabled));
            assert_eq!(vendetta_protocol_rt::config::coordinator_problem(), None);
        });
    }
}
