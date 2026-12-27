//! Drafts kept across runs, as the apps keep theirs on the device: each
//! chat's unsent text under the chat's ID, in `tui-drafts.json` in the state
//! directory, mode 0600, with the message it replies to and what it names
//! with @; another computer's in a file of their own. An app gives a chat its
//! ID once and never another chat the same, while `fleet_key` changes as the
//! worker joins or leaves a coordinator. Only the owner's own unsent text;
//! never a message, answer, or tool argument.
use super::hosts::COORDINATOR;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub(crate) const FILE: &str = "tui-drafts.json";

/// How often typing writes the file; leaving a chat or the chooser writes it at once.
const EVERY: Duration = Duration::from_secs(2);

/// One chat's unsent message.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Draft {
    pub text: String,
    /// The message it replies to: its ID and quote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<(String, String)>,
    /// What it names with @: kind, ID, and name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mentions: Vec<(String, String, String)>,
}

#[derive(Default)]
pub(crate) struct Drafts {
    /// Where they are kept; none in tests, which keep nothing.
    path: Option<PathBuf>,
    /// By topic ID.
    pub kept: BTreeMap<String, Draft>,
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

    /// Those of the chats on `host`, by its id; this computer's without. Each
    /// app gives its own IDs, so one's drafts are never another's.
    pub(crate) fn of_state(host: Option<&str>) -> Drafts {
        let file = match host {
            None => FILE.to_owned(),
            Some(id)
                if id == COORDINATOR
                    || vendetta_protocol::rpc::coordinator::valid_worker_id(id) =>
            {
                format!("tui-drafts-{id}.json")
            }
            Some(_) => return Drafts::default(),
        };
        Drafts::at(vendetta_protocol_rt::state_directory().join(file))
    }

    pub(crate) fn get(&self, topic: &str) -> Option<&Draft> {
        self.kept.get(topic)
    }

    /// Keeps the chat's draft; one with no text drops it.
    pub(crate) fn set(&mut self, topic: &str, draft: Draft) {
        let changed = if draft.text.trim().is_empty() {
            self.kept.remove(topic).is_some()
        } else {
            self.kept.get(topic) != Some(&draft) && {
                self.kept.insert(topic.to_owned(), draft);
                true
            }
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
                vendetta_protocol_rt::private_state_directory(directory)?;
            }
            vendetta_protocol_rt::write_private(path, &serde_json::to_vec(&self.kept)?)
        };
        // Losing a draft's copy must not stop the chat.
        let _ = write();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each app numbers its own chats, so `t1` here is another chat there.
    #[test]
    fn another_computers_drafts_are_in_a_file_of_their_own() {
        let file = |host| {
            let path = Drafts::of_state(host).path?;
            Some(path.file_name()?.to_str()?.to_owned())
        };
        assert_eq!(file(None).as_deref(), Some(FILE));
        assert_eq!(
            file(Some("coordinator")).as_deref(),
            Some("tui-drafts-coordinator.json")
        );
        assert_eq!(
            file(Some("90f3161ee73892d5")).as_deref(),
            Some("tui-drafts-90f3161ee73892d5.json")
        );
        assert_eq!(file(Some("../elsewhere")), None);
    }

    #[test]
    fn drafts_are_kept_0600_and_read_back() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("state").join(FILE);
        let mut drafts = Drafts::at(path.clone());
        let draft = |text: &str| Draft {
            text: text.into(),
            ..Draft::default()
        };
        let replying = Draft {
            text: "ask @Errands".into(),
            reply_to: Some(("m7".into(), "Seedlings are in.".into())),
            mentions: vec![("agent".into(), "t2".into(), "Errands".into())],
        };
        drafts.set("k1", replying.clone());
        drafts.set("k2", draft("  "));
        drafts.save(true);
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let again = Drafts::at(path.clone());
        assert_eq!(again.get("k1"), Some(&replying));
        assert_eq!(again.get("k2"), None);
        // An emptied draft goes from the file too.
        drafts.set("k1", draft(""));
        drafts.save(true);
        assert!(Drafts::at(path).kept.is_empty());
    }
}
