//! One tool call in full, found in a transcript by its line's key: what the
//! owner sees when they expand a tool line. Read backwards from the
//! transcript's end in chunks, within a byte and a time budget; nothing is
//! kept of it.

use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    fs::{File, Metadata, OpenOptions},
    io::{Read, Seek, SeekFrom},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use super::{Kit, tool_input::input_fields};
use vendetta_protocol::relayed::{
    DETAIL_OUTPUT_BYTES, DETAIL_OUTPUT_LINES, ToolDetail, ToolStatus,
};

/// How far back from the transcript's end a call is looked for.
pub(super) const SCAN_BYTES: u64 = 64 * 1024 * 1024;
/// How long the look may take, kept below a plugin's heartbeat.
pub(super) const SCAN_TIME: Duration = Duration::from_secs(2);
pub(super) const CHUNK: u64 = 2 * 1024 * 1024;

pub(crate) fn read_tool_detail(
    provider: &Kit,
    session_id: &str,
    hint: Option<&Path>,
    key: &str,
) -> Result<Option<ToolDetail>> {
    ensure!(
        provider.capabilities.transcripts,
        "unsupported: {provider} keeps no transcripts"
    );
    ensure!(
        !session_id.is_empty()
            && !key.is_empty()
            && key.len() <= 32
            && key.bytes().all(|byte| byte.is_ascii_alphanumeric()),
        "invalid: exact session and tool key required"
    );
    let (mut file, metadata, _) = open_exact(provider, session_id, hint)?;
    let deadline = Instant::now() + SCAN_TIME;
    let mut found = Found::default();
    let max_line = crate::served::transcripts::MAX_LINE_BYTES as u64;
    scan_back(
        &mut file,
        metadata.len(),
        metadata.len().saturating_sub(SCAN_BYTES),
        deadline,
        CHUNK,
        max_line,
        |_, line| {
            let Ok(value) = serde_json::from_slice::<Value>(line) else {
                return false;
            };
            found.take(provider, &value, key);
            found.call.is_some()
        },
    )?;
    Ok(found.detail(provider, key))
}

/// The transcript of `session_id` itself, open to read, and where it is.
pub(super) fn open_exact(
    provider: &Kit,
    session_id: &str,
    hint: Option<&Path>,
) -> Result<(File, Metadata, PathBuf)> {
    let path = provider
        .resolve(session_id, hint)?
        .context("Exact transcript is temporarily unavailable")?;
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path)
        .context("Exact transcript is temporarily unavailable")?;
    let metadata = file.metadata()?;
    ensure!(metadata.is_file(), "Transcript is not a regular file");
    ensure!(
        provider
            .session_metadata_file(&mut file, session_id)
            .is_some(),
        "Transcript header does not match this conversation"
    );
    Ok((file, metadata, path))
}

#[derive(Default)]
struct Found {
    /// The call: its name and whole input.
    call: Option<(String, Value)>,
    /// Its result: the text, and whether it failed.
    result: Option<(Option<String>, bool)>,
}

impl Found {
    fn take(&mut self, provider: &Kit, value: &Value, key: &str) {
        let plugin = provider.plugin;
        // Seen newest first: the last result written is the first met.
        if self.result.is_none() {
            // Only a record that answers this call is read further.
            if let Some(id) = provider
                .answered(value)
                .into_iter()
                .find(|id| crate::edits::key_of(id) == key)
            {
                let failed = plugin.failed(value).contains(&id);
                self.result = Some((plugin.result_text(value, id), failed));
            }
        }
        let calls = plugin.full_calls(value);
        if calls.is_empty() {
            return;
        }
        let ids = plugin.call_ids(value);
        for (index, (own, name, input)) in calls.into_iter().enumerate() {
            let id = ids
                .get(index)
                .cloned()
                .flatten()
                .or_else(|| own.map(str::to_owned));
            if id.is_some_and(|id| crate::edits::key_of(&id) == key) {
                self.call = Some((
                    name.to_owned(),
                    provider.plugin.call_input(input).into_owned(),
                ));
            }
        }
    }

