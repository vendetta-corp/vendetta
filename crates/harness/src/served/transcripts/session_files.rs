//! The files a conversation needs to go on elsewhere: its transcript, and what its harness names
//! beside it. Regular files only: a link may lead to what is not the conversation's.

use super::super::Kit;
use crate::wire::{SessionFile, SessionRef};
use anyhow::{Result, ensure};
use std::{fs, io, os::unix::fs::MetadataExt, path::Path};

/// The most files one conversation has here; the transcript is the first.
const MAX_FILES: usize = 20_000;

pub(crate) fn session_files(
    provider: &Kit,
    session: &SessionRef,
) -> Result<Option<Vec<SessionFile>>> {
    let id = &session.session_id;
    ensure!(
        !id.is_empty(),
        "invalid: session files need an exact session ID"
    );
    let Some(transcript) = provider.resolve(id, session.hint.as_deref())? else {
        return Ok(None);
    };
    let (root, beside) = provider.session_files(&transcript, id);
    let mut found = Vec::new();
    add(&root, &transcript, &mut found)?;
    for path in beside {
        add(&root, &path, &mut found)?;
    }
    Ok(Some(found))
}

/// Adds the file `path`, or all in that folder. What went meanwhile is left out.
fn add(root: &Path, path: &Path, found: &mut Vec<SessionFile>) -> Result<()> {
    let mut paths = vec![path.to_owned()];
    while let Some(path) = paths.pop() {
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        if metadata.is_dir() {
            match fs::read_dir(&path) {
                Ok(entries) => {
                    for entry in entries {
                        paths.push(entry?.path());
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        } else if metadata.is_file()
            && found.len() < MAX_FILES
            && let Some(name) = path.strip_prefix(root).ok().and_then(Path::to_str)
        {
            found.push(SessionFile {
                name: name.to_owned(),
                size: metadata.len(),
                modified: metadata.mtime() * 1_000_000_000 + metadata.mtime_nsec(),
                path,
            });
        }
    }
    Ok(())
}
