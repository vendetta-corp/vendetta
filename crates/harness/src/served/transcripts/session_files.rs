//! The files a conversation needs to go on elsewhere: its transcript, and what its harness names
//! beside it. Regular files only: a link may lead to what is not the conversation's.

use super::super::Kit;
use crate::plugin::SessionState;
use crate::wire::{ProjectFiles, ProjectRef, SessionFile, SessionFiles, SessionRef};
use anyhow::{Result, ensure};
use std::{
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

/// The most files one conversation has here; the transcript is the first.
const MAX_FILES: usize = 20_000;

pub(crate) fn session_files(provider: &Kit, session: &SessionRef) -> Result<Option<SessionFiles>> {
    let id = &session.session_id;
    ensure!(
        !id.is_empty(),
        "invalid: session files need an exact session ID"
    );
    let Some(transcript) = provider.resolve(id, session.hint.as_deref())? else {
        return Ok(None);
    };
    let (root, beside) = provider.session_files(&transcript, id);
    let mut found = SessionFiles::default();
    add(&root, &transcript, &mut found);
    for path in beside {
        add(&root, &path, &mut found);
    }
    if let Some(SessionState { state, file }) = provider.session_state(&transcript, id) {
        let there = file.and_then(|file| Some((fs::symlink_metadata(&file).ok()?, file)));
        match there.filter(|(metadata, _)| metadata.is_file()) {
            Some((metadata, path)) => found.files.push(listed(&state.name, path, &metadata)),
            None => found.left_out += 1,
        }
        let roots = provider.session_roots(std::env::home_dir().as_deref());
        found.state_path = (roots.iter())
            .find(|root| transcript.starts_with(root))
            .or(roots.first())
            .and_then(|root| provider.session_place(root, Path::new(&state.name), id));
        found.state = Some(state);
    }
    Ok(Some(found))
}

fn listed(name: &str, path: PathBuf, metadata: &fs::Metadata) -> SessionFile {
    SessionFile {
        name: name.to_owned(),
        size: metadata.len(),
        modified: metadata.mtime() * 1_000_000_000 + metadata.mtime_nsec(),
        path,
    }
}

/// What is in the folder a project's conversations share; none where there is no such folder.
pub(crate) fn project_files(provider: &Kit, project: &ProjectRef) -> Option<ProjectFiles> {
    let folder = provider.project_folder(&project.transcript, &project.project)?;
    // A link may lead to what is another's.
    if !fs::symlink_metadata(&folder).is_ok_and(|found| found.is_dir()) {
        return None;
    }
    let mut files = SessionFiles::default();
    add(&folder, &folder, &mut files);
    Some(ProjectFiles { folder, files })
}

/// Adds the file `path`, or all in that folder. What went meanwhile is left out, and what cannot be
/// read is counted.
fn add(root: &Path, path: &Path, found: &mut SessionFiles) {
    let mut paths = vec![path.to_owned()];
    let failed = |error: &io::Error| u64::from(error.kind() != io::ErrorKind::NotFound);
    while let Some(path) = paths.pop() {
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) => {
                found.left_out += failed(&error);
                continue;
            }
        };
        if metadata.is_dir() {
            let entries = match fs::read_dir(&path) {
                Ok(entries) => entries,
                Err(error) => {
                    found.left_out += failed(&error);
                    continue;
                }
            };
            for entry in entries {
                match entry {
                    Ok(entry) => paths.push(entry.path()),
                    Err(error) => {
                        found.left_out += failed(&error);
                        break;
                    }
                }
            }
        } else if metadata.is_file() {
            match path.strip_prefix(root).ok().and_then(Path::to_str) {
                Some(name) if found.files.len() < MAX_FILES => {
                    let file = listed(name, path.clone(), &metadata);
                    found.files.push(file);
                }
                _ => found.left_out += 1,
            }
        }
    }
}
