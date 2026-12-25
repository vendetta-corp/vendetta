//! Releases and rollouts on the coordinator (docs/coordinator.md, "Updates").
//!
//! A worker uploads a release it published and signed (`releases/REVISION-
//! PLATFORM`, the newest two per platform kept). A rollout of a revision
//! updates the coordinator first, which then restarts on it, and then every
//! enrolled worker together: each fetches its platform's release over its own
//! connection, applies it, and reports. Each is healthy once it reported
//! `applied` and relinked as the release's build. If any is not, every one
//! returns to what it ran: the coordinator first, then each worker by
//! `update rollback`. The rollout is kept in `rollout.json`, so it carries on
//! across the coordinator's own restarts.

use super::{Line, Own, registry::Registry};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::{HashMap, HashSet},
    io::Write,
    net::TcpStream,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};
use tungstenite::{Message, WebSocket};
use vendetta_protocol::rpc::coordinator::{
    Release, ReleaseManifest, Rollout, RolloutPhase, RolloutWorker, UpdateState,
};
use vendetta_protocol_rt::write_private;

/// Releases kept per platform.
const KEEP: usize = 2;
/// The largest archive a release uploads.
const MAX_ARCHIVE: u64 = 2 << 30;
/// How long a phase may take before what has not answered counts as failed.
const PHASE: Duration = Duration::from_secs(600);
const PIECE: usize = 1 << 20;

pub struct Rollouts {
    releases: PathBuf,
    file: PathBuf,
    /// `notify` or `auto`: whether an upload starts a rollout itself.
    updates: String,
    state: Mutex<Option<Rollout>>,
    /// Lines waiting for a worker's link.
    outbox: Mutex<HashMap<String, Vec<Own>>>,
    /// Workers that reported `applied`, waiting to relink as the release's build.
    applied: Mutex<HashSet<String>>,
    /// Workers told to roll back.
    told: Mutex<HashSet<String>>,
    phase_began: Mutex<Instant>,
}

fn done(phase: RolloutPhase) -> bool {
    matches!(phase, RolloutPhase::Done | RolloutPhase::RolledBack)
}

impl Rollouts {
    pub fn open(state: &Path, updates: String) -> Result<Self> {
        let file = state.join("rollout.json");
        let rollout = vendetta_protocol_rt::load_json(&file, super::MAX_STATE)?;
        Ok(Self {
            releases: state.join("releases"),
            file,
            updates,
            state: Mutex::new(rollout),
            outbox: Mutex::default(),
            applied: Mutex::default(),
            told: Mutex::default(),
            phase_began: Mutex::new(Instant::now()),
        })
    }

    fn save(&self, rollout: &Rollout) -> Result<()> {
        write_private(&self.file, &serde_json::to_vec_pretty(rollout)?)
    }

    /// The current or last rollout.
    pub fn status(&self) -> Option<Rollout> {
        self.state.lock().unwrap().clone()
    }

    /// The lines waiting for worker `id`'s link, taken.
    pub fn take(&self, id: &str) -> Vec<Own> {
        self.outbox.lock().unwrap().remove(id).unwrap_or_default()
    }

    fn push(&self, id: &str, own: Own) {
        self.outbox
            .lock()
            .unwrap()
            .entry(id.to_owned())
            .or_default()
            .push(own);
    }

    /// Every release kept, newest first.
    pub fn list(&self) -> Vec<ReleaseManifest> {
        let mut releases: Vec<ReleaseManifest> = std::fs::read_dir(&self.releases)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
            .filter_map(|entry| read_release(&entry.path()).ok())
            .map(|release| release.manifest)
            .collect();
        releases.sort_by_key(|release| std::cmp::Reverse(release.published_ms));
        releases
    }

    fn folder(&self, revision: &str, platform: &str) -> PathBuf {
        self.releases.join(format!("{revision}-{platform}"))
    }

