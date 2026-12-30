//! What a conversation's background jobs are, in words, and one of them with
//! its latest output: read from its transcript and the file the job prints to
//! only when asked. Kept between two reads is where the transcript tells of
//! them, never what it says.

use anyhow::Result;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fs::{File, OpenOptions},
    io::{Read, Seek, SeekFrom},
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    sync::Mutex,
    time::Instant,
};

use super::{
    Kit,
    tool_detail::{CHUNK, SCAN_BYTES, SCAN_TIME, end_of, open_exact, scan_back},
    transcripts::{MAX_LINE_BYTES, log::records_before},
};
use crate::{
    plugin::{Background, JobAt, JobOutput, JobWords},
    status::MAX_BACKGROUND,
    wire::{JobTold, JobsRead, JobsTold},
};
use vendetta_protocol::relayed::{JOB_OUTPUT_LINES, JOB_TEXT_BYTES, JobDetail};

/// The most transcripts whose places are kept.
const KEPT: usize = 16;
/// The most jobs of one transcript whose places are kept.
const JOBS: usize = 512;
/// The most of a job's output read: its end.
const OUTPUT_READ: u64 = 64 * 1024;
const TITLE_CHARS: usize = 200;

/// Where the transcripts read lately tell of their jobs, by path.
#[derive(Default)]
pub(super) struct Indexes(HashMap<PathBuf, (Index, Option<Instant>)>);

/// A line of the transcript: where it starts, and its length.
type Line = (u64, usize);

/// Where one transcript tells of background jobs.
#[derive(Clone, Default)]
struct Index {
    inode: u64,
    /// Read up to here.
    end: u64,
    started: HashMap<String, Start>,
    /// Where each job's end is told.
    ended: HashMap<String, u64>,
    /// The last record that names an output file.
    named: Option<Line>,
    /// Looked for in the whole part of the transcript that is read, and not found.
    missing: HashSet<String>,
}

#[derive(Clone)]
struct Start {
    /// The record that says it started.
    told: Line,
    /// The call that started it.
    call_id: Option<String>,
    call: Option<Line>,
}

impl Index {
    /// Reads what the transcript says of `ids` that is not known yet: what was
    /// written since the last read, and for an unknown job back from the end once.
    /// What `deadline` cut off is read the next time.
    fn update(
        &mut self,
        kit: &Kit,
        file: &mut File,
        path: &Path,
        ids: &[String],
        deadline: Instant,
    ) -> Result<()> {
        let metadata = file.metadata()?;
        let len = metadata.len();
        if metadata.ino() != self.inode || len < self.end || len - self.end > SCAN_BYTES {
            *self = Self {
                inode: metadata.ino(),
                ..Self::default()
            };
        }
        if self.end > 0 && len > self.end {
            // From the newline before it, so its first line is read whole.
            let (end, whole) = self.scan(kit, file, path, len, self.end - 1, deadline, &[])?;
            if whole {
                self.end = end;
            }
        }
        let unknown: Vec<String> = ids
            .iter()
            .filter(|id| !self.known(id) && !self.missing.contains(*id))
            .cloned()
            .collect();
        if !unknown.is_empty() {
            let floor = len.saturating_sub(SCAN_BYTES);
            let (end, whole) = self.scan(kit, file, path, len, floor, deadline, &unknown)?;
            self.end = end;
            if whole {
                let missing = unknown.into_iter().filter(|id| !self.known(id));
                let missing: Vec<_> = missing.collect();
                self.missing.extend(missing);
            }
        }
        self.missing.retain(|id| ids.contains(id));
        if self.started.len() > JOBS {
            self.started.retain(|id, _| ids.contains(id));
        }
        if self.ended.len() > JOBS {
            self.ended.retain(|id, _| ids.contains(id));
        }
        Ok(())
    }

    fn known(&self, id: &str) -> bool {
        self.started
            .get(id)
            .is_some_and(|start| start.call.is_some() || start.call_id.is_none())
    }

