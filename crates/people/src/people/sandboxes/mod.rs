//! Project sandboxes: one container per listed project, whose own worker runs
//! that project's agents on a private clone. The host worker links each running
//! sandbox (`link`), lists its agents beside the host's, and routes every call
//! about them there (`route`). `docs/sandboxes.md` is the guide; the protocol's
//! "Project sandboxes" section is the contract.

pub mod attach;
pub mod attached;
pub mod cli;
pub mod clone;
pub mod container;
pub mod engine;
pub mod host_calls;
pub(crate) mod images;
pub mod inside;
pub mod layers;
pub mod link;
pub mod places;
pub mod project_file;
pub mod projects;
pub mod provisioner;
pub mod proxy_check;
pub mod remote;
pub mod report;
pub mod route;
pub mod runtimes;
pub mod secrets;
pub mod sockets;
pub mod ssh_hosts;
pub mod stats;
pub mod updates;

use anyhow::{Context, Result};

use std::path::{Path, PathBuf};
use vendetta_base::settings::sandboxes::{
    HostSettings, INSIDE_ENV, NO_RUNTIME, Project, ProxyMode, RESERVED, Settings, VM_RUNTIMES,
    is_vm, validate, validate_size, validate_tags,
};

/// What an attach pane's in-sandbox tmux client carries, so stale ones are reaped.
pub(super) const ATTACH_ENV: &str = "VENDETTA_ATTACH";
/// The in-sandbox tmux server.
pub(super) const TMUX_NAME: &str = "vendetta";
/// The image's user and its home, which the volumes mount under.
pub(super) const HOME: &str = "/home/agent";
/// Where Claude reads its managed `CLAUDE.md`: `[sandboxes] instructions`,
/// mounted read-only, so no agent changes it.
pub(super) const INSTRUCTIONS_MOUNT: &str = "/etc/claude-code";
pub(super) const LABEL_SANDBOX: &str = "dev.vendetta.machine";
pub(super) const LABEL_INSTANCE: &str = "dev.vendetta.instance";
/// A person's sandboxes also carry their name.
pub(super) const LABEL_PERSON: &str = "dev.vendetta.person";

/// A person's Chats: their sandbox project of this name, which every
/// listing shows as [`vendetta_protocol::CHATS`]. The admin's Chats is on the host.
pub(crate) const CHATS_SANDBOX: &str = "chats";

fn login_socket(provider: &str) -> Option<(&'static str, &'static str)> {
    match provider {
        "codex" => Some((vendetta_base::proxies::CODEX_SOCKET, "Codex")),
        "agy" => Some((vendetta_base::proxies::AGY_SOCKET, "Google")),
        _ => None,
    }
}

/// Why `provider` has no usable login in `sandbox`, for a start naming no
/// harness and the clients' pickers: Codex and agy take the admin's login only
/// while the sandbox is served its socket. A sign-in of their own there is
/// theirs to pick by name; it is never the default.
pub(crate) fn login_missing(sandbox: &Sandbox, provider: &str) -> Option<String> {
    let (socket, login) = login_socket(provider)?;
    let served = sandbox
        .claude_dir
        .as_ref()
        .is_some_and(|dir| vendetta_base::proxies::granted(&dir.join(socket)));
    (!served).then(|| {
        format!(
            "login_missing: no {login} login is shared to {}",
            sandbox.name
        )
    })
}

/// [`login_missing`] across `sandboxes` and `providers`, loading the sandbox
/// settings at most once and skipping the load unless Codex or agy is listed.
/// Returns `(sandbox, provider, reason)` triples.
pub fn logins_missing(sandboxes: &[String], providers: &[&str]) -> Vec<(String, String, String)> {
    logins_missing_with(sandboxes, providers, || {
        let context = cli::Sandboxes::load(None).ok()?;
        Some(
            sandboxes
                .iter()
                .filter(|name| context.settings.projects.contains_key(*name))
                .filter_map(|name| context.sandbox(name).ok())
                .collect(),
        )
    })
}