    /// Starts a rollout of `revision`: refused while one runs, while a worker
    /// is not linked, or while a platform among them has no release. A run's
    /// worker has no part in it: it ends with its agents.
    pub fn start(&self, registry: &Registry, revision: &str) -> Result<Rollout> {
        let mut state = self.state.lock().unwrap();
        if let Some(current) = state.as_ref() {
            ensure!(
                done(current.phase),
                "A rollout of {} runs; wait for it to end",
                current.revision
            );
        }
        let mut records = registry.records();
        records.retain(|record| record.run.is_none());
        let mut platforms = vec![crate::update::layout::platform()];
        for record in &records {
            ensure!(
                registry.linked(&record.id),
                "Worker {} is not linked: every worker updates together",
                record.name
            );
            platforms.push(format!("{}-{}", record.arch, record.os));
        }
        for platform in &platforms {
            ensure!(
                self.folder(revision, platform)
                    .join("release.json")
                    .is_file(),
                "No release of {revision} for {platform}: publish one there"
            );
        }
        let layout = crate::update::layout::Layout::new()?;
        let rollout = Rollout {
            revision: revision.to_owned(),
            previous: std::fs::read_to_string(layout.releases.join("current"))
                .ok()
                .map(|text| text.trim().to_owned()),
            phase: RolloutPhase::Coordinator,
            started_ms: super::now_ms(),
            ended_ms: None,
            coordinator: UpdateState::Waiting,
            workers: records
                .iter()
                .map(|record| RolloutWorker {
                    id: record.id.clone(),
                    state: UpdateState::Waiting,
                    ..RolloutWorker::default()
                })
                .collect(),
        };
        self.save(&rollout)?;
        *state = Some(rollout.clone());
        self.applied.lock().unwrap().clear();
        self.told.lock().unwrap().clear();
        *self.phase_began.lock().unwrap() = Instant::now();
        Ok(rollout)
    }

    /// A worker's report of what its apply or rollback of `revision` did.
    pub fn report(&self, id: &str, revision: &str, state: &str, error: Option<String>) {
        let mut current = self.state.lock().unwrap();
        let Some(rollout) = current
            .as_mut()
            .filter(|rollout| rollout.revision == revision)
        else {
            return;
        };
        let phase = rollout.phase;
        let Some(worker) = rollout.workers.iter_mut().find(|worker| worker.id == id) else {
            return;
        };
        if let Some(sandboxes) = state.strip_prefix("sandboxes_") {
            worker.sandboxes = Some(sandboxes.to_owned());
            worker.sandboxes_error = error;
            let snapshot = rollout.clone();
            drop(current);
            if let Err(error) = self.save(&snapshot) {
                eprintln!("Coordinator: saving the rollout: {error:#}");
            }
            return;
        }
        match (phase, state) {
            (RolloutPhase::Workers, "applied") => {
                self.applied.lock().unwrap().insert(id.to_owned());
            }
            (RolloutPhase::Workers, _) => {
                // It returned to its install itself, or never left it.
                worker.state = UpdateState::Failed;
                worker.error = error.or_else(|| Some(state.to_owned()));
            }
            (RolloutPhase::RollingBack, "rolled_back") => worker.state = UpdateState::RolledBack,
            (RolloutPhase::RollingBack, "applied") => {
                // Applied as the rollback began: it is told to roll back too.
                worker.state = UpdateState::Healthy;
            }
            (RolloutPhase::RollingBack, _) => {
                worker.state = UpdateState::Failed;
                worker.error = error.or_else(|| Some(state.to_owned()));
            }
            _ => return,
        }
        let snapshot = rollout.clone();
        drop(current);
        if let Err(error) = self.save(&snapshot) {
            eprintln!("Coordinator: saving the rollout: {error:#}");
        }
    }

    /// Moves the rollout on; the coordinator calls this every tick. It may
    /// restart the coordinator, when its own install changes.
    pub fn tick(&self, registry: &Registry) {
        let Some(mut rollout) = self.status().filter(|rollout| !done(rollout.phase)) else {
            return;
        };
        let before = rollout.clone();
        let restart = match rollout.phase {
            RolloutPhase::Coordinator => self.coordinator(registry, &mut rollout),
            RolloutPhase::Workers => {
                self.workers(registry, &mut rollout);
                false
            }
            RolloutPhase::RollingBack => self.rolling_back(registry, &mut rollout),
            RolloutPhase::Done | RolloutPhase::RolledBack => false,
        };
        if rollout.phase != before.phase {
            *self.phase_began.lock().unwrap() = Instant::now();
            if done(rollout.phase) {
                rollout.ended_ms = Some(super::now_ms());
            }
        }
        if rollout != before || restart {
            if let Err(error) = self.save(&rollout) {
                eprintln!("Coordinator: saving the rollout: {error:#}");
                return;
            }
            *self.state.lock().unwrap() = Some(rollout);
        }
        if restart {
            let error = restart_self();
            eprintln!("Coordinator: restarting on its install failed: {error:#}");
        }
    }

    fn expired(&self) -> bool {
        self.phase_began.lock().unwrap().elapsed() >= vendetta_protocol::timer("ROLLOUT", PHASE)
    }

