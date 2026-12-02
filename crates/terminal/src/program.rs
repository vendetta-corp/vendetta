//! OSC 7501, the Program Status Protocol (rev 0.4): the records a program
//! reports of itself to its terminal. A terminal plugin that sees a pane's output keeps
//! them with [`Terminal`]; one whose terminal keeps them maps them with
//! [`summary`]. Either way a pane carries its most urgent record and the
//! process that reported it ([`ProgramStatus`]).
use base64::Engine;
use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use vendetta_protocol::pane::{ProgramState, ProgramStatus, ProgramWait};

/// The longest sequence, `ESC ] 7501 ;` through `ESC \`.
const MAX_SEQUENCE: usize = 4096;
const MAX_BODY: usize = MAX_SEQUENCE - "\x1b]7501;".len() - 2;
const MAX_KEY: usize = 16;
const MAX_MSG: (usize, usize) = (2732, 2048);
const MAX_TITLE: (usize, usize) = (256, 192);
const MAX_NAME: usize = 32;
const MAX_DEPTH: usize = 8;
/// Records kept per terminal; the least recently reported goes first.
const MAX_RECORDS: usize = 64;

/// One record as reported.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Record {
    /// Empty for the root record.
    pub id: String,
    pub state: ProgramState,
    pub kind: Option<ProgramWait>,
    pub progress: Option<u8>,
    pub app: String,
    pub title: String,
    pub msg: String,
}

/// What a report asks of a terminal's records.
#[derive(Debug, Eq, PartialEq)]
pub enum Report {
    Set(Record),
    /// The record with this id and its descendants; empty clears every one.
    Clear(String),
}

fn name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_NAME
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.+-".contains(&byte))
}

fn valid_id(id: &str) -> bool {
    let segments: Vec<_> = id.split('/').collect();
    segments.len() <= MAX_DEPTH && segments.iter().all(|segment| name(segment))
}

fn text(encoded: &str, (max_encoded, max_decoded): (usize, usize)) -> Option<String> {
    if encoded.len() > max_encoded {
        return None;
    }
    let padded = format!("{encoded}{}", "=".repeat((4 - encoded.len() % 4) % 4));
    let raw = base64::engine::general_purpose::STANDARD
        .decode(padded)
        .ok()?;
    let text = String::from_utf8(raw).ok()?;
    (text.len() <= max_decoded && !text.chars().any(char::is_control)).then_some(text)
}

/// The body of an OSC 7501 report, after `7501;`; `None` when the spec says
/// to discard it whole.
pub fn parse(body: &[u8]) -> Option<Report> {
    if body.len() > MAX_BODY {
        return None;
    }
    let body = String::from_utf8_lossy(body);
    let mut values: HashMap<&str, &str> = HashMap::new();
    for pair in body.split(':') {
        let Some((key, value)) = pair.split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        if key.len() > MAX_KEY {
            return None;
        }
        if key.is_empty() || !key.bytes().all(|byte| byte.is_ascii_lowercase()) {
            continue;
        }
        if !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.,+/=-".contains(&byte))
        {
            if key == "id" {
                return None;
            }
            continue;
        }
        let too_long = match key {
            "id" => !valid_id(value),
            "app" => value.len() > MAX_NAME,
            "msg" => value.len() > MAX_MSG.0,
            "title" => value.len() > MAX_TITLE.0,
            _ => false,
        };
        if too_long {
            return None;
        }
        values.insert(key, value);
    }
    let title = match values.get("title").filter(|title| !title.is_empty()) {
        Some(title) => text(title, MAX_TITLE)?,
        None => String::new(),
    };
    let msg = match values.get("msg").filter(|msg| !msg.is_empty()) {
        Some(msg) => text(msg, MAX_MSG)?,
        None => String::new(),
    };
    let id = values.get("id").copied().unwrap_or_default().to_owned();
    let state = match values.get("state").copied()? {
        "clear" => return Some(Report::Clear(id)),
        "idle" => ProgramState::Idle,
        "working" => ProgramState::Working,
        "done" => ProgramState::Done,
        "blocked" => ProgramState::Blocked,
        "error" => ProgramState::Error,
        _ => return None,
    };
    let kind = (state == ProgramState::Blocked)
        .then(|| match values.get("kind").copied() {
            Some("permission") => Some(ProgramWait::Permission),
            Some("question") => Some(ProgramWait::Question),
            Some("auth") => Some(ProgramWait::Auth),
            _ => None,
        })
        .flatten();
    let progress = matches!(state, ProgramState::Working | ProgramState::Blocked)
        .then(|| {
            values
                .get("progress")?
                .parse::<u8>()
                .ok()
                .filter(|p| *p <= 100)
        })
        .flatten();
    let app = values
        .get("app")
        .copied()
        .filter(|app| name(app))
        .unwrap_or_default()
        .to_owned();
    Some(Report::Set(Record {
        id,
        state,
        kind,
        progress,
        app,
        title,
        msg,
    }))
}