    fn detail(self, provider: &Kit, key: &str) -> Option<ToolDetail> {
        let (name, input) = self.call?;
        let (input, input_truncated) = input_fields(&input);
        let (status, output) = match self.result {
            Some((text, true)) => (ToolStatus::Failed, text),
            Some((text, false)) => (ToolStatus::Ok, text),
            None if provider.plugin.records_results() => (ToolStatus::Running, None),
            None => (ToolStatus::Ok, None),
        };
        let (output, output_truncated) = match output {
            Some(text) => {
                let (text, cut) = tail(&text);
                (Some(text), cut)
            }
            None => (None, false),
        };
        Some(ToolDetail {
            key: key.to_owned(),
            name,
            status,
            input,
            input_truncated,
            output,
            output_truncated,
        })
    }
}

/// Each complete line from `floor` to `len`, with where it starts, the newest chunk of
/// `base` bytes first and in order within it, until a chunk in which `each`
/// said stop, or the time is up. A call's result comes after it: the chunk
/// holding the call is read whole. A line longer than the chunk is read by
/// growing the chunk, up to `max_line`; a longer one is not read at all.
/// False when the time was up first: what comes before is not read.
pub(super) fn scan_back(
    file: &mut File,
    len: u64,
    floor: u64,
    deadline: Instant,
    base: u64,
    max_line: u64,
    mut each: impl FnMut(u64, &[u8]) -> bool,
) -> Result<bool> {
    let mut end = len;
    let mut chunk = base;
    // `end` is inside a line over the limit, which is passed over.
    let mut skipping = false;
    while end > floor && Instant::now() < deadline {
        let start = end.saturating_sub(chunk).max(floor);
        let mut bytes = vec![0; (end - start) as usize];
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(&mut bytes)?;
        if skipping {
            // What follows this chunk's last newline is the start of that line.
            match bytes.iter().rposition(|byte| *byte == b'\n') {
                Some(at) => {
                    bytes.truncate(at + 1);
                    skipping = false;
                }
                None if start == 0 || start == floor => return Ok(true),
                None => {
                    end = start;
                    continue;
                }
            }
        }
        // A line cut by the chunk's start belongs to the next, earlier chunk.
        let from = if start == 0 {
            0
        } else {
            // The last byte may be the newline that ends the line before it.
            let before = &bytes[..bytes.len() - 1];
            match before.iter().position(|byte| *byte == b'\n') {
                Some(at) => at + 1,
                None if start == floor => return Ok(true),
                // One line longer than the chunk: read it whole, if it may be.
                None if chunk < max_line => {
                    chunk = (chunk * 2).min(max_line);
                    continue;
                }
                None => {
                    skipping = true;
                    chunk = base;
                    end = start;
                    continue;
                }
            }
        };
        let mut stop = false;
        let mut at = start + from as u64;
        for line in bytes[from..].split_inclusive(|byte| *byte == b'\n') {
            // The last line may still be written: it is not a record yet.
            if line.ends_with(b"\n") {
                stop |= each(at, line);
            }
            at += line.len() as u64;
        }
        if stop || start == 0 || start == floor {
            return Ok(true);
        }
        chunk = base;
        end = start + from as u64;
    }
    Ok(end <= floor)
}

fn tail(text: &str) -> (String, bool) {
    end_of(text, DETAIL_OUTPUT_LINES, DETAIL_OUTPUT_BYTES)
}

