//! The transcripts Vendetta keeps itself, of harnesses whose own store is private to them
//! (`plugin_transcripts`): their plugin writes `STATE/transcripts/HARNESS/SESSION.jsonl`, with the
//! folder `SESSION` of its pictures beside it. Each goes with its chat.

use super::Key;
use std::{fs, io, path::PathBuf};
use vendetta_harness::safe_session_id;

fn root() -> PathBuf {
    vendetta_protocol_rt::state_directory().join("transcripts")
}

/// The conversations that have one.
pub(super) fn kept() -> Vec<Key> {
    let entries = |path: PathBuf| fs::read_dir(path).into_iter().flatten().flatten();
    let harnesses = entries(root()).filter_map(|entry| entry.file_name().into_string().ok());
    harnesses
        .flat_map(|harness| {
            let names = entries(root().join(&harness));
            let names = names.filter_map(|entry| entry.file_name().into_string().ok());
            names.filter_map(move |name| {
                let session = name.strip_suffix(".jsonl")?;
                Some((harness.clone(), session.to_owned()))
            })
        })
        .collect()
}

/// Deletes that of a conversation; there may be none.
pub(super) fn delete((harness, session): &Key) -> io::Result<()> {
    if !safe_session_id(harness) || !safe_session_id(session) {
        return Ok(());
    }
    let gone = |done: io::Result<()>| match done {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    };
    let folder = root().join(harness);
    gone(fs::remove_file(folder.join(format!("{session}.jsonl"))))?;
    gone(fs::remove_dir_all(folder.join(session)))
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
        }
        delete(&key("ses_a")).unwrap();
        delete(&key("ses_a")).unwrap();
        // Names nothing but a conversation's own files.
        for outside in ["", "..", "../opencode/ses_b", "ses_b.jsonl/"] {
            delete(&key(outside)).unwrap();
        }
        assert_eq!(kept(), [key("ses_b")]);
        assert!(folder.join("ses_b/picture.png").exists() && !folder.join("ses_a").exists());
    }
}
