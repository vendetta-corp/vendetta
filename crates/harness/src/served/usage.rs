//! What an agent's own records say about its model, context, and usage: its
//! exact transcript, read incrementally, and the harness's local files beside
//! it. Only numbers and model names are kept; message text never is.

use super::Kit;
use crate::{UsageRecords, hash_bytes, usage::Info};
use anyhow::{Context as _, Result, ensure};
use serde_json::Value;
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::Mutex,
    time::Instant,
};

/// The most transcript one read covers. A longer one is read from this far
/// before its end, and then has no session totals.
const MAX_SCAN_BYTES: u64 = 512 * 1024 * 1024;
/// Longer records are skipped unparsed.
const MAX_LINE_BYTES: usize = 16 * 1024 * 1024;
/// How many transcripts keep their scan, the least recently read dropped first.
const CACHED: usize = 64;

/// What `provider` records about one exact conversation, and the transcript
/// read, if any. A provider without readable records, or a conversation
/// without a transcript yet, gives only its provider.
pub(crate) fn read(
    provider: &Kit,
    session_id: &str,
    hint: Option<&Path>,
) -> Result<(Info, Option<PathBuf>)> {
    let mut info = Info {
        provider: provider.id.clone(),
        ..Info::default()
    };
    if !provider.capabilities.transcripts {
        return Ok((info, None));
    }
    info.supported = true;
    if session_id.is_empty() {
        return Ok((info, None));
    }
    let Some(path) = provider.resolve(session_id, hint)? else {
        return Ok((info, None));
    };
    let mut file = File::open(&path).context("Exact transcript is temporarily unavailable")?;
    let header = provider
        .session_metadata_file(&mut file, session_id)
        .context("Transcript header does not match this conversation")?;
    ensure!(
        header.0 == session_id,
        "Transcript header does not match this conversation"
    );
    let Some(mut found) = scan(&file, &path, session_id, &provider.id, || provider.usage())? else {
        return Ok((info, None));
    };
    found.provider = info.provider;
    found.supported = true;
    Ok((found, Some(path)))
}

/// A transcript's records taken in so far.
struct Scanned {
    path: PathBuf,
    session_id: String,
    provider: String,
    device: u64,
    inode: u64,
    /// The end of the last record taken in, and that record's hash: a
    /// rewritten transcript is read again from its start.
    offset: u64,
    anchor: u64,
    complete: bool,
    used: Instant,
    records: Box<dyn UsageRecords>,
}

vendetta_instance::instance_local! {
    static SCANS: Mutex<Vec<Scanned>> = Mutex::new(Vec::new());
}

fn scans() -> std::sync::MutexGuard<'static, Vec<Scanned>> {
    SCANS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// `None` when the provider reads no usage records.
fn scan(
    file: &File,
    path: &Path,
    session_id: &str,
    provider: &str,
    fresh: impl FnOnce() -> Option<Box<dyn UsageRecords>>,
) -> Result<Option<Info>> {
    scan_within(file, path, session_id, provider, fresh, MAX_SCAN_BYTES)
}

/// Take in the transcript's records since the last read of the same file,
/// or from its start, at most `budget` bytes back, when it was replaced.
fn scan_within(
    file: &File,
    path: &Path,
    session_id: &str,
    provider: &str,
    fresh: impl FnOnce() -> Option<Box<dyn UsageRecords>>,
    budget: u64,
) -> Result<Option<Info>> {
    let metadata = file.metadata()?;
    let end = complete_end(file, metadata.len())?;
    let taken = {
        let mut scans = scans();
        scans
            .iter()
            .position(|scanned| scanned.path == path)
            .map(|index| scans.swap_remove(index))
    };
    let resumed = match taken {
        Some(scanned)
            if scanned.session_id == session_id
                && scanned.device == metadata.dev()
                && scanned.inode == metadata.ino()
                && scanned.offset <= end
                && end - scanned.offset <= budget
                && scanned.provider == provider
                && anchor(file, scanned.offset).ok() == Some(scanned.anchor) =>
        {
            Some(scanned)
        }
        _ => None,
    };
    let mut scanned = match resumed {
        Some(scanned) => scanned,
        None => {
            let Some(records) = fresh() else {
                return Ok(None);
            };
            let start = line_start(file, end.saturating_sub(budget), end)?;
            Scanned {
                path: path.to_owned(),
                session_id: session_id.to_owned(),
                provider: provider.to_owned(),
                device: metadata.dev(),
                inode: metadata.ino(),
                offset: start,
                anchor: 0,
                complete: start == 0,
                used: Instant::now(),
                records,
            }
        }
    };
    let records = &mut scanned.records;
    let markers = records.markers();
    let mut reader = BufReader::with_capacity(1 << 20, file);
    reader.seek(SeekFrom::Start(scanned.offset))?;
    let mut reader = reader.take(end - scanned.offset);
    let mut line = Vec::new();
    while let Some(whole) = read_line(&mut reader, &mut line)? {
        if !whole {
            continue;
        }
        let Ok(text) = std::str::from_utf8(&line) else {
            continue;
        };
        if !markers.iter().any(|marker| text.contains(marker)) {
            continue;
        }
        if let Ok(record) = serde_json::from_str::<Value>(text) {
            records.observe(&record, session_id);
        }
    }
    let info = records.info(scanned.complete, path);
    scanned.offset = end;
    scanned.anchor = anchor(file, end)?;
    scanned.used = Instant::now();
    let mut scans = scans();
    if scans.len() >= CACHED
        && let Some(oldest) = scans
            .iter()
            .enumerate()
            .min_by_key(|(_, scanned)| scanned.used)
            .map(|(index, _)| index)
    {
        scans.swap_remove(oldest);
    }
    scans.push(scanned);
    Ok(Some(info))
}

