//! What an agent's own records say about its model, context, and usage: its
//! exact transcript, read incrementally, and the provider's local files beside
//! it. Only numbers and model names are kept; message text never is.

use crate::agents::transcripts::hash_bytes;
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
use vendetta_protocol::Provider;

/// The most transcript one read covers. A longer one is read from this far
/// before its end, and then has no session totals.
const MAX_SCAN_BYTES: u64 = 512 * 1024 * 1024;
/// Longer records are skipped unparsed.
const MAX_LINE_BYTES: usize = 16 * 1024 * 1024;
/// How many transcripts keep their scan, the least recently read dropped first.
const CACHED: usize = 64;

use vendetta_provider::UsageRecords;
pub(crate) use vendetta_provider::usage::{
    ContextUse, Info, Limit, Model, Tokens, count, label, timestamp_ms,
};

/// A reading of transcript records still in core (omp's), until its provider
/// crate implements `UsageRecords` itself.
pub(super) trait Records: Default + Send + 'static {
    /// Only records containing one of these are parsed; the rest are skipped.
    const MARKERS: &'static [&'static str];
    /// Take in one record of the exact conversation, oldest first.
    fn observe(&mut self, record: &Value, session_id: &str);
    /// What the records say. `complete` when every record since the start was taken in.
    fn info(&self, complete: bool, transcript: &Path) -> Info;
}

/// A core `Records` as the contract's `UsageRecords`.
#[derive(Default)]
pub(super) struct Core<R>(R);

impl<R: Records> UsageRecords for Core<R> {
    fn markers(&self) -> &'static [&'static str] {
        R::MARKERS
    }
    fn observe(&mut self, record: &Value, session_id: &str) {
        self.0.observe(record, session_id);
    }
    fn info(&self, complete: bool, transcript: &Path) -> Info {
        self.0.info(complete, transcript)
    }
}

