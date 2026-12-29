//! Live agents whose status their transcripts record: each watched
//! transcript is read from its tail when first watched, so a status a
//! restart missed is caught up at once, then followed as it grows, and its
//! status written as the agent's status record whenever it changes.

use super::Kit;
use crate::{Observed, StatusRecords};
use crate::{status::HookRecord, wire::Watched};
use anyhow::Result;
use serde_json::Value;
use std::{
    collections::HashMap,
    fs::File,
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

/// How far back from its end a newly watched transcript is read.
const TAIL_BYTES: u64 = 2 * 1024 * 1024;
/// The most one read of a transcript takes in.
const MAX_READ: u64 = 8 * 1024 * 1024;
/// A partial record longer than this is dropped.
const MAX_PARTIAL: usize = 16 * 1024 * 1024;
/// How often the watched transcripts are read on.
const TICK: Duration = Duration::from_millis(500);

/// One watched transcript as read so far.
struct Reader {
    agent: Watched,
    offset: u64,
    partial: Vec<u8>,
    /// Its conversation and whether it is the agent's own, from its header.
    header: Option<(String, bool)>,
    records: Box<dyn StatusRecords>,
    /// The status last written.
    written: Option<Observed>,
}

impl Reader {
    /// Takes in what was appended since the last read; from the tail of
    /// the file when it is new to this reader or was replaced shorter.
    fn read(&mut self, kit: &Kit, path: &Path) -> std::io::Result<()> {
        let mut file = File::open(path)?;
        let len = file.metadata()?.len();
        if self.offset == 0 || len < self.offset {
            if self.offset != 0 {
                self.header = None;
            }
            let mut header = Vec::new();
            BufReader::new((&mut file).take(TAIL_BYTES)).read_until(b'\n', &mut header)?;
            if let Ok(value) = serde_json::from_slice::<Value>(&header) {
                self.header = self.records.header(&value);
            }
            if self.header.is_none() {
                self.header = kit.transcript_session(path).map(|id| (id, true));
            }
            self.partial.clear();
            self.offset = len.saturating_sub(TAIL_BYTES);
            if self.offset > 0 {
                // The first line read is cut short: drop it below.
                self.partial.push(0);
            }
        }
        file.seek(SeekFrom::Start(self.offset))?;
        let mut bytes = Vec::new();
        file.take(MAX_READ).read_to_end(&mut bytes)?;
        self.offset += bytes.len() as u64;
        self.partial.extend(bytes);
        let mut consumed = 0;
        for index in 0..self.partial.len() {
            if self.partial[index] == b'\n' {
                if let Ok(value) = serde_json::from_slice::<Value>(&self.partial[consumed..index]) {
                    self.records.observe(&value);
                }
                consumed = index + 1;
            }
        }
        self.partial.drain(..consumed);
        if self.partial.len() > MAX_PARTIAL {
            self.partial.clear();
            self.partial.push(0);
        }
        Ok(())
    }

    /// Writes the agent's status record when its own transcript's status
    /// changed since the last one written, unless a hook has said something
    /// later.
    fn write(&mut self, kit: &Kit, directory: &Path) {
        let Some((session_id, true)) = self.header.clone() else {
            return;
        };
        let Some(status) = self.records.status() else {
            return;
        };
        if self.written.as_ref() == Some(&status) {
            return;
        }
        let (cwd, terminal) = crate::status::place(self.agent.pid, self.agent.shared);
        let record = HookRecord {
            provider: kit.id.clone(),
            pid: self.agent.pid,
            process_start: self.agent.start.clone(),
            shared: self.agent.shared,
            session_id,
            state: status.state,
            activity: None,
            question_pending: Some(status.question_pending),
            question_call: status.question_call.clone(),
            detail: status.detail.clone(),
            updated_ms: status.updated_ms,
            cwd,
            terminal,
            heartbeat_ms: 0,
            stale: false,
            background: Vec::new(),
            limit_resets_ms: status.limit_resets_ms,
            auth_failed: None,
            background_since_ms: None,
            policy_wait: false,
            permission_mode: None,
            choice_ms: None,
            compacting_ms: None,
            turn: status.turn.clone(),
            unseen: None,
            model_moved: None,
            approval_ms: None,
            headless: false,
            title: None,
        };
        if record.outdated(directory) || record.write(directory).is_ok() {
            self.written = Some(status);
        }
    }
}

/// The transcripts watched now, by agent and path, and whether the thread
/// that follows them runs.
#[derive(Default)]
pub(super) struct Watching {
    readers: HashMap<(u32, PathBuf), Reader>,
    following: bool,
}

/// Watches exactly `agents`: a new one's status is read from its
/// transcript's tail and written before this returns; one no longer listed
/// is let go.
pub(super) fn watch(kit: &Kit, watching: &Arc<Mutex<Watching>>, agents: &[Watched]) -> Result<()> {
    let directory = vendetta_protocol_rt::state_directory();
    let mut state = watching
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    // Each open file as the transcript it stands for, once per agent.
    let mut transcripts: Vec<Watched> = Vec::new();
    for agent in agents {
        let Some(path) = kit.open_transcript(&agent.path) else {
            continue;
        };
        if !transcripts
            .iter()
            .any(|known| known.pid == agent.pid && known.path == path)
        {
            transcripts.push(Watched {
                path,
                ..agent.clone()
            });
        }
    }
    let agents = &transcripts;
    state.readers.retain(|(pid, path), _| {
        agents
            .iter()
            .any(|agent| agent.pid == *pid && agent.path == *path)
    });
    for agent in agents {
        let key = (agent.pid, agent.path.clone());
        if state.readers.contains_key(&key) {
            continue;
        }
        let Some(records) = kit.status_records() else {
            anyhow::bail!("unsupported: {kit} reads no status from its transcripts");
        };
        let mut reader = Reader {
            agent: agent.clone(),
            offset: 0,
            partial: Vec::new(),
            header: None,
            records,
            written: None,
        };
        if reader.read(kit, &agent.path).is_ok() {
            reader.write(kit, &directory);
        }
        state.readers.insert(key, reader);
    }
    if !state.following && !state.readers.is_empty() {
        state.following = true;
        let (kit, watching) = (kit.clone(), watching.clone());
        vendetta_instance::Builder::new()
            .name("harness-watch".into())
            .spawn(move || follow(&kit, &watching))?;
    }
    Ok(())
}

/// Reads on every watched transcript each tick and writes what changed.
fn follow(kit: &Kit, watching: &Mutex<Watching>) {
    let directory = vendetta_protocol_rt::state_directory();
    let heartbeat = vendetta_protocol_rt::Heartbeat::new("harness watch", Duration::from_secs(120));
    loop {
        heartbeat.beat();
        {
            let mut state = watching
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            for ((_, path), reader) in &mut state.readers {
                if reader.read(kit, path).is_ok() {
                    reader.write(kit, &directory);
                }
            }
        }
        std::thread::sleep(TICK);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use vendetta_protocol::State;

    /// A header `{"id"}` and records `{"state": "input"|"running"}`.
    #[derive(Default)]
    struct States(Option<State>);

    impl StatusRecords for States {
        fn header(&mut self, record: &Value) -> Option<(String, bool)> {
            Some((record["id"].as_str()?.to_owned(), true))
        }
        fn observe(&mut self, record: &Value) {
            self.0 = match record["state"].as_str() {
                Some("input") => Some(State::Input),
                Some("running") => Some(State::Running),
                _ => self.0,
            };
        }
        fn status(&self) -> Option<Observed> {
            Some(Observed {
                state: self.0?,
                question_pending: false,
                question_call: None,
                detail: String::new(),
                updated_ms: 0,
                limit_resets_ms: None,
                turn: None,
            })
        }
    }

    fn reader() -> Reader {
        Reader {
            agent: Watched {
                shared: false,
                pid: 1,
                start: "1".into(),
                path: PathBuf::new(),
            },
            offset: 0,
            partial: Vec::new(),
            header: None,
            records: Box::new(States::default()),
            written: None,
        }
    }

    /// A harness of no transcripts of its own.
    struct Plain;

    impl crate::Plugin for Plain {
        fn id(&self) -> &'static str {
            "plain"
        }
        fn declaration(&self) -> vendetta_protocol::Declaration {
            serde_json::from_value(serde_json::json!({
                "id": "plain", "name": "Plain",
                "icon": {"glyph": "P", "fallback": "Plain", "color": "#000000"},
                "capabilities": [], "detect": {"names": ["plain"]},
            }))
            .unwrap()
        }
    }

    fn kit() -> Kit {
        super::super::Served::new(&Plain).kit
    }

    fn state(reader: &Reader) -> Option<State> {
        reader.records.status().map(|status| status.state)
    }

    #[test]
    fn a_large_header_still_names_the_conversation_and_the_tail_its_status() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        writeln!(
            file,
            "{}",
            serde_json::json!({"id":"root","pad":"x".repeat(25000)})
        )
        .unwrap();
        writeln!(file, "{}", serde_json::json!({"state":"input"})).unwrap();
        let mut reader = reader();
        reader.read(&kit(), file.path()).unwrap();
        assert_eq!(reader.header, Some(("root".into(), true)));
        assert_eq!(state(&reader), Some(State::Input));
    }

    #[test]
    fn a_partial_record_is_read_once_it_is_whole() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        writeln!(file, "{}", serde_json::json!({"id":"root"})).unwrap();
        write!(file, "{{\"state\":").unwrap();
        let mut reader = reader();
        reader.read(&kit(), file.path()).unwrap();
        assert_eq!(state(&reader), None);
        writeln!(file, "\"running\"}}").unwrap();
        reader.read(&kit(), file.path()).unwrap();
        assert_eq!(state(&reader), Some(State::Running));
    }
}