    /// The coordinator's own update; true to restart on its install now.
    fn coordinator(&self, registry: &Registry, rollout: &mut Rollout) -> bool {
        match rollout.coordinator {
            UpdateState::Waiting => {
                let keys = registry.release_keys();
                let own = self.folder(&rollout.revision, &crate::update::layout::platform());
                match crate::update::coordinator_place(&own, &keys) {
                    Ok(()) => {
                        rollout.coordinator = UpdateState::Applying;
                        true
                    }
                    Err(error) => {
                        eprintln!("Coordinator: its own update failed: {error:#}");
                        let _ = crate::update::coordinator_restore();
                        rollout.coordinator = UpdateState::Failed;
                        rollout.phase = RolloutPhase::RolledBack;
                        false
                    }
                }
            }
            UpdateState::Applying => {
                // Restarted: healthy when it runs the release's build.
                let own = self.folder(&rollout.revision, &crate::update::layout::platform());
                let expected = read_release(&own).map(|release| release.manifest.build);
                if expected.as_deref().ok() == Some(registry.build().build.as_str()) {
                    rollout.coordinator = UpdateState::Healthy;
                    rollout.phase = RolloutPhase::Workers;
                    false
                } else {
                    rollout.coordinator = UpdateState::RolledBack;
                    rollout.phase = RolloutPhase::RolledBack;
                    crate::update::coordinator_restore().is_ok()
                }
            }
            _ => {
                rollout.phase = RolloutPhase::Workers;
                false
            }
        }
    }

    fn workers(&self, registry: &Registry, rollout: &mut Rollout) {
        let builds: HashMap<String, (String, String)> = registry
            .records()
            .into_iter()
            .map(|record| {
                (
                    record.id.clone(),
                    (format!("{}-{}", record.arch, record.os), record.build),
                )
            })
            .collect();
        let applied = self.applied.lock().unwrap().clone();
        for worker in &mut rollout.workers {
            match worker.state {
                UpdateState::Waiting if registry.linked(&worker.id) => {
                    self.push(
                        &worker.id,
                        Own::Update {
                            revision: rollout.revision.clone(),
                        },
                    );
                    worker.state = UpdateState::Applying;
                }
                UpdateState::Applying if applied.contains(&worker.id) => {
                    let Some((platform, build)) = builds.get(&worker.id) else {
                        continue;
                    };
                    let expected = read_release(&self.folder(&rollout.revision, platform))
                        .map(|release| release.manifest.build);
                    if registry.linked(&worker.id) && expected.as_deref().ok() == Some(build) {
                        worker.state = UpdateState::Healthy;
                    }
                }
                _ => {}
            }
        }
        let expired = self.expired();
        if expired {
            for worker in &mut rollout.workers {
                if matches!(worker.state, UpdateState::Waiting | UpdateState::Applying) {
                    worker.state = UpdateState::Failed;
                    worker.error = Some("no healthy answer in time".into());
                }
            }
        }
        let busy = rollout
            .workers
            .iter()
            .any(|worker| matches!(worker.state, UpdateState::Waiting | UpdateState::Applying));
        let failed = rollout
            .workers
            .iter()
            .any(|worker| worker.state == UpdateState::Failed);
        if failed && !busy {
            rollout.phase = RolloutPhase::RollingBack;
        } else if !busy {
            rollout.phase = RolloutPhase::Done;
        }
    }

    /// Every one back: the coordinator first, restarting; then each worker
    /// that took the release. True to restart on the restored install now.
    fn rolling_back(&self, registry: &Registry, rollout: &mut Rollout) -> bool {
        if rollout.coordinator == UpdateState::Healthy {
            rollout.coordinator = UpdateState::RolledBack;
            return match crate::update::coordinator_restore() {
                Ok(()) => true,
                Err(error) => {
                    eprintln!("Coordinator: returning its own install failed: {error:#}");
                    rollout.coordinator = UpdateState::Failed;
                    false
                }
            };
        }
        let mut told = self.told.lock().unwrap();
        for worker in &mut rollout.workers {
            if worker.state == UpdateState::Healthy
                && registry.linked(&worker.id)
                && told.insert(worker.id.clone())
            {
                self.push(
                    &worker.id,
                    Own::Rollback {
                        revision: rollout.revision.clone(),
                    },
                );
            }
        }
        drop(told);
        if self.expired() {
            for worker in &mut rollout.workers {
                if worker.state == UpdateState::Healthy {
                    worker.state = UpdateState::Failed;
                    worker.error = Some("did not roll back in time".into());
                }
            }
        }
        if !rollout
            .workers
            .iter()
            .any(|worker| worker.state == UpdateState::Healthy)
        {
            rollout.phase = RolloutPhase::RolledBack;
        }
        false
    }

