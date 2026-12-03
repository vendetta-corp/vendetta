//! Drafts kept across runs, as the apps keep theirs on the device: each
//! chat's unsent text under the key every endpoint gives its conversation
//! (`fleet_key`, else its hash, else its ID), in `tui-drafts.json` in the
//! state directory, mode 0600. Only the owner's own unsent text; never a
//! message, answer, or tool argument.
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use vendetta_kit::models::Topic;

pub(crate) const FILE: &str = "tui-drafts.json";

/// How often typing writes the file; leaving a chat or the chooser writes it at once.
const EVERY: Duration = Duration::from_secs(2);

/// A chat's key for its draft.
pub(crate) fn key(topic: &Topic) -> String {
    topic
        .fleet_key
        .clone()
        .or_else(|| topic.conversation.clone())
        .unwrap_or_else(|| topic.id.clone())
}

#[derive(Default)]
pub(crate) struct Drafts {
    /// Where they are kept; none in tests, which keep nothing.
    path: Option<PathBuf>,
    pub kept: BTreeMap<String, String>,
    /// The last write, and whether something changed since.
    written: Option<Instant>,
    dirty: bool,
}

impl Drafts {
    /// The drafts kept at `path`, read now.
    pub(crate) fn at(path: PathBuf) -> Drafts {
        let kept = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Drafts {
            path: Some(path),
            kept,
            written: None,
            dirty: false,
        }
    }

    pub(crate) fn of_state() -> Drafts {
        Drafts::at(vendetta_protocol::state_directory().join(FILE))
    }

    pub(crate) fn get(&self, key: &str) -> Option<&str> {
        self.kept.get(key).map(String::as_str)
    }

    /// Keeps `text` as the chat's draft; an empty one drops it.
    pub(crate) fn set(&mut self, key: String, text: &str) {
        let changed = if text.trim().is_empty() {
            self.kept.remove(&key).is_some()
        } else {
            self.kept.insert(key, text.to_owned()).as_deref() != Some(text)
        };
        self.dirty |= changed;
    }

    /// Writes them if they changed and the last write is `EVERY` old, or `now`.
    pub(crate) fn save(&mut self, at_once: bool) {
        if !self.dirty || !at_once && self.written.is_some_and(|at| at.elapsed() < EVERY) {
            return;
        }
        self.dirty = false;
        self.written = Some(Instant::now());
        let Some(path) = &self.path else {
            return;
        };
        let write = || -> anyhow::Result<()> {
            if let Some(directory) = path.parent() {
                vendetta_protocol::private_state_directory(directory)?;
            }
            vendetta_protocol::write_private(path, &serde_json::to_vec(&self.kept)?)
        };
        // Losing a draft's copy must not stop the chat.
        let _ = write();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drafts_are_kept_0600_and_read_back() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("state").join(FILE);
        let mut drafts = Drafts::at(path.clone());
        drafts.set("k1".into(), "half a thought");
        drafts.set("k2".into(), "  ");
        drafts.save(true);
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let again = Drafts::at(path.clone());
        assert_eq!(again.get("k1"), Some("half a thought"));
        assert_eq!(again.get("k2"), None);
        // An emptied draft goes from the file too.
        drafts.set("k1".into(), "");
        drafts.save(true);
        assert!(Drafts::at(path).kept.is_empty());
    }
}