    /// Reads back from `len` to `floor`, or until all of `wanted` are known:
    /// where the last line read ends, and whether `deadline` cut nothing off.
    #[allow(clippy::too_many_arguments)]
    fn scan(
        &mut self,
        kit: &Kit,
        file: &mut File,
        path: &Path,
        len: u64,
        floor: u64,
        deadline: Instant,
        wanted: &[String],
    ) -> Result<(u64, bool)> {
        // Every call met, as the record of a job it started comes after it.
        let mut calls: HashMap<String, Line> = HashMap::new();
        let mut end = self.end;
        let earlier = file.try_clone()?;
        let whole = scan_back(
            file,
            len,
            floor,
            deadline,
            CHUNK,
            MAX_LINE_BYTES as u64,
            |at, line| {
                end = end.max(at + line.len() as u64);
                if let Ok(mut value) = serde_json::from_slice::<Value>(line) {
                    let starts = |work: &Background| matches!(work, Background::Started(_));
                    if kit.plugin.background(&value).iter().any(starts) {
                        let mut before = records_before(&earlier, at);
                        value = kit.plugin.placed(value, &mut before);
                    }
                    let line = (at, line.len());
                    if kit.plugin.names_job_output(&value, path) {
                        self.named = self.named.max(Some(line));
                    }
                    self.take(kit, &value, line, &mut calls);
                }
                !wanted.is_empty() && wanted.iter().all(|id| self.known(id))
            },
        )?;
        Ok((end, whole))
    }

    fn take(&mut self, kit: &Kit, value: &Value, line: Line, calls: &mut HashMap<String, Line>) {
        let plugin = kit.plugin;
        for id in plugin.call_ids(value).into_iter().flatten() {
            for start in self.started.values_mut() {
                if start.call_id.as_deref() == Some(&id) {
                    start.call = Some(line);
                }
            }
            calls.insert(id, line);
        }
        for started in plugin.background(value) {
            let Background::Started(id) = started else {
                continue;
            };
            // A job may be resumed: its last start counts.
            if self
                .started
                .get(id)
                .is_some_and(|known| known.told.0 > line.0)
            {
                continue;
            }
            let call_id = plugin.answered(value).first().map(|id| (*id).to_owned());
            let call = call_id.as_ref().and_then(|id| calls.get(id).copied());
            self.missing.remove(id);
            self.started.insert(
                id.to_owned(),
                Start {
                    told: line,
                    call_id,
                    call,
                },
            );
        }
        if let Some(id) = plugin.work_over(value) {
            let at = self.ended.entry(id.to_owned()).or_default();
            *at = line.0.max(*at);
        }
    }
}

/// What the transcript says of the jobs `read` names, and the open one in full.
pub(super) fn read(kit: &Kit, indexes: &Mutex<Indexes>, read: &JobsRead) -> Result<JobsTold> {
    let session = &read.session.session_id;
    // One more than a status names: the open one may not be among them.
    let ids = &read.ids[..read.ids.len().min(MAX_BACKGROUND + 1)];
    let (mut file, _, path) = open_exact(kit, session, read.session.hint.as_deref())?;
    let lock = || {
        indexes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    };
    // Read outside the lock: another conversation's jobs wait for none of it.
    let mut index = lock()
        .0
        .get(&path)
        .map(|(index, _)| index.clone())
        .unwrap_or_default();
    index.update(kit, &mut file, &path, ids, Instant::now() + SCAN_TIME)?;
    let mut told = JobsTold::default();
    for id in ids {
        let start = index.started.get(id);
        let record = start.and_then(|start| line_at(&mut file, start.told));
        let words = start.and_then(|start| words(kit, &mut file, start));
        let JobWords {
            description,
            command,
        } = words.unwrap_or_default();
        let started_ms = record
            .as_ref()
            .and_then(super::transcripts::stamp)
            .and_then(|stamp| chrono::DateTime::parse_from_rfc3339(stamp).ok())
            .map(|stamp| stamp.timestamp_millis());
        let mut ended = start.is_some_and(|start| {
            index
                .ended
                .get(id)
                .is_some_and(|ended| *ended > start.told.0)
        });
        if read.open.as_ref() == Some(id) {
            let command = command.as_deref().map(|text| start_of(&plain(text)));
            let named = index.named.and_then(|line| line_at(&mut file, line));
            let environment = read.pid.and_then(super::sessions::environment);
            let output = record.as_ref().and_then(|started| {
                kit.plugin.job_output(&JobAt {
                    id,
                    started,
                    transcript: &path,
                    named: named.as_ref(),
                    environment: &environment.unwrap_or_default(),
                })
            });
            // Looked at before its output, so what it printed last is read too.
            ended |= read
                .pid
                .is_some_and(|pid| gone(pid, started_ms, output.as_ref()));
            let output = output.and_then(|output| {
                (output.files.iter()).find_map(|file| tail_of(file, &output.own))
            });
            let (command, command_truncated) = parted(command);
            let (output, output_truncated) = parted(output);
            told.open = Some(JobDetail {
                id: id.clone(),
                command,
                command_truncated,
                output,
                output_truncated,
                ended,
            });
        }
        told.jobs.push(JobTold {
            id: id.clone(),
            title: description.as_deref().or(command.as_deref()).map(title),
            started_ms,
            ended,
        });
    }
    let mut kept = lock();
    kept.0.insert(path, (index, Some(Instant::now())));
    if kept.0.len() > KEPT
        && let Some(oldest) = kept
            .0
            .iter()
            .min_by_key(|(_, (_, at))| *at)
            .map(|(path, _)| path.clone())
    {
        kept.0.remove(&oldest);
    }
    Ok(told)
}

