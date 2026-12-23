//! Persistent non-sensitive metadata for `telegram-group`.
//!
//! Stores only `last_update_id`, in-flight turns, ids of messages addressed to the bot and
//! notes owed to the owner in `$XDG_STATE_HOME/vendetta/telegram-group/state.json` (`0700`
//! dir, `0600` file), writing to disk only when the serialized state actually changes.
//! Never persists prompt text, transcripts, or credentials.

use crate::{PLUGIN, telegram_io::RecentMessages};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};
use vendetta_protocol_rt::{
    Atomic, load_state, private_state_directory, state_directory, write_atomic,
};

const STATE_FILE: &str = "state.json";
const MAX_STATE_BYTES: u64 = 1024 * 1024;

/// Non-sensitive metadata for an in-flight group turn persisted across restarts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedTurn {
    pub chat_id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to_message_id: Option<i64>,
    #[serde(default)]
    pub replied: bool,
    pub started_ms: u64,
    /// `prompt_hash`es of the group's prompt: hashes, never its text.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prompt_hashes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_before: Option<PromptBefore>,
    #[serde(default)]
    pub listed: Listed,
    /// Its agent, as last listed.
    #[serde(default)]
    pub process_key: String,
}

/// A note for the owner: fixed words and a chat's id, never what anyone wrote.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnerNote {
    /// The conversation it is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    pub text: String,
}

/// The group's prompt in the worker's `prompts` listing.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listed {
    /// Its id, when the worker follows its delivery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// The newest id listed just before it was sent; none when that wasn't read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<ListedBefore>,
}

/// The newest prompt the worker listed for a conversation just before the group's was sent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ListedBefore {
    /// It listed none.
    None,
    Id(String),
}

/// The newest prompt a transcript showed just before the group's prompt was sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptBefore {
    /// It showed no prompt at all.
    None,
    /// The history entry `key` of that prompt.
    Key(u64),
}

/// Non-sensitive persistent metadata stored on disk.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PersistedState {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_update_id: Option<i64>,
    /// Transcript cursor per conversation key for active turns only.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub turn_cursors: BTreeMap<String, String>,
    /// In-flight group turns awaiting reply delivery across restarts.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub active_turns: BTreeMap<String, PersistedTurn>,
    /// Members' messages addressed to the bot: their replies to these go on with them.
    #[serde(skip_serializing_if = "RecentMessages::is_empty")]
    pub addressed: RecentMessages,
    /// What the owner is owed should the process end here; told at the next start.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub owed_notes: Vec<OwnerNote>,
}

/// Manages private state persistence in `$XDG_STATE_HOME/vendetta/telegram-group/state.json`.
pub struct StateStore {
    dir: PathBuf,
    pub data: PersistedState,
    last_written: Option<Vec<u8>>,
}

impl StateStore {
    /// Opens the default state store under `$XDG_STATE_HOME/vendetta/telegram-group`.
    pub fn open_default() -> Result<Self> {
        Self::open_in(state_directory().join(PLUGIN))
    }

    /// Opens a state store in `dir`, creating it with `0700` permissions if needed.
    pub fn open_in(dir: PathBuf) -> Result<Self> {
        private_state_directory(&dir)?;
        let data: PersistedState = load_state(
            &dir,
            STATE_FILE,
            MAX_STATE_BYTES,
            "telegram-group state file is too large",
            "telegram-group state file is invalid JSON",
        )?;
        validate_state(&data)?;
        let path = dir.join(STATE_FILE);
        let last_written = if path.exists() {
            Some(serialize_state(&data)?)
        } else {
            None
        };
        Ok(Self {
            dir,
            data,
            last_written,
        })
    }

    /// Returns the private, expiring media directory beside `state.json`.
    pub fn media_dir(&self) -> PathBuf {
        vendetta_protocol::media_folder(&self.dir.join(STATE_FILE))
    }

