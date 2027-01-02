//! The notification worker's own state files, in
//! `vendetta_protocol_rt::notifications_directory()`: its lock, `status.json`,
//! and the stop request, which the worker keeps and `vendetta notify` and
//! `vendetta update` read.

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::File,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

const MAX_STATE_BYTES: u64 = 4096;

pub struct Paths {
    pub dir: PathBuf,
}

impl Paths {
    pub fn new() -> Result<Self> {
        Self::at(vendetta_protocol_rt::notifications_directory())
    }

    pub fn at(dir: PathBuf) -> Result<Self> {
        vendetta_protocol_rt::private_state_directory(&dir)?;
        Ok(Self { dir })
    }

    pub fn open(&self, name: &str, create: bool) -> Result<File> {
        vendetta_protocol_rt::open_state_file(&self.dir, name, create)
    }

    pub fn lock(&self, name: &str) -> Result<Option<File>> {
        vendetta_protocol_rt::lock_state_file(&self.dir, name)
    }

    pub fn launch_lock(&self) -> Result<File> {
        vendetta_protocol_rt::launch_lock(&self.dir)
    }

    /// The worker lock, or None while a worker holds it. `status` probes it
    /// by taking it for an instant, so only a lock held throughout a short
    /// wait means a running worker.
    pub fn worker_lock(&self) -> Result<Option<File>> {
        let deadline = Instant::now() + Duration::from_millis(500);
        loop {
            if let Some(lock) = self.lock("worker.lock")? {
                return Ok(Some(lock));
            }
            if Instant::now() >= deadline {
                return Ok(None);
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    pub fn save(&self, name: &str, value: &impl Serialize) -> Result<()> {
        let raw = serde_json::to_vec(value)?;
        ensure!(
            raw.len() <= MAX_STATE_BYTES as usize,
            "Notification state exceeds size limit"
        );
        let temporary = format!(".{}.tmp", vendetta_protocol_rt::process::uuid()?);
        vendetta_protocol_rt::write_atomic(
            &self.dir.join(temporary),
            &self.dir.join(name),
            &raw,
            vendetta_protocol_rt::Atomic::UNSYNCED,
        )
    }

    /// Saves the worker's `status.json`, with as many of its plugins' reasons as fit.
    pub fn save_status(&self, state: &WorkerState) -> Result<()> {
        let mut state = state.clone();
        while serde_json::to_vec(&state)?.len() > MAX_STATE_BYTES as usize
            && (state.reasons.pop_last().is_some() || state.keys.pop_last().is_some())
        {}
        self.save("status.json", &state)
    }

    pub fn load<T: serde::de::DeserializeOwned>(&self, name: &str) -> Result<Option<T>> {
        let raw = vendetta_protocol_rt::read_state(
            &self.dir,
            name,
            MAX_STATE_BYTES,
            "Notification state exceeds size limit",
        )?;
        raw.map(|raw| serde_json::from_slice(&raw).context("Read notification worker state"))
            .transpose()
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct WorkerState {
    pub id: String,
    pub pid: u32,
    pub started_ms: i64,
    pub ready: bool,
    #[serde(default)]
    pub plugins: BTreeMap<String, String>,
    /// Why a plugin that ended by itself, or did not start, is down.
    #[serde(default)]
    pub reasons: BTreeMap<String, String>,
    /// Which key of a run-once plugin can't be read here, in words.
    #[serde(default)]
    pub keys: BTreeMap<String, String>,
}

pub fn stop(paths: &Paths) -> Result<()> {
    let _launch = paths.launch_lock()?;
    if paths.lock("worker.lock")?.is_some() {
        println!("Notification worker is stopped");
        return Ok(());
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    let state = loop {
        if let Some(state) = paths.load::<WorkerState>("status.json")? {
            break state;
        }
        ensure!(
            Instant::now() < deadline,
            "Worker holds its lock but has no readable state; no PID was signalled"
        );
        thread::sleep(Duration::from_millis(50));
    };
    paths.save("stop.json", &state.id)?;
    let deadline = if state.plugins.is_empty() {
        deadline
    } else {
        Instant::now() + Duration::from_secs(25)
    };
    loop {
        if paths.lock("worker.lock")?.is_some() {
            println!("Notification worker stopped");
            return Ok(());
        }
        ensure!(
            Instant::now() < deadline,
            "Notification worker did not stop before its shutdown deadline; no PID was signalled"
        );
        thread::sleep(Duration::from_millis(50));
    }
}

/// The running worker as `vendetta update` restarts it.
pub struct RunningWorker {
    pub pid: u32,
    pub ready: bool,
    /// Each plugin's state.
    pub plugins: BTreeMap<String, String>,
    /// Why one that ended by itself, or did not start, is down.
    pub reasons: BTreeMap<String, String>,
}

/// The running worker; `None` while it is stopped.
pub fn running() -> Result<Option<RunningWorker>> {
    let paths = Paths::new()?;
    if paths.lock("worker.lock")?.is_some() {
        return Ok(None);
    }
    Ok(paths
        .load::<WorkerState>("status.json")?
        .map(|state| RunningWorker {
            pid: state.pid,
            ready: state.ready,
            plugins: state.plugins,
            reasons: state.reasons,
        }))
}

/// Stops the running worker, as `vendetta notify stop` does.
pub fn stop_running() -> Result<()> {
    stop(&Paths::new()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_is_saved_however_much_its_plugins_say() {
        let directory = tempfile::tempdir().unwrap();
        let paths = Paths::at(directory.path().join("notifications")).unwrap();
        let named = |said: String| (0..15).map(move |n| (format!("plugin-{n:02}"), said.clone()));
        let state = WorkerState {
            id: "a".into(),
            pid: 7,
            started_ms: 1,
            ready: true,
            plugins: named("unavailable".into()).collect(),
            reasons: named("ж".repeat(301)).collect(),
            keys: BTreeMap::new(),
        };
        paths.save_status(&state).unwrap();
        let saved = paths.load::<WorkerState>("status.json").unwrap().unwrap();
        assert_eq!(saved.plugins, state.plugins);
        assert!(!saved.reasons.is_empty() && saved.reasons.len() < 15);
    }
}
