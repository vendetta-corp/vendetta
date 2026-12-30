//! Whether a prompt the worker sent reached the transcript.

use super::Kit;
use crate::wire::{InputSeen, InputWatch};
use anyhow::Result;
use serde_json::Value;
use std::io::{BufRead, Read, Seek, SeekFrom};

/// The most of a transcript one look reads.
const MAX_READ: u64 = 4 * 1024 * 1024;

/// What a prompt's text is known by while the worker waits for it to land.
pub fn input_digest(text: &str) -> u64 {
    crate::hash_bytes(text.trim().as_bytes())
}

/// How many lines [`input_digest`]'s text has.
pub fn input_lines(text: &str) -> usize {
    text.trim().lines().count()
}

/// How long [`input_digest`]'s text is.
pub fn input_bytes(text: &str) -> usize {
    text.trim().len()
}

/// Whether the transcript past `watch.offset` has a user-input record whose
/// text has `watch.digest`, or one of a turn stopped before it, and the offset
/// past its last whole line read.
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
    let mut stopped = false;
    loop {
        line.clear();
        let read = reader.read_until(b'\n', &mut line)?;
        if read == 0 || line.last() != Some(&b'\n') {
            return Ok(InputSeen {
                found: false,
                stopped,
                offset: at,
            });
        }
        at += read as u64;
        let Ok(record) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        if kit
            .user_text(&record)
            .is_some_and(|text| holds(&text, watch, kit.joins_queued()))
        {
            return Ok(InputSeen {
                found: true,
                stopped: false,
                offset: at,
            });
        }
        stopped |= kit.stops_turn(&record);
    }
}

/// The most bytes hashed to look through a joined record.
const MAX_HASHED: usize = 16 * 1024 * 1024;

/// Whether `text` is the prompt watched for, or, `joined` (prompts queued
/// behind a turn recorded as one, line by line), holds it as a run of its lines
/// or at its end: pasted behind what a stop put back in the prompt, it goes on
/// in that one's last line.
fn holds(text: &str, watch: &InputWatch, joined: bool) -> bool {
    if input_digest(text) == watch.digest {
        return true;
    }
    if !joined || watch.lines == 0 {
        return false;
    }
    let whole = text.trim().as_bytes();
    if let Some(before) = whole.len().checked_sub(watch.bytes)
        && crate::hash_bytes(&whole[before..]) == watch.digest
    {
        return true;
    }
    let lines: Vec<&str> = text.lines().collect();
    let mut hashed = 0;
    lines
        .windows(watch.lines)
        .map(|run| run.join("\n"))
        .take_while(|run| {
            hashed += run.len();
            hashed <= MAX_HASHED
        })
        .any(|run| input_digest(&run) == watch.digest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn watch(text: &str) -> InputWatch {
        InputWatch {
            path: "/t".into(),
            offset: 0,
            digest: input_digest(text),
            lines: input_lines(text),
            bytes: input_bytes(text),
        }
    }

    #[test]
    fn a_joined_record_holds_each_prompt_it_joined() {
        let long: Vec<String> = (0..300).map(|line| format!("line {line}")).collect();
        let long = long.join("\n");
        let joined = format!("are u using it\nare u using it\nline one\nline two\n{long}\nlast");
        for prompt in ["are u using it", " line one\nline two ", &long, "last"] {
            assert!(holds(&joined, &watch(prompt), true), "{prompt}");
            assert!(!holds(&joined, &watch(prompt), false), "{prompt}");
        }
        assert!(holds(&joined, &watch(&joined), false));
        assert!(!holds(&joined, &watch("never sent"), true));
        assert!(!holds("one", &watch("one\ntwo"), true));
        // Pasted behind what a stop put back.
        let behind = "put back\nand thisnew\nmessage";
        assert!(holds(behind, &watch("new\nmessage"), true));
        assert!(!holds(behind, &watch("new\nmessage"), false));
        assert!(!holds(behind, &watch("new"), true));
    }

    #[test]
    fn input_digest_matches_prompts_with_trailing_backslash_and_guard_space() {
        assert_eq!(input_digest(r"foo\ "), input_digest(r"foo\"));
        assert_eq!(input_digest("foo\\\n "), input_digest("foo\\\n"));
    }
}
