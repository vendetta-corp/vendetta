//! The user manager, through `systemctl --user`: each VM's unit, its state,
//! and its cgroup.

use crate::machine::unit;
use anyhow::{Context, Result};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
use vendetta_provision::{Ran, Status, bounded};

/// The most one `systemctl` call takes.
const DEADLINE: Duration = Duration::from_secs(30);

pub struct Systemd<'a> {
    pub program: &'a Path,
}

impl Systemd<'_> {
    fn run(&self, arguments: &[&str]) -> Result<Ran> {
        let mut command = Command::new(self.program);
        command.arg("--user").args(arguments);
        bounded(command, DEADLINE).context("Run systemctl")
    }

    fn checked(&self, arguments: &[&str], what: &str) -> Result<String> {
        self.run(arguments)?.checked(what)
    }

    /// Where the user manager reads the units its user writes: the entry of
    /// its search path under the home folder that ends `systemd/user`, so a
    /// caller with its own `XDG_CONFIG_HOME` writes where the manager reads.
    pub fn unit_dir(&self, home: &Path) -> Result<PathBuf> {
        let paths = self.checked(
            &["show", "--property=UnitPath", "--value"],
            "Reading the user manager's unit path",
        )?;
        Ok(paths
            .split_whitespace()
            .map(PathBuf::from)
            .find(|path| path.starts_with(home) && path.ends_with("systemd/user"))
            .unwrap_or_else(|| home.join(".config/systemd/user")))
    }

    /// Writes `name`'s unit into `dir` and reloads the manager when it changed.
    pub fn install(&self, dir: &Path, name: &str, text: &str) -> Result<()> {
        let path = dir.join(unit(name));
        if std::fs::read_to_string(&path).ok().as_deref() == Some(text) {
            return Ok(());
        }
        std::fs::create_dir_all(dir).with_context(|| format!("Create {}", dir.display()))?;
        std::fs::write(&path, text).with_context(|| format!("Write {}", path.display()))?;
        self.checked(&["daemon-reload"], "Reloading the user manager")?;
        Ok(())
    }

    /// Starts `name` and keeps it starting with the manager.
    pub fn enable_now(&self, name: &str) -> Result<()> {
        let unit = unit(name);
        // A unit that gave up restarting starts again only once reset.
        let _ = self.run(&["reset-failed", &unit]);
        self.checked(&["enable", "--now", &unit], "Starting the micro VM")?;
        Ok(())
    }

    /// Stops `name` (its processes get SIGTERM, then SIGKILL) and keeps it
    /// stopped across the manager's restarts.
    pub fn disable_now(&self, name: &str) -> Result<()> {
        let unit = unit(name);
        self.checked(&["disable", "--now", &unit], "Stopping the micro VM")?;
        let _ = self.run(&["reset-failed", &unit]);
        Ok(())
    }

    /// Stops `name` and removes its unit from `dir`.
    pub fn uninstall(&self, dir: &Path, name: &str) -> Result<()> {
        let path = dir.join(unit(name));
        if !path.exists() {
            // Nothing to disable; stop one left running all the same.
            let _ = self.run(&["stop", &unit(name)]);
            return Ok(());
        }
        self.disable_now(name)?;
        std::fs::remove_file(&path).with_context(|| format!("Remove {}", path.display()))?;
        self.checked(&["daemon-reload"], "Reloading the user manager")?;
        Ok(())
    }

    /// Each of `names`' state and cgroup.
    pub fn units(&self, names: &[String]) -> Result<BTreeMap<String, UnitState>> {
        if names.is_empty() {
            return Ok(BTreeMap::new());
        }
        let units: Vec<String> = names.iter().map(|name| unit(name)).collect();
        let mut arguments = vec![
            "show",
            "--property=Id,ActiveState,SubState,ControlGroup,MemoryCurrent",
        ];
        arguments.extend(units.iter().map(String::as_str));
        let shown = self.checked(&arguments, "Reading the micro VMs' units")?;
        let states = parse_show(&shown);
        Ok(names
            .iter()
            .filter_map(|name| Some((name.clone(), states.get(&unit(name))?.clone())))
            .collect())
    }

    pub fn status(&self, name: &str) -> Result<Status> {
        Ok(self
            .units(&[name.to_owned()])?
            .remove(name)
            .map(|state| state.status)
            .unwrap_or(Status::Stopped))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnitState {
    pub status: Status,
    /// Its cgroup under the cgroup root, while it runs.
    pub cgroup: Option<String>,
    pub memory: Option<u64>,
}

/// A unit's state in `Status`' words: starting, stopping, and waiting to
/// restart are `busy`.
pub fn status(active: &str, sub: &str) -> Status {
    match (active, sub) {
        (_, "auto-restart") => Status::Busy,
        ("active", _) => Status::Running,
        ("inactive" | "failed", _) => Status::Stopped,
        _ => Status::Busy,
    }
}

/// `systemctl show`'s blocks, one per unit, by `Id`.
pub fn parse_show(text: &str) -> BTreeMap<String, UnitState> {
    let mut found = BTreeMap::new();
    for block in text.split("\n\n") {
        let fields: BTreeMap<&str, &str> = block
            .lines()
            .filter_map(|line| line.split_once('='))
            .collect();
        let Some(id) = fields.get("Id") else { continue };
        let state = UnitState {
            status: status(
                fields.get("ActiveState").copied().unwrap_or("inactive"),
                fields.get("SubState").copied().unwrap_or(""),
            ),
            cgroup: fields
                .get("ControlGroup")
                .filter(|cgroup| !cgroup.is_empty())
                .map(|cgroup| cgroup.to_string()),
            memory: fields
                .get("MemoryCurrent")
                .and_then(|memory| memory.parse().ok()),
        };
        found.insert(id.to_string(), state);
    }
    found
}
