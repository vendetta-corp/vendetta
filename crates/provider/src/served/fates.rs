//! Whether a prompt the worker sent reached the transcript.

use super::Kit;
use anyhow::Result;
use serde_json::Value;
use std::io::{BufRead, Read, Seek, SeekFrom};
use vendetta_harness::wire::{InputSeen, InputWatch};

/// The most of a transcript one look reads.
const MAX_READ: u64 = 4 * 1024 * 1024;

/// What a prompt's text is known by while the worker waits for it to land.
pub fn input_digest(text: &str) -> u64 {
    crate::hash_bytes(text.trim().as_bytes())
}

/// Whether the transcript past `watch.offset` has a user-input record whose
/// text has `watch.digest`, and the offset past its last whole line read.
pub(super) fn user_input_since(kit: &Kit, watch: &InputWatch) -> Result<InputSeen> {
    let mut file = std::fs::File::open(&watch.path)?;
    let length = file.metadata()?.len();
    // A transcript rewritten shorter is read again from its start.
    let offset = if length < watch.offset {
        0
    } else {
        watch.offset
    };
    file.seek(SeekFrom::Start(offset))?;
    let mut reader = std::io::BufReader::new(file.take(MAX_READ));
    let mut at = offset;
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = reader.read_until(b'\n', &mut line)?;
        if read == 0 || line.last() != Some(&b'\n') {
            return Ok(InputSeen {
                found: false,
                offset: at,
            });
        }
        at += read as u64;
        let Ok(record) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        if kit
            .user_text(&record)
            .is_some_and(|text| input_digest(&text) == watch.digest)
        {
            return Ok(InputSeen {
                found: true,
                offset: at,
            });
        }
    }
}
