//! Finding a conversation's transcript: by the path the worker last knew,
//! else under the harness's session roots, always by its header.

use super::Kit;
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// A transcript may be unsafe to name even when its text is a valid ID.
pub(super) fn ensure_session_id(kit: &Kit, id: &str) -> Result<()> {
    ensure!(crate::safe_session_id(id), "Unsafe session ID");
    ensure!(
        kit.plugin.valid_session_id(id),
        "Invalid {} session ID",
        kit.id
    );
    Ok(())
}

/// The saved ID and working directory the transcript at `path` names, when it
/// is conversation `id`'s.
pub(super) fn session_metadata(kit: &Kit, path: &Path, id: &str) -> Option<(String, String)> {
    crate::session_metadata(kit.plugin, path, id)
}

/// The transcript of conversation `id` and the working directory its header
/// names: `hint` when its header is `id`'s, else the one file under the
/// session roots that is.
pub(super) fn locate(
    kit: &Kit,
    id: &str,
    hint: Option<&Path>,
) -> Result<Option<(PathBuf, String)>> {
    ensure!(
        kit.capabilities.transcripts,
        "unsupported: {} keeps no transcripts",
        kit.id
    );
    ensure_session_id(kit, id)?;
    if let Some(path) = hint {
        ensure!(
            path.is_absolute() && !path.to_string_lossy().chars().any(char::is_control),
            "Transcript path is not safe"
        );
        // A path from before sandboxes' rename names the file it moved to.
        let path = PathBuf::from(crate::renamed(&path.to_string_lossy()));
        let path = fs::canonicalize(path).context("Transcript file is unavailable")?;
        ensure!(path.is_file(), "Transcript file is unavailable");
        let (_, cwd) = session_metadata(kit, &path, id)
            .context("Transcript header does not match this conversation")?;
        return Ok(Some((path, cwd)));
    }
    let home = vendetta_instance::var_os("HOME").map(PathBuf::from);
    find(kit, &kit.plugin.session_roots(home.as_deref()), id)
}

/// The one transcript under `roots` whose header is conversation `id`'s,
/// and the working directory it names.
pub fn find_session(
    plugin: &'static dyn crate::Plugin,
    roots: &[PathBuf],
    id: &str,
) -> Result<Option<(PathBuf, String)>> {
    find(&super::Served::new(plugin).kit, roots, id)
}

fn find(kit: &Kit, roots: &[PathBuf], id: &str) -> Result<Option<(PathBuf, String)>> {
    let Some(layout) = kit
        .plugin
        .session_layout(id)
        .filter(|_| kit.capabilities.transcripts)
    else {
        bail!("unsupported: {} keeps no transcripts", kit.id);
    };
    ensure_session_id(kit, id)?;
    let mut pending: Vec<_> = roots.iter().map(|root| (root.clone(), 0)).collect();
    let mut remaining = 50_000usize;
    let mut found: Option<(PathBuf, String)> = None;
    while let Some((directory, depth)) = pending.pop() {
        let Ok(files) = fs::read_dir(directory) else {
            continue;
        };
        for file in files.flatten() {
            ensure!(
                remaining > 0,
                "Too many session files to recover this history safely"
            );
            remaining -= 1;
            let Ok(kind) = file.file_type() else { continue };
            if kind.is_dir() && layout.descends(depth, &file.file_name()) {
                pending.push((file.path(), depth + 1));
            } else if kind.is_file()
                && file
                    .file_name()
                    .to_str()
                    .is_some_and(|name| layout.matches_file(name))
            {
                let Some((_, cwd)) = session_metadata(kit, &file.path(), id) else {
                    continue;
                };
                let path = fs::canonicalize(file.path())?;
                if let Some((previous, _)) = &found {
                    ensure!(
                        *previous == path,
                        "Multiple files match this exact conversation; cannot choose a saved session safely"
                    );
                } else {
                    found = Some((path, cwd));
                }
            }
        }
    }
    Ok(found)
}
