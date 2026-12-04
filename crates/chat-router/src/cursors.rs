//! Transcript cursors move on every tick an agent writes. A save that moves only
//! cursors writes them to a small file beside the state file, `<state>.cursors`,
//! naming the write of the state file it applies to; any other change writes the
//! whole state file, cursors included, under the next generation, which retires
//! the small file. Each save is still one atomic write of everything it changed.
use super::*;
use sha2::{Digest, Sha256};

/// What the state file on disk holds.
#[derive(Default)]
pub(super) struct Written {
    pub(super) generation: u64,
    hash: Option<[u8; 32]>,
    /// Each topic's conversation and cursor as the state file holds them.
    keys: Vec<String>,
    base: Vec<Option<String>>,
    /// The cursors file's bytes for this generation, once written or read.
    cursors: Option<Vec<u8>>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursors {
    generation: u64,
    cursors: Vec<Moved>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Moved {
    topic: usize,
    conversation_key: String,
    cursor: Option<String>,
}

impl Written {
    pub(super) fn loaded(raw: &[u8], state: &State) -> Self {
        Self {
            generation: state.generation,
            hash: Some(Sha256::digest(raw).into()),
            keys: state
                .topics
                .iter()
                .map(|topic| topic.conversation_key.clone())
                .collect(),
            base: state
                .topics
                .iter()
                .map(|topic| topic.cursor.clone())
                .collect(),
            cursors: None,
        }
    }

    /// The cursors file for `state` when it differs from the state file on disk
    /// in its cursors alone; none when anything else changed.
    pub(super) fn cursors_only(&self, state: &mut State) -> Result<Option<Vec<u8>>> {
        let Some(hash) = self.hash else {
            return Ok(None);
        };
        if state.generation != self.generation
            || state.topics.len() != self.keys.len()
            || state
                .topics
                .iter()
                .zip(&self.keys)
                .any(|(topic, key)| &topic.conversation_key != key)
        {
            return Ok(None);
        }
        let current: Vec<Option<String>> = state
            .topics
            .iter_mut()
            .zip(&self.base)
            .map(|(topic, base)| std::mem::replace(&mut topic.cursor, base.clone()))
            .collect();
        let same = serde_json::to_vec(&*state).map(|raw| <[u8; 32]>::from(Sha256::digest(&raw)));
        for (topic, cursor) in state.topics.iter_mut().zip(current) {
            topic.cursor = cursor;
        }
        if same? != hash {
            return Ok(None);
        }
        let cursors = Cursors {
            generation: self.generation,
            cursors: state
                .topics
                .iter()
                .zip(&self.base)
                .enumerate()
                .filter(|(_, (topic, base))| &topic.cursor != *base)
                .map(|(index, (topic, _))| Moved {
                    topic: index,
                    conversation_key: topic.conversation_key.clone(),
                    cursor: topic.cursor.clone(),
                })
                .collect(),
        };
        let raw = serde_json::to_vec(&cursors)?;
        ensure!(
            raw.len() as u64 <= MAX_STATE_BYTES,
            "Messaging cursors exceed size limit"
        );
        Ok(Some(raw))
    }
}

impl StateFile {
    pub(super) fn cursors_path(&self) -> PathBuf {
        let mut name = self.path.as_os_str().to_owned();
        name.push(".cursors");
        PathBuf::from(name)
    }

    /// Applies the cursors file written for the state file just read, and
    /// returns its bytes; one left from an earlier write of it no longer applies.
    pub(super) fn apply_cursors(&mut self, state: &mut State) -> Result<Option<Vec<u8>>> {
        let Some(mut file) = private_file(&self.cursors_path())? else {
            return Ok(None);
        };
        let mut raw = Vec::new();
        Read::by_ref(&mut file)
            .take(MAX_STATE_BYTES + 1)
            .read_to_end(&mut raw)?;
        let cursors: Cursors = serde_json::from_slice(&raw).map_err(|_| {
            anyhow::anyhow!(
                "Messaging cursors are corrupt or incompatible; nothing was overwritten"
            )
        })?;
        if cursors.generation != state.generation {
            return Ok(None);
        }
        for moved in cursors.cursors {
            let topic = state
                .topics
                .get_mut(moved.topic)
                .filter(|topic| topic.conversation_key == moved.conversation_key)
                .context("Messaging cursors name a topic the state does not hold")?;
            topic.cursor = moved.cursor;
        }
        self.written.cursors = Some(raw.clone());
        Ok(Some(raw))
    }

    pub(super) fn save_cursors(&mut self, raw: Vec<u8>, durable: bool) -> Result<()> {
        if self.written.cursors.as_ref() == Some(&raw) {
            return Ok(());
        }
        self.write(&self.cursors_path(), &raw, durable)?;
        self.written.cursors = Some(raw);
        Ok(())
    }
}