fn logins_missing_with(
    sandboxes: &[String],
    providers: &[&str],
    load: impl FnOnce() -> Option<Vec<Sandbox>>,
) -> Vec<(String, String, String)> {
    let checked: Vec<&str> = providers
        .iter()
        .copied()
        .filter(|provider| login_socket(provider).is_some())
        .collect();
    if sandboxes.is_empty() || checked.is_empty() {
        return Vec::new();
    }
    let Some(loaded) = load() else {
        return Vec::new();
    };
    let mut missing = Vec::new();
    for sandbox in loaded {
        for &provider in &checked {
            if let Some(reason) = login_missing(&sandbox, provider) {
                missing.push((sandbox.name.clone(), provider.to_owned(), reason));
            }
        }
    }
    missing
}

/// Whether `name` is a person's Chats sandbox, on a person's worker.
pub(crate) fn is_chats(name: &str) -> bool {
    name == CHATS_SANDBOX && vendetta_base::settings::person::is_person()
}

/// The Master's folder in a Chats sandbox: `master` in its clone, as the
/// host's is `master` in its data folder.
pub(crate) fn master_folder(clone: &Path) -> PathBuf {
    clone.join("master")
}

/// Where a Chats sandbox's chats are made: `chats/YYYY-MM-DD-ID` in its clone.
pub(crate) fn chats_folder(clone: &Path) -> PathBuf {
    clone.join("chats")
}

/// Whether `cwd` is one of a Chats sandbox's chat folders, or in one.
pub(crate) fn in_chat_folder(clone: &Path, cwd: &Path) -> bool {
    cwd.strip_prefix(chats_folder(clone))
        .is_ok_and(|rest| rest.components().next().is_some())
}

/// A sandbox's clone: named after it, so the project inside is named as on the host.
pub(crate) fn clone_of(state: &Path, name: &str) -> PathBuf {
    state.join("sandboxes").join(name).join(name)
}

/// One configured sandbox, with every name and path it uses.
#[derive(Clone, Debug, PartialEq)]
pub struct Sandbox {
    pub name: String,
    pub(super) container: String,
    pub(super) claude_volume: String,
    pub(super) state_volume: String,
    /// `~/.local/share`: tools agents install for their own MCP servers,
    /// kept across `recreate` as their Claude config is.
    pub(super) tools_volume: String,
    /// A host's sandbox's clone: a volume there, at `clone`.
    pub(super) clone_volume: String,
    pub repo: PathBuf,
    pub clone: PathBuf,
    pub(super) inbox: PathBuf,
    pub directory: PathBuf,
    pub(super) memory: String,
    /// The Claude proxy target's folder, mounted at /run/vendetta-claude:
    /// the socket while it gets the admin's Claude, and what the admin
    /// shares with it.
    pub(super) claude_dir: Option<PathBuf>,
    /// The git proxy target's folder, mounted at /run/vendetta-git: its
    /// socket while it gets the admin's git.
    pub(super) git_dir: Option<PathBuf>,
    /// Its own Claude login, inside the sandbox: a person's sandbox the
    /// admin's resolver gives no Claude.
    pub(super) own_claude: bool,
    /// Its CPUs and processes, when limited.
    pub(super) cpus: Option<f64>,
    pub(super) pids: Option<u32>,
    /// The host it runs on, by name, else this host: its clone is then a
    /// volume there, made inside, and nothing of this host's is mounted.
    pub on_host: Option<(String, HostSettings)>,
    /// A sandbox of its host's own Vendetta: linked only, never made,
    /// changed, or removed here (`vendetta sandbox attach`).
    pub attached: bool,
    /// Its provisioner on this host: its project's, else `[sandboxes] runtime`.
    pub runtime: String,
    /// Its provisioner mounts nothing of this host's (`describe`'s
    /// `no_binds`, a VM's): what a local sandbox mounts is copied in, as on
    /// an SSH host, while its image stays this host's.
    pub no_binds: bool,
    /// A VM sandbox's OS disk, else `[vms] disk`.
    pub(super) disk: Option<String>,
}

impl Sandbox {
    /// Its volumes: Claude's config, Vendetta's state, and installed tools.
    pub(super) fn volumes(&self) -> Vec<&String> {
        let mut volumes = vec![&self.claude_volume, &self.state_volume, &self.tools_volume];
        if !self.mounts() {
            volumes.push(&self.clone_volume);
        }
        volumes
    }

