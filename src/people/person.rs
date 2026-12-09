//! A person on this host: a Vendetta worker, its state, and an app port,
//! all under the admin's Linux account, whose agents run only in their
//! sandbox projects. The admin's `vendetta people` makes the layout here;
//! the `vendetta-person-*@NAME` units run `vendetta person NAME …` in it.
//!
//! ```text
//! <admin state>/people/NAME/          0700
//!   state/      XDG_STATE_HOME: their worker's whole state
//!   config/     XDG_CONFIG_HOME: config/vendetta/config.toml
//!   targets/    their sandboxes' Claude proxy targets (sandboxes/M) and git
//!               proxy targets (git/M)
//! <admin runtime>/vendetta/people/NAME/   their XDG_RUNTIME_DIR
//! <admin runtime>/vendetta/links/S/C.sock the socket worker S serves caller C on
//! ```
//!
//! A worker is a person's when its config has `[person]`, which the admin
//! writes. Only Vendetta's own processes run on the host under this account;
//! people's code runs in containers, which see none of these folders, so the
//! socket a call arrives on says who makes it.

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// `[person]` in a person's config.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Settings {
    /// Their name: the admin's registry's.
    pub(super) name: String,
    /// The admin's name, whose worker they link to.
    pub(super) admin: String,
    /// Their folder, `<admin state>/people/NAME`.
    pub(crate) root: PathBuf,
    /// Where every worker's link sockets are.
    pub(super) links: PathBuf,
}

impl Settings {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            vendetta_protocol::valid_person_name(&self.name),
            "[person] name is not a person's name"
        );
        ensure!(
            !self.admin.is_empty() && !self.admin.contains('/'),
            "[person] admin is not a name"
        );
        ensure!(
            self.root.is_absolute() && self.links.is_absolute(),
            "[person] root and links must be absolute"
        );
        Ok(())
    }

    /// Their sandbox's Claude proxy target folder.
    pub(crate) fn sandbox_target(&self, sandbox: &str) -> PathBuf {
        sandbox_target(&self.root, sandbox)
    }

    /// Their sandbox's git proxy target folder.
    pub(crate) fn git_target(&self, sandbox: &str) -> PathBuf {
        git_target(&self.root, sandbox)
    }
}

/// `[people]` in the admin's config: what each person's sandboxes may use,
/// and whether each person gets a Master.
#[derive(Clone, Debug, Deserialize, PartialEq, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Limits {
    /// Make each person's Master: an agent in their `master` sandbox project.
    pub(super) master: bool,
    /// Each sandbox's memory, as `podman run --memory` takes it.
    pub(super) memory: String,
    /// Each sandbox's CPUs.
    pub(super) cpus: f64,
    /// Each sandbox's processes.
    pub(super) pids: u32,
    /// Sandboxes per person.
    pub(super) sandboxes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            master: true,
            memory: "2g".into(),
            cpus: 2.0,
            pids: 1024,
            sandboxes: 5,
        }
    }
}

impl Limits {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            crate::people::sandboxes::memory_bytes(&self.memory)
                .is_some_and(|bytes| bytes >= 128 << 20),
            "[people] memory must be at least 128m, as 512m or 2g"
        );
        ensure!(
            self.cpus > 0.0 && self.cpus <= 1024.0,
            "[people] cpus must be above 0"
        );
        ensure!(self.pids >= 64, "[people] pids must be at least 64");
        ensure!(
            (1..=64).contains(&self.sandboxes),
            "[people] sandboxes must be 1..64"
        );
        Ok(())
    }
}

/// This worker's `[person]`, read once from its config: `None` for the admin
/// and anyone else.
pub(crate) fn current() -> Option<&'static Settings> {
    static CURRENT: OnceLock<Option<Settings>> = OnceLock::new();
    CURRENT
        .get_or_init(|| {
            let config = crate::config::Config::load(None).ok()?;
            config.person
        })
        .as_ref()
}

/// Whether this worker is a person's.
pub(crate) fn is_person() -> bool {
    current().is_some()
}

/// The refusal for anything a person's worker never does on the host.
pub(crate) fn refuse_host(what: &str) -> Result<()> {
    if let Some(person) = current() {
        bail!(
            "contained: {}'s agents run only in their sandbox projects; {what} needs one",
            person.name
        );
    }
    Ok(())
}

pub(super) fn people_root(admin_state: &Path) -> PathBuf {
    admin_state.join("people")
}

pub(crate) fn root(admin_state: &Path, name: &str) -> PathBuf {
    people_root(admin_state).join(name)
}

pub(super) fn state_home(root: &Path) -> PathBuf {
    root.join("state")
}

/// Their state directory, as `vendetta_protocol::state_directory` gives it
/// in their worker.
pub(super) fn state_directory(root: &Path) -> PathBuf {
    state_home(root).join("vendetta")
}

pub(super) fn config_home(root: &Path) -> PathBuf {
    root.join("config")
}

