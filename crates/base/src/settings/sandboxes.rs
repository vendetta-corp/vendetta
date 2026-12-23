//! `[sandboxes]`, `[hosts]` and `[vms]` as sandboxes read them, the projects' own settings,
//! and their checks.

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

/// Inside a sandbox, the worker's environment says so: only there does a
/// reporter exec'd from outside get the owner's rights.
pub const INSIDE_ENV: &str = vendetta_protocol::SANDBOX_ENV;

#[derive(Clone, Debug, Deserialize, PartialEq, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// The provisioner, `vendetta-provision-NAME`: `docker` or `podman`
    /// ship with Vendetta.
    pub runtime: String,
    /// The runtime's own program, passed to the provisioner.
    pub runtime_path: Option<PathBuf>,
    /// The sandbox image's name.
    pub image: String,
    /// Where CI publishes the images, each tagged with its sources' hash; empty to build locally.
    pub registry: String,
    /// Each sandbox's memory, as `podman run --memory` takes it.
    pub memory: String,
    /// Each sandbox's CPUs, when limited.
    pub cpus: Option<f64>,
    /// Each sandbox's processes, when limited.
    pub pids: Option<u32>,
    /// The most sandbox projects, when limited.
    pub max_projects: Option<usize>,
    /// What each sandbox container's name starts with.
    pub prefix: String,
    /// How sandboxes' Claude reaches the admin's Claude proxy.
    pub claude_proxy: ProxyMode,
    /// Where new and cloned sandbox projects are made.
    pub checkouts: PathBuf,
    /// What every agent in these sandboxes reads first, as Claude's managed
    /// `CLAUDE.md` (`/etc/claude-code`); empty for none.
    pub instructions: String,
    /// Other hosts sandboxes run on, reached over SSH: a project names
    /// one when it is added (`--host`). The configuration's top-level
    /// `[hosts]`, never a key of `[sandboxes]`.
    #[serde(skip)]
    pub hosts: BTreeMap<String, HostSettings>,
    /// `[vms]`, the configuration's top-level table: a VM runtime's
    /// settings on each of its calls, and its sandboxes' sizes by default.
    #[serde(skip)]
    pub vms: vendetta_provision::vm_settings::VmSettings,
    /// The sandbox projects, from the worker's state (`projects.json`),
    /// never the configuration.
    #[serde(skip)]
    pub projects: BTreeMap<String, Project>,
}

/// A host: another host whose Docker or Podman runs sandboxes, made by
/// the `ssh` provisioner, which is given this table as it is; or, with
/// `vendetta`, one whose own Vendetta runs them, attached to and never made.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HostSettings {
    /// The SSH destination: `user@host`, or a host in `ssh_config`.
    pub ssh: String,
    /// `docker` or `podman` there.
    #[serde(default = "podman")]
    pub runtime: String,
    /// The runtime's program there, else found on its `PATH`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_path: Option<String>,
    /// An SSH config file read in place of `~/.ssh/config`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_config: Option<PathBuf>,
    /// The host runs its own Vendetta: its sandboxes are attached to
    /// (`vendetta sandbox attach`), linked only, never made or removed here.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub vendetta: bool,
    /// Its `vendetta` there, else found on its `PATH`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendetta_path: Option<String>,
    /// The owner's tags for its sandboxes, which agents select by: the
    /// core's, never the provisioner's.
    #[serde(default, skip_serializing)]
    pub tags: Vec<String>,
}

/// The most tags one place carries.
const MAX_TAGS: usize = 16;

/// A tag: 1 to 32 of a-z, 0-9, '.', '_', '-', starting with a letter or digit.
pub(crate) fn valid_tag(tag: &str) -> bool {
    (1..=32).contains(&tag.len())
        && tag.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && tag
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'))
}

/// `tags`, as `what` names them: valid, distinct, and at most 16.
pub fn validate_tags(what: &str, tags: &[String]) -> Result<()> {
    ensure!(tags.len() <= MAX_TAGS, "{what}: at most {MAX_TAGS} tags");
    for (at, tag) in tags.iter().enumerate() {
        ensure!(
            valid_tag(tag),
            "{what}: {tag:?} is not a tag: 1 to 32 of a-z, 0-9, '.', '_', '-', starting with a letter or digit"
        );
        ensure!(!tags[..at].contains(tag), "{what}: {tag} is given twice");
    }
    Ok(())
}