/// What `provider` records about one exact conversation, and the transcript
/// read, if any. A provider without readable records, or a conversation
/// without a transcript yet, gives only its provider.
pub(crate) fn read(
    provider: &str,
    session_id: &str,
    hint: Option<&Path>,
) -> Result<(Info, Option<PathBuf>)> {
    let mut info = Info {
        provider: provider.to_owned(),
        ..Info::default()
    };
    let Some(parsed) = Provider::parse(provider).filter(|provider| provider.has_transcripts())
    else {
        return Ok((info, None));
    };
    info.supported = true;
    if session_id.is_empty() {
        return Ok((info, None));
    }
    let Some(path) = super::resolve_session_file(parsed, session_id, hint)? else {
        return Ok((info, None));
    };
    let mut file = File::open(&path).context("Exact transcript is temporarily unavailable")?;
    let header = super::session_metadata_file(&mut file, parsed, session_id)
        .context("Transcript header does not match this conversation")?;
    ensure!(
        header.0 == session_id,
        "Transcript header does not match this conversation"
    );
    let plugin = super::registry::plugin(parsed);
    // omp's reader stays in core until vendetta-provider-omp implements `usage`.
    let fresh = || match parsed {
        Provider::Omp => Some(Box::<Core<super::omp::Usage>>::default() as Box<dyn UsageRecords>),
        _ => plugin.usage(),
    };
    let Some(mut found) = scan(&file, &path, session_id, parsed, fresh)? else {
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
    provider: Provider,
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

static SCANS: Mutex<Vec<Scanned>> = Mutex::new(Vec::new());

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
    provider: Provider,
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
    provider: Provider,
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
                provider,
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
pub(crate) mod tests {
    use super::*;
    use serde_json::json;
    use std::{fs, io::Write};
    use vendetta_provider::usage::{Credits, Session};

    /// Records as one compact JSON line each, the way providers write them.
    pub(crate) fn lines(records: &[Value]) -> String {
        records.iter().map(|record| format!("{record}\n")).collect()
    }

    pub(crate) fn append(path: &Path, records: &[Value]) {
        fs::OpenOptions::new()
            .append(true)
            .open(path)
            .unwrap()
            .write_all(lines(records).as_bytes())
            .unwrap();
    }

    fn future() -> String {
        (chrono::Utc::now() + chrono::Duration::days(1)).to_rfc3339()
    }

    fn codex_records() -> Option<Box<dyn UsageRecords>> {
        crate::agents::providers::registry::plugin(Provider::Codex).usage()
    }

    const CODEX_ID: &str = "01a0856c-bfb2-7e93-bb7b-edcb7077de70";
    const OMP_ID: &str = "01a10c46-bcad-7172-95c1-f8d8e2f28d6f";

    /// A Codex rollout of one exact conversation and its records so far.
    pub(crate) fn codex_rollout(dir: &Path, records: &[Value]) -> PathBuf {
        let folder = dir.join("sessions/2026/10/30");
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join(format!("rollout-2026-10-30T01-00-00-{CODEX_ID}.jsonl"));
        let header = json!({"timestamp":"2026-10-30T01:00:00.000Z","type":"session_meta",
            "payload":{"id":CODEX_ID,"cwd":dir,"model_provider":"openai"}});
        let mut all = vec![header];
        all.extend_from_slice(records);
        fs::write(&path, lines(&all)).unwrap();
        path
    }

    pub(crate) fn codex_id() -> &'static str {
        CODEX_ID
    }

    fn claude_response(id: &str, at: &str, usage: Value) -> Value {
        json!({"parentUuid":"p","isSidechain":false,"type":"assistant","uuid":format!("{id}-{at}"),
            "timestamp":at,"sessionId":crate::agents::providers::sessions::tests::CLAUDE_ID,
            "requestId":format!("req-{id}"),"requestedModel":"claude-opus-5-5",
            "effort":"high","perTurnEffort":"high",
            "message":{"model":"claude-opus-5-5","id":id,"type":"message","role":"assistant",
                "stop_reason":"tool_use","usage":usage,
                "content":[{"type":"text","text":"never kept"}]}})
    }

    fn claude_command_output(at: &str, text: &str) -> Value {
        json!({"parentUuid":"p","isSidechain":false,"type":"user","uuid":format!("out-{at}"),
            "timestamp":at,"sessionId":crate::agents::providers::sessions::tests::CLAUDE_ID,
            "message":{"role":"user","content":format!("<local-command-stdout>{text}</local-command-stdout>")}})
    }

    #[test]
    fn claude_shows_effort_and_model_changed_since_the_last_response() {
        use crate::agents::providers::sessions::tests::{CLAUDE_ID, claude_record};
        let dir = crate::test_support::tempdir().unwrap();
        let config = dir.path().join("config");
        let project = config.join("projects/-encoded-project");
        let catalogs = config.join("cache/model-catalog");
        fs::create_dir_all(&project).unwrap();
        fs::create_dir_all(&catalogs).unwrap();
        fs::write(
            catalogs.join("cc.json"),
            json!({"fetchedAt":1,"catalog":{"config":{"models":[
            {"id":"claude-opus-5-5","name":"Opus 5.5","runtime":{"max_input_tokens":1000000}},
            {"id":"claude-sonnet-5-5","name":"Sonnet 5.5","runtime":{"max_input_tokens":200000}}]}}})
            .to_string(),
        )
        .unwrap();
        let path = project.join(format!("{CLAUDE_ID}.jsonl"));
        let usage = json!({"input_tokens":1,"output_tokens":2});
        let shown = |path: &Path| {
            let model = read("claude", CLAUDE_ID, Some(path))
                .unwrap()
                .0
                .model
                .unwrap();
            (model.id, model.name, model.effort)
        };
        fs::write(
            &path,
            lines(&[
                claude_record(dir.path()),
                claude_response("msg_a", "2026-10-30T01:00:01.000Z", usage.clone()),
                claude_command_output(
                    "2026-10-30T01:00:02.000Z",
                    "Set effort level to max (this session only): Maximum capability",
                ),
            ]),
        )
        .unwrap();
        assert_eq!(
            shown(&path),
            (
                "claude-opus-5-5".into(),
                "Opus 5.5".into(),
                Some("max".into())
            )
        );
        append(
            &path,
            &[claude_command_output(
                "2026-10-30T01:00:03.000Z",
                "Effort level set to auto",
            )],
        );
        assert_eq!(shown(&path).2, None);
        append(
            &path,
            &[claude_command_output(
                "2026-10-30T01:00:04.000Z",
                "Set effort level to low (saved as your default for new sessions): Quick",
            )],
        );
        assert_eq!(shown(&path).2, Some("low".into()));
        // A refused level changes nothing.
        append(
            &path,
            &[claude_command_output(
                "2026-10-30T01:00:05.000Z",
                "Unknown option: bogus. Options: low, medium, high, xhigh, max, auto",
            )],
        );
        assert_eq!(shown(&path).2, Some("low".into()));
        // A switched model shows by its catalog id; its effort is unknown until set or answered.
        append(
            &path,
            &[claude_command_output(
                "2026-10-30T01:00:06.000Z",
                "Set model to `Sonnet 5.5` and saved as your default for new sessions",
            )],
        );
        assert_eq!(
            shown(&path),
            ("claude-sonnet-5-5".into(), "Sonnet 5.5".into(), None)
        );
        let (info, _) = read("claude", CLAUDE_ID, Some(&path)).unwrap();
        assert_eq!(info.context.unwrap().window, Some(200_000));
        append(
            &path,
            &[claude_command_output(
                "2026-10-30T01:00:07.000Z",
                "Set effort level to xhigh (saved as your default for new sessions): Deeper",
            )],
        );
        assert_eq!(shown(&path).2, Some("xhigh".into()));
        // A model the catalog does not list shows by Claude's name for it.
        append(
            &path,
            &[claude_command_output(
                "2026-10-30T01:00:08.000Z",
                "Set model to `Opus 6 (default)` and saved as your default for new sessions",
            )],
        );
        assert_eq!(shown(&path), ("Opus 6".into(), "Opus 6".into(), None));
        // The next response is the session's own word again.
        append(
            &path,
            &[claude_response("msg_b", "2026-10-30T01:00:09.000Z", usage)],
        );
        assert_eq!(
            shown(&path),
            (
                "claude-opus-5-5".into(),
                "Opus 5.5".into(),
                Some("high".into())
            )
        );
    }

    #[test]
    fn claude_reads_model_context_deduplicated_totals_and_its_account() {
        use crate::agents::providers::sessions::tests::{CLAUDE_ID, claude_record};
        let dir = crate::test_support::tempdir().unwrap();
        let config = dir.path().join("config");
        let project = config.join("projects/-encoded-project");
        let catalogs = config.join("cache/model-catalog");
        fs::create_dir_all(&project).unwrap();
        fs::create_dir_all(&catalogs).unwrap();
        // The newest cached catalog names the model and its window.
        fs::write(
            catalogs.join("old-cc.json"),
            json!({"fetchedAt":1,"catalog":{"config":{"models":[
            {"id":"claude-opus-5-5","name":"Old name","runtime":{"max_input_tokens":200000}}]}}})
            .to_string(),
        )
        .unwrap();
        fs::write(
            catalogs.join("new-cc.json"),
            json!({"fetchedAt":2,"catalog":{"config":{"models":[
            {"id":"claude-opus-5-5","name":"Opus 5.5","runtime":{"max_input_tokens":1000000}}]}}})
            .to_string(),
        )
        .unwrap();
        fs::write(
            config.join(".claude.json"),
            json!({
            "oauthAccount":{"accountUuid":"account","organizationType":"claude_max",
                "organizationRateLimitTier":"default_claude_max_20x","emailAddress":"never@read"},
            "cachedUsageUtilization":{"fetchedAtMs":5,"accountUuid":"account","utilization":{
                "five_hour":{"utilization":42,"resets_at":future()},
                "seven_day":{"utilization":18,"resets_at":"2020-01-01T00:00:00Z"},
                "seven_day_opus":{"utilization":7,"resets_at":future()},
                "seven_day_sonnet":null}}})
            .to_string(),
        )
        .unwrap();
        let path = project.join(format!("{CLAUDE_ID}.jsonl"));
        let first = json!({"input_tokens":10,"cache_creation_input_tokens":100,
            "cache_read_input_tokens":1000,"output_tokens":50,
            "output_tokens_details":{"thinking_tokens":20},"speed":"standard",
            "iterations":[{"type":"message","input_tokens":10,"cache_creation_input_tokens":100,
                "cache_read_input_tokens":1000,"output_tokens":50}]});
        let mut thinking = claude_response("msg_a", "2026-10-30T01:00:01.000Z", first.clone());
        thinking["thinkingDisplay"] = json!("summarized");
        let mut sidechain = claude_response("msg_side", "2026-10-30T01:00:02.000Z", first.clone());
        sidechain["isSidechain"] = json!(true);
        let mut synthetic = claude_response(
            "msg_err",
            "2026-10-30T01:00:02.000Z",
            json!({"input_tokens":0,"output_tokens":0}),
        );
        synthetic["message"]["model"] = json!("<synthetic>");
        let mut other = claude_response("msg_other", "2026-10-30T01:00:02.000Z", first.clone());
        other["sessionId"] = json!("11111111-1111-4111-8111-111111111111");
        // The last model iteration, past an advisor's, is the context.
        let second = json!({"input_tokens":5,"cache_creation_input_tokens":0,
            "cache_read_input_tokens":1200,"output_tokens":30,
            "iterations":[{"type":"message","input_tokens":1,"cache_creation_input_tokens":0,
                "cache_read_input_tokens":1100,"output_tokens":10},
                {"type":"advisor_message","input_tokens":9,"cache_creation_input_tokens":0,
                "cache_read_input_tokens":9,"output_tokens":9}]});
        fs::write(&path, lines(&[
            claude_record(dir.path()),
            json!({"type":"api-request","sessionId":CLAUDE_ID,"querySource":"repl_main_thread",
                "params":{"model":"claude-opus-5-5","betas":["claude-code-20250219"]}}),
            thinking,
            // The same response's next content block repeats its usage.
            claude_response("msg_a", "2026-10-30T01:00:01.500Z", first),
            sidechain,
            synthetic,
            other,
            claude_response("msg_b", "2026-10-30T01:00:03.000Z", second),
            json!({"type":"cost-state","sessionId":CLAUDE_ID,"totalCostUSD":1.5,"modelUsage":{}}),
        ])).unwrap();
        let (info, read_path) = read("claude", CLAUDE_ID, Some(&path)).unwrap();
        assert_eq!(read_path.unwrap(), fs::canonicalize(&path).unwrap());
        assert_eq!(info.as_of_ms, Some(1793322003000));
        assert_eq!(
            info.model,
            Some(Model {
                id: "claude-opus-5-5".into(),
                name: "Opus 5.5".into(),
                provider: None,
                effort: Some("high".into()),
                detail: Some("thinking summarized".into()),
            })
        );
        assert_eq!(
            info.context,
            Some(ContextUse {
                used: 1111,
                window: Some(1_000_000)
            })
        );
        assert_eq!(
            info.session,
            Some(Session {
                input: 15,
                output: 80,
                cache_read: 2200,
                cache_write: 100,
                reasoning: Some(20),
                cost_usd: Some(1.5),
                responses: 2,
            })
        );
        assert_eq!(info.plan.as_deref(), Some("max 20x"));
        let limits: Vec<_> = info
            .limits
            .iter()
            .map(|limit| {
                (
                    limit.name.as_str(),
                    limit.scope.as_deref(),
                    limit.used_percent,
                    limit.window_minutes,
                    limit.as_of_ms,
                )
            })
            .collect();
        assert_eq!(
            limits,
            [
                ("5-hour", None, 42.0, Some(300), Some(5)),
                ("weekly", Some("Opus"), 7.0, Some(10080), Some(5))
            ]
        );
        let serialized = serde_json::to_string(&info).unwrap();
        assert!(!serialized.contains("never"), "{serialized}");

        // Appended records are read on their own; a later response makes the
        // stopped session's cost stale, and an unlisted model's window unknown.
        let mut fast = claude_response(
            "msg_c",
            "2026-10-30T01:00:04.000Z",
            json!({"input_tokens":1,"cache_creation_input_tokens":0,"cache_read_input_tokens":0,
                "output_tokens":2,"speed":"fast"}),
        );
        fast["message"]["model"] = json!("claude-haiku-4-5-20251001");
        fast["requestedModel"] = json!("claude-haiku-4-5-20251001");
        fast["perTurnEffort"] = json!("max");
        append(&path, &[fast]);
        let (info, _) = read("claude", CLAUDE_ID, Some(&path)).unwrap();
        let model = info.model.unwrap();
        assert_eq!(
            (model.name.as_str(), model.detail.as_deref()),
            ("Haiku 4.5", Some("fast mode, max effort this turn"))
        );
        assert_eq!(
            info.context,
            Some(ContextUse {
                used: 3,
                window: None
            })
        );
        let session = info.session.unwrap();
        assert_eq!(
            (session.responses, session.input, session.cost_usd),
            (3, 16, None)
        );
        // The million-token beta on the main thread's requests sets the window.
        append(
            &path,
            &[json!({"type":"api-request","sessionId":CLAUDE_ID,
            "querySource":"repl_main_thread:outputStyle:Concise",
            "params":{"betas":["context-1m-2025-08-07"]}})],
        );
        let (info, _) = read("claude", CLAUDE_ID, Some(&path)).unwrap();
        assert_eq!(info.context.unwrap().window, Some(1_000_000));

        // A rewritten transcript is read again from its start.
        fs::write(&path, lines(&[claude_record(dir.path())])).unwrap();
        let (info, _) = read("claude", CLAUDE_ID, Some(&path)).unwrap();
        assert!(info.model.is_none() && info.context.is_none());
        assert_eq!(info.session.unwrap().responses, 0);

        // Without the account's files, nothing is guessed.
        fs::remove_file(config.join(".claude.json")).unwrap();
        fs::remove_dir_all(&catalogs).unwrap();
        append(
            &path,
            &[claude_response(
                "msg_d",
                "2026-10-30T01:00:05.000Z",
                json!({"input_tokens":1,"output_tokens":1}),
            )],
        );
        let (info, _) = read("claude", CLAUDE_ID, Some(&path)).unwrap();
        assert_eq!(
            info.context,
            Some(ContextUse {
                used: 2,
                window: None
            })
        );
        assert!(info.limits.is_empty() && info.plan.is_none());
    }

    fn token_count(total: Value, last: Value, limits: Value) -> Value {
        json!({"timestamp":"2026-10-30T01:00:05.000Z","type":"event_msg","payload":{"type":"token_count",
            "info":{"total_token_usage":total,"last_token_usage":last,"model_context_window":258400},
            "rate_limits":limits}})
    }

    fn codex_usage(input: u64, cached: u64, written: u64, output: u64, reasoning: u64) -> Value {
        json!({"input_tokens":input,"cached_input_tokens":cached,"cache_write_input_tokens":written,
            "output_tokens":output,"reasoning_output_tokens":reasoning,"total_tokens":input + output})
    }

    #[test]
    fn codex_reads_turn_settings_lifetime_totals_and_newest_limits() {
        let dir = crate::test_support::tempdir().unwrap();
        let reset = (chrono::Utc::now() + chrono::Duration::days(1)).timestamp();
        let first = codex_usage(1000, 800, 0, 100, 40);
        let path = codex_rollout(
            dir.path(),
            &[
                json!({"timestamp":"2026-10-30T01:00:01.000Z","type":"turn_context","payload":{
                "model":"gpt-6-astra","effort":"xhigh","summary":"detailed",
                "collaboration_mode":{"mode":"plan","settings":{}}}}),
                token_count(
                    first.clone(),
                    first.clone(),
                    json!({"limit_id":"codex","limit_name":null,
                "primary":{"used_percent":12.5,"window_minutes":300,"resets_at":reset},
                "secondary":{"used_percent":40.0,"window_minutes":10080,"resets_at":1},
                "credits":{"has_credits":true,"unlimited":false,"balance":"5.2"},"plan_type":"pro"}),
                ),
                // A repeated report is not another response.
                token_count(first.clone(), first, Value::Null),
                token_count(
                    codex_usage(3000, 2500, 100, 300, 90),
                    codex_usage(2000, 1700, 100, 200, 50),
                    Value::Null,
                ),
                json!({"timestamp":"2026-10-30T01:00:06.000Z","type":"event_msg","payload":{"type":"token_count",
                "info":null,"rate_limits":{"limit_id":"codex_bengalfox","limit_name":"GPT-5.3-Codex-Spark",
                "primary":{"used_percent":3.0,"window_minutes":10080,"resets_at":reset},
                "secondary":null,"credits":null,"plan_type":"pro"}}}),
            ],
        );
        let (info, _) = read("codex", CODEX_ID, Some(&path)).unwrap();
        assert_eq!(
            info.model,
            Some(Model {
                id: "gpt-6-astra".into(),
                name: "gpt-6-astra".into(),
                provider: Some("openai".into()),
                effort: Some("xhigh".into()),
                detail: Some("detailed reasoning summaries, plan mode".into()),
            })
        );
        // Codex leaves reasoning out of the context it shows.
        assert_eq!(
            info.context,
            Some(ContextUse {
                used: 2150,
                window: Some(258400)
            })
        );
        assert_eq!(
            info.session,
            Some(Session {
                input: 400,
                output: 300,
                cache_read: 2500,
                cache_write: 100,
                reasoning: Some(90),
                cost_usd: None,
                responses: 2
            })
        );
        let limits: Vec<_> = info
            .limits
            .iter()
            .map(|limit| {
                (
                    limit.name.as_str(),
                    limit.scope.as_deref(),
                    limit.used_percent,
                    limit.resets_at_ms,
                )
            })
            .collect();
        assert_eq!(
            limits,
            [
                ("5-hour", None, 12.5, Some(reset * 1000)),
                (
                    "weekly",
                    Some("GPT-5.3-Codex-Spark"),
                    3.0,
                    Some(reset * 1000)
                )
            ]
        );
        assert_eq!(info.plan.as_deref(), Some("pro"));
        assert_eq!(
            info.credits,
            Some(Credits {
                balance: Some("5.2".into()),
                unlimited: false
            })
        );
        assert_eq!(info.as_of_ms, Some(1793322005000));

        // A resumed process counts from zero again; the earlier lifetime stays counted.
        let resumed = codex_usage(500, 0, 0, 50, 10);
        append(&path, &[token_count(resumed.clone(), resumed, Value::Null)]);
        let (info, _) = read("codex", CODEX_ID, Some(&path)).unwrap();
        assert_eq!(info.context.unwrap().used, 540);
        assert_eq!(
            info.session,
            Some(Session {
                input: 900,
                output: 350,
                cache_read: 2500,
                cache_write: 100,
                reasoning: Some(100),
                cost_usd: None,
                responses: 3
            })
        );

        // Without token counts, the totals are unknown rather than zero.
        let path = codex_rollout(dir.path(), &[]);
        let (info, _) = read("codex", CODEX_ID, Some(&path)).unwrap();
        assert!(info.session.is_none() && info.context.is_none() && info.model.is_none());
        assert!(info.limits.is_empty() && info.plan.is_none() && info.credits.is_none());
    }

    fn omp_response(stop: &str, usage: Value) -> Value {
        json!({"type":"message","id":"a1","timestamp":"2026-10-30T01:00:03.000Z","message":{
            "role":"assistant","provider":"anthropic","model":"claude-opus-5-5","usage":usage,
            "stopReason":stop,"serviceTier":"priority","content":[{"type":"text","text":"never kept"}]}})
    }

    #[test]
    fn omp_reads_model_changes_thinking_level_context_and_cost() {
        let dir = crate::test_support::tempdir().unwrap();
        let folder = dir.path().join("sessions/-project");
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join(format!("2026-10-30T01-00-00-000Z_{OMP_ID}.jsonl"));
        let mut quiet = omp_response(
            "stop",
            json!({"input":2,"output":3,"cacheRead":300,"cacheWrite":0,
            "totalTokens":305,"orchestration":{"input":1,"output":1,"cacheRead":3},"cost":{"total":0.5}}),
        );
        quiet["message"]["serviceTier"] = json!("default");
        fs::write(&path, lines(&[
            json!({"type":"title","title":"never kept"}),
            json!({"type":"session","version":3,"id":OMP_ID,"cwd":dir.path()}),
            json!({"type":"model_change","model":"anthropic/claude-opus-5-5"}),
            json!({"type":"thinking_level_change","thinkingLevel":"high","configured":null}),
            omp_response("toolUse", json!({"input":10,"output":20,"cacheRead":100,"cacheWrite":5,
                "totalTokens":135,"reasoningTokens":4,"cost":{"total":0.25}})),
            json!({"type":"message","message":{"role":"toolResult","content":[]}}),
            json!({"type":"model_usage","role":"memory","model":"gpt-5.6-sol",
                "usage":{"input":3,"output":2,"cacheRead":0,"cacheWrite":0,"totalTokens":5,"cost":{"total":0.01}}}),
            quiet,
            // An aborted response is spent, but leaves the context as it was.
            omp_response("aborted", json!({"input":1,"output":1,"cacheRead":0,"cacheWrite":0,"totalTokens":2})),
        ])).unwrap();
        let (info, _) = read("omp", OMP_ID, Some(&path)).unwrap();
        assert_eq!(
            info.model,
            Some(Model {
                id: "claude-opus-5-5".into(),
                name: "Opus 5.5".into(),
                provider: Some("anthropic".into()),
                effort: Some("high".into()),
                detail: Some("priority tier".into()),
            })
        );
        assert_eq!(
            info.context,
            Some(ContextUse {
                used: 300,
                window: None
            })
        );
        let session = info.session.unwrap();
        assert_eq!(
            (
                session.input,
                session.output,
                session.cache_read,
                session.cache_write,
                session.reasoning,
                session.responses
            ),
            (16, 26, 400, 5, Some(4), 3)
        );
        assert!((session.cost_usd.unwrap() - 0.76).abs() < 1e-9);
        assert!(info.limits.is_empty() && info.plan.is_none());

        // OMP's own context count wins; a model change is the model from then on.
        append(
            &path,
            &[
                omp_response(
                    "stop",
                    json!({"input":1,"output":1,"cacheRead":0,"cacheWrite":0,
                "totalTokens":2,"contextTokens":42}),
                ),
                json!({"type":"model_change","model":"openai-codex/gpt-6-astra"}),
            ],
        );
        let (info, _) = read("omp", OMP_ID, Some(&path)).unwrap();
        let model = info.model.unwrap();
        assert_eq!(
            (
                model.id.as_str(),
                model.provider.as_deref(),
                model.effort.as_deref(),
                model.detail
            ),
            ("gpt-6-astra", Some("openai-codex"), Some("high"), None)
        );
        assert_eq!(info.context.unwrap().used, 42);
        assert_eq!(info.session.unwrap().responses, 4);
    }

    #[test]
    fn a_transcript_longer_than_the_budget_has_no_session_totals() {
        let dir = crate::test_support::tempdir().unwrap();
        let path = codex_rollout(
            dir.path(),
            &[
                json!({"type":"turn_context","payload":{"model":"gpt-6-astra","effort":"low"}}),
                token_count(
                    codex_usage(10, 0, 0, 1, 0),
                    codex_usage(10, 0, 0, 1, 0),
                    Value::Null,
                ),
            ],
        );
        let file = File::open(&path).unwrap();
        let tail = fs::read_to_string(&path)
            .unwrap()
            .lines()
            .last()
            .unwrap()
            .len() as u64
            + 1;
        let info = scan_within(
            &file,
            &path,
            CODEX_ID,
            Provider::Codex,
            codex_records,
            tail + 3,
        )
        .unwrap()
        .unwrap();
        assert!(info.model.is_none() && info.session.is_none());
        assert_eq!(info.context.unwrap().used, 11);
        // The same records within the budget, as a transcript of their own.
        let whole = path.with_file_name(format!("rollout-whole-{CODEX_ID}.jsonl"));
        fs::copy(&path, &whole).unwrap();
        let file = File::open(&whole).unwrap();
        let info = scan_within(
            &file,
            &whole,
            CODEX_ID,
            Provider::Codex,
            codex_records,
            tail + 4096,
        )
        .unwrap()
        .unwrap();
        assert_eq!(info.session.unwrap().responses, 1);
        assert_eq!(info.model.unwrap().effort.as_deref(), Some("low"));
    }

    #[test]
    fn providers_without_records_give_only_their_provider() {
        for provider in ["opencode", "gemini", "aider", "unknown"] {
            let (info, path) = read(provider, "session", None).unwrap();
            assert_eq!(
                info,
                Info {
                    provider: provider.into(),
                    ..Info::default()
                }
            );
            assert!(path.is_none());
        }
        let (info, path) = read("omp", "", None).unwrap();
        assert!(info.supported && info.model.is_none() && path.is_none());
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