pub(crate) fn config_file(root: &Path) -> PathBuf {
    config_home(root).join("vendetta/config.toml")
}

pub(crate) fn sandbox_target(root: &Path, sandbox: &str) -> PathBuf {
    root.join("targets/sandboxes").join(sandbox)
}

pub(crate) fn git_target(root: &Path, sandbox: &str) -> PathBuf {
    root.join("targets/git").join(sandbox)
}

/// Every worker's link sockets: `<runtime>/vendetta/links`.
pub(super) fn links_root(admin_runtime: &Path) -> PathBuf {
    admin_runtime.join("vendetta/links")
}

/// A person's `XDG_RUNTIME_DIR`.
pub(super) fn runtime(admin_runtime: &Path, name: &str) -> PathBuf {
    admin_runtime.join("vendetta/people").join(name)
}

/// The socket `server`'s worker serves `caller` on.
pub(super) fn link_socket(links: &Path, server: &str, caller: &str) -> PathBuf {
    links.join(server).join(format!("{caller}.sock"))
}

/// The admin's `XDG_CONFIG_HOME` (empty when unset), which Podman reads
/// its configuration from in a person's worker.
pub(super) const ADMIN_CONFIG_HOME: &str = "VENDETTA_ADMIN_CONFIG_HOME";

/// The admin's runtime directory, which the layout needs.
pub(super) fn admin_runtime() -> Result<PathBuf> {
    vendetta_protocol::runtime_directory().context("XDG_RUNTIME_DIR is not set")
}

/// `vendetta person NAME CMD…`: runs `vendetta CMD…` as NAME's worker, in
/// their folders. The units run it; so do tests.
pub(crate) fn run(name: &str, command: &[String]) -> Result<()> {
    ensure!(
        vendetta_protocol::valid_person_name(name),
        "Not a person's name: {name}"
    );
    ensure!(
        !is_person(),
        "A person's Vendetta cannot start another person's"
    );
    let admin_state = vendetta_protocol::state_directory();
    let registry = crate::people::members::registry::Store::peek(&admin_state)?;
    let entry = registry
        .get(name)
        .with_context(|| format!("{name} is not a person Vendetta added"))?;
    // While they are removed, their sandboxes are, but their workers never start.
    let starts = matches!(
        command
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .as_slice(),
        ["notify", "run", ..] | ["schedule", "run", ..]
    );
    ensure!(
        !starts || entry.state != crate::people::members::registry::State::Removing,
        "{name} is being removed"
    );
    let root = root(&admin_state, name);
    let config = config_file(&root);
    ensure!(
        config.is_file(),
        "{name}'s configuration {} is missing",
        config.display()
    );
    let runtime = runtime(&admin_runtime()?, name);
    vendetta_protocol::private_state_directory(&runtime)?;
    // Their own `vendetta`, so their config's plugins register its commands.
    let mut child = std::process::Command::new(std::env::current_exe()?);
    child
        .args(command)
        // Podman reads its own configuration from the admin's folders.
        .env(
            ADMIN_CONFIG_HOME,
            std::env::var_os("XDG_CONFIG_HOME").unwrap_or_default(),
        )
        .env("XDG_STATE_HOME", state_home(&root))
        .env("XDG_CONFIG_HOME", config_home(&root))
        .env("XDG_RUNTIME_DIR", &runtime)
        .env_remove(vendetta_protocol::CONFIG_ENV)
        .env_remove(vendetta_protocol::SOCKET_ENV)
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .current_dir(&root);
    use std::os::unix::process::CommandExt;
    Err(child.exec()).context("Start the person's Vendetta")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_layout_is_under_the_admins_folders() {
        let root = root(Path::new("/s/vendetta"), "ana");
        assert_eq!(root, Path::new("/s/vendetta/people/ana"));
        assert_eq!(
            state_directory(&root),
            Path::new("/s/vendetta/people/ana/state/vendetta")
        );
        assert_eq!(
            config_file(&root),
            Path::new("/s/vendetta/people/ana/config/vendetta/config.toml")
        );
        assert_eq!(
            sandbox_target(&root, "pinebox"),
            Path::new("/s/vendetta/people/ana/targets/sandboxes/pinebox")
        );
        assert_eq!(
            git_target(&root, "pinebox"),
            Path::new("/s/vendetta/people/ana/targets/git/pinebox")
        );
        let links = links_root(Path::new("/run/user/1000"));
        assert_eq!(
            link_socket(&links, "ana", "georgi"),
            Path::new("/run/user/1000/vendetta/links/ana/georgi.sock")
        );
    }

    #[test]
    fn limits_default_and_check() {
        let limits = Limits::default();
        limits.validate().unwrap();
        assert_eq!((limits.cpus, limits.pids, limits.sandboxes), (2.0, 1024, 5));
        assert!(
            Limits {
                sandboxes: 0,
                ..Limits::default()
            }
            .validate()
            .is_err()
        );
    }
}