    /// `upload`: worker `record`'s own release, its archive following.
    pub fn upload(
        &self,
        registry: &Registry,
        record: &super::registry::Record,
        release: Release,
        socket: &mut WebSocket<TcpStream>,
    ) -> Result<String> {
        ensure!(
            !record.made(),
            "{}: worker {} runs on a host another worker made, and publishes no release",
            vendetta_protocol::rpc::hosts::PROVISIONED_HOST,
            record.id
        );
        let manifest = &release.manifest;
        ensure!(
            manifest.publisher == record.identity_pub,
            "A worker uploads only releases it signed itself"
        );
        ensure!(
            vendetta_people::identity::verify(
                &manifest.publisher,
                &manifest.signed_bytes(),
                &release.signature
            ),
            "Its signature does not check"
        );
        let revision = manifest.revision.as_deref().unwrap_or_default();
        ensure!(
            crate::update::valid_revision(revision)
                && crate::update::valid_revision(&manifest.triple),
            "Its revision or platform names no folder"
        );
        std::fs::DirBuilder::new()
            .recursive(true)
            .create(&self.releases)?;
        let name = format!("{revision}-{}", manifest.triple);
        let staging = self
            .releases
            .join(format!(".{name}.{}", super::digest(&record.id)));
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir(&staging)?;
        let received = (|| -> Result<()> {
            let mut archive = std::fs::File::create(staging.join("files.tar.gz"))?;
            let mut size = 0u64;
            let deadline = Instant::now() + Duration::from_secs(1800);
            loop {
                ensure!(Instant::now() < deadline, "The upload took too long");
                match socket.read() {
                    Ok(Message::Binary(piece)) => {
                        size += piece.len() as u64;
                        ensure!(size <= MAX_ARCHIVE, "The archive is too large");
                        archive.write_all(&piece)?;
                    }
                    Ok(Message::Text(text)) => match Line::parse(text.as_bytes())? {
                        Line::Other(Own::UploadEnd) => break,
                        _ => bail!("Unexpected line in an upload"),
                    },
                    Ok(Message::Close(_)) => bail!("The upload ended early"),
                    Ok(_) => {}
                    Err(tungstenite::Error::Io(error))
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) => {}
                    Err(error) => return Err(error.into()),
                }
            }
            archive.sync_all()?;
            let (digest, _) = crate::update::sha256_file(&staging.join("files.tar.gz"))?;
            ensure!(
                digest == manifest.archive_sha256,
                "Its archive's digest does not match"
            );
            std::fs::write(staging.join("release.json"), serde_json::to_vec(&release)?)?;
            Ok(())
        })();
        if let Err(error) = received {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(error);
        }
        let folder = self.releases.join(&name);
        if folder.exists() {
            std::fs::remove_dir_all(&folder)?;
        }
        std::fs::rename(&staging, &folder)?;
        self.prune(&manifest.triple);
        if self.updates == "auto"
            && let Err(error) = self.start(registry, revision)
        {
            eprintln!("Coordinator: no rollout of {revision} yet: {error:#}");
        }
        Ok(name)
    }

    /// Keeps the newest [`KEEP`] releases of `platform`, and the rollout's.
    fn prune(&self, platform: &str) {
        let keep = self.status().map(|rollout| rollout.revision);
        let mut releases: Vec<ReleaseManifest> = self
            .list()
            .into_iter()
            .filter(|manifest| manifest.triple == platform)
            .collect();
        releases.sort_by_key(|release| std::cmp::Reverse(release.published_ms));
        for old in releases.into_iter().skip(KEEP) {
            let revision = old.revision.unwrap_or_default();
            if keep.as_deref() != Some(revision.as_str()) {
                let _ = std::fs::remove_dir_all(self.folder(&revision, platform));
            }
        }
    }

    /// `fetch`: `revision` for worker `record`'s platform, sent whole.
    pub fn fetch(
        &self,
        record: &super::registry::Record,
        revision: &str,
        socket: &mut WebSocket<TcpStream>,
    ) -> Result<()> {
        ensure!(crate::update::valid_revision(revision), "Not a revision");
        let folder = self.folder(revision, &format!("{}-{}", record.arch, record.os));
        let release = read_release(&folder)
            .with_context(|| format!("No release of {revision} for this worker's platform"))?;
        super::serve::send(socket, &Line::Other(Own::Release(release)))?;
        use std::io::Read;
        let mut archive = std::fs::File::open(folder.join("files.tar.gz"))?;
        let mut piece = vec![0; PIECE];
        loop {
            let read = archive.read(&mut piece)?;
            if read == 0 {
                break;
            }
            socket.send(Message::binary(piece[..read].to_vec()))?;
        }
        super::serve::send(socket, &Line::Other(Own::FetchEnd))?;
        Ok(())
    }
}