/// What a scanner found in a pane's output.
#[derive(Debug, Eq, PartialEq)]
pub enum Event {
    /// An OSC 7501 report's body; `?`, the probe, among them.
    Report(Vec<u8>),
    /// A new shell prompt (OSC 133 `A`).
    Prompt,
    /// A full reset (RIS, `ESC c`).
    Reset,
}

#[derive(Default)]
enum Phase {
    #[default]
    Ground,
    Escape,
    /// Inside `ESC ]`, `escape` after an `ESC` that may start `ESC \`.
    Osc {
        escape: bool,
    },
}

/// Finds OSC 7501 reports, prompts, and resets in a stream of terminal
/// output, across reads, keeping at most one sequence's bytes.
#[derive(Default)]
pub struct Scanner {
    phase: Phase,
    osc: Vec<u8>,
    /// The sequence outgrew [`MAX_SEQUENCE`]: skipped to its end.
    overflow: bool,
}

impl Scanner {
    pub fn feed(&mut self, bytes: &[u8], mut found: impl FnMut(Event)) {
        for &byte in bytes {
            match self.phase {
                Phase::Ground => {
                    if byte == 0x1b {
                        self.phase = Phase::Escape;
                    }
                }
                Phase::Escape => {
                    self.phase = match byte {
                        b']' => {
                            self.osc.clear();
                            self.overflow = false;
                            Phase::Osc { escape: false }
                        }
                        b'c' => {
                            found(Event::Reset);
                            Phase::Ground
                        }
                        0x1b => Phase::Escape,
                        _ => Phase::Ground,
                    }
                }
                Phase::Osc { escape } => {
                    if escape || byte == 0x07 {
                        if byte == 0x07 || byte == b'\\' {
                            self.end(&mut found);
                            self.phase = Phase::Ground;
                        } else {
                            // Any other escape ends the string and starts anew.
                            self.phase = if byte == b']' {
                                self.osc.clear();
                                self.overflow = false;
                                Phase::Osc { escape: false }
                            } else {
                                Phase::Ground
                            };
                        }
                        continue;
                    }
                    match byte {
                        0x1b => self.phase = Phase::Osc { escape: true },
                        0x18 | 0x1a => self.phase = Phase::Ground,
                        _ if self.osc.len() >= MAX_SEQUENCE => self.overflow = true,
                        _ => self.osc.push(byte),
                    }
                }
            }
        }
    }

    fn end(&mut self, found: &mut impl FnMut(Event)) {
        if self.overflow {
            return;
        }
        if let Some(body) = self.osc.strip_prefix(b"7501;") {
            found(Event::Report(body.to_vec()));
        } else if self.osc == b"133;A" || self.osc.starts_with(b"133;A;") {
            found(Event::Prompt);
        }
    }
}

/// Urgency, highest first to show: Kitty's order.
fn urgency(state: ProgramState) -> u8 {
    match state {
        ProgramState::Idle => 0,
        ProgramState::Working => 1,
        ProgramState::Done => 2,
        ProgramState::Error => 3,
        ProgramState::Blocked => 4,
    }
}

