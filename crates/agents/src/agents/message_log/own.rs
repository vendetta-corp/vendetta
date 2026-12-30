//! The transcripts Vendetta keeps itself, of harnesses whose own store is private to them
//! (`plugin_transcripts`): their plugin writes `STATE/transcripts/HARNESS/SESSION.jsonl`, with the
//! folder `SESSION` of its pictures beside it, or `SESSION.db`, a copy of a harness's own database.
//! Each goes with its chat.

use super::Key;
use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};
use vendetta_harness::safe_session_id;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

fn root() -> PathBuf {
    vendetta_protocol_rt::state_directory().join("transcripts")
}

/// The names in a folder; none where there is no such folder.
fn names(path: &Path) -> Vec<String> {
    let entries = fs::read_dir(path).into_iter().flatten().flatten();
    entries
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect()
}

/// The conversation a file or folder is of, also one a killed terminal left half written.
fn session_of(name: &str) -> &str {
    [".jsonl", ".db"]
        .into_iter()
        .find_map(|end| name.split_once(end))
        .map_or(name, |(session, _)| session)
}

/// The conversations something is kept of.
pub(super) fn kept() -> BTreeSet<Key> {
    let of = |harness: String| {
        let names = names(&root().join(&harness)).into_iter();
        names.map(move |name| (harness.clone(), session_of(&name).to_owned()))
    };
    names(&root()).into_iter().flat_map(of).collect()
}

/// Deletes all that is kept of a conversation; there may be nothing.
pub(super) fn delete((harness, session): &Key) -> io::Result<()> {
    if !safe_session_id(harness) || !safe_session_id(session) {
        return Ok(());
    }
    let folder = root().join(harness);
    for path in all_of(&folder, session) {
        let done = if path.is_dir() {
            fs::remove_dir_all(path)
        } else {
            fs::remove_file(path)
        };
        done.or_else(|error| match error.kind() {
            io::ErrorKind::NotFound => Ok(()),
            _ => Err(error),
        })?;
    }
    Ok(())
}

fn all_of(folder: &Path, session: &str) -> Vec<PathBuf> {
    let names = names(folder).into_iter();
    let own = names.filter(|name| session_of(name) == session);
    own.map(|name| folder.join(name)).collect()
}

/// Whether nothing was written there for a day.
pub(super) fn is_old((harness, session): &Key) -> bool {
    let fresh = |path: &PathBuf| {
        let changed = fs::symlink_metadata(path).and_then(|metadata| metadata.modified());
        changed.is_ok_and(|at| at.elapsed().is_ok_and(|age| age < DAY) || at > SystemTime::now())
    };
    !all_of(&root().join(harness), session).iter().any(fresh)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_goes_with_its_pictures_and_no_other() {
        let instance = vendetta_instance::Instance::new("own-transcripts");
        let _entered = instance.enter();
        let folder = root().join("opencode");
        let key = |session: &str| ("opencode".to_owned(), session.to_owned());
        assert!(kept().is_empty());
        for session in ["ses_a", "ses_b"] {
            fs::create_dir_all(folder.join(session)).unwrap();
            fs::write(folder.join(session).join("picture.png"), "x").unwrap();
            fs::write(folder.join(format!("{session}.jsonl")), "{}\n").unwrap();
            // Of a terminal killed as it wrote.
            fs::write(folder.join(format!("{session}.jsonl.1-ab.tmp")), "").unwrap();
            fs::write(folder.join(format!("{session}.db")), "").unwrap();
            fs::write(folder.join(format!("{session}.db.part")), "").unwrap();
        }
        delete(&key("ses_a")).unwrap();
        delete(&key("ses_a")).unwrap();
        // Names nothing but a conversation's own files.
        for outside in ["", "..", "../opencode/ses_b", "ses_b.jsonl/"] {
            delete(&key(outside)).unwrap();
        }
        assert_eq!(kept(), BTreeSet::from([key("ses_b")]));
        assert_eq!(all_of(&folder, "ses_b").len(), 5);
        assert!(folder.join("ses_b/picture.png").exists() && !folder.join("ses_a").exists());
    }
}