/// The end of `text`: its last lines within the line and byte caps, and whether
/// it is cut.
pub(super) fn end_of(text: &str, most_lines: usize, most_bytes: usize) -> (String, bool) {
    let text = text.trim_end_matches(['\n', '\r']);
    let lines: Vec<&str> = text.split('\n').collect();
    let mut cut = lines.len() > most_lines;
    let kept = lines[lines.len().saturating_sub(most_lines)..].join("\n");
    if kept.len() <= most_bytes {
        return (kept, cut);
    }
    cut = true;
    let mut start = kept.len() - most_bytes;
    while !kept.is_char_boundary(start) {
        start += 1;
    }
    (kept[start..].to_owned(), cut)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_output_keeps_its_end() {
        let many: String = (0..100).map(|n| format!("line {n}\n")).collect();
        let (out, cut) = tail(&many);
        assert!(
            cut && out.starts_with("line 60") && out.ends_with("line 99"),
            "{out}"
        );
        let (short, cut) = tail("done\n");
        assert_eq!((short.as_str(), cut), ("done", false));
        let (wide, cut) = tail(&"x".repeat(DETAIL_OUTPUT_BYTES * 2));
        assert!(cut && wide.len() == DETAIL_OUTPUT_BYTES);
    }

    #[test]
    fn scanning_back_reads_every_line_once_newest_chunk_first() {
        use std::io::Write;
        let mut file = tempfile::tempfile().unwrap();
        let lines: Vec<String> = (0..2000).map(|n| format!("{{\"n\":{n}}}\n")).collect();
        for line in &lines {
            file.write_all(line.as_bytes()).unwrap();
        }
        file.write_all(b"{\"partial\"").unwrap();
        let len = file.metadata().unwrap().len();
        let mut seen = Vec::new();
        scan_back(
            &mut file,
            len,
            0,
            Instant::now() + Duration::from_secs(5),
            4096,
            1 << 20,
            |_, line| {
                seen.push(String::from_utf8(line.to_vec()).unwrap());
                false
            },
        )
        .unwrap();
        seen.sort();
        let mut want = lines.clone();
        want.sort();
        assert_eq!(seen, want);
    }

    #[test]
    fn a_scan_its_time_cut_says_so() {
        use std::io::Write;
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(b"{}\n{}\n").unwrap();
        let mut whole = |deadline| {
            let mut lines = 0;
            let whole = scan_back(&mut file, 6, 0, deadline, 4096, 1 << 20, |_, _| {
                lines += 1;
                false
            });
            (whole.unwrap(), lines)
        };
        assert_eq!(whole(Instant::now()), (false, 0));
        assert_eq!(whole(Instant::now() + Duration::from_secs(5)), (true, 2));
    }

    #[test]
    fn a_chunk_holding_the_call_is_read_whole_and_older_ones_not_at_all() {
        use std::io::Write;
        let mut file = tempfile::tempfile().unwrap();
        for n in 0..2000 {
            writeln!(file, "{{\"n\":{n}}}").unwrap();
        }
        let len = file.metadata().unwrap().len();
        let mut seen = Vec::new();
        scan_back(
            &mut file,
            len,
            0,
            Instant::now() + Duration::from_secs(5),
            4096,
            1 << 20,
            |_, line| {
                let n: u32 = std::str::from_utf8(line).unwrap().trim()[5..]
                    .trim_end_matches('}')
                    .parse()
                    .unwrap();
                seen.push(n);
                n == 1500
            },
        )
        .unwrap();
        // Its result comes after it: the lines after it in its chunk were read too.
        assert!(seen.contains(&1500) && seen.contains(&1501) && seen.contains(&1999));
        assert!(!seen.contains(&0) && seen.len() < 800, "{}", seen.len());
    }

    #[test]
    fn a_line_longer_than_the_chunk_is_read_whole_and_one_over_the_limit_is_passed_over() {
        use std::io::Write;
        let mut file = tempfile::tempfile().unwrap();
        for n in 0..50 {
            writeln!(file, "{{\"n\":{n}}}").unwrap();
        }
        // Over the chunk, within the limit; then over the limit; then a short one,
        // each ending the file's chunk with its newline.
        writeln!(file, "{{\"big\":\"{}\"}}", "a".repeat(10_000)).unwrap();
        writeln!(file, "{{\"huge\":\"{}\"}}", "b".repeat(100_000)).unwrap();
        writeln!(file, "{{\"last\":1}}").unwrap();
        writeln!(file, "{{\"large\":\"{}\"}}", "c".repeat(10_000)).unwrap();
        let len = file.metadata().unwrap().len();
        let mut seen = Vec::new();
        scan_back(
            &mut file,
            len,
            0,
            Instant::now() + Duration::from_secs(5),
            1024,
            64 * 1024,
            |_, line| {
                seen.push(String::from_utf8_lossy(&line[..line.len().min(12)]).into_owned());
                false
            },
        )
        .unwrap();
        let has = |start: &str| seen.iter().any(|line| line.starts_with(start));
        assert!(has("{\"large\""), "{seen:?}");
        assert!(has("{\"last\""), "{seen:?}");
        assert!(!has("{\"huge\""), "a line over the limit was read");
        assert!(has("{\"big\""), "{seen:?}");
        assert!(has("{\"n\":0}") && has("{\"n\":49}"), "{seen:?}");
        assert_eq!(seen.len(), 53, "{seen:?}");
    }
}