fn under(id: &str, ancestor: &str) -> bool {
    ancestor.is_empty() || id == ancestor || id.starts_with(&format!("{ancestor}/"))
}

/// The record a pane shows of `records`, in the order they last changed:
/// the most urgent, the latest of equals, its `app` inherited from the
/// nearest ancestor with one.
pub fn summary(records: &[Record]) -> Option<Record> {
    let (index, _) = records
        .iter()
        .enumerate()
        .max_by_key(|(index, record)| (urgency(record.state), *index))?;
    let mut shown = records[index].clone();
    if shown.app.is_empty() {
        let mut id = shown.id.as_str();
        while !id.is_empty() {
            id = id.rsplit_once('/').map_or("", |(parent, _)| parent);
            if let Some(parent) = records
                .iter()
                .find(|record| record.id == id && !record.app.is_empty())
            {
                shown.app.clone_from(&parent.app);
                break;
            }
        }
    }
    Some(shown)
}

/// The process that reported a record and when it changed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Reporter {
    pub pid: u32,
    pub start: String,
    pub updated_ms: i64,
}

impl Reporter {
    /// The process in front of the terminal whose first process is
    /// `pane_pid`, now; that process itself when none is.
    pub fn now(pane_pid: u32) -> Self {
        let pid = vendetta_protocol::process::foreground_group(pane_pid).unwrap_or(pane_pid);
        Self {
            start: vendetta_protocol::process::process_start(pid),
            pid,
            updated_ms: now_ms(),
        }
    }