fn read_release(folder: &Path) -> Result<Release> {
    Ok(serde_json::from_slice(&std::fs::read(
        folder.join("release.json"),
    )?)?)
}

/// Runs the install's `vendetta` in place of this process, with its arguments.
fn restart_self() -> anyhow::Error {
    use std::os::unix::process::CommandExt;
    let vendetta = match crate::update::layout::Layout::new() {
        Ok(layout) => layout.bin.join("vendetta"),
        Err(error) => return error,
    };
    vendetta_instance::command(vendetta)
        .args(std::env::args_os().skip(1))
        .exec()
        .into()
}

/// `vendetta coordinator releases` and `vendetta coordinator rollout`.
pub(crate) fn releases_command() -> Result<()> {
    let client = super::enroll::client()?;
    let listed = client.call("list_releases", serde_json::json!({}))?;
    let releases: Vec<ReleaseManifest> =
        serde_json::from_value(listed["releases"].clone()).unwrap_or_default();
    if releases.is_empty() {
        println!("No releases: publish one on a worker with `vendetta release publish`.");
    }
    for release in releases {
        println!(
            "{}  {}  {}",
            release.revision.unwrap_or_default(),
            release.triple,
            release.version
        );
    }
    Ok(())
}

pub(crate) fn rollout_command(revision: Option<String>, json: bool) -> Result<()> {
    let client = super::enroll::client()?;
    let answer = match revision {
        Some(revision) => {
            client.call("rollout_start", serde_json::json!({"revision": revision}))?
        }
        None => client.call("rollout_status", serde_json::json!({}))?["rollout"].clone(),
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&answer)?);
        return Ok(());
    }
    let Ok(rollout) = serde_json::from_value::<Rollout>(answer) else {
        println!("No rollout yet.");
        return Ok(());
    };
    println!(
        "{}: {} (coordinator {})",
        rollout.revision,
        words(&rollout.phase),
        words(&rollout.coordinator)
    );
    for worker in rollout.workers {
        println!(
            "  {}  {}{}{}",
            worker.id,
            words(&worker.state),
            worker
                .error
                .map(|error| format!(": {error}"))
                .unwrap_or_default(),
            worker
                .sandboxes
                .map(|sandboxes| format!(
                    "  sandboxes {sandboxes}{}",
                    worker
                        .sandboxes_error
                        .map(|error| format!(": {error}"))
                        .unwrap_or_default()
                ))
                .unwrap_or_default()
        );
    }
    Ok(())
}

/// A wire value's own word, as `rollout_status` says it.
fn words(value: &impl serde::Serialize) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_protocol::{BuildInfo, rpc::hosts::RunKind};

    #[test]
    fn a_run_not_linked_holds_no_rollout_up() {
        let dir = tempfile::tempdir().unwrap();
        let registry = Registry::open(
            dir.path().join("workers.json"),
            BuildInfo::default(),
            Box::new(|_| {}),
        )
        .unwrap();
        let rollouts = Rollouts::open(dir.path(), "notify".into()).unwrap();
        let release = rollouts.folder("r1", &crate::update::layout::platform());
        std::fs::create_dir_all(&release).unwrap();
        std::fs::write(release.join("release.json"), "{}").unwrap();
        let enroll = |id: &str, run: Option<RunKind>| {
            let record = super::super::registry::Record {
                id: id.repeat(16),
                name: id.into(),
                identity_pub: id.into(),
                run,
                ..Default::default()
            };
            registry.enroll(record, "token").unwrap();
        };
        enroll("a", Some(RunKind::default()));
        let started = rollouts.start(&registry, "r1").unwrap();
        assert!(started.workers.is_empty(), "{started:?}");
        // Any other worker not linked still does.
        let rollouts = Rollouts::open(&dir.path().join("other"), "notify".into()).unwrap();
        enroll("b", None);
        let refused = rollouts.start(&registry, "r1").unwrap_err().to_string();
        assert!(refused.contains("Worker b is not linked"), "{refused}");
    }
}