/// One line without its newline: `Some(false)` for one over the limit,
/// skipped, and `None` at the end.
fn read_line(reader: &mut impl BufRead, line: &mut Vec<u8>) -> io::Result<Option<bool>> {
    line.clear();
    let read = reader
        .by_ref()
        .take(MAX_LINE_BYTES as u64 + 1)
        .read_until(b'\n', line)?;
    if read == 0 {
        return Ok(None);
    }
    if line.last() == Some(&b'\n') {
        line.pop();
        return Ok(Some(true));
    }
    if line.len() > MAX_LINE_BYTES {
        reader.skip_until(b'\n')?;
    }
    line.clear();
    Ok(Some(false))
}

/// The end of the last complete line within the first `len` bytes.
fn complete_end(file: &File, len: u64) -> Result<u64> {
    let lower = len.saturating_sub(MAX_LINE_BYTES as u64);
    let mut end = len;
    let mut buffer = [0u8; 8192];
    while end > lower {
        let start = lower.max(end.saturating_sub(buffer.len() as u64));
        let slice = &mut buffer[..(end - start) as usize];
        std::os::unix::fs::FileExt::read_exact_at(file, slice, start)?;
        if let Some(position) = slice.iter().rposition(|byte| *byte == b'\n') {
            return Ok(start + position as u64 + 1);
        }
        end = start;
    }
    ensure!(
        lower == 0,
        "Transcript record exceeds the 16 MiB safety limit"
    );
    Ok(0)
}

/// The first line start at or after `from`, never past `end`.
fn line_start(file: &File, from: u64, end: u64) -> Result<u64> {
    if from == 0 {
        return Ok(0);
    }
    let mut reader = BufReader::new(file);
    reader.seek(SeekFrom::Start(from - 1))?;
    let skipped = reader.take(end - (from - 1)).skip_until(b'\n')?;
    Ok((from - 1 + skipped as u64).min(end))
}

/// The hash of the complete line that ends at `offset`.
fn anchor(file: &File, offset: u64) -> Result<u64> {
    if offset == 0 {
        return Ok(hash_bytes(&[]));
    }
    let start = complete_end(file, offset - 1)?;
    let mut line = vec![0; (offset - start) as usize];
    std::os::unix::fs::FileExt::read_exact_at(file, &mut line, start)?;
    ensure!(line.ends_with(b"\n"), "Transcript changed while reading");
    Ok(hash_bytes(&line))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// Counts the records it takes in; totals only when it took in all.
    struct Counted(u64);

    impl UsageRecords for Counted {
        fn markers(&self) -> &'static [&'static str] {
            &["\"n\""]
        }
        fn observe(&mut self, _: &Value, _: &str) {
            self.0 += 1;
        }
        fn info(&self, complete: bool, _: &Path) -> Info {
            Info {
                session: complete.then_some(crate::usage::Session {
                    input: 0,
                    output: 0,
                    cache_read: 0,
                    cache_write: 0,
                    reasoning: None,
                    cost_usd: None,
                    responses: self.0,
                }),
                ..Info::default()
            }
        }
    }

    fn counted() -> Option<Box<dyn UsageRecords>> {
        Some(Box::new(Counted(0)))
    }

    #[test]
    fn a_transcript_longer_than_the_budget_has_no_session_totals() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("long.jsonl");
        let mut file = File::create(&path).unwrap();
        writeln!(file, "{{\"n\":1}}").unwrap();
        writeln!(file, "{{\"n\":2}}").unwrap();
        drop(file);
        let file = File::open(&path).unwrap();
        let tail = "{\"n\":2}\n".len() as u64;
        let info = scan_within(&file, &path, "s", "a", counted, tail + 3)
            .unwrap()
            .unwrap();
        assert!(info.session.is_none());
        // The same records within the budget, as a transcript of their own.
        let whole = dir.path().join("whole.jsonl");
        std::fs::copy(&path, &whole).unwrap();
        let file = File::open(&whole).unwrap();
        let info = scan_within(&file, &whole, "s", "a", counted, 4096)
            .unwrap()
            .unwrap();
        assert_eq!(info.session.unwrap().responses, 2);
    }

    #[test]
    fn long_records_are_skipped_whole() {
        let mut input = Vec::new();
        input.extend(b"short\n");
        input.extend(vec![b'x'; MAX_LINE_BYTES + 10]);
        input.extend(b"\nnext\n");
        let mut reader = io::Cursor::new(input);
        let mut line = Vec::new();
        assert_eq!(read_line(&mut reader, &mut line).unwrap(), Some(true));
        assert_eq!(line, b"short");
        assert_eq!(read_line(&mut reader, &mut line).unwrap(), Some(false));
        assert!(line.is_empty());
        assert_eq!(read_line(&mut reader, &mut line).unwrap(), Some(true));
        assert_eq!(line, b"next");
        assert_eq!(read_line(&mut reader, &mut line).unwrap(), None);
    }
}