    /// Whether it runs on a host: its image is copied there, and its
    /// runtime is that host's.
    pub fn remote(&self) -> bool {
        self.on_host.is_some()
    }

    /// Whether this host's folders are mounted in it: its clone, inbox, and
    /// proxy targets. Neither an SSH host's sandbox nor a VM's mounts any;
    /// their clone is a volume made inside and the rest is copied in or
    /// carried by the link.
    pub fn mounts(&self) -> bool {
        !self.remote() && !self.no_binds
    }

    pub fn new(settings: &Settings, name: &str, state: &Path) -> Result<Self> {
        let project = settings
            .projects
            .get(name)
            .with_context(|| format!("{name} is not a sandbox project"))?;
        let repo = expand_home(&project.repo);
        let directory = state.join("sandboxes").join(name);
        let runtime = if vendetta_base::settings::person::is_person() {
            provisioner::people()
        } else {
            project
                .runtime
                .clone()
                .unwrap_or_else(|| settings.runtime.clone())
        };
        let vm = is_vm(&runtime) && project.on_host.is_none();
        // An attached sandbox is named to its host's Vendetta by its project.
        let container = if project.attached.is_some() {
            name.to_owned()
        } else {
            format!("{}{name}", settings.prefix)
        };
        Ok(Self {
            name: name.to_owned(),
            claude_volume: format!("{container}-claude"),
            state_volume: format!("{container}-state"),
            tools_volume: format!("{container}-tools"),
            clone_volume: format!("{container}-clone"),
            on_host: project
                .on_host
                .as_ref()
                // Its host's tags are no part of the sandbox: a change relinks nothing.
                .and_then(|on| {
                    let on_host = HostSettings {
                        tags: Vec::new(),
                        ..settings.hosts.get(on)?.clone()
                    };
                    Some((on.clone(), on_host))
                }),
            container,
            repo: repo.clone(),
            clone: project
                .attached
                .clone()
                .unwrap_or_else(|| clone_of(state, name)),
            attached: project.attached.is_some(),
            inbox: directory.join("inbox"),
            claude_dir: crate::proxies::Proxy::Claude.sandbox_target_dir(&directory, name),
            git_dir: crate::proxies::Proxy::Git.sandbox_target_dir(&directory, name),
            // Decided when its container is made (`cli::proxies_ready`).
            own_claude: false,
            cpus: match (vm, project.cpus) {
                (true, cpus) => Some(f64::from(cpus.unwrap_or(settings.vms.cpus))),
                (false, _) => settings.cpus,
            },
            pids: settings.pids,
            directory,
            memory: project.memory.clone().unwrap_or_else(|| {
                if vm {
                    settings.vms.memory.clone()
                } else {
                    settings.memory.clone()
                }
            }),
            no_binds: project.on_host.is_none() && provisioner::no_binds(settings, &runtime),
            disk: project
                .disk
                .clone()
                .or_else(|| vm.then(|| settings.vms.disk.clone())),
            runtime,
        })
    }

    /// How large a host is to make its volumes, in bytes, when its project
    /// says; a VM's `disk` is the OS's.
    pub(super) fn volume_size(&self) -> Result<Option<u64>> {
        self.disk
            .as_deref()
            .filter(|_| self.remote())
            .map(vendetta_provision::vm_settings::bytes)
            .transpose()
    }

    /// The folder mounted at `INSTRUCTIONS_MOUNT`.
    pub(super) fn instructions_dir(&self) -> PathBuf {
        self.directory.join("instructions")
    }

    /// Writes `[sandboxes] instructions` where the sandbox reads it, only when
    /// it changed; empty removes it. Claude reads it at each session's start.
    /// A person's Chats sandbox gets none: they are for project work.
    pub(super) fn write_instructions(&self, text: &str) -> Result<()> {
        let dir = self.instructions_dir();
        let file = dir.join("CLAUDE.md");
        let text = if is_chats(&self.name) {
            ""
        } else {
            text.trim()
        };
        if text.is_empty() {
            if file.exists() {
                std::fs::remove_file(&file)
                    .with_context(|| format!("Removing {}", file.display()))?;
            }
            std::fs::create_dir_all(&dir).with_context(|| format!("Making {}", dir.display()))?;
            return Ok(());
        }
        let text = format!("{text}\n");
        if std::fs::read_to_string(&file).is_ok_and(|current| current == text) {
            return Ok(());
        }
        std::fs::create_dir_all(&dir).with_context(|| format!("Making {}", dir.display()))?;
        let partial = dir.join(".CLAUDE.md.partial");
        std::fs::write(&partial, &text)
            .and_then(|()| std::fs::rename(&partial, &file))
            .with_context(|| format!("Writing {}", file.display()))
    }