fn podman() -> String {
    "podman".into()
}

/// `socket`: Claude's native socket mode. `token`: a dummy token and a base
/// URL on a forwarder inside the sandbox, for a Claude whose socket mode broke.
#[derive(
    Clone, Copy, Debug, Default, Deserialize, serde::Serialize, PartialEq, Eq, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum ProxyMode {
    #[default]
    Socket,
    Token,
}

impl ProxyMode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Socket => "socket",
            Self::Token => "token",
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            runtime: "docker".into(),
            runtime_path: None,
            image: "vendetta-sandbox".into(),
            registry: "ghcr.io/vendetta-corp/vendetta-sandbox".into(),
            memory: "2g".into(),
            cpus: None,
            pids: None,
            max_projects: None,
            prefix: "vendetta-".into(),
            claude_proxy: ProxyMode::Socket,
            checkouts: "~/projects".into(),
            instructions: String::new(),
            hosts: BTreeMap::new(),
            vms: vendetta_provision::vm_settings::VmSettings::default(),
            projects: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Project {
    pub repo: PathBuf,
    pub memory: Option<String>,
    /// The host it runs on, else this host.
    pub on_host: Option<String>,
    /// A sandbox of the host's own Vendetta, attached to: its clone as the
    /// host names it. Linked only; the host makes, updates, and removes it.
    pub attached: Option<PathBuf>,
    /// The owner's tags for its sandbox.
    pub tags: Vec<String>,
    /// Its provisioner, chosen when it was added: `[sandboxes] runtime`
    /// when none was.
    pub runtime: Option<String>,
    /// A VM runtime's vCPUs, else `[vms]`'s.
    pub cpus: Option<u32>,
    /// A VM runtime's OS disk, else `[vms]`'s; or on a host the size of the
    /// sandbox's volumes, else the host's own.
    pub disk: Option<String>,
}

/// The provisioners whose sandboxes are VMs: their sizes default to
/// `[vms]`'s, and each call carries `[vms]` as its settings.
pub const VM_RUNTIMES: [&str; 2] = ["vm", "microvm"];

/// `[sandboxes] runtime` on a worker that runs no sandboxes, such as a
/// micro VM host's.
pub const NO_RUNTIME: &str = "none";

pub fn is_vm(runtime: &str) -> bool {
    VM_RUNTIMES.contains(&runtime)
}

/// `[vms]`, checked: its sizes read and its folder named.
pub(crate) fn validate_vms(vms: &vendetta_provision::vm_settings::VmSettings) -> Result<()> {
    use vendetta_provision::vm_settings::bytes;
    for (key, value) in [
        ("budget", &vms.budget),
        ("min_free", &vms.min_free),
        ("memory", &vms.memory),
        ("disk", &vms.disk),
    ] {
        bytes(value).with_context(|| format!("vms.{key} must be a size, as 2g or 40G"))?;
    }
    ensure!(
        bytes(&vms.memory)? >= 256 << 20,
        "vms.memory must be at least 256m"
    );
    ensure!(bytes(&vms.disk)? >= 4 << 30, "vms.disk must be at least 4G");
    ensure!((1..=256).contains(&vms.cpus), "vms.cpus must be 1 to 256");
    ensure!(!vms.dir.trim().is_empty(), "vms.dir must name a folder");
    ensure!(
        valid_runtime(&vms.images) && !is_vm(&vms.images),
        "vms.images must name a container runtime's provisioner, as podman"
    );
    Ok(())
}

/// A sandbox's sizes as given, checked: CPUs, memory, and disk.
pub fn validate_size(
    what: &str,
    cpus: Option<u32>,
    memory: Option<&str>,
    disk: Option<&str>,
) -> Result<()> {
    if let Some(cpus) = cpus {
        ensure!((1..=256).contains(&cpus), "{what}: cpus must be 1 to 256");
    }
    if let Some(memory) = memory {
        ensure!(
            memory_bytes(memory).is_some_and(|bytes| bytes >= 256 << 20),
            "{what}: memory must be at least 256m, as 512m or 4g"
        );
    }
    if let Some(disk) = disk {
        ensure!(
            vendetta_provision::vm_settings::bytes(disk).is_ok_and(|bytes| bytes >= 4 << 30),
            "{what}: disk must be at least 4G, as 20G"
        );
    }
    Ok(())
}

