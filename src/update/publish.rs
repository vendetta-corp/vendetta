//! `vendetta release publish`: this install packed as a release
//! (docs/protocol.md, "Rollouts"): every unit of `integrations/binaries.txt`
//! it holds, in one archive, with a manifest its identity key signs.

use super::layout;
use crate::worker::identity;
use anyhow::{Context, Result, bail, ensure};
use std::path::{Path, PathBuf};
use vendetta_protocol::BuildInfo;
use vendetta_protocol::rpc::coordinator::{Release, ReleaseFile, ReleaseManifest};

pub(super) const MANIFEST: &str = "release.json";
pub(super) const ARCHIVE: &str = "files.tar.gz";
/// The most files one release carries.
pub(super) const MAX_FILES: usize = 20_000;

/// A revision names a release's folder: a commit, or what `--revision` gave.
pub(crate) fn valid_revision(revision: &str) -> bool {
    (1..=64).contains(&revision.len())
        && revision
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
        && !revision.starts_with('.')
}

/// Packs the install into `to/REVISION-PLATFORM` and answers that folder.
pub(super) fn publish(to: &Path, revision: Option<String>) -> Result<PathBuf> {
    let layout = layout::Layout::new()?;
    let vendetta = layout.bin.join("vendetta");
    ensure!(
        vendetta.is_file(),
        "{} is not installed: nothing to publish",
        vendetta.display()
    );
    let build = describe(&vendetta)?;
    let revision = match (build.revision.clone(), revision) {
        (_, Some(revision)) => revision,
        (Some(revision), None) => revision,
        (None, None) => bail!(
            "{} was not built by install.sh from a clean checkout; name its revision with --revision",
            vendetta.display()
        ),
    };
    ensure!(
        valid_revision(&revision),
        "A revision is 1 to 64 letters, digits, and . _ -"
    );
    let platform = layout::platform();
    let files = gather(&layout)?;
    std::fs::create_dir_all(to).with_context(|| format!("Make {}", to.display()))?;
    let name = format!("{revision}-{platform}");
    let destination = to.join(&name);
    ensure!(
        !destination.exists(),
        "{} is already published",
        destination.display()
    );
    let staging = to.join(format!(".{name}.{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir(&staging)?;
    let result = (|| -> Result<()> {
        let tree = staging.join("tree");
        let mut listed = Vec::new();
        for (path, source) in &files {
            let target = tree.join(path);
            std::fs::create_dir_all(target.parent().expect("a file's folder"))?;
            std::fs::copy(source, &target).with_context(|| format!("Copy {}", source.display()))?;
            listed.push(path.clone());
        }
        let list = staging.join("files.txt");
        std::fs::write(&list, listed.join("\n") + "\n")?;
        let archive = staging.join(ARCHIVE);
        let status = std::process::Command::new("tar")
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(&tree)
            .arg("-T")
            .arg(&list)
            .status()
            .context("Run tar")?;
        ensure!(status.success(), "tar could not pack the release");
        let mut manifest_files = Vec::new();
        for (path, source) in &files {
            let (sha256, size) = super::sha256_file(&tree.join(path))?;
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(source)?.permissions().mode() & 0o777;
            manifest_files.push(ReleaseFile {
                path: path.clone(),
                sha256,
                mode,
                size,
            });
        }
        let key = identity::key()?;
        let manifest = ReleaseManifest {
            version: build.version.clone(),
            revision: Some(revision.clone()),
            build: build.build.clone(),
            triple: platform.clone(),
            files: manifest_files,
            archive_sha256: super::sha256_file(&archive)?.0,
            published_ms: super::now_ms(),
            publisher: identity::public(&key),
        };
        let signature = identity::sign(&key, &manifest.signed_bytes());
        let release = Release {
            manifest,
            signature,
        };
        std::fs::write(staging.join(MANIFEST), serde_json::to_vec_pretty(&release)?)?;
        std::fs::remove_dir_all(&tree)?;
        std::fs::remove_file(&list)?;
        std::fs::rename(&staging, &destination)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    result?;
    Ok(destination)
}

/// What the installed `vendetta` is, as it says itself.
fn describe(vendetta: &Path) -> Result<BuildInfo> {
    let output = std::process::Command::new(vendetta)
        .args(["release", "describe"])
        .stdin(std::process::Stdio::null())
        .output()
        .with_context(|| format!("Run {}", vendetta.display()))?;
    ensure!(
        output.status.success(),
        "{} could not describe itself: {}",
        vendetta.display(),
        String::from_utf8_lossy(&output.stderr).trim()
    );
    serde_json::from_slice(&output.stdout)
        .with_context(|| format!("{} described itself unreadably", vendetta.display()))
}

/// Every file of the install's units, as `(release path, where it is)`.
fn gather(layout: &layout::Layout) -> Result<Vec<(String, PathBuf)>> {
    let mut files = Vec::new();
    for entry in layout::entries() {
        let target = layout.target(&entry.unit);
        if entry.folder {
            if target.is_dir() {
                walk(&target, &entry.unit, &mut files)?;
            }
        } else if target.is_file() {
            files.push((entry.unit.clone(), target));
        }
    }
    ensure!(
        files.len() <= MAX_FILES,
        "The install holds over {MAX_FILES} files"
    );
    Ok(files)
}

fn walk(folder: &Path, unit: &str, files: &mut Vec<(String, PathBuf)>) -> Result<()> {
    let mut entries = std::fs::read_dir(folder)?.collect::<std::io::Result<Vec<_>>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let name = entry.file_name();
        let name = name
            .to_str()
            .with_context(|| format!("{} is not UTF-8", entry.path().display()))?;
        let path = format!("{unit}/{name}");
        let kind = entry.file_type()?;
        if kind.is_dir() {
            walk(&entry.path(), &path, files)?;
        } else if kind.is_file() {
            files.push((path, entry.path()));
        } else {
            bail!("{} is neither a file nor a folder", entry.path().display());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn revisions_name_a_folder() {
        for revision in ["4e932e4d", "v1.2.3", "test-good_1"] {
            assert!(super::valid_revision(revision), "{revision}");
        }
        for revision in ["", ".hidden", "a/b", "..", "x y", &"a".repeat(65)] {
            assert!(!super::valid_revision(revision), "{revision}");
        }
    }
}
