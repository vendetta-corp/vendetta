//! libvirt through `virsh -c URI`, each call bounded. `VENDETTA_TEST_VMM`
//! names a stand-in program for tests.

use anyhow::{Context, Result, bail};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};
use vendetta_provision::{Ran, Status, bounded, find_on_path};

/// The variable naming a stand-in `virsh`.
pub const TEST_VMM: &str = "VENDETTA_TEST_VMM";

#[derive(Clone, Debug)]
pub struct Virsh {
    pub program: PathBuf,
    pub uri: String,
}

/// A domain's figures from `domstats`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DomStats {
    /// CPU time in nanoseconds.
    pub cpu_time: Option<u64>,
    /// Resident memory in bytes.
    pub rss: Option<u64>,
}

#[cfg(test)]
thread_local! {
    /// The stand-in a unit test runs, its thread's alone: `cargo test` runs
    /// tests side by side in one process, whose environment they share.
    pub static TEST_PROGRAM: std::cell::RefCell<Option<PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

impl Virsh {
    pub fn new(uri: &str) -> Result<Self> {
        #[cfg(test)]
        if let Some(program) = TEST_PROGRAM.with_borrow(Clone::clone) {
            return Ok(Self {
                program,
                uri: uri.to_owned(),
            });
        }
        let program = match std::env::var_os(TEST_VMM) {
            Some(program) => PathBuf::from(program),
            None => find_on_path("virsh").context("virsh is not installed")?,
        };
        Ok(Self {
            program,
            uri: uri.to_owned(),
        })
    }

    pub fn run(&self, arguments: &[&str], deadline: Duration) -> Result<Ran> {
        let mut command = Command::new(&self.program);
        command.arg("-c").arg(&self.uri).args(arguments);
        bounded(command, deadline).with_context(|| format!("virsh {}", arguments[0]))
    }

    pub fn checked(&self, arguments: &[&str], what: &str, deadline: Duration) -> Result<String> {
        self.run(arguments, deadline)?.checked(what)
    }

    /// The domain's state, `None` when there is no such domain.
    pub fn state(&self, name: &str, deadline: Duration) -> Result<Option<Status>> {
        let ran = self.run(&["domstate", name], deadline)?;
        if !ran.success() {
            if missing(&ran.stderr) {
                return Ok(None);
            }
            bail!("Reading {name}'s state failed: {}", last_line(&ran.stderr));
        }
        Ok(Some(status(ran.stdout.trim())))
    }

    /// Every domain and its state.
    pub fn list(&self, deadline: Duration) -> Result<BTreeMap<String, Status>> {
        let text = self.checked(&["list", "--all"], "Listing VMs", deadline)?;
        Ok(parse_list(&text))
    }

    pub fn dumpxml(&self, name: &str, deadline: Duration) -> Result<String> {
        self.checked(&["dumpxml", name], "Reading the VM", deadline)
    }

    pub fn define(&self, xml: &Path, deadline: Duration) -> Result<()> {
        self.checked(
            &["define", &xml.display().to_string()],
            "Defining the VM",
            deadline,
        )
        .map(drop)
    }

    /// Starts a transient domain, gone once it stops.
    pub fn create(&self, xml: &Path, deadline: Duration) -> Result<()> {
        self.checked(
            &["create", &xml.display().to_string()],
            "Starting the VM",
            deadline,
        )
        .map(drop)
    }

    pub fn start(&self, name: &str, deadline: Duration) -> Result<()> {
        self.checked(&["start", name], "Starting the VM", deadline)
            .map(drop)
    }

    /// Turns it off at once; one already off is no error.
    pub fn destroy(&self, name: &str, deadline: Duration) -> Result<()> {
        let ran = self.run(&["destroy", name], deadline)?;
        if ran.success() || ran.stderr.contains("not running") || missing(&ran.stderr) {
            return Ok(());
        }
        bail!("Turning the VM off failed: {}", last_line(&ran.stderr))
    }

    /// Forgets it; one already gone is no error.
    pub fn undefine(&self, name: &str, deadline: Duration) -> Result<()> {
        let ran = self.run(&["undefine", name], deadline)?;
        if ran.success() || missing(&ran.stderr) {
            return Ok(());
        }
        bail!("Removing the VM failed: {}", last_line(&ran.stderr))
    }

    pub fn autostart(&self, name: &str, on: bool, deadline: Duration) -> Result<()> {
        let mut arguments = vec!["autostart"];
        if !on {
            arguments.push("--disable");
        }
        arguments.push(name);
        self.checked(&arguments, "Marking the VM to start", deadline)
            .map(drop)
    }

    pub fn domstats(
        &self,
        names: &[String],
        deadline: Duration,
    ) -> Result<BTreeMap<String, DomStats>> {
        if names.is_empty() {
            return Ok(BTreeMap::new());
        }
        let mut arguments = vec!["domstats", "--cpu-total", "--balloon"];
        arguments.extend(names.iter().map(String::as_str));
        let ran = self.run(&arguments, deadline)?;
        Ok(parse_domstats(&ran.stdout))
    }

    /// Waits until `name` is off or `until`; whether it is off.
    pub fn wait_off(&self, name: &str, until: Instant) -> Result<bool> {
        loop {
            let left = until.saturating_duration_since(Instant::now());
            match self.state(name, left.max(Duration::from_secs(2)))? {
                None | Some(Status::Stopped) => return Ok(true),
                _ if left.is_zero() => return Ok(false),
                _ => std::thread::sleep(Duration::from_millis(200)),
            }
        }
    }
}

/// A state as virsh words it.
pub fn status(text: &str) -> Status {
    match text {
        "running" | "idle" | "blocked" => Status::Running,
        "shut off" | "crashed" => Status::Stopped,
        _ => Status::Busy,
    }
}

fn missing(error: &str) -> bool {
    error.contains("failed to get domain") || error.contains("Domain not found")
}

fn last_line(text: &str) -> &str {
    text.trim().lines().last().unwrap_or("no error output")
}

/// `list --all`'s table: ` Id   Name   State`, a rule, then a row each.
pub fn parse_list(text: &str) -> BTreeMap<String, Status> {
    text.lines()
        .skip_while(|line| !line.trim_start().starts_with("--"))
        .skip(1)
        .filter_map(|line| {
            let line = line.trim();
            let (_id, rest) = line.split_once(char::is_whitespace)?;
            let rest = rest.trim_start();
            let (name, state) = rest.split_once(char::is_whitespace)?;
            Some((name.to_owned(), status(state.trim())))
        })
        .collect()
}

/// `domstats`'s blocks: `Domain: 'NAME'`, then `  key=value` lines.
pub fn parse_domstats(text: &str) -> BTreeMap<String, DomStats> {
    let mut all = BTreeMap::new();
    let mut current: Option<(String, DomStats)> = None;
    for line in text.lines() {
        if let Some(name) = line.strip_prefix("Domain: ") {
            if let Some((name, stats)) = current.take() {
                all.insert(name, stats);
            }
            current = Some((
                name.trim().trim_matches('\'').to_owned(),
                DomStats::default(),
            ));
            continue;
        }
        let Some((_, stats)) = current.as_mut() else {
            continue;
        };
        let Some((key, value)) = line.trim().split_once('=') else {
            continue;
        };
        match key {
            "cpu.time" => stats.cpu_time = value.parse().ok(),
            "balloon.rss" => stats.rss = value.parse::<u64>().ok().map(|kib| kib * 1024),
            _ => {}
        }
    }
    if let Some((name, stats)) = current {
        all.insert(name, stats);
    }
    all
}