/// Bytes a memory limit such as `512m` or `2g` names.
pub fn memory_bytes(memory: &str) -> Option<u64> {
    let memory = memory.trim();
    let (number, unit) = match memory.char_indices().last()? {
        (index, unit) if unit.is_ascii_alphabetic() => (&memory[..index], Some(unit)),
        _ => (memory, None),
    };
    if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let scale: u64 = match unit.map(|unit| unit.to_ascii_lowercase()) {
        None | Some('b') => 1,
        Some('k') => 1 << 10,
        Some('m') => 1 << 20,
        Some('g') => 1 << 30,
        _ => return None,
    };
    number.parse::<u64>().ok()?.checked_mul(scale)
}

/// A provisioner's name, as in `vendetta-provision-NAME`.
pub(crate) fn valid_runtime(name: &str) -> bool {
    name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

pub(crate) fn valid_prefix(prefix: &str) -> bool {
    let bytes = prefix.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 32
        && bytes[0].is_ascii_lowercase()
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"_.-".contains(byte))
}

pub(crate) fn valid_image(image: &str) -> bool {
    !image.is_empty()
        && image.len() <= 128
        && !image.contains(':')
        && image.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"_.-/".contains(&byte)
        })
}

/// An image name whose registry host may name a port (`host:5000/name`).
pub(crate) fn valid_registry(registry: &str) -> bool {
    let Some((host, name)) = registry.split_once('/') else {
        return false;
    };
    let host = match host.split_once(':') {
        Some((host, port)) => {
            if port.is_empty() || !port.bytes().all(|byte| byte.is_ascii_digit()) {
                return false;
            }
            host
        }
        None => host,
    };
    valid_image(host) && !host.contains('/') && valid_image(name)
}

/// An image's name with its registry's host (`host:5000/me/name`). A runtime
/// takes a first part with no dot and no port for a folder of a registry of
/// its own choice, so that is none.
pub fn valid_repository(repository: &str) -> bool {
    let Some((place, name)) = repository.split_once('/') else {
        return false;
    };
    let (host, port) = match place.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (place, None),
    };
    let valid = |part: &str| {
        let edge = |c: char| c.is_ascii_alphanumeric();
        valid_image(part) && part.starts_with(edge) && part.ends_with(edge)
    };
    (host == "localhost" || host.contains('.') || port.is_some())
        && port
            .is_none_or(|port| !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit()))
        && host.split('.').all(valid)
        && name.len() <= 128
        && name.split('/').all(valid)
}

/// Names of the host's own files beside sandboxes' folders and clones.
pub const RESERVED: [&str; 9] = [
    "inbox",
    "history.json",
    "image-guest.json",
    "history.tmp",
    "hosts.json",
    "image.json",
    "image.tmp",
    "projects.json",
    "projects.lock",
];

