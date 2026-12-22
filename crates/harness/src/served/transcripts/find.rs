//! Finding one whole record in a transcript that moved under its reader.

use anyhow::Result;
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
};

use super::MAX_LINE_BYTES;
use crate::MAX_SCAN_BYTES;

/// How far back a record is looked for: past any real transcript's size, and
/// bounded, so a call on a damaged one ends.
pub(super) const MAX_BYTES: u64 = 512 * 1024 * 1024;

/// A record as it stands in the file, its newline with it.
pub(super) struct Found {
    pub(super) start: u64,
    pub(super) line: Vec<u8>,
    /// No other record up to the end of the file matched as well.
    pub(super) alone: bool,
}

/// The newest whole record within the last `within` bytes of the first `len`
/// that `matches`. Read back from the end one window at a time, so what is
/// near the end is found at the cost of a window, whatever the file's size;
/// a record over the bound never matches.
pub(super) fn newest(
    file: &mut File,
    len: u64,
    within: u64,
    mut matches: impl FnMut(&[u8]) -> bool,
) -> Result<Option<Found>> {
    let floor = len.saturating_sub(within);
    // What was read of the record the last window began inside, which is
    // none of a record past the bound: its rest is passed over.
    let mut rest = Vec::new();
    let mut over_long = false;
    let mut end = len;
    while end > floor {
        let start = end.saturating_sub(MAX_SCAN_BYTES).max(floor);
        let mut window = vec![0; (end - start) as usize];
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(&mut window)?;
        // Only a window at the file's start begins with a whole record.
        let first = if start == 0 {
            Some(0)
        } else {
            window
                .iter()
                .position(|byte| *byte == b'\n')
                .map(|at| at + 1)
        };
        end = start;
        if over_long {
            // Its last newline ends the record before the over-long one.
            let whole = window.iter().rposition(|byte| *byte == b'\n');
            window.truncate(whole.map_or(0, |at| at + 1));
            over_long = whole.is_none();
        } else {
            window.append(&mut rest);
        }
        let Some(first) = first.filter(|_| !over_long) else {
            over_long |= window.len() > MAX_LINE_BYTES;
            rest = if over_long { Vec::new() } else { window };
            continue;
        };
        let mut found: Option<Found> = None;
        let mut next = window.len();
        for line in window[first..].split_inclusive(|byte| *byte == b'\n').rev() {
            next -= line.len();
            if !line.ends_with(b"\n") || line.len() > MAX_LINE_BYTES || !matches(line) {
                continue;
            }
            match &mut found {
                Some(found) => found.alone = false,
                None => {
                    found = Some(Found {
                        start: start + next as u64,
                        line: line.to_vec(),
                        alone: true,
                    });
                }
            }
        }
        if found.is_some() {
            return Ok(found);
        }
        window.truncate(first);
        rest = window;
    }
    Ok(None)
}