/// Whether a job that started at `started_ms` runs no more under the agent `pid`, by its processes:
/// an earlier process of the agent started it, or its own is gone.
fn gone(pid: u32, started_ms: Option<i64>, output: Option<&JobOutput>) -> bool {
    use vendetta_protocol_rt::process::{descriptor, process_start, started_ms as since};
    let agent = process_start(pid);
    if let (Some(job), Some(agent)) = (started_ms, since(&agent))
        && before(job, agent)
    {
        return true;
    }
    let Some(output) = output.filter(|output| output.printed) else {
        return false;
    };
    let runs = (crate::serving::children(pid).into_iter())
        .filter_map(|child| descriptor(child, 1))
        .any(|printed| printed.ends_with(&output.own));
    // An agent that went meanwhile has no children to go by.
    !runs && !agent.is_empty() && process_start(pid) == agent
}

/// Whether a job stamped `job` started before its agent did, in milliseconds. A harness may stamp
/// whole seconds.
fn before(job: i64, agent: i64) -> bool {
    job / 1000 < agent / 1000
}

fn parted(text: Option<(String, bool)>) -> (Option<String>, bool) {
    match text {
        Some((text, cut)) => (Some(text), cut),
        None => (None, false),
    }
}

fn line_at(file: &mut File, (at, length): Line) -> Option<Value> {
    let mut bytes = vec![0; length];
    file.seek(SeekFrom::Start(at)).ok()?;
    file.read_exact(&mut bytes).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// What the call that started a job says of it.
fn words(kit: &Kit, file: &mut File, start: &Start) -> Option<JobWords> {
    let record = line_at(file, start.call?)?;
    let ids = kit.plugin.call_ids(&record);
    let at = ids.iter().position(|id| *id == start.call_id)?;
    let (_, name, input) = kit.plugin.full_calls(&record).into_iter().nth(at)?;
    Some(kit.plugin.job_words(name, &kit.plugin.call_input(input)))
}

/// `text` on one line, at most [`TITLE_CHARS`] long.
fn title(text: &str) -> String {
    let text = plain(text);
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.char_indices().nth(TITLE_CHARS) {
        Some((at, _)) => format!("{}…", line[..at].trim_end()),
        None => line,
    }
}

fn start_of(text: &str) -> (String, bool) {
    let mut end = text.len().min(JOB_TEXT_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    (text[..end].to_owned(), end < text.len())
}

/// The end of what a job printed to `path`, and whether more came before it.
/// Only from the file itself, not through a link, and a regular one of the same
/// user's whose real path ends with `own`: the file opened is what is looked at.
fn tail_of(path: &Path, own: &Path) -> Option<(String, bool)> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    let metadata = file.metadata().ok()?;
    let opened =
        vendetta_protocol_rt::process::descriptor(std::process::id(), file.as_raw_fd() as u32)?;
    if !metadata.is_file()
        || metadata.uid() != vendetta_protocol_rt::process::uid()
        || metadata.nlink() != 1
        || !opened.ends_with(own)
    {
        return None;
    }
    let from = metadata.len().saturating_sub(OUTPUT_READ);
    file.seek(SeekFrom::Start(from)).ok()?;
    let mut bytes = Vec::new();
    file.take(OUTPUT_READ).read_to_end(&mut bytes).ok()?;
    // A cut line may start inside an escape or a character.
    let whole = match bytes.iter().position(|byte| *byte == b'\n') {
        Some(at) if from > 0 => &bytes[at + 1..],
        _ => &bytes,
    };
    let (text, cut) = end_of(
        &plain(&String::from_utf8_lossy(whole)),
        JOB_OUTPUT_LINES,
        JOB_TEXT_BYTES,
    );
    Some((text, cut || from > 0))
}

/// `text` as a terminal would leave it, near enough to read: no escapes, no
/// control characters or marks that reorder text, and of a line written over
/// again after a carriage return only what was written last.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut line = 0;
    // A carriage return was read: what comes next on the line replaces it.
    let mut over = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => match chars.next() {
                Some('[') => {
                    while chars
                        .next_if(|c| ('\u{20}'..='\u{3f}').contains(c))
                        .is_some()
                    {}
                    chars.next_if(|c| ('\u{40}'..='\u{7e}').contains(c));
                }
                // A string (a title, a link's address) up to its end.
                Some(']' | 'P' | 'X' | '^' | '_') => {
                    while let Some(c) = chars.next_if(|c| *c != '\n') {
                        if c == '\u{7}' || c == '\u{9c}' {
                            break;
                        }
                        if c == '\u{1b}' {
                            chars.next_if_eq(&'\\');
                            break;
                        }
                    }
                }
                Some('\u{20}'..='\u{2f}') => {
                    chars.next_if(|c| ('\u{30}'..='\u{7e}').contains(c));
                }
                _ => {}
            },
            '\n' => {
                out.push('\n');
                line = out.len();
                over = false;
            }
            '\r' => over = true,
            '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => {}
            c if c.is_control() && c != '\t' => {}
            c => {
                if std::mem::take(&mut over) {
                    out.truncate(line);
                }
                out.push(c);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{io::Write, time::Duration};

    /// A harness whose jobs start with `{"started": id}`.
    struct Starts;

    impl crate::Plugin for Starts {
        fn id(&self) -> &'static str {
            "starts"
        }
        fn declaration(&self) -> vendetta_protocol::Declaration {
            serde_json::from_value(json!({
                "id": "starts", "name": "Starts",
                "icon": {"glyph": "S", "fallback": "Starts", "color": "#000000"},
                "capabilities": ["transcripts"], "detect": {"names": ["starts"]},
            }))
            .unwrap()
        }
        fn background<'v>(&self, value: &'v Value) -> Vec<Background<'v>> {
            (value["started"].as_str().map(Background::Started))
                .into_iter()
                .collect()
        }
    }

    #[test]
    fn what_the_time_limit_cut_off_is_read_the_next_time() {
        let kit = crate::served::Served::new(&Starts).kit;
        let mut file = tempfile::tempfile().unwrap();
        let mut index = Index::default();
        let ids = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>();
        let later = || Instant::now() + Duration::from_secs(5);
        writeln!(file, "{}", json!({"started": "a"})).unwrap();
        let first = file.metadata().unwrap().len();
        // Looked for back from the end: not missing while the look was cut.
        index
            .update(
                &kit,
                &mut file,
                Path::new("t"),
                &ids(&["a"]),
                Instant::now(),
            )
            .unwrap();
        assert!(index.missing.is_empty() && !index.known("a"));
        index
            .update(&kit, &mut file, Path::new("t"), &ids(&["a", "b"]), later())
            .unwrap();
        assert!(index.known("a") && index.missing.contains("b"));
        assert_eq!(index.end, first);
        // Written since the last read: the same.
        file.seek(SeekFrom::End(0)).unwrap();
        writeln!(file, "{}", json!({"started": "b"})).unwrap();
        index
            .update(
                &kit,
                &mut file,
                Path::new("t"),
                &ids(&["a", "b"]),
                Instant::now(),
            )
            .unwrap();
        assert_eq!((index.end, index.known("b")), (first, false));
        index
            .update(&kit, &mut file, Path::new("t"), &ids(&["a", "b"]), later())
            .unwrap();
        assert_eq!((index.known("b"), index.missing.len()), (true, 0));
        assert!(index.end > first);
    }

    #[test]
    fn a_job_of_the_agents_first_second_is_its_own() {
        // Stamped 5 s, by an agent that began at 5.9 s.
        assert!(!before(5_000, 5_900));
        assert!(!before(6_000, 5_900));
        assert!(before(4_999, 5_000));
    }

    #[test]
    fn output_reads_without_escapes_controls_and_lines_written_over() {
        assert_eq!(
            plain("\u{1b}[1;32mok\u{1b}[0m\u{7} done\r\n10%\r50%\r100%\nnext\r\n"),
            "ok done\n100%\nnext\n"
        );
        // A title, a link and a string cut off by the line's end leave their text alone.
        assert_eq!(
            plain("\u{1b}]0;title\u{7}a\u{1b}]8;;http://x\u{1b}\\b\u{1b}]0;cut\nc\u{1b}(Bd"),
            "ab\ncd"
        );
        assert_eq!(plain("a\u{202e}b\u{9b}31mc\tд"), "ab31mc\tд");
        assert_eq!(title("  run\n  the \u{1b}[1mtests "), "run the tests");
        assert_eq!(title(&"д".repeat(300)).chars().count(), TITLE_CHARS + 1);
    }

    #[test]
    fn only_the_jobs_own_file_is_read_and_only_its_end() {
        let dir = tempfile::tempdir().unwrap();
        let tasks = dir.path().join("tasks");
        std::fs::create_dir(&tasks).unwrap();
        let path = tasks.join("b1.output");
        std::fs::write(&path, "one\ntwo\n").unwrap();
        assert_eq!(
            tail_of(&path, Path::new("tasks/b1.output")),
            Some(("one\ntwo".into(), false))
        );
        std::fs::write(&path, "").unwrap();
        assert_eq!(
            tail_of(&path, Path::new("tasks/b1.output")),
            Some((String::new(), false))
        );
        // Another job's file, one elsewhere, and what is no file at all.
        assert_eq!(tail_of(&path, Path::new("tasks/b2.output")), None);
        let elsewhere = dir.path().join("b1.output");
        std::fs::write(&elsewhere, "private").unwrap();
        assert_eq!(tail_of(&elsewhere, Path::new("tasks/b1.output")), None);
        assert_eq!(tail_of(&tasks, Path::new("tasks/b1.output")), None);
        // A link to a file, by either kind, and a folder that is a link to one
        // of another name.
        let link = tasks.join("b3.output");
        std::os::unix::fs::symlink(&elsewhere, &link).unwrap();
        assert_eq!(tail_of(&link, Path::new("tasks/b3.output")), None);
        let hard = tasks.join("b4.output");
        std::fs::hard_link(&elsewhere, &hard).unwrap();
        assert_eq!(tail_of(&hard, Path::new("tasks/b4.output")), None);
        std::fs::create_dir(dir.path().join("run")).unwrap();
        std::fs::create_dir(dir.path().join("other")).unwrap();
        std::fs::write(dir.path().join("other/b5.output"), "private").unwrap();
        std::os::unix::fs::symlink("../other", dir.path().join("run/tasks")).unwrap();
        assert_eq!(
            tail_of(
                &dir.path().join("run/tasks/b5.output"),
                Path::new("tasks/b5.output")
            ),
            None
        );
        // A pipe, which would block a reader.
        let pipe = tasks.join("b6.output");
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&pipe)
                .status()
                .unwrap()
                .success()
        );
        assert_eq!(tail_of(&pipe, Path::new("tasks/b6.output")), None);

        let long: String = (0..50_000).map(|n| format!("ред {n}\n")).collect();
        std::fs::write(&path, &long).unwrap();
        let (text, cut) = tail_of(&path, Path::new("tasks/b1.output")).unwrap();
        assert!(cut && text.ends_with("ред 49999") && text.starts_with("ред 49800"));
        // One endless line is cut between characters.
        std::fs::write(&path, "д".repeat(100_000)).unwrap();
        let (text, cut) = tail_of(&path, Path::new("tasks/b1.output")).unwrap();
        assert!(cut && text.len() <= JOB_TEXT_BYTES && text.chars().all(|c| c == 'д'));
    }
}
