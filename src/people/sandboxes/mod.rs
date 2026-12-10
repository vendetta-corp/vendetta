//! Project sandboxes: one container per listed project, whose own worker runs
//! that project's agents on a private clone. The host worker links each running
//! sandbox (`link`), lists its agents beside the host's, and routes every call
//! about them there (`route`). `docs/sandboxes.md` is the guide; the protocol's
//! "Project sandboxes" section is the contract.

pub mod attach;
pub mod attached;
pub mod cli;
pub mod container;
pub(crate) mod engine;
pub mod host_calls;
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

use anyhow::{Context, Result, ensure};

pub(crate) use crate::base::settings::sandboxes::{
    HostSettings, INSIDE_ENV, NO_RUNTIME, Project, ProxyMode, RESERVED, Settings, VM_RUNTIMES,
    is_vm, validate, validate_size, validate_tags,
};
use std::path::{Path, PathBuf};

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

/// Whether `name` is a person's Chats sandbox, on a person's worker.
pub(crate) fn is_chats(name: &str) -> bool {
    name == CHATS_SANDBOX && crate::people::person::is_person()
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
pub(crate) struct Sandbox {
    pub(crate) name: String,
    pub(super) container: String,
    pub(super) claude_volume: String,
    pub(super) state_volume: String,
    /// `~/.local/share`: tools agents install for their own MCP servers,
    /// kept across `recreate` as their Claude config is.
    pub(super) tools_volume: String,
    /// A host's sandbox's clone: a volume there, at `clone`.
    pub(super) clone_volume: String,
    pub(crate) repo: PathBuf,
    pub(crate) clone: PathBuf,
    pub(super) inbox: PathBuf,
    pub(crate) directory: PathBuf,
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
    pub(crate) on_host: Option<(String, HostSettings)>,
    /// A sandbox of its host's own Vendetta: linked only, never made,
    /// changed, or removed here (`vendetta sandbox attach`).
    pub(crate) attached: bool,
    /// Its provisioner on this host: its project's, else `[sandboxes] runtime`.
    pub(crate) runtime: String,
    /// Its provisioner mounts nothing of this host's (`describe`'s
    /// `no_binds`, a VM's): what a local sandbox mounts is copied in, as on
    /// an SSH host, while its image stays this host's.
    pub(crate) no_binds: bool,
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
    pub(crate) fn remote(&self) -> bool {
        self.on_host.is_some()
    }

    /// Whether this host's folders are mounted in it: its clone, inbox, and
    /// proxy targets. Neither an SSH host's sandbox nor a VM's mounts any;
    /// their clone is a volume made inside and the rest is copied in or
    /// carried by the link.
    pub(crate) fn mounts(&self) -> bool {
        !self.remote() && !self.no_binds
    }

    pub(crate) fn new(settings: &Settings, name: &str, state: &Path) -> Result<Self> {
        let project = settings
            .projects
            .get(name)
            .with_context(|| format!("{name} is not a sandbox project"))?;
        let repo = expand_home(&project.repo);
        let directory = state.join("sandboxes").join(name);
        let runtime = if crate::people::person::is_person() {
            provisioner::PEOPLE.to_owned()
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
            disk: vm.then(|| {
                project
                    .disk
                    .clone()
                    .unwrap_or_else(|| settings.vms.disk.clone())
            }),
            runtime,
        })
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
pub(crate) fn box_names(settings: &Settings) -> Vec<String> {
    settings
        .hosts
        .iter()
        .filter(|(_, on)| !on.vendetta)
        .map(|(name, _)| name.clone())
        .collect()
}

pub(crate) fn checkouts_folder(settings: &Settings) -> PathBuf {
    expand_home(&settings.checkouts)
}

/// `~` is this person's home: a person's own folder under the admin's.
pub(super) fn expand_home(path: &Path) -> PathBuf {
    match path.strip_prefix("~") {
        Ok(rest) => match crate::people::person::current() {
            Some(person) => person.root.join("home").join(rest),
            None => PathBuf::from(vendetta_protocol::dirs::var_os("HOME").unwrap_or_default())
                .join(rest),
        },
        Err(_) => path.to_path_buf(),
    }
}

/// Every configured sandbox.
pub(crate) fn configured(settings: &Settings, state: &Path) -> Vec<Sandbox> {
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

/// Refuses a host launch or session in a sandbox's folder: a clone there is
/// the container's, and whatever runs in it on the host (an agent's hooks, a
/// shell prompt's git) runs what the container put there. Inside a sandbox,
/// its own clone alone (`VENDETTA_PROJECT_DIR`, set by its container's spec)
/// is let through: where the host's home is the image's (a host VM's
/// `/home/agent`), the clone is bound under the sandbox's own state folder.
pub(crate) fn refuse_clone(cwd: &str) -> Result<()> {
    let own = std::env::var_os(INSIDE_ENV)
        .and(std::env::var_os("VENDETTA_PROJECT_DIR"))
        .map(PathBuf::from);
    refuse_clone_on(cwd, &vendetta_protocol::state_directory(), own.as_deref())
}

/// [`refuse_clone`] with this worker's state folder and, inside a sandbox,
/// its own clone.
fn refuse_clone_on(cwd: &str, state: &Path, own_clone: Option<&Path>) -> Result<()> {
    let resolve = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let cwd = Path::new(cwd);
    if let Some(own) = own_clone.filter(|own| own.is_absolute())
        && resolve(cwd).starts_with(resolve(own))
        && !cwd
            .components()
            .any(|part| part == std::path::Component::ParentDir)
    {
        return Ok(());
    }
    let sandboxes = state.join("sandboxes");
    ensure!(
        !resolve(cwd).starts_with(resolve(&sandboxes)) && !cwd.starts_with(&sandboxes),
        "sandbox_unsupported: the host never runs anything in a sandbox's folder: {}",
        cwd.display()
    );
    Ok(())
}

/// The current settings, read afresh, so config and project changes apply
/// without a restart.
pub(crate) fn settings(config: Option<PathBuf>) -> Result<Settings> {
    let mut settings = crate::config::Config::load(config)?.sandboxes;
    let state = vendetta_protocol::state_directory();
    settings.projects = projects::as_settings(&projects::read(&state)?);
    Ok(settings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::base::settings::sandboxes::memory_bytes;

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
    fn nothing_on_the_host_runs_in_a_sandboxes_folder() {
        let state = vendetta_protocol::state_directory();
        let clone = state.join("sandboxes/g/g");
        assert!(refuse_clone(clone.to_str().unwrap()).is_err());
        assert!(refuse_clone(state.join("sandboxes/g/g/../g/src").to_str().unwrap()).is_err());
        assert!(refuse_clone(state.to_str().unwrap()).is_ok());
        assert!(refuse_clone("/tmp").is_ok());
        // A sandbox's own clone, under its own state folder on a host VM.
        let inside = Path::new("/home/agent/.local/state/vendetta");
        let own = "/home/agent/.local/state/vendetta/sandboxes/shop/shop";
        let clone = Path::new(own);
        assert!(refuse_clone_on(own, inside, Some(clone)).is_ok());
        assert!(refuse_clone_on(&format!("{own}/src"), inside, Some(clone)).is_ok());
        assert!(refuse_clone_on(own, inside, None).is_err());
        // Any other folder of its sandboxes' is still refused there.
        for other in [
            "/home/agent/.local/state/vendetta/sandboxes/shop",
            "/home/agent/.local/state/vendetta/sandboxes/shop/inbox",
            "/home/agent/.local/state/vendetta/sandboxes/other/other",
            "/home/agent/.local/state/vendetta/sandboxes/shop/shop-x",
            "/home/agent/.local/state/vendetta/sandboxes/shop/shop/../inbox",
        ] {
            assert!(
                refuse_clone_on(other, inside, Some(clone)).is_err(),
                "{other}"
            );
        }
        // A link in the clone to another sandbox's folder is refused by where it leads.
        let state = tempfile::tempdir().unwrap();
        let clone = state.path().join("sandboxes/shop/shop");
        std::fs::create_dir_all(&clone).unwrap();
        std::fs::create_dir_all(state.path().join("sandboxes/other/other")).unwrap();
        std::os::unix::fs::symlink(
            state.path().join("sandboxes/other/other"),
            clone.join("out"),
        )
        .unwrap();
        let out = clone.join("out");
        assert!(refuse_clone_on(out.to_str().unwrap(), state.path(), Some(&clone)).is_err());
        assert!(refuse_clone_on(clone.to_str().unwrap(), state.path(), Some(&clone)).is_ok());
        // A relative clone names nothing.
        assert!(refuse_clone_on(own, inside, Some(Path::new(""))).is_err());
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
}
