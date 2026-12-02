//! `vendetta update apply` and `vendetta update rollback`: a release checked,
//! unpacked into `lib/vendetta/releases/REVISION`, and placed unit by unit, the
//! units it replaces kept in `releases/.rollback`; then the scheduler and the
//! worker restart on it. When they are not healthy, the previous install
//! comes back the same way.

use super::publish::{ARCHIVE, MANIFEST, MAX_FILES, valid_revision};
use super::{layout, restart};
use crate::worker::identity;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use vendetta_protocol::rpc::coordinator::{RELEASE_REFUSED, Release};

const MAX_MANIFEST: u64 = 16 * 1024 * 1024;
const ROLLBACK: &str = ".rollback";
const ABSENT: &str = "absent.json";
const CURRENT: &str = "current";
/// The last apply's outcome, for a rollout to read.
const LAST: &str = "last.json";
/// A file mode a release may set: no setuid, setgid, or sticky bit.
const MODES: u32 = 0o777;

/// What the last apply or rollback did.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct Outcome {
    pub(crate) revision: String,
    /// `applied`, `rolled_back`, or `rollback_failed`.
    pub(crate) state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) error: Option<String>,
    /// What the sandboxes' job did after it applied: their own outcome,
    /// which never rolls the update back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) sandboxes: Option<super::sandboxes::Sandboxes>,
}

/// What a rollback restores: the units an apply replaced, and those it added.
#[derive(Default, Serialize, Deserialize)]
struct Absent {
    /// The revision installed before, when a release was.
    previous: Option<String>,
    /// Units the apply added, which a rollback removes.
    units: Vec<String>,
}

pub(super) fn apply(config: Option<PathBuf>, release: &Path) -> Result<()> {
    let layout = layout::Layout::new()?;
    let settings = crate::config::Config::load(config.clone())?;
    let (release_value, archive) = check(release, &settings.updates.release_keys, true)?;
    let manifest = &release_value.manifest;
    let revision = manifest.revision.clone().expect("checked");
    std::fs::create_dir_all(&layout.releases)?;
    let unpacked = unpack(&layout, &release_value, &archive, &revision)?;
    let units = units_of(&release_value)?;
    let previous = read_current(&layout);
    snapshot(&layout, ROLLBACK, &unpacked, &units, previous.clone())?;
    let before = restart::before(config.as_deref())?;
    let applied = (|| -> Result<()> {
        place(&layout, &unpacked, &units, &[], true)?;
        restart::check_binary(&layout)?;
        restart::restart(&layout, &before)?;
        restart::healthy(&layout, &before)
    })();
    match applied {
        Ok(()) => {
            write_current(&layout, &revision)?;
            prune(&layout, &revision, previous.as_deref());
            outcome(&layout, &revision, "applied", None)?;
            println!("Installed {revision}; the scheduler and the worker run on it");
            Ok(())
        }
        Err(error) => {
            let reason = format!("{error:#}");
            match back(&layout, &before) {
                Ok(()) => {
                    outcome(&layout, &revision, "rolled_back", Some(&reason))?;
                    bail!("update_failed: {reason}; the previous install is back")
                }
                Err(again) => {
                    outcome(&layout, &revision, "rollback_failed", Some(&reason))?;
                    bail!(
                        "update_failed: {reason}; returning to the previous install failed too: {again:#}"
                    )
                }
            }
        }
    }
}

/// What the last apply or rollback in this install did.
pub(crate) fn last(layout: &layout::Layout) -> Option<Outcome> {
    serde_json::from_slice(&std::fs::read(layout.releases.join(LAST)).ok()?).ok()
}

/// Returns to what the last apply replaced, as after a failed health check:
/// a rollout rolls every worker back when one fails.
pub(super) fn rollback(config: Option<PathBuf>) -> Result<()> {
    let layout = layout::Layout::new()?;
    ensure!(
        layout.releases.join(ROLLBACK).join(ABSENT).is_file(),
        "No update to roll back"
    );
    let before = restart::before(config.as_deref())?;
    let revision = read_current(&layout).unwrap_or_default();
    back(&layout, &before)?;
    outcome(&layout, &revision, "rolled_back", None)?;
    println!("The previous install is back");
    Ok(())
}