    /// The host's last copy of the sandbox's history, for when it is stopped.
    pub(super) fn history_cache(&self) -> PathBuf {
        self.directory.join("history.json")
    }
}

/// Where new and cloned projects are made: `[sandboxes] checkouts`.
/// The hosts of `[hosts]` sandboxes are made on, by name: not those
/// running their own Vendetta, whose sandboxes are only attached to.
pub fn box_names(settings: &Settings) -> Vec<String> {
    settings
        .hosts
        .iter()
        .filter(|(_, on)| !on.vendetta)
        .map(|(name, _)| name.clone())
        .collect()
}

pub fn checkouts_folder(settings: &Settings) -> PathBuf {
    expand_home(&settings.checkouts)
}

/// `~` is this person's home: a person's own folder under the admin's.
pub(super) fn expand_home(path: &Path) -> PathBuf {
    match path.strip_prefix("~") {
        Ok(rest) => match vendetta_base::settings::person::current() {
            Some(person) => person.root.join("home").join(rest),
            None => PathBuf::from(vendetta_protocol_rt::dirs::var_os("HOME").unwrap_or_default())
                .join(rest),
        },
        Err(_) => path.to_path_buf(),
    }
}

/// Every configured sandbox.
pub fn configured(settings: &Settings, state: &Path) -> Vec<Sandbox> {
    settings
        .projects
        .keys()
        .filter_map(|name| Sandbox::new(settings, name, state).ok())
        .collect()
}

