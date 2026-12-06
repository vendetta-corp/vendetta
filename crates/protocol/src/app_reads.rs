//! The read markers a linked worker's app passes on to the coordinator's
//! (docs/protocol.md, "The coordinator's plugins"): each chat's marker by its
//! `fleet_key`, the one name every endpoint of the fleet gives a conversation.
//! A marker is an app message ID, which follows the clock (milliseconds times
//! 1000), so it reads as a moment on any endpoint.

use anyhow::Result;
use std::{
    collections::BTreeMap, io::Write, os::unix::fs::OpenOptionsExt, path::Path, time::SystemTime,
};

/// A worker's app's own markers, beside its chats' file: the worker sends them on its link.
pub const OWN: &str = "app-reads.json";
/// The fleet's markers, beside the coordinator's app's chats' file: what its
/// workers sent, the newest of each kept.
pub const FLEET: &str = "app-fleet-reads.json";
/// The most a file keeps, the newest markers first.
pub const MAX: usize = 4096;

/// Markers by `fleet_key`.
pub type Reads = BTreeMap<String, u64>;

/// The markers in `path`; none when it is missing or unreadable.
pub fn read(path: &Path) -> Reads {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|file| serde_json::from_value(file["reads"].clone()).ok())
        .unwrap_or_default()
}

/// Writes `reads` to `path` whole, private, in place of what was there: at
/// most [`MAX`], the newest kept.
pub fn write(path: &Path, reads: &Reads) -> Result<()> {
    let reads = newest(reads);
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&temporary)?;
    file.write_all(&serde_json::to_vec(&serde_json::json!({ "reads": reads }))?)?;
    std::fs::rename(&temporary, path)?;
    Ok(())
}

/// Takes each of `given` past the marker `reads` holds for its key. Says
/// whether any moved.
pub fn merge(reads: &mut Reads, given: &Reads) -> bool {
    let mut moved = false;
    for (key, marker) in given {
        let held = reads.entry(key.clone()).or_default();
        if *marker > *held {
            *held = *marker;
            moved = true;
        }
    }
    moved
}

/// At most [`MAX`] of `reads`, the newest.
pub fn newest(reads: &Reads) -> Reads {
    if reads.len() <= MAX {
        return reads.clone();
    }
    let mut all: Vec<(&String, &u64)> = reads.iter().collect();
    all.sort_by(|a, b| b.1.cmp(a.1));
    all.into_iter()
        .take(MAX)
        .map(|(key, marker)| (key.clone(), *marker))
        .collect()
}

/// When `path` last changed, to notice a change without reading it.
pub fn stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_merge_keeps_each_keys_newest_and_a_file_its_newest_markers() {
        let mut reads = Reads::from([("a".into(), 5), ("b".into(), 9)]);
        assert!(merge(
            &mut reads,
            &Reads::from([("a".into(), 7), ("b".into(), 3), ("c".into(), 1)])
        ));
        assert_eq!(
            reads,
            Reads::from([("a".into(), 7), ("b".into(), 9), ("c".into(), 1)])
        );
        assert!(!merge(&mut reads, &Reads::from([("a".into(), 7)])));

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(FLEET);
        let many: Reads = (0..MAX as u64 + 2).map(|n| (format!("k{n}"), n)).collect();
        write(&path, &many).unwrap();
        let kept = read(&path);
        assert_eq!(kept.len(), MAX);
        assert!(!kept.contains_key("k0") && !kept.contains_key("k1") && kept.contains_key("k2"));
        assert_eq!(read(&directory.path().join("missing")), Reads::new());
    }
}
