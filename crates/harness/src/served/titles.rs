//! Conversation titles: from a title index the harness keeps beside its
//! transcripts, read incrementally, or from the transcript's own metadata.

use super::Kit;
use crate::wire::{TitleQuery, Titles};
use anyhow::Result;
use serde::Deserialize;
use std::{
    collections::HashMap,
    fs::File,
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::Mutex,
};

/// A title index as read so far: each conversation's name by its id.
#[derive(Default)]
pub struct TitleIndex {
    offset: u64,
    names: HashMap<String, String>,
}

#[derive(Deserialize)]
struct Entry {
    id: String,
    thread_name: String,
}

impl TitleIndex {
    pub fn refresh(&mut self, path: &Path) -> std::io::Result<()> {
        let mut file = File::open(path)?;
        if file.metadata()?.len() < self.offset {
            self.offset = 0;
            self.names.clear();
        }
        file.seek(SeekFrom::Start(self.offset))?;
        let mut reader = BufReader::new(file.take(8 * 1024 * 1024));
        let mut line = Vec::new();
        while reader.read_until(b'\n', &mut line)? > 0 {
            // Don't consume an entry that Codex is still writing.
            if !line.ends_with(b"\n") {
                break;
            }
            self.offset += line.len() as u64;
            if let Ok(entry) = serde_json::from_slice::<Entry>(&line) {
                self.names.insert(
                    entry.id,
                    entry
                        .thread_name
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" "),
                );
            }
            line.clear();
        }
        Ok(())
    }

    pub fn get(&self, id: &str) -> Option<&str> {
        self.names
            .get(id)
            .map(String::as_str)
            .filter(|s| !s.is_empty())
    }
}

/// The titles of `sessions`, each read only after its transcript's header is
/// verified as that conversation's; the indexes read are kept in `indexes`
/// and read on from where they ended.
pub(super) fn titles(
    kit: &Kit,
    indexes: &Mutex<HashMap<PathBuf, TitleIndex>>,
    sessions: &[TitleQuery],
) -> Result<Titles> {
    let mut found = Titles::default();
    let mut indexes = indexes
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    for query in sessions {
        let Some(path) = kit.open_transcript(&query.path) else {
            continue;
        };
        let (title, index) = title(kit, &mut indexes, &path, &query.session_id);
        // A transcript other than the open file names its title elsewhere:
        // its change asks again.
        let index = index.or_else(|| (path != query.path).then(|| path.clone()));
        if let Some(index) = index.filter(|index| !found.watch.contains(index)) {
            found.watch.push(index);
        }
        if let Some(title) = title {
            found.titles.insert(query.session_id.clone(), title);
        }
    }
    Ok(found)
}

/// Read only title metadata, after verifying the exact conversation on the
/// same open file, and the index it came from, if any.
fn title(
    kit: &Kit,
    indexes: &mut HashMap<PathBuf, TitleIndex>,
    path: &Path,
    id: &str,
) -> (Option<String>, Option<PathBuf>) {
    if !crate::safe_session_id(id) {
        return (None, None);
    }
    let Some(mut file) = File::open(path)
        .ok()
        .filter(|file| file.metadata().is_ok_and(|metadata| metadata.is_file()))
    else {
        return (None, None);
    };
    if kit.session_metadata_file(&mut file, id).is_none() {
        return (None, None);
    }
    let (title, index) = match kit.title_index(Some(path)) {
        Some(index) => {
            let read = indexes.entry(index.clone()).or_default();
            let title = read
                .refresh(&index)
                .ok()
                .and_then(|()| read.get(id))
                .map(|title| title.trim().to_owned());
            (title, Some(index))
        }
        None => (kit.conversation_title(&mut file, id), None),
    };
    let title = title.filter(|title| {
        !title.is_empty() && title.len() <= 4096 && !title.chars().any(char::is_control)
    });
    (title, index)
}