/// The release checked before anything is unpacked: its publisher trusted,
/// its signature, its platform, its paths, and its archive's digest.
fn check(folder: &Path, keys: &[String], own: bool) -> Result<(Release, PathBuf)> {
    let refuse = |why: String| anyhow::anyhow!("{RELEASE_REFUSED}: {why}");
    let path = folder.join(MANIFEST);
    let file = std::fs::File::open(&path).with_context(|| format!("Open {}", path.display()))?;
    let mut raw = Vec::new();
    use std::io::Read;
    file.take(MAX_MANIFEST + 1).read_to_end(&mut raw)?;
    ensure!(
        raw.len() as u64 <= MAX_MANIFEST,
        refuse("its manifest is too large".into())
    );
    let release: Release =
        serde_json::from_slice(&raw).map_err(|error| refuse(format!("its manifest: {error}")))?;
    let manifest = &release.manifest;
    let own = if own {
        Some(identity::public(&identity::key()?))
    } else {
        None
    };
    if own.as_ref() != Some(&manifest.publisher)
        && !keys.iter().any(|key| key == &manifest.publisher)
    {
        return Err(refuse(format!(
            "its publisher {} is not among [updates] release_keys",
            manifest.publisher
        )));
    }
    if !identity::verify(
        &manifest.publisher,
        &manifest.signed_bytes(),
        &release.signature,
    ) {
        return Err(refuse("its signature does not check".into()));
    }
    let platform = layout::platform();
    if manifest.triple != platform {
        return Err(refuse(format!(
            "it is for {}, this is {platform}",
            manifest.triple
        )));
    }
    if !manifest.revision.as_deref().is_some_and(valid_revision) {
        return Err(refuse("its revision names no folder".into()));
    }
    if manifest.files.len() > MAX_FILES {
        return Err(refuse("it holds too many files".into()));
    }
    let entries = layout::entries();
    let mut seen = BTreeSet::new();
    for file in &manifest.files {
        if layout::unit_of(&entries, &file.path).is_none() || !seen.insert(file.path.as_str()) {
            return Err(refuse(format!(
                "{:?} is no path a release may hold",
                file.path
            )));
        }
        if file.mode & !MODES != 0 {
            return Err(refuse(format!(
                "{:?} asks for mode {:o}",
                file.path, file.mode
            )));
        }
    }
    if !manifest
        .files
        .iter()
        .any(|file| file.path == "bin/vendetta")
    {
        return Err(refuse("it carries no bin/vendetta".into()));
    }
    let archive = folder.join(ARCHIVE);
    let (digest, _) = super::sha256_file(&archive)?;
    if digest != manifest.archive_sha256 {
        return Err(refuse("its archive's digest does not match".into()));
    }
    Ok((release, archive))
}

