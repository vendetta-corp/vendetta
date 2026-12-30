//! The commands and watchers a Claude in a terminal left running, and which are over, as its
//! transcript says: a reloaded Mod has forgotten them, and hears of no end within a turn. Whether
//! a command still runs its process says; of a watcher only what a turn's end names tells besides.

use super::wire::{Left, transcript};
use serde_json::Value;
use std::{
    collections::HashMap,
    fs::File,
    io::{Read, Seek, SeekFrom},
    os::unix::fs::MetadataExt,
    path::PathBuf,
    time::{Duration, Instant},
};
use vendetta_harness::status::BackgroundKind;
use vendetta_harness_claude::{is_session_id, left_running, work_over};

/// The most read of a transcript that was there before: its end.
const READ: u64 = 64 * 1024 * 1024;
/// Read at a time. A longer line is passed over: none that tells of a job comes near.
const CHUNK: usize = 2 * 1024 * 1024;
/// How long one look reads; the rest is read by the next.
const LOOK: Duration = Duration::from_millis(100);
/// How often a transcript not found yet is looked for while a turn runs.
const FIND: Duration = Duration::from_secs(2);
/// How long an end counts as work after the turn: it wakes the agent, and the session between
/// the two is not done.
const WAKES: i64 = 5_000;
/// The most jobs kept.
const JOBS: usize = 512;
/// What a line that tells of a job has.
const MARKS: [&str; 4] = [
    "\"backgroundTaskId\"",
    "\"timeoutMs\"",
    "\"task_type\"",
    "<task-notification>",
];

struct Job {
    /// None for one whose start wasn't read.
    kind: Option<BackgroundKind>,
    /// When it began, in milliseconds, or was first known.
    began: i64,
    /// When it was over, in milliseconds.
    over: Option<i64>,
}

#[derive(Default)]
pub(super) struct Jobs {
    session: String,
    /// What began earlier ran in another process, and isn't running.
    since: i64,
    pub(super) path: Option<PathBuf>,
    sought: Option<Instant>,
    inode: u64,
    /// Read up to here, and the length last seen.
    read: u64,
    seen: u64,
    /// Inside a line that is passed over.
    skips: bool,
    jobs: HashMap<String, Job>,
    /// What the last ended turn left running.
    left: Option<Left>,
    looked: i64,
}

/// Whether `job` is a watcher Claude dropped without a word: begun before the turn's end that
/// doesn't name it.
fn dropped(left: &Option<Left>, id: &str, job: &Job) -> bool {
    job.kind == Some(BackgroundKind::Monitor)
        && (left.as_ref())
            .is_some_and(|left| job.began < left.at && !left.named.iter().any(|named| named == id))
}

impl Jobs {
    /// Those of a process started at `since`, whose earlier helper last named `watchers`.
    pub(super) fn new(since: i64, watchers: impl Iterator<Item = String>) -> Self {
        let began = chrono::Utc::now().timestamp_millis();
        let open = |id| {
            let (kind, over) = (Some(BackgroundKind::Monitor), None);
            (id, Job { kind, began, over })
        };
        Self {
            since,
            jobs: watchers.map(open).collect(),
            ..Self::default()
        }
    }

    /// Closes the watchers an ended turn no longer names; those whose start is read later too.
    pub(super) fn turn_left(&mut self, left: Left) {
        self.left = Some(left);
        for (id, job) in &mut self.jobs {
            if job.over.is_none() && dropped(&self.left, id, job) {
                job.over = Some(0);
            }
        }
    }

    /// Reads what `session`'s transcript says since the last look, and whether that changed
    /// anything. With nothing written this is one `stat`.
    pub(super) fn look(&mut self, session: &str, turn: bool, now: i64) -> bool {
        if self.session != session {
            // Jobs outlive `/clear`: they are the process's. Those the transcript of a session
            // taken up later names from before are not.
            if !self.session.is_empty() {
                self.since = now;
            }
            self.session = session.to_owned();
            self.path = None;
            self.sought = None;
            self.restart(0);
        }
        if self.path.is_none() {
            let due = (self.sought).is_none_or(|at| turn && at.elapsed() >= FIND);
            if due && is_session_id(session) {
                self.sought = Some(Instant::now());
                self.path = transcript(session);
            }
        }
        let before = std::mem::replace(&mut self.looked, now);
        let woke = |over: i64| (before..now).contains(&(over + WAKES));
        let passed = self.jobs.values().any(|job| job.over.is_some_and(woke));
        self.read_on(turn, now).unwrap_or(false) | passed
    }

