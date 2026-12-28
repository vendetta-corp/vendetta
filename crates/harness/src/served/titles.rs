//! Conversation titles: from a title index the harness keeps beside its
//! transcripts, read incrementally, from the transcript's own metadata, or
//! from the store of a harness that keeps no transcripts itself.

use super::Kit;
use crate::wire::{TitleQuery, Titles};
use anyhow::Result;
use serde::Deserialize;
use std::{
    collections::{BTreeSet, HashMap},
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

/// The most conversations whose place is remembered; past it all are found anew.
const LOCATED: usize = 1024;

/// The titles of `sessions`, each read only after its transcript's header is
/// verified as that conversation's; the indexes read are kept in `indexes`
/// and read on from where they ended. A conversation none of whose queries
/// names its transcript is found by its id, and its place kept in `located`.
pub(super) fn titles(
    kit: &Kit,
    indexes: &Mutex<HashMap<PathBuf, TitleIndex>>,
    located: &Mutex<HashMap<String, PathBuf>>,
    sessions: &[TitleQuery],
) -> Result<Titles> {
    let mut found = Titles::default();
    let mut indexes = indexes
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut unread: BTreeSet<&str> = BTreeSet::new();
    let mut read: BTreeSet<&str> = BTreeSet::new();
    let mut take = |id: &str, (title, watch): (Option<String>, Vec<PathBuf>)| {
        for file in watch {
            if !found.watch.contains(&file) {
                found.watch.push(file);
            }
        }
        if let Some(title) = title {
            found.titles.insert(id.to_owned(), title);
        }
    };
    for query in sessions {
        let id = query.session_id.as_str();
        let answer = query
            .path
            .as_deref()
            .filter(|_| kit.capabilities.transcripts)
            .and_then(|path| kit.open_transcript(path))
            .and_then(|path| title(kit, &mut indexes, &path, id));
        match answer {
            Some(answer) => {
                read.insert(id);
                take(id, answer);
            }
            None => {
                unread.insert(id);
            }
        }
    }
    for id in unread.difference(&read) {
        if !crate::safe_session_id(id) || !kit.valid_session_id(id) {
            continue;
        }
        if !kit.capabilities.transcripts || kit.capabilities.plugin_transcripts {
            take(
                id,
                (kit.stored_title(id).and_then(clean), kit.title_files()),
            );
        } else if let Some(answer) =
            locate(kit, located, id).and_then(|path| title(kit, &mut indexes, &path, id))
        {
            take(id, answer);
        }
    }
    Ok(found)
}

/// Conversation `id`'s transcript: where it was last found, while it is
/// still there, else found under the harness's session roots.
fn locate(kit: &Kit, located: &Mutex<HashMap<String, PathBuf>>, id: &str) -> Option<PathBuf> {
    let mut located = located
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(path) = located.get_mut(id)
        && let Ok(Some(found)) = kit.resolve(id, Some(path))
    {
        path.clone_from(&found);
        return Some(found);
    }
    located.remove(id);
    let path = kit.resolve(id, None).ok().flatten()?;
    if located.len() >= LOCATED {
        located.clear();
    }
    located.insert(id.to_owned(), path.clone());
    Some(path)
}

/// A title fit to show, or none.
fn clean(title: String) -> Option<String> {
    let title = title.trim();
    (!title.is_empty() && title.len() <= 4096 && !title.chars().any(char::is_control))
        .then(|| title.to_owned())
}

/// Read only title metadata, after verifying the exact conversation on the
/// same open file, and the files whose change may change it; nothing for a
/// file that is not that conversation's.
fn title(
    kit: &Kit,
    indexes: &mut HashMap<PathBuf, TitleIndex>,
    path: &Path,
    id: &str,
) -> Option<(Option<String>, Vec<PathBuf>)> {
    if !crate::safe_session_id(id) {
        return None;
    }
    let mut file = File::open(path)
        .ok()
        .filter(|file| file.metadata().is_ok_and(|metadata| metadata.is_file()))?;
    kit.session_metadata_file(&mut file, id)?;
    let (title, mut watch) = match kit.title_index(Some(path)) {
        Some(index) => {
            let read = indexes.entry(index.clone()).or_default();
            let title = read
                .refresh(&index)
                .ok()
                .and_then(|()| read.get(id))
                .map(str::to_owned);
            (title, vec![index])
        }
        None => (kit.conversation_title(&mut file, id), kit.title_files()),
    };
    // One kept nowhere else changes with the transcript.
    if watch.is_empty() {
        watch.push(path.to_owned());
    }
    Some((title.and_then(clean), watch))
}