/// Unpacks into `releases/REVISION`, every file checked against the manifest.
fn unpack(
    layout: &layout::Layout,
    release: &Release,
    archive: &Path,
    revision: &str,
) -> Result<PathBuf> {
    let incoming = layout
        .releases
        .join(format!(".incoming.{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&incoming);
    std::fs::create_dir(&incoming)?;
    let result = (|| -> Result<()> {
        let status = std::process::Command::new("tar")
            .arg("-xzf")
            .arg(archive)
            .arg("-C")
            .arg(&incoming)
            .arg("--no-same-owner")
            .status()
            .context("Run tar")?;
        ensure!(status.success(), "tar could not unpack the release");
        let mut found = Vec::new();
        files_in(&incoming, "", &mut found)?;
        let expected: BTreeSet<&str> = release
            .manifest
            .files
            .iter()
            .map(|file| file.path.as_str())
            .collect();
        let found: BTreeSet<&str> = found.iter().map(String::as_str).collect();
        ensure!(
            found == expected,
            "{RELEASE_REFUSED}: its archive holds other files than its manifest"
        );
        use std::os::unix::fs::PermissionsExt;
        for file in &release.manifest.files {
            let path = incoming.join(&file.path);
            let (digest, size) = super::sha256_file(&path)?;
            ensure!(
                digest == file.sha256 && size == file.size,
                "{RELEASE_REFUSED}: {} does not match its manifest",
                file.path
            );
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(file.mode))?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        let _ = std::fs::remove_dir_all(&incoming);
        return Err(error);
    }
    let unpacked = layout.releases.join(revision);
    if unpacked.exists() {
        std::fs::remove_dir_all(&unpacked)?;
    }
    std::fs::rename(&incoming, &unpacked)?;
    Ok(unpacked)
}

/// Every regular file under `folder`, relative; anything else refuses.
fn files_in(folder: &Path, prefix: &str, files: &mut Vec<String>) -> Result<()> {
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name
            .to_str()
            .context("A release's file name is not UTF-8")?;
        let path = if prefix.is_empty() {
            name.to_owned()
        } else {
            format!("{prefix}/{name}")
        };
        let kind = entry.file_type()?;
        if kind.is_dir() {
            files_in(&entry.path(), &path, files)?;
        } else if kind.is_file() {
            files.push(path);
        } else {
            bail!("{RELEASE_REFUSED}: {path} is neither a file nor a folder");
        }
        ensure!(
            files.len() <= MAX_FILES,
            "{RELEASE_REFUSED}: too many files"
        );
    }
    Ok(())
}

/// The release's units in the order the list places them, then any it does
/// not know.
fn units_of(release: &Release) -> Result<Vec<layout::Entry>> {
    let entries = layout::entries();
    let mut units: Vec<layout::Entry> = Vec::new();
    for file in &release.manifest.files {
        let unit = layout::unit_of(&entries, &file.path).context("checked")?;
        if !units.iter().any(|known| known.unit == unit.unit) {
            units.push(unit);
        }
    }
    let rank = |unit: &layout::Entry| {
        entries
            .iter()
            .position(|entry| entry.unit == unit.unit)
            .unwrap_or(usize::MAX)
    };
    units.sort_by_key(rank);
    Ok(units)
}

/// Keeps in `releases/NAME` what each unit replaces, and which it adds, for a
/// rollback. A unit already the same as the release's is left out: on a
/// host whose coordinator shares the install, the coordinator placed it
/// first and keeps what it replaced.
fn snapshot(
    layout: &layout::Layout,
    name: &str,
    source: &Path,
    units: &[layout::Entry],
    previous: Option<String>,
) -> Result<()> {
    let rollback = layout.releases.join(name);
    let staging = layout
        .releases
        .join(format!("{name}.{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir(&staging)?;
    let mut absent = Absent {
        previous,
        units: Vec::new(),
    };
    for unit in units {
        let target = layout.target(&unit.unit);
        if std::fs::symlink_metadata(&target).is_err() {
            absent.units.push(unit.unit.clone());
            continue;
        }
        if same(&target, &source.join(&unit.unit))? {
            continue;
        }
        copy_unit(&target, &staging.join(&unit.unit), unit.folder)?;
    }
    std::fs::write(staging.join(ABSENT), serde_json::to_vec(&absent)?)?;
    if rollback.exists() {
        std::fs::remove_dir_all(&rollback)?;
    }
    std::fs::rename(&staging, &rollback)?;
    Ok(())
}

/// Returns to the snapshot, then restarts and checks again.
fn back(layout: &layout::Layout, before: &restart::Before) -> Result<()> {
    restore(layout, ROLLBACK, true)?;
    restart::restart(layout, before)?;
    restart::healthy(layout, before)
}

/// Places what the snapshot `releases/NAME` kept back.
fn restore(layout: &layout::Layout, name: &str, installs: bool) -> Result<()> {
    let rollback = layout.releases.join(name);
    let absent: Absent = serde_json::from_slice(&std::fs::read(rollback.join(ABSENT))?)?;
    let entries = layout::entries();
    let mut units = Vec::new();
    for entry in &entries {
        if rollback.join(&entry.unit).exists() {
            units.push(entry.clone());
        }
    }
    // Units a newer list knew: whatever else the snapshot holds in bin.
    if let Ok(names) = std::fs::read_dir(rollback.join("bin")) {
        for name in names.flatten() {
            let unit = format!("bin/{}", name.file_name().to_string_lossy());
            if !units.iter().any(|known| known.unit == unit)
                && let Some(entry) = layout::unit_of(&entries, &unit)
            {
                units.push(entry);
            }
        }
    }
    place(layout, &rollback, &units, &absent.units, installs)?;
    match &absent.previous {
        Some(previous) => write_current(layout, previous)?,
        None => {
            let _ = std::fs::remove_file(layout.releases.join(CURRENT));
        }
    }
    Ok(())
}

/// Places each unit from `source` (a tree of units), then removes `remove`.
fn place(
    layout: &layout::Layout,
    source: &Path,
    units: &[layout::Entry],
    remove: &[String],
    installs: bool,
) -> Result<()> {
    std::fs::create_dir_all(&layout.bin)?;
    for unit in units {
        let target = layout.target(&unit.unit);
        let from = source.join(&unit.unit);
        if unit.folder {
            replace_folder(&from, &target)?;
        } else {
            replace_file(&from, &target)?;
            if unit.unit == "bin/vendetta" {
                let vt = layout.bin.join("vt");
                if std::fs::symlink_metadata(&vt).is_err() {
                    std::os::unix::fs::symlink("vendetta", &vt)?;
                }
            }
            if unit.install && installs {
                // As install.sh: a provider that is missing never stops the rest.
                match std::process::Command::new(&target)
                    .arg("install")
                    .stdin(std::process::Stdio::null())
                    .status()
                {
                    Ok(status) if status.success() => {}
                    _ => eprintln!(
                        "Skipped `{} install`; rerun it once its provider is installed",
                        target.display()
                    ),
                }
            }
        }
    }
    for unit in remove {
        let target = layout.target(unit);
        if target.is_dir() {
            std::fs::remove_dir_all(&target)?;
        } else if std::fs::symlink_metadata(&target).is_ok() {
            std::fs::remove_file(&target)?;
        }
    }
    Ok(())
}

/// Copied beside it, then renamed over it: a running program keeps its file.
fn replace_file(from: &Path, target: &Path) -> Result<()> {
    let name = target.file_name().context("A unit has a name")?;
    let temporary = target.with_file_name(format!(
        ".{}.update.{}",
        name.to_string_lossy(),
        std::process::id()
    ));
    let _ = std::fs::remove_file(&temporary);
    std::fs::copy(from, &temporary).with_context(|| format!("Copy {}", from.display()))?;
    if let Err(error) = std::fs::rename(&temporary, target) {
        let _ = std::fs::remove_file(&temporary);
        return Err(error).with_context(|| format!("Replace {}", target.display()));
    }
    Ok(())
}

/// The new folder copied beside it, then swapped in, as install.sh does.
fn replace_folder(from: &Path, target: &Path) -> Result<()> {
    let name = target.file_name().context("A unit has a name")?;
    let parent = target.parent().context("A unit has a folder")?;
    std::fs::create_dir_all(parent)?;
    let staging = parent.join(format!(
        ".{}.update.{}",
        name.to_string_lossy(),
        std::process::id()
    ));
    let old = parent.join(format!(
        ".{}.old.{}",
        name.to_string_lossy(),
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&staging);
    let _ = std::fs::remove_dir_all(&old);
    copy_unit(from, &staging, true)?;
    if target.exists() {
        std::fs::rename(target, &old)?;
    }
    std::fs::rename(&staging, target)?;
    let _ = std::fs::remove_dir_all(&old);
    Ok(())
}

/// A file with its mode, or a folder of files and folders.
fn copy_unit(from: &Path, to: &Path, folder: bool) -> Result<()> {
    std::fs::create_dir_all(to.parent().context("A unit has a folder")?)?;
    if !folder {
        std::fs::copy(from, to).with_context(|| format!("Copy {}", from.display()))?;
        return Ok(());
    }
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            copy_unit(&entry.path(), &target, true)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

fn read_current(layout: &layout::Layout) -> Option<String> {
    std::fs::read_to_string(layout.releases.join(CURRENT))
        .ok()
        .map(|text| text.trim().to_owned())
        .filter(|revision| valid_revision(revision))
}

fn write_current(layout: &layout::Layout, revision: &str) -> Result<()> {
    vendetta_protocol::write_atomic(
        &layout
            .releases
            .join(format!(".{CURRENT}.{}", std::process::id())),
        &layout.releases.join(CURRENT),
        format!("{revision}\n").as_bytes(),
        vendetta_protocol::Atomic::PRIVATE,
    )
}

fn outcome(
    layout: &layout::Layout,
    revision: &str,
    state: &str,
    error: Option<&str>,
) -> Result<()> {
    let outcome = Outcome {
        revision: revision.to_owned(),
        state: state.to_owned(),
        error: error.map(str::to_owned),
        sandboxes: None,
    };
    save(layout, &outcome)
}

/// The worker is healthy on the release just applied: its sandboxes follow,
/// started now and, with `wait`, followed to their end; what they did is
/// kept with the apply's outcome.
pub(super) fn sandboxes_after(wait: bool) -> Result<super::sandboxes::Sandboxes> {
    let layout = layout::Layout::new()?;
    let sandboxes = super::sandboxes::update_sandboxes(wait);
    if let Some(mut outcome) = last(&layout) {
        outcome.sandboxes = Some(sandboxes.clone());
        save(&layout, &outcome)?;
    }
    Ok(sandboxes)
}

fn save(layout: &layout::Layout, outcome: &Outcome) -> Result<()> {
    vendetta_protocol::write_atomic(
        &layout
            .releases
            .join(format!(".{LAST}.{}", std::process::id())),
        &layout.releases.join(LAST),
        &serde_json::to_vec(outcome)?,
        vendetta_protocol::Atomic::PRIVATE,
    )
}

/// Keeps the current release and the one before it; removes older ones.
fn prune(layout: &layout::Layout, current: &str, previous: Option<&str>) {
    let Ok(entries) = std::fs::read_dir(&layout.releases) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name == current || Some(name.as_str()) == previous {
            continue;
        }
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Whether the installed unit at `target` has the same files as `source`.
fn same(target: &Path, source: &Path) -> Result<bool> {
    if target.is_dir() != source.is_dir() {
        return Ok(false);
    }
    if !target.is_dir() {
        return Ok(target.is_file() && super::sha256_file(target)? == super::sha256_file(source)?);
    }
    let (mut ours, mut theirs) = (Vec::new(), Vec::new());
    if files_in(target, "", &mut ours).is_err() {
        return Ok(false);
    }
    files_in(source, "", &mut theirs)?;
    ours.sort();
    theirs.sort();
    if ours != theirs {
        return Ok(false);
    }
    for path in &ours {
        if super::sha256_file(&target.join(path))? != super::sha256_file(&source.join(path))? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Where a coordinator keeps what its own update replaced.
const COORDINATOR_ROLLBACK: &str = ".rollback-coordinator";

/// A coordinator's own update: the release in `folder` checked against the
/// keys of its enrolled workers, unpacked, and placed in its install (no
/// harness installs: a coordinator runs no agents). It restarts itself after.
pub(crate) fn coordinator_place(folder: &Path, keys: &[String]) -> Result<()> {
    let layout = layout::Layout::new()?;
    let (release, archive) = check(folder, keys, false)?;
    let revision = release.manifest.revision.clone().expect("checked");
    std::fs::create_dir_all(&layout.releases)?;
    let unpacked = unpack(&layout, &release, &archive, &revision)?;
    let units = units_of(&release)?;
    snapshot(
        &layout,
        COORDINATOR_ROLLBACK,
        &unpacked,
        &units,
        read_current(&layout),
    )?;
    place(&layout, &unpacked, &units, &[], false)?;
    restart::check_binary(&layout)?;
    write_current(&layout, &revision)
}

/// A coordinator's own rollback: what its update replaced, placed back.
pub(crate) fn coordinator_restore() -> Result<()> {
    let layout = layout::Layout::new()?;
    if layout
        .releases
        .join(COORDINATOR_ROLLBACK)
        .join(ABSENT)
        .is_file()
    {
        restore(&layout, COORDINATOR_ROLLBACK, false)?;
    }
    Ok(())
}