    fn restart(&mut self, inode: u64) {
        (self.inode, self.read, self.seen, self.skips) = (inode, 0, 0, false);
    }

    fn read_on(&mut self, turn: bool, now: i64) -> std::io::Result<bool> {
        let Some(path) = &self.path else {
            return Ok(false);
        };
        let metadata = std::fs::metadata(path)?;
        let len = metadata.len();
        if metadata.ino() != self.inode || len < self.read {
            self.restart(metadata.ino());
            self.read = len.saturating_sub(READ);
            self.skips = self.read > 0;
        }
        if len == self.seen {
            return Ok(false);
        }
        let mut file = File::open(self.path.as_ref().unwrap())?;
        let deadline = Instant::now() + LOOK;
        let mut changed = false;
        while Instant::now() < deadline {
            file.seek(SeekFrom::Start(self.read))?;
            let mut bytes = Vec::new();
            (&mut file).take(CHUNK as u64).read_to_end(&mut bytes)?;
            match bytes.iter().rposition(|byte| *byte == b'\n') {
                Some(end) => {
                    let mut lines = bytes[..end].split(|byte| *byte == b'\n');
                    if std::mem::take(&mut self.skips) {
                        lines.next();
                    }
                    for line in lines {
                        changed |= self.take(line, turn, now);
                    }
                    self.read += end as u64 + 1;
                }
                // The last line is still being written.
                None if bytes.len() < CHUNK => {
                    self.seen = len;
                    break;
                }
                None => {
                    self.read += bytes.len() as u64;
                    self.skips = true;
                }
            }
        }
        Ok(changed)
    }

    fn take(&mut self, line: &[u8], turn: bool, now: i64) -> bool {
        let Ok(line) = std::str::from_utf8(line) else {
            return false;
        };
        if !MARKS.iter().any(|mark| line.contains(mark)) {
            return false;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            return false;
        };
        let at = (value["timestamp"].as_str())
            .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
            .map(|at| at.timestamp_millis());
        if let Some((id, kind)) = left_running(&value) {
            if at.is_none_or(|at| at < self.since) {
                return false;
            }
            // One that runs again under its id is open again.
            let (kind, began, over) = (Some(kind), at.unwrap_or(now), None);
            let mut job = Job { kind, began, over };
            job.over = dropped(&self.left, id, &job).then_some(0);
            self.jobs.insert(id.to_owned(), job);
        } else if let Some(id) = work_over(&value) {
            let job = self.jobs.entry(id.to_owned()).or_insert(Job {
                kind: None,
                began: now,
                over: None,
            });
            // Told again as the agent hears of it.
            if job.over.is_some() {
                return false;
            }
            // Heard within a turn, it wakes nobody after it.
            job.over = Some(if turn { 0 } else { at.unwrap_or(now) });
        } else {
            return false;
        }
        while self.jobs.len() > JOBS {
            let oldest = (self.jobs.iter())
                .filter_map(|(id, job)| Some((job.over?, id)))
                .min()
                .map(|(_, id)| id.clone());
            let Some(oldest) = oldest else { break };
            self.jobs.remove(&oldest);
        }
        true
    }

    fn runs(&self, job: &Job, turn: bool) -> bool {
        job.over
            .is_none_or(|over| !turn && over + WAKES >= self.looked)
    }

    /// Whether job `id` is over; within a turn from the moment it was.
    pub(super) fn over(&self, id: &str, turn: bool) -> bool {
        self.jobs.get(id).is_some_and(|job| !self.runs(job, turn))
    }