pub fn validate(settings: &Settings) -> Result<()> {
    ensure!(
        valid_runtime(&settings.runtime),
        "sandboxes.runtime must name a provisioner: lowercase letters, digits, and '-', starting with a letter"
    );
    ensure!(
        valid_prefix(&settings.prefix),
        "sandboxes.prefix must be lowercase letters, digits, '_', '.', or '-', starting with a letter"
    );
    ensure!(
        valid_image(&settings.image),
        "sandboxes.image must be an image name without a tag"
    );
    ensure!(
        settings.registry.is_empty() || valid_registry(&settings.registry),
        "sandboxes.registry must be an image name without a tag, or empty"
    );
    for (name, memory) in std::iter::once(("sandboxes", &settings.memory)).chain(
        settings.projects.iter().filter_map(|(name, project)| {
            project
                .memory
                .as_ref()
                .map(|memory| (name.as_str(), memory))
        }),
    ) {
        ensure!(
            memory_bytes(memory).is_some_and(|bytes| bytes >= 128 << 20),
            "{name}: memory must be at least 128m, as 512m or 2g"
        );
    }
    for (name, settings) in &settings.hosts {
        ensure!(
            vendetta_protocol::valid_sandbox_name(name),
            "hosts.{name}: a host's name is 1 to 63 of a-z, 0-9, '_', '.', '-'"
        );
        ensure!(
            !settings.ssh.is_empty() && !settings.ssh.starts_with('-'),
            "hosts.{name}: ssh must be a destination such as user@host"
        );
        // `fake` is the tests' provisioner (plugins/provision-fake), never shipped.
        ensure!(
            matches!(settings.runtime.as_str(), "docker" | "podman")
                || (cfg!(feature = "test-hooks") && settings.runtime == "fake"),
            "hosts.{name}: runtime must be docker or podman"
        );
        ensure!(
            settings
                .vendetta_path
                .as_ref()
                .is_none_or(|path| !path.is_empty() && !path.starts_with('-')),
            "hosts.{name}: vendetta_path must be a program's path"
        );
        validate_tags(&format!("hosts.{name}.tags"), &settings.tags)?;
    }
    for (name, project) in &settings.projects {
        validate_tags(&format!("{name}: tags"), &project.tags)?;
        if let Some(runtime) = &project.runtime {
            ensure!(
                valid_runtime(runtime) && runtime != NO_RUNTIME,
                "{name}: runtime must name a provisioner, as podman or vm"
            );
            ensure!(
                !super::person::is_person(),
                "{name}: a person's sandboxes run in the admin's Podman"
            );
            ensure!(
                project.on_host.is_none() || !is_vm(runtime),
                "{name}: a VM sandbox runs on this host"
            );
        }
        ensure!(
            project.runtime.as_deref().is_some_and(is_vm)
                || project.cpus.is_none() && (project.disk.is_none() || project.on_host.is_some()),
            "{name}: cpus are a VM sandbox's, and disk is one's or a host's"
        );
        validate_size(name, project.cpus, None, project.disk.as_deref())?;
        if let Some(on) = &project.on_host {
            ensure!(
                settings.hosts.contains_key(on),
                "{name}: no host {on} in [hosts]"
            );
            ensure!(
                !super::person::is_person(),
                "{name}: a person's sandboxes run on this host"
            );
            let runs_vendetta = settings.hosts.get(on).is_some_and(|on| on.vendetta);
            ensure!(
                project.attached.is_some() == runs_vendetta,
                "{}",
                if runs_vendetta {
                    format!(
                        "{name}: the host {on} runs its own Vendetta: attach to its sandboxes (vendetta sandbox attach {on} NAME), never make one there"
                    )
                } else {
                    format!("{name}: the host {on} runs no Vendetta (vendetta = true) to attach to")
                }
            );
        }
        ensure!(
            project.attached.is_none() || project.on_host.is_some(),
            "{name}: an attached sandbox is on a host"
        );
        ensure!(
            vendetta_protocol::valid_sandbox_name(name),
            "{name}: a sandbox name is 1 to 63 of a-z, 0-9, '_', '.', '-', starting with a letter or digit"
        );
        ensure!(
            !RESERVED.contains(&name.as_str()),
            "{name}: that name is one of Vendetta's own files there"
        );
        // A person's Chats runs in its own sandbox; the admin's on the host.
        ensure!(
            !name.eq_ignore_ascii_case(vendetta_protocol::CHATS) || super::person::is_person(),
            "{name}: Vendetta's own Chats project cannot be a sandbox"
        );
        ensure!(
            project.attached.is_some() || !project.repo.as_os_str().is_empty(),
            "{name}: repo is required"
        );
    }
    Ok(())
}

/// Whether this worker runs in a sandbox.
pub fn inside() -> bool {
    vendetta_instance::var_os(INSIDE_ENV).is_some()
}

/// Refuses a host launch or session in a sandbox's folder: a clone there is
/// the container's, and whatever runs in it on the host (an agent's hooks, a
/// shell prompt's git) runs what the container put there. Inside a sandbox,
/// its own clone alone (`VENDETTA_PROJECT_DIR`, set by its container's spec)
/// is let through: where the host's home is the image's (a host VM's
/// `/home/agent`), the clone is bound under the sandbox's own state folder.
pub fn refuse_clone(cwd: &str) -> Result<()> {
    let own = vendetta_instance::var_os(INSIDE_ENV)
        .and(vendetta_instance::var_os("VENDETTA_PROJECT_DIR"))
        .map(PathBuf::from);
    refuse_clone_on(
        cwd,
        &vendetta_protocol_rt::state_directory(),
        own.as_deref(),
    )
}

/// [`refuse_clone`] with this worker's state folder and, inside a sandbox,
/// its own clone.
pub(crate) fn refuse_clone_on(cwd: &str, state: &Path, own_clone: Option<&Path>) -> Result<()> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn nothing_on_the_host_runs_in_a_sandboxes_folder() {
        let state = vendetta_protocol_rt::state_directory();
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
}
