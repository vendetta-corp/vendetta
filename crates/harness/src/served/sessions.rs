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
/// names: `hint` when its header is `id`'s. Without one, or once it is gone
/// (Claude moves a transcript as its session enters a worktree), the one file
/// under the session roots that is.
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
    let home = vendetta_protocol_rt::dirs::var_os("HOME").map(PathBuf::from);
    let roots = || kit.plugin.session_roots(home.as_deref());
    if let Some(path) = hint {
        ensure!(
            path.is_absolute() && !path.to_string_lossy().chars().any(char::is_control),
            "Transcript path is not safe"
        );
        // A path from before sandboxes' rename names the file it moved to.
        let path = PathBuf::from(crate::renamed(&path.to_string_lossy()));
        let path = match fs::canonicalize(path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if let Some(found) = find_moved(kit, &roots(), id)? {
                    return Ok(Some(found));
                }
                Err(error)
            }
            path => path,
        }
        .context("Transcript file is unavailable")?;
        ensure!(path.is_file(), "Transcript file is unavailable");
        let (_, cwd) = session_metadata(kit, &path, id)
            .context("Transcript header does not match this conversation")?;
        return Ok(Some((path, cwd)));
    }
    find(kit, &roots(), id)
}

/// How many moved transcripts are remembered.
const MOVED: usize = 4096;

/// [`find`], but first where it was found before, while that still is
/// conversation `id`'s.
fn find_moved(kit: &Kit, roots: &[PathBuf], id: &str) -> Result<Option<(PathBuf, String)>> {
    let moved = || {
        kit.moved
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    let known = moved().get(id).cloned();
    if let Some(path) = known
        && let Some((_, cwd)) = session_metadata(kit, &path, id)
    {
        return Ok(Some((path, cwd)));
    }
    let found = find(kit, roots, id)?;
    let mut moved = moved();
    moved.remove(id);
    if let Some((path, _)) = &found {
        if moved.len() >= MOVED {
            moved.clear();
        }
        moved.insert(id.to_owned(), path.clone());
    }
    Ok(found)
}

/// The environment of process `pid`, `NAME=value` each, unless it can't be read whole.
pub(super) fn environment(pid: u32) -> Option<Vec<String>> {
    let environment = vendetta_protocol_rt::process::environment(pid).filter(|environment| {
        !environment.is_empty()
            && environment.len() < vendetta_protocol_rt::process::MAX_ENVIRONMENT
    })?;
    let entries = environment.split(|byte| *byte == 0);
    Some(
        entries
            .filter_map(|entry| std::str::from_utf8(entry).ok())
            .map(str::to_owned)
            .collect(),
    )
}

/// Whether nothing of conversation `id` is saved where `pid`, a live process
/// that ran it, or this harness keeps sessions.
pub(super) fn unsaved_by(kit: &Kit, id: &str, pid: u32) -> Result<bool> {
    let assignments = environment(pid).context("The process's environment is unreadable")?;
    let own = kit
        .plugin
        .process_session_roots(&assignments)
        .context("The process's session folders are unknown")?;
    let home = vendetta_protocol_rt::dirs::var_os("HOME").map(PathBuf::from);
    let mut roots = kit.plugin.session_roots(home.as_deref());
    roots.extend(own);
    roots.sort();
    roots.dedup();
    absent(kit, &roots, id)
}

/// Whether no file under `roots` is named for conversation `id`, every folder
/// of them read whole: a transcript the header check passes over, as one cut
/// short or with a long first message, is still a saved one. An error wherever
/// that can't be told.
pub fn no_session(plugin: &'static dyn crate::Plugin, roots: &[PathBuf], id: &str) -> Result<bool> {
    absent(&super::Served::new(plugin).kit, roots, id)
}

fn absent(kit: &Kit, roots: &[PathBuf], id: &str) -> Result<bool> {
    let Some(layout) = kit
        .plugin
        .session_layout(id)
        .filter(|_| kit.capabilities.transcripts)
    else {
        bail!("unsupported: {} keeps no transcripts", kit.id);
    };
    ensure_session_id(kit, id)?;
    ensure!(!roots.is_empty(), "No session folders to search");
    let mut pending: Vec<_> = roots.iter().map(|root| (root.clone(), 0)).collect();
    let mut remaining = 50_000usize;
    while let Some((directory, depth)) = pending.pop() {
        for file in fs::read_dir(directory).context("A session folder is unreadable")? {
            let file = file.context("A session folder is unreadable")?;
            ensure!(remaining > 0, "Too many session files to search");
            remaining -= 1;
            let name = file.file_name();
            if name.to_str().is_some_and(|name| layout.matches_file(name)) {
                return Ok(false);
            }
            // A linked folder is searched too; a link to nothing is doubt.
            let kind = file.file_type()?;
            let folder = if kind.is_symlink() {
                fs::metadata(file.path())?.is_dir()
            } else {
                kind.is_dir()
            };
            if folder && layout.descends(depth, &name) {
                pending.push((file.path(), depth + 1));
            }
        }
    }
    Ok(true)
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