    /// The jobs left running that aren't over, sorted.
    pub(super) fn open(&self, turn: bool) -> Vec<(&str, BackgroundKind)> {
        let mut open: Vec<_> = (self.jobs.iter())
            .filter(|(_, job)| self.runs(job, turn))
            .filter_map(|(id, job)| Some((id.as_str(), job.kind?)))
            .collect();
        open.sort_by_key(|(id, _)| *id);
        open
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;

    pub(crate) fn at(ms: i64) -> String {
        let at = chrono::DateTime::from_timestamp_millis(ms).unwrap();
        at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
    }
    /// The result of a call, with what Claude's tool gave.
    pub(crate) fn result(ms: i64, given: Value) -> Value {
        json!({"type": "user", "isSidechain": false, "sessionId": "s", "uuid": "u",
            "timestamp": at(ms), "toolUseResult": given, "message": {"role": "user",
            "content": [{"type": "tool_result", "tool_use_id": "t", "content": "ok"}]}})
    }
    /// What Claude queues for the agent about task `id`.
    pub(crate) fn queued(ms: i64, id: &str, rest: &str) -> Value {
        json!({"type": "queue-operation", "operation": "enqueue", "sessionId": "s",
            "timestamp": at(ms), "content": format!(
                "<task-notification>\n<task-id>{id}</task-id>\n{rest}\n</task-notification>")})
    }
    pub(crate) const ENDED: &str = "<output-file>/t/tasks/x.output</output-file>\n\
        <status>completed</status>\n<summary>Monitor \"x\" stream ended</summary>";

    struct Book {
        jobs: Jobs,
        file: tempfile::NamedTempFile,
        now: i64,
    }
    impl Book {
        fn new() -> Self {
            let file = tempfile::NamedTempFile::new().unwrap();
            let mut jobs = Jobs::new(1_000, std::iter::empty());
            jobs.look("s", true, 10_000);
            jobs.path = Some(file.path().into());
            let now = 10_000;
            Self { jobs, file, now }
        }
        fn write(&mut self, records: &[Value]) -> bool {
            for record in records {
                writeln!(self.file, "{record}").unwrap();
            }
            self.jobs.look("s", true, self.now)
        }
        fn open(&self) -> Vec<&str> {
            (self.jobs.open(true).into_iter())
                .map(|(id, _)| id)
                .collect()
        }
    }

    #[test]
    fn what_was_left_running_is_open_until_its_end_is_queued() {
        let mut book = Book::new();
        // A foreground command, one of a process from before, a command, one moved there, a watcher.
        assert!(book.write(&[
            result(2_000, json!({"stdout": "", "interrupted": false})),
            result(500, json!({"backgroundTaskId": "old"})),
            result(2_000, json!({"backgroundTaskId": "b1"})),
            result(
                2_000,
                json!({"backgroundTaskId": "b2", "timedOutAfterMs": 1})
            ),
            result(
                2_000,
                json!({"taskId": "m1", "timeoutMs": 60_000, "persistent": false})
            ),
            result(
                2_000,
                json!({"taskId": "m2", "timeoutMs": 60_000, "persistent": false})
            ),
            result(2_000, json!({"taskId": "m3", "timeoutMs": 60_000})),
        ]));
        assert_eq!(book.open(), ["b1", "b2", "m1", "m2", "m3"]);
        assert_eq!(book.jobs.open(true)[2].1, BackgroundKind::Monitor);
        assert!(!book.jobs.look("s", true, 10_000));
        // A watcher's event is no end, whatever it says; nor is the same text elsewhere.
        let event = "<summary>Monitor event: \"x\"</summary>\n<event>[Monitor</event>\n\
            <event>[Monitor expired after 2s]</event><status>completed</status>";
        let mut quoted = result(3_000, json!({"stdout": ""}));
        let mut removed = queued(3_000, "b1", ENDED);
        quoted["message"]["content"][0]["content"] = removed["content"].clone();
        removed["operation"] = json!("remove");
        assert!(!book.write(&[queued(3_000, "m1", event), quoted, removed]));
        assert_eq!(book.open(), ["b1", "b2", "m1", "m2", "m3"]);
        // Ends: by itself, by its time, for its much output, stopped.
        let expired = "<summary>Monitor event: \"x\"</summary>\n\
            <event>[Monitor expired after 2s; still running]</event>";
        let noisy = "<summary>Monitor event: \"x\"</summary>\n<event>[Monitor stopped \u{2014} too \
            much output (12 events suppressed over 3s). Restart with a more selective source.]</event>";
        assert!(book.write(&[
            queued(9_000, "m1", ENDED),
            queued(9_000, "m2", expired),
            queued(9_000, "m3", noisy),
            result(
                9_000,
                json!({"message": "stopped", "task_id": "b2", "task_type": "local_bash"})
            ),
        ]));
        assert_eq!(book.open(), ["b1"]);
        assert!(book.jobs.over("m1", false));
        // Past the turn the end wakes the agent: over a moment later.
        writeln!(book.file, "{}", queued(9_800, "b1", ENDED)).unwrap();
        assert!(book.jobs.look("s", false, 10_000));
        assert!(!book.jobs.over("b1", false) && book.jobs.over("b1", true));
        assert!(book.jobs.look("s", false, 20_000));
        assert!(book.jobs.over("b1", false));
        // An id that starts again is open again.
        assert!(book.write(&[result(9_500, json!({"backgroundTaskId": "b2"}))]));
        assert_eq!(book.open(), ["b2"]);
    }

    #[test]
    fn a_watcher_an_ended_turn_no_longer_names_is_over() {
        let watcher = |ms, id: &str| result(ms, json!({"taskId": id, "timeoutMs": 60_000}));
        let mut book = Book::new();
        let left = |at, named: &[&str]| Left {
            at,
            named: named.iter().map(|id| id.to_string()).collect(),
        };
        // `m1` was dropped without a word, the end of `m2` stands before its start.
        book.write(&[
            watcher(2_000, "m1"),
            queued(2_000, "m2", ENDED),
            watcher(2_000, "m2"),
            watcher(2_000, "m3"),
            result(2_000, json!({"backgroundTaskId": "b1"})),
        ]);
        assert_eq!(book.open(), ["b1", "m1", "m2", "m3"]);
        book.jobs.turn_left(left(5_000, &["m3"]));
        // A command's process tells of it. One begun since isn't the list's to name.
        assert_eq!(book.open(), ["b1", "m3"]);
        book.write(&[watcher(6_000, "m4")]);
        book.jobs.turn_left(left(5_000, &["m3"]));
        assert_eq!(book.open(), ["b1", "m3", "m4"]);
        // Its start read only after the turn's end was told.
        book.write(&[watcher(4_000, "m5")]);
        assert_eq!(book.open(), ["b1", "m3", "m4"]);
        assert!(book.jobs.over("m5", false));
    }

    #[test]
    fn jobs_outlive_a_clear_and_a_session_taken_up_brings_none() {
        let mut book = Book::new();
        book.write(&[result(2_000, json!({"backgroundTaskId": "b1"}))]);
        let mut other = tempfile::NamedTempFile::new().unwrap();
        writeln!(
            other,
            "{}",
            result(9_000, json!({"backgroundTaskId": "b8"}))
        )
        .unwrap();
        book.jobs.look("other", true, 10_000);
        book.jobs.path = Some(other.path().into());
        writeln!(
            other,
            "{}",
            result(11_000, json!({"backgroundTaskId": "b9"}))
        )
        .unwrap();
        assert!(book.jobs.look("other", true, 12_000));
        assert_eq!(book.open(), ["b1", "b9"]);
        writeln!(other, "{}", queued(11_500, "b1", ENDED)).unwrap();
        book.jobs.look("other", true, 12_000);
        assert_eq!(book.open(), ["b9"]);
    }

    #[test]
    fn a_line_still_being_written_and_one_too_long_are_no_records() {
        let mut book = Book::new();
        let line = result(2_000, json!({"backgroundTaskId": "b1"})).to_string();
        write!(book.file, "{}", &line[..40]).unwrap();
        assert!(!book.write(&[]));
        writeln!(book.file, "{}", &line[40..]).unwrap();
        assert!(book.write(&[]));
        book.file.write_all(&vec![b'x'; 2 * CHUNK + 5]).unwrap();
        writeln!(book.file).unwrap();
        book.write(&[result(3_000, json!({"backgroundTaskId": "b2"}))]);
        for _ in 0..100 {
            if book.open().len() == 2 {
                break;
            }
            book.write(&[]);
        }
        assert_eq!(book.open(), ["b1", "b2"]);
    }
}