    /// Saves the update being taken. It may be lower than the last: after a week without updates,
    /// or with another bot, Telegram's ids start elsewhere. An update taken before never comes
    /// back, as each poll starts past the one saved here ([`Self::next_offset`]).
    pub fn set_last_update_id(&mut self, update_id: i64) -> Result<()> {
        ensure!(update_id >= 0, "Telegram update_id must be non-negative");
        let before = self.data.last_update_id.replace(update_id);
        // Unsaved, it is not taken: it stays at Telegram for the next run.
        self.save_if_changed()
            .inspect_err(|_| self.data.last_update_id = before)
    }

    /// Where the next poll starts, which confirms every update before it.
    pub fn next_offset(&self) -> Option<i64> {
        self.data.last_update_id.map(|id| id.saturating_add(1))
    }

    /// Persists `state.json` atomically (`0600`) only when its serialized bytes changed.
    pub fn save_if_changed(&mut self) -> Result<()> {
        validate_state(&self.data)?;
        let bytes = serialize_state(&self.data)?;
        if self.last_written.as_deref() == Some(bytes.as_slice()) {
            return Ok(());
        }
        private_state_directory(&self.dir)?;
        let destination = self.dir.join(STATE_FILE);
        let temporary = self.dir.join("state.json.tmp");
        write_atomic(&temporary, &destination, &bytes, Atomic::PRIVATE)
            .with_context(|| format!("Write {}", destination.display()))?;
        self.last_written = Some(bytes);
        Ok(())
    }
}

fn serialize_state(data: &PersistedState) -> Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec_pretty(data)?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn validate_state(data: &PersistedState) -> Result<()> {
    if let Some(id) = data.last_update_id {
        ensure!(id >= 0, "Persisted last_update_id must be non-negative");
    }
    for (key, turn) in &data.active_turns {
        ensure!(
            !key.is_empty() && key.len() <= 512,
            "Invalid active turn key"
        );
        ensure!(
            turn.chat_id < 0,
            "Invalid active turn chat_id {}",
            turn.chat_id
        );
    }
    for (key, cursor) in &data.turn_cursors {
        ensure!(
            !key.is_empty() && key.len() <= 512,
            "Invalid turn cursor key"
        );
        ensure!(
            cursor.len() <= vendetta_protocol::MAX_CURSOR_BYTES,
            "Invalid turn cursor length"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    #[test]
    fn creates_private_dir_and_file_and_skips_unchanged_writes() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("telegram-group");
        let mut store = StateStore::open_in(dir.clone()).unwrap();
        let dir_mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700);

        // No file yet until something changes and saves.
        store.save_if_changed().unwrap();
        let path = dir.join(STATE_FILE);
        assert!(path.exists());
        let file_meta_1 = std::fs::metadata(&path).unwrap();
        assert_eq!(file_meta_1.permissions().mode() & 0o777, 0o600);

        // Calling save_if_changed again without modification must not rewrite (same inode & mtime).
        store.save_if_changed().unwrap();
        let file_meta_2 = std::fs::metadata(&path).unwrap();
        assert_eq!(file_meta_1.ino(), file_meta_2.ino());
        assert_eq!(file_meta_1.mtime_nsec(), file_meta_2.mtime_nsec());

        // Mutating writes the updated contents.
        store.set_last_update_id(10).unwrap();
        store.save_if_changed().unwrap();
        let file_meta_3 = std::fs::metadata(&path).unwrap();
        assert!(file_meta_3.len() > file_meta_2.len());

        // Reload round-trip.
        let reloaded = StateStore::open_in(dir).unwrap();
        assert_eq!(reloaded.data.last_update_id, Some(10));
    }

    #[test]
    fn update_id_follows_telegram_down_and_is_validated() {
        let tmp = tempfile::tempdir().unwrap();
        let mut store = StateStore::open_in(tmp.path().join("state")).unwrap();
        store.set_last_update_id(50).unwrap();
        store.set_last_update_id(40).unwrap();
        assert_eq!(store.next_offset(), Some(41));
        assert!(store.set_last_update_id(-1).is_err());
    }
}