/// This instance's label value: its state directory, hashed, so two
/// instances on one runtime never act on each other's sandboxes.
pub(super) fn instance(state: &Path) -> String {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(state.as_os_str().as_encoded_bytes());
    digest[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The current settings, read afresh, so config and project changes apply
/// without a restart.
pub fn settings(config: Option<PathBuf>) -> Result<Settings> {
    let mut settings = vendetta_base::config::Config::load(config)?.sandboxes;
    let state = vendetta_protocol_rt::state_directory();
    settings.projects = projects::as_settings(&projects::read(&state)?);
    Ok(settings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_base::settings::sandboxes::memory_bytes;

    /// `[sandboxes]` from `toml_text`, with its `[hosts.NAME]` tables.
    fn settings(toml_text: &str) -> Settings {
        let mut table: toml::Table = toml::from_str(toml_text).unwrap();
        let hosts = table
            .remove("hosts")
            .unwrap_or_else(|| toml::Table::new().into());
        let mut settings: Settings = table.try_into().unwrap();
        settings.hosts = hosts.try_into().unwrap();
        settings
    }

    #[test]
    fn settings_default_and_validate() {
        let defaults = Settings::default();
        assert_eq!(settings(""), defaults);
        validate(&defaults).unwrap();
        let good = settings("runtime = \"podman\"\nmemory = \"1g\"\n");
        assert_eq!(good.runtime, "podman");
        validate(&good).unwrap();
        for registry in ["", "127.0.0.1:5055/vendetta-sandbox", "git.example.dev/o/m"] {
            validate(&settings(&format!("registry = \"{registry}\""))).unwrap();
        }
        for bad in [
            "prefix = \"Vendetta-\"",
            "image = \"vendetta-sandbox:1\"",
            "registry = \"git.example.dev/o/m:latest\"",
            "registry = \"vendetta-sandbox\"",
            "registry = \"host:/m\"",
            "memory = \"lots\"",
            "memory = \"64m\"",
        ] {
            assert!(validate(&settings(bad)).is_err(), "{bad}");
        }
        let with = |name: &str, repo: &str, memory: Option<&str>| {
            let mut settings = Settings::default();
            settings.projects.insert(
                name.into(),
                Project {
                    repo: repo.into(),
                    memory: memory.map(str::to_owned),
                    on_host: None,
                    tags: Vec::new(),
                    attached: None,
                    ..Default::default()
                },
            );
            settings
        };
        validate(&with("groceries", "/r", Some("512m"))).unwrap();
        for (name, repo, memory) in [
            ("Groceries", "/r", None),
            ("chats", "/r", None),
            ("inbox", "/r", None),
            ("history.json", "/r", None),
            ("image.json", "/r", None),
            ("projects.json", "/r", None),
            ("g", "", None),
            ("g", "/r", Some("1t")),
        ] {
            assert!(validate(&with(name, repo, memory)).is_err(), "{name}");
        }
        let runtime = Settings {
            runtime: "Docker!".into(),
            ..Settings::default()
        };
        assert!(validate(&runtime).is_err());
        // The list lives in the worker's state: the configuration has none.
        assert!(toml::from_str::<Settings>("[projects.g]\nrepo = \"/r\"").is_err());
    }

    #[test]
    fn a_box_running_vendetta_only_takes_attached_sandboxes() {
        let mut base = settings(
            "[hosts.lab]\nssh = \"me@lab\"\nvendetta = true\n\
             [hosts.bare]\nssh = \"me@bare\"\n",
        );
        let project = |on: &str, attached: Option<&str>| Project {
            repo: if attached.is_some() {
                PathBuf::new()
            } else {
                "/r".into()
            },
            memory: None,
            on_host: Some(on.into()),
            tags: Vec::new(),
            attached: attached.map(PathBuf::from),
            ..Default::default()
        };
        base.projects
            .insert("g".into(), project("lab", Some("/s/sandboxes/g/g")));
        validate(&base).unwrap();
        let sandbox = Sandbox::new(&base, "g", Path::new("/state")).unwrap();
        assert!(sandbox.attached && sandbox.remote());
        // Named to its host by its project, its clone as the host has it.
        assert_eq!(sandbox.container, "g");
        assert_eq!(sandbox.clone, Path::new("/s/sandboxes/g/g"));
        assert_eq!(box_names(&base), ["bare"]);
        for (on, attached) in [("lab", None), ("bare", Some("/s/g"))] {
            let mut bad = base.clone();
            bad.projects.insert("g".into(), project(on, attached));
            assert!(validate(&bad).is_err(), "{on}");
        }
    }

    #[test]
    fn instructions_are_written_only_when_changed_and_removed_when_empty() {
        let folder = tempfile::tempdir().unwrap();
        let mut settings = Settings::default();
        settings.projects.insert(
            "groceries".into(),
            Project {
                repo: "/home/me/projects/groceries".into(),
                memory: None,
                on_host: None,
                tags: Vec::new(),
                attached: None,
                ..Default::default()
            },
        );
        let sandbox = Sandbox::new(&settings, "groceries", folder.path()).unwrap();
        let file = sandbox.instructions_dir().join("CLAUDE.md");
        sandbox.write_instructions("  Pull first.\n").unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "Pull first.\n");
        let written = std::fs::metadata(&file).unwrap().modified().unwrap();
        sandbox.write_instructions("Pull first.").unwrap();
        assert_eq!(
            std::fs::metadata(&file).unwrap().modified().unwrap(),
            written
        );
        sandbox.write_instructions("").unwrap();
        assert!(!file.exists());
        assert!(
            sandbox.instructions_dir().is_dir(),
            "the mount's source stays"
        );
    }

    #[test]
    fn memory_limits_parse() {
        assert_eq!(memory_bytes("512m"), Some(512 << 20));
        assert_eq!(memory_bytes("2G"), Some(2 << 30));
        assert_eq!(memory_bytes("1024"), Some(1024));
        for bad in ["", "m", "1.5g", "-1g", "1gb", "1t"] {
            assert_eq!(memory_bytes(bad), None, "{bad}");
        }
    }

    #[test]
    fn tags_are_plain_distinct_and_few_and_a_hosts_are_the_cores() {
        assert!(validate_tags("t", &["gpu".into(), "eu-1".into(), "a.b_c".into()]).is_ok());
        for bad in [
            vec!["GPU".to_owned()],
            vec!["-x".into()],
            vec!["".into()],
            vec!["a b".into()],
            vec!["x".repeat(33)],
            vec!["gpu".into(), "gpu".into()],
        ] {
            assert!(validate_tags("t", &bad).is_err(), "{bad:?}");
        }
        assert!(validate_tags("t", &(0..17).map(|i| format!("t{i}")).collect::<Vec<_>>()).is_err());
        let mut settings = settings(
            "[hosts.lab]\nssh = \"me@lab\"\ntags = [\"gpu\"]\n[hosts.bad]\nssh = \"me@bad\"\n",
        );
        assert_eq!(settings.hosts["lab"].tags, ["gpu"]);
        // The provisioner is never given them.
        let sent = serde_json::to_value(&settings.hosts["lab"]).unwrap();
        assert!(sent.get("tags").is_none(), "{sent}");
        settings.projects.insert(
            "g".into(),
            Project {
                repo: "/r".into(),
                memory: None,
                on_host: Some("lab".into()),
                tags: vec!["fast".into()],
                attached: None,
                ..Default::default()
            },
        );
        assert!(validate(&settings).is_ok());
        // Nor is the sandbox: a tag changed relinks nothing.
        let sandbox = Sandbox::new(&settings, "g", Path::new("/s")).unwrap();
        assert!(sandbox.on_host.unwrap().1.tags.is_empty());
        settings.hosts.get_mut("bad").unwrap().tags = vec!["No".into()];
        assert!(validate(&settings).is_err());
    }

    #[test]
    fn a_sandbox_names_its_container_volumes_and_clone() {
        let mut settings = Settings::default();
        settings.projects.insert(
            "groceries".into(),
            Project {
                repo: "/home/me/projects/groceries".into(),
                memory: None,
                on_host: None,
                tags: Vec::new(),
                attached: None,
                ..Default::default()
            },
        );
        let sandbox = Sandbox::new(&settings, "groceries", Path::new("/state")).unwrap();
        assert_eq!(sandbox.container, "vendetta-groceries");
        assert_eq!(sandbox.claude_volume, "vendetta-groceries-claude");
        assert_eq!(sandbox.state_volume, "vendetta-groceries-state");
        assert_eq!(
            sandbox.clone,
            Path::new("/state/sandboxes/groceries/groceries")
        );
        assert_eq!(sandbox.inbox, Path::new("/state/sandboxes/groceries/inbox"));
        assert_eq!(sandbox.memory, "2g");
        assert!(Sandbox::new(&settings, "other", Path::new("/state")).is_err());
        assert_eq!(instance(Path::new("/a")).len(), 16);
        assert_ne!(instance(Path::new("/a")), instance(Path::new("/b")));
    }

    #[test]
    fn logins_missing_loads_once_and_skips_unrelated_providers() {
        let mut settings = Settings::default();
        for name in ["alpha", "beta"] {
            settings.projects.insert(
                name.into(),
                Project {
                    repo: format!("/r/{name}").into(),
                    memory: None,
                    on_host: None,
                    tags: Vec::new(),
                    attached: None,
                    ..Default::default()
                },
            );
        }
        let dir = tempfile::tempdir().unwrap();
        let make = |name: &str| {
            let mut s = Sandbox::new(&settings, name, dir.path()).unwrap();
            s.claude_dir = Some(dir.path().join(name));
            s
        };
        let sandboxes = vec!["alpha".to_owned(), "beta".to_owned()];

        // No sandboxes or no Codex/agy providers: loader never runs.
        assert!(logins_missing_with(&[], &["codex", "agy"], || panic!("loaded")).is_empty());
        assert!(
            logins_missing_with(&sandboxes, &["claude", "omp"], || panic!("loaded")).is_empty()
        );

        // Multiple sandboxes and providers: loader runs once.
        let mut loads = 0usize;
        let missing = logins_missing_with(&sandboxes, &["claude", "codex", "agy"], || {
            loads += 1;
            Some(vec![make("alpha"), make("beta")])
        });
        assert_eq!(loads, 1);
        assert_eq!(missing.len(), 4);
        assert!(missing.iter().all(|(place, provider, reason)| {
            (place == "alpha" || place == "beta")
                && (provider == "codex" || provider == "agy")
                && reason.starts_with("login_missing:")
        }));
    }
}
