//! Transcript cursors move on every tick an agent writes, and a running turn's
//! receipt changes around each edit of its message. A save that changes only a
//! few topics writes them to a small file beside the state file,
//! `<state>.cursors`, naming the write of the state file it applies to: the
//! cursor alone where only it moved, else the whole topic. Any other change, or
//! topics past [`SIDE_BYTES`], writes the whole state file under the next
//! generation, which retires the small file. Each save is still one atomic
//! write of everything it changed.
use super::*;
use sha2::{Digest, Sha256};

/// The most whole topics' bytes the small file carries before a save writes
/// the state file instead.
const SIDE_BYTES: usize = 64 * 1024;

/// What the state file on disk holds.
#[derive(Default)]
pub(super) struct Written {
    pub(super) generation: u64,
    /// The state file's hash, which the cursors file names.
    file: [u8; 32],
    /// Everything but the topics, hashed; none before the first read or write,
    /// and after a read whose state writes differently from the file.
    rest: Option<[u8; 32]>,
    /// Each topic's conversation, cursor, and hash as the state file holds them.
    keys: Vec<String>,
    base: Vec<Option<String>>,
    topics: Vec<[u8; 32]>,
    /// The cursors file's bytes for this generation, once written or read.
    cursors: Option<Vec<u8>>,
}

#[derive(Serialize)]
struct Side<'a> {
    generation: u64,
    state: String,
    cursors: Vec<Moved>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    topics: Vec<Changed<'a>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SideRead {
    generation: u64,
    /// The state file it applies to; a file changed by hand since takes none.
    #[serde(default)]
    state: Option<String>,
    cursors: Vec<Moved>,
    #[serde(default)]
    topics: Vec<ChangedRead>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Moved {
    topic: usize,
    conversation_key: String,
    cursor: Option<String>,
}

#[derive(Serialize)]
struct Changed<'a> {
    topic: usize,
    conversation_key: &'a str,
    value: &'a Topic,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChangedRead {
    topic: usize,
    conversation_key: String,
    value: Topic,
}

fn hash(value: &impl Serialize) -> Result<[u8; 32]> {
    Ok(Sha256::digest(serde_json::to_vec(value)?).into())
}

fn hex(hash: &[u8; 32]) -> String {
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Everything in `state` but its topics, hashed.
fn rest(state: &mut State) -> Result<[u8; 32]> {
    let topics = std::mem::take(&mut state.topics);
    let rest = hash(&*state);
    state.topics = topics;
    rest
}

impl Written {
    /// What `raw`, the state file, holds as `state`; `exact` when `raw` is
    /// `state` as written, else a state that writes differently (one a load
    /// repaired or an older build wrote) is written whole at the next save.
    pub(super) fn loaded(raw: &[u8], state: &mut State, exact: bool) -> Result<Self> {
        let file: [u8; 32] = Sha256::digest(raw).into();
        let same = exact || hash(&*state)? == file;
        Ok(Self {
            generation: state.generation,
            file,
            rest: if same { Some(rest(state)?) } else { None },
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
            topics: state.topics.iter().map(hash).collect::<Result<_>>()?,
            cursors: None,
        })
    }

    /// The cursors file for `state` when it differs from the state file on disk
    /// in a few topics alone; none when anything else changed.
    pub(super) fn cursors_only(&self, state: &mut State) -> Result<Option<Vec<u8>>> {
        let Some(base_rest) = self.rest else {
            return Ok(None);
        };
        if state.generation != self.generation
            || state.topics.len() != self.keys.len()
            || state
                .topics
                .iter()
                .zip(&self.keys)
                .any(|(topic, key)| &topic.conversation_key != key)
            || rest(state)? != base_rest
        {
            return Ok(None);
        }
        let mut cursors = Vec::new();
        let mut whole = Vec::new();
        for (index, topic) in state.topics.iter_mut().enumerate() {
            if hash(&*topic)? == self.topics[index] {
                continue;
            }
            let base = &self.base[index];
            let cursor = std::mem::replace(&mut topic.cursor, base.clone());
            let moved_only = hash(&*topic)? == self.topics[index];
            topic.cursor = cursor;
            if moved_only {
                cursors.push(Moved {
                    topic: index,
                    conversation_key: topic.conversation_key.clone(),
                    cursor: topic.cursor.clone(),
                });
            } else {
                whole.push(index);
            }
        }
        let side = Side {
            generation: self.generation,
            state: hex(&self.file),
            cursors,
            topics: whole
                .iter()
                .map(|&index| Changed {
                    topic: index,
                    conversation_key: &state.topics[index].conversation_key,
                    value: &state.topics[index],
                })
                .collect(),
        };
        let raw = serde_json::to_vec(&side)?;
        if !side.topics.is_empty() && raw.len() > SIDE_BYTES {
            return Ok(None);
        }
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
        let side: SideRead = serde_json::from_slice(&raw).map_err(|_| {
            anyhow::anyhow!(
                "Messaging cursors are corrupt or incompatible; nothing was overwritten"
            )
        })?;
        if side.generation != state.generation
            || side
                .state
                .is_some_and(|named| named != hex(&self.written.file))
        {
            return Ok(None);
        }
        for changed in side.topics {
            let topic = state
                .topics
                .get_mut(changed.topic)
                .filter(|topic| topic.conversation_key == changed.conversation_key)
                .context("Messaging cursors name a topic the state does not hold")?;
            *topic = changed.value;
        }
        for moved in side.cursors {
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
