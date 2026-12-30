//! The conversation's transcript, read as agy writes it: the names its rows have in the history,
//! and what agy's lines leave out.

use crate::{index, log, transcript};
use serde_json::Value;
use std::{
    fs::File,
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::PathBuf,
};
use vendetta_harness::{fallback_id, hash_bytes};

/// A line longer than this is no row of a conversation's.
const MAX_LINE: u64 = 64 * 1024 * 1024;

/// A whole line of the transcript.
pub(super) struct Row {
    pub(super) at: u64,
    /// Its name in the history.
    pub(super) id: String,
    pub(super) value: Value,
}

/// A call as its reply's row has it.
pub(super) struct Call {
    pub(super) id: String,
    /// The step that answers it.
    pub(super) step: u64,
    pub(super) name: String,
    pub(super) input: Value,
}

/// The calls a reply's row makes, in their order.
pub(super) fn calls(row: &Value) -> Vec<Call> {
    let step = row["step_index"].as_u64().unwrap_or_default();
    let calls = row["tool_calls"].as_array().into_iter().flatten();
    calls
        .enumerate()
        .map(|(at, call)| Call {
            id: log::call_id(row, at),
            step: step + 1 + at as u64,
            name: call["name"].as_str().unwrap_or_default().to_owned(),
            input: call["args"].clone(),
        })
        .collect()
}

#[derive(Default)]
pub(super) struct Tail {
    path: Option<PathBuf>,
    /// Where the next row begins.
    pub(super) at: u64,
}

impl Tail {
    /// Of conversation `session`, from `at` on.
    pub(super) fn of(session: &str, at: u64) -> Self {
        Self {
            path: index::data_dir(None).map(|data| transcript(&data, session)),
            at,
        }
    }

    /// Where conversation `session` ends now.
    pub(super) fn end(session: &str) -> u64 {
        let path = index::data_dir(None).map(|data| transcript(&data, session));
        let length = path.and_then(|path| path.metadata().ok());
        length.map_or(0, |found| found.len())
    }

    /// The folder agy keeps the conversation's own files in.
    pub(super) fn folder(&self) -> Option<PathBuf> {
        Some(self.path.as_ref()?.ancestors().nth(3)?.to_owned())
    }

    /// The rows written since the last call; half a one waits for its end.
    pub(super) fn read(&mut self) -> Vec<Row> {
        self.rows().unwrap_or_default()
    }

    fn rows(&mut self) -> std::io::Result<Vec<Row>> {
        let Some(path) = &self.path else {
            return Ok(Vec::new());
        };
        // Looked at with every line of agy's: opened only when it grew.
        if path.metadata()?.len() <= self.at {
            return Ok(Vec::new());
        }
        let mut file = BufReader::new(File::open(path)?);
        file.seek(SeekFrom::Start(self.at))?;
        let mut rows = Vec::new();
        loop {
            let mut line = Vec::new();
            let read = (&mut file).take(MAX_LINE).read_until(b'\n', &mut line)? as u64;
            if !line.ends_with(b"\n") && read < MAX_LINE {
                return Ok(rows);
            }
            if let Ok(value) = serde_json::from_slice(&line) {
                rows.push(Row {
                    at: self.at,
                    id: fallback_id("agy", self.at, hash_bytes(&line)),
                    value,
                });
            }
            self.at += read;
        }
    }

    #[cfg(test)]
    pub(super) fn file(path: PathBuf) -> Self {
        Self {
            path: Some(path),
            at: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn a_row_is_read_once_and_whole() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("transcript_full.jsonl");
        let mut tail = Tail::file(path.clone());
        assert!(tail.read().is_empty());
        let mut file = File::create(&path).unwrap();
        let first = "{\"step_index\":0}\n";
        write!(file, "{first}{{\"step_").unwrap();
        let rows = tail.read();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].id,
            fallback_id("agy", 0, hash_bytes(first.as_bytes()))
        );
        assert!(tail.read().is_empty());
        writeln!(file, "index\":1}}").unwrap();
        let rows = tail.read();
        assert_eq!(rows[0].value["step_index"], 1);
        assert_eq!(rows[0].at, first.len() as u64);
        assert!(tail.read().is_empty());
    }
}