    fn alive(&self) -> bool {
        !self.start.is_empty() && vendetta_protocol::process::process_start(self.pid) == self.start
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

/// `record` as a pane carries it.
pub fn status(record: Record, reporter: &Reporter) -> ProgramStatus {
    ProgramStatus {
        state: record.state,
        kind: record.kind,
        progress: record.progress,
        app: record.app,
        title: record.title,
        msg: record.msg,
        pid: reporter.pid,
        start: reporter.start.clone(),
        updated_ms: reporter.updated_ms,
    }
}

/// One terminal's records, for a terminal plugin that reads its output itself.
#[derive(Default)]
pub struct Terminal {
    scanner: Scanner,
    /// By id, each with its reporter and the order it was last reported in.
    records: BTreeMap<String, (Record, Reporter, u64)>,
    reported: u64,
}

impl Terminal {
    /// Read output of the terminal whose first process is `pane_pid`.
    pub fn feed(&mut self, bytes: &[u8], pane_pid: u32) {
        let mut events = Vec::new();
        self.scanner.feed(bytes, |event| events.push(event));
        for event in events {
            match event {
                Event::Report(body) => {
                    if let Some(report) = parse(&body) {
                        self.apply(report, pane_pid);
                    }
                }
                Event::Prompt => self.drop_transient(),
                Event::Reset => self.records.clear(),
            }
        }
    }

    fn apply(&mut self, report: Report, pane_pid: u32) {
        match report {
            Report::Clear(id) => self.records.retain(|record, _| !under(record, &id)),
            Report::Set(record) => {
                self.reported += 1;
                let reported = self.reported;
                if let Some((kept, _, order)) = self.records.get_mut(&record.id)
                    && *kept == record
                {
                    *order = reported;
                    return;
                }
                let id = record.id.clone();
                self.records
                    .insert(id, (record, Reporter::now(pane_pid), reported));
                while self.records.len() > MAX_RECORDS {
                    let oldest = self
                        .records
                        .iter()
                        .min_by_key(|(_, (_, _, order))| *order)
                        .map(|(id, _)| id.clone());
                    if let Some(oldest) = oldest {
                        self.records.remove(&oldest);
                    }
                }
            }
        }
    }

    /// A new prompt or the reporter's exit ends working, blocked, and idle
    /// records; done and error stay.
    fn drop_transient(&mut self) {
        self.records.retain(|_, (record, ..)| {
            matches!(record.state, ProgramState::Done | ProgramState::Error)
        });
    }

    /// What the pane shows now, its records of exited reporters dropped as
    /// the spec drops them on exit.
    pub fn status(&mut self) -> Option<ProgramStatus> {
        self.records.retain(|_, (record, reporter, _)| {
            reporter.alive() || matches!(record.state, ProgramState::Done | ProgramState::Error)
        });
        let mut ordered: Vec<_> = self.records.values().collect();
        ordered.sort_by_key(|(_, reporter, _)| reporter.updated_ms);
        let records: Vec<Record> = ordered.iter().map(|(record, ..)| record.clone()).collect();
        let shown = summary(&records)?;
        let (_, reporter, _) = self.records.get(&shown.id)?;
        Some(status(shown, reporter))
    }
}

/// Reporters of records a terminal keeps itself, as Kitty does: stamped
/// with the process in front when the pane's records last changed.
#[derive(Default)]
pub struct Reporters {
    by_pane: Mutex<HashMap<String, (Vec<Record>, Reporter)>>,
}

impl Reporters {
    /// `records` of pane `pane`, whose first process is `pane_pid`, in the
    /// order they last changed, as the pane carries them.
    pub fn status(&self, pane: &str, pane_pid: u32, records: Vec<Record>) -> Option<ProgramStatus> {
        let mut by_pane = self
            .by_pane
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if records.is_empty() {
            by_pane.remove(pane);
            return None;
        }
        let shown = summary(&records)?;
        let reporter = match by_pane.get(pane) {
            Some((kept, reporter)) if *kept == records => reporter.clone(),
            _ => {
                let reporter = Reporter::now(pane_pid);
                by_pane.insert(pane.to_owned(), (records, reporter.clone()));
                reporter
            }
        };
        Some(status(shown, &reporter))
    }

    /// Forget panes no longer listed.
    pub fn retain(&self, live: impl Fn(&str) -> bool) {
        self.by_pane
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .retain(|pane, _| live(pane));
    }
}

/// A terminal's program status by pane: tmux's, read from the panes' output.
pub trait Programs: Send + Sync {
    /// Pane `pane`'s status, whose first process is `pane_pid`.
    fn status(&self, pane: &str, pane_pid: u32) -> Option<ProgramStatus>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b64(text: &str) -> String {
        base64::engine::general_purpose::STANDARD.encode(text)
    }

    #[test]
    fn a_report_parses_as_the_spec_says() {
        let body = format!(
            "state=blocked:kind=auth:app=brew:msg={}:title={}",
            b64("Password required"),
            b64("Upgrade")
        );
        let Some(Report::Set(record)) = parse(body.as_bytes()) else {
            panic!("no record");
        };
        assert_eq!(record.state, ProgramState::Blocked);
        assert_eq!(record.kind, Some(ProgramWait::Auth));
        assert_eq!(record.app, "brew");
        assert_eq!(record.msg, "Password required");
        assert_eq!(record.title, "Upgrade");
        assert_eq!(
            parse(b"state=clear:id=a/b"),
            Some(Report::Clear("a/b".into()))
        );
        // A missing or unknown state, a bad id, and control characters discard it.
        assert_eq!(parse(b"app=x"), None);
        assert_eq!(parse(b"state=sleeping"), None);
        assert_eq!(parse(b"state=idle:id=a//b"), None);
        assert_eq!(
            parse(format!("state=idle:msg={}", b64("a\nb")).as_bytes()),
            None
        );
        // Malformed pairs are skipped; kind and progress only where they mean something.
        let Some(Report::Set(record)) =
            parse(b"junk:state=working:progress=101:kind=question:app=a b")
        else {
            panic!("no record");
        };
        assert_eq!(
            (record.kind, record.progress, record.app.as_str()),
            (None, None, "")
        );
        let Some(Report::Set(record)) = parse(b" state = working : progress=40") else {
            panic!("no record");
        };
        assert_eq!(record.progress, Some(40));
    }

    #[test]
    fn the_scanner_finds_reports_across_reads() {
        let mut scanner = Scanner::default();
        let mut events = Vec::new();
        let stream = b"hi\x1b]7501;state=working\x1b\\ \x1b]133;A\x07\x1b]0;title\x07\x1b]7501;sta";
        scanner.feed(stream, |event| events.push(event));
        scanner.feed(b"te=idle\x07\x1bc", |event| events.push(event));
        assert_eq!(
            events,
            [
                Event::Report(b"state=working".to_vec()),
                Event::Prompt,
                Event::Report(b"state=idle".to_vec()),
                Event::Reset,
            ]
        );
        let mut long = b"\x1b]7501;".to_vec();
        long.extend(std::iter::repeat_n(b'a', MAX_SEQUENCE));
        long.extend(b"\x07\x1b]7501;state=done\x07");
        let mut events = Vec::new();
        scanner.feed(&long, |event| events.push(event));
        assert_eq!(events, [Event::Report(b"state=done".to_vec())]);
    }

    fn record(id: &str, state: ProgramState, app: &str) -> Record {
        Record {
            id: id.into(),
            state,
            kind: None,
            progress: None,
            app: app.into(),
            title: String::new(),
            msg: String::new(),
        }
    }

    #[test]
    fn the_most_urgent_record_shows_with_its_parents_app() {
        let records = [
            record("", ProgramState::Idle, "agent"),
            record("a/b", ProgramState::Blocked, ""),
            record("a", ProgramState::Working, ""),
        ];
        let shown = summary(&records).unwrap();
        assert_eq!((shown.id.as_str(), shown.app.as_str()), ("a/b", "agent"));
        assert_eq!(summary(&[]), None);
    }

    #[test]
    fn a_terminal_keeps_records_until_cleared_or_a_prompt() {
        let pid = std::process::id();
        let mut terminal = Terminal::default();
        terminal.feed(b"\x1b]7501;state=working:app=demo\x07", pid);
        let status = terminal.status().unwrap();
        assert_eq!(
            (status.state, status.app.as_str()),
            (ProgramState::Working, "demo")
        );
        assert_eq!(
            status.start,
            vendetta_protocol::process::process_start(status.pid)
        );
        terminal.feed(b"\x1b]7501;id=job:state=done:app=demo\x07", pid);
        assert_eq!(terminal.status().unwrap().state, ProgramState::Done);
        terminal.feed(b"\x1b]133;A\x07", pid);
        assert_eq!(terminal.records.len(), 1);
        terminal.feed(b"\x1b]7501;state=clear\x07", pid);
        assert_eq!(terminal.status(), None);
        terminal.feed(b"\x1b]7501;state=idle\x07\x1bc", pid);
        assert_eq!(terminal.status(), None);
    }

    #[test]
    fn an_exited_reporters_working_record_goes() {
        let mut terminal = Terminal::default();
        terminal.feed(b"\x1b]7501;state=working\x07", std::process::id());
        let (_, reporter, _) = terminal.records.get_mut("").unwrap();
        reporter.start = "0".into();
        assert_eq!(terminal.status(), None);
    }

    #[test]
    fn a_kept_reporter_changes_only_with_the_records() {
        let reporters = Reporters::default();
        let pid = std::process::id();
        let first = reporters
            .status("%1", pid, vec![record("", ProgramState::Working, "a")])
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2));
        let same = reporters
            .status("%1", pid, vec![record("", ProgramState::Working, "a")])
            .unwrap();
        assert_eq!(first.updated_ms, same.updated_ms);
        let changed = reporters
            .status("%1", pid, vec![record("", ProgramState::Idle, "a")])
            .unwrap();
        assert!(changed.updated_ms > first.updated_ms);
        assert_eq!(reporters.status("%1", pid, Vec::new()), None);
    }
}
