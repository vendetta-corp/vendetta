//! Personal tasks and their calendar from the plugin serving the `tasks`
//! service (docs/protocol.md, "Tasks"). Every edit goes through its guarded
//! `task_mutate`, so the app and Telegram show the same thing. Calls never
//! run on the input thread.
use crate::{
    dialog::{self, BLUE, FG, GREEN, MUTED, PEACH, RED, SURFACE, YELLOW},
    keys::{Action, Keys},
};
use chrono::{
    DateTime, Datelike, Duration, NaiveDate, NaiveTime, SecondsFormat, TimeZone, Utc, Weekday,
};
use chrono_tz::Tz;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    prelude::*,
    widgets::{Block, BorderType, Borders, Paragraph, Wrap},
};
use serde_json::{Map, Value, json};
use std::{collections::HashMap, sync::mpsc};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Status {
    Open,
    InProgress,
    Blocked,
    Done,
    Canceled,
}

impl Status {
    const ACTIVE: [Self; 3] = [Self::Open, Self::InProgress, Self::Blocked];

    fn parse(text: &str) -> Self {
        match text {
            "in_progress" => Self::InProgress,
            "blocked" => Self::Blocked,
            "done" => Self::Done,
            "canceled" => Self::Canceled,
            _ => Self::Open,
        }
    }
    fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::InProgress => "in_progress",
            Self::Blocked => "blocked",
            Self::Done => "done",
            Self::Canceled => "canceled",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::InProgress => "In progress",
            Self::Blocked => "Blocked",
            Self::Done => "Done",
            Self::Canceled => "Canceled",
        }
    }
    fn mark(self) -> (&'static str, Color) {
        match self {
            Self::Open => ("○", MUTED),
            Self::InProgress => ("◐", BLUE),
            Self::Blocked => ("⊘", RED),
            Self::Done => ("✓", GREEN),
            Self::Canceled => ("✕", MUTED),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(crate) enum Priority {
    Low,
    Normal,
    High,
    Urgent,
}

impl Priority {
    const ALL: [Self; 4] = [Self::Low, Self::Normal, Self::High, Self::Urgent];

    fn parse(text: &str) -> Self {
        match text {
            "low" => Self::Low,
            "high" => Self::High,
            "urgent" => Self::Urgent,
            _ => Self::Normal,
        }
    }
    fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Normal => "normal",
            Self::High => "high",
            Self::Urgent => "urgent",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Low => "Low",
            Self::Normal => "Normal",
            Self::High => "High",
            Self::Urgent => "Urgent",
        }
    }
    fn mark(self) -> (&'static str, Color) {
        match self {
            Self::Urgent => ("‼ ", RED),
            Self::High => ("! ", PEACH),
            _ => ("  ", MUTED),
        }
    }
}

/// A hub date: a whole day, or an exact moment, in a named time zone.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum HubTime {
    Day(NaiveDate, Tz),
    Moment(DateTime<Utc>, Tz),
}

/// The first instant of a local day; a day starting in a DST gap begins after it.
fn day_start(date: NaiveDate, zone: Tz) -> DateTime<Utc> {
    let midnight = date.and_time(NaiveTime::MIN);
    (0..3)
        .find_map(|hour| {
            zone.from_local_datetime(&(midnight + Duration::hours(hour)))
                .earliest()
        })
        .map_or_else(|| midnight.and_utc(), |at| at.with_timezone(&Utc))
}

impl HubTime {
    fn parse(value: &Value, fallback: Tz) -> Option<Self> {
        let zone = value["zone"]
            .as_str()
            .and_then(|zone| zone.parse().ok())
            .unwrap_or(fallback);
        if let Some(date) = value["date"].as_str() {
            return NaiveDate::parse_from_str(date, "%Y-%m-%d")
                .ok()
                .map(|date| Self::Day(date, zone));
        }
        let at = DateTime::parse_from_rfc3339(value["instant"].as_str()?).ok()?;
        Some(Self::Moment(at.with_timezone(&Utc), zone))
    }

    fn json(&self) -> Value {
        match self {
            Self::Day(date, zone) => {
                json!({"date": date.format("%Y-%m-%d").to_string(), "zone": zone.name()})
            }
            Self::Moment(at, zone) => json!({
                "instant": at.to_rfc3339_opts(SecondsFormat::Secs, true),
                "zone": zone.name(),
            }),
        }
    }

    fn start(&self) -> DateTime<Utc> {
        match self {
            Self::Day(date, zone) => day_start(*date, *zone),
            Self::Moment(at, _) => *at,
        }
    }

    /// When a deadline passes: the end of a whole day, or the moment.
    fn end(&self) -> DateTime<Utc> {
        match self {
            Self::Day(date, zone) => day_start(date.succ_opt().unwrap_or(*date), *zone),
            Self::Moment(at, _) => *at,
        }
    }

    /// The day this falls on: a whole day is a date in its own zone.
    fn date(&self, zone: Tz) -> NaiveDate {
        match self {
            Self::Day(date, _) => *date,
            Self::Moment(at, _) => at.with_timezone(&zone).date_naive(),
        }
    }

    /// The editor's text for this time.
    fn text(&self) -> String {
        match self {
            Self::Day(date, _) => date.format("%Y-%m-%d").to_string(),
            Self::Moment(at, zone) => at.with_timezone(zone).format("%Y-%m-%d %H:%M").to_string(),
        }
    }

    fn describe(&self, zone: Tz, today: NaiveDate) -> String {
        match self {
            Self::Day(date, _) => day_label(*date, today),
            Self::Moment(at, own) => {
                let local = at.with_timezone(own);
                let mut text = format!(
                    "{} {}",
                    day_label(local.date_naive(), today),
                    local.format("%H:%M")
                );
                if *own != zone {
                    text.push_str(&format!(" {}", own.name()));
                }
                text
            }
        }
    }
}

fn day_label(date: NaiveDate, today: NaiveDate) -> String {
    match (date - today).num_days() {
        0 => "today".into(),
        1 => "tomorrow".into(),
        -1 => "yesterday".into(),
        _ if date.year() == today.year() => date.format("%a %-d %b").to_string(),
        _ => date.format("%a %-d %b %Y").to_string(),
    }
}

fn today(zone: Tz) -> NaiveDate {
    Utc::now().with_timezone(&zone).date_naive()
}

/// Reads a typed date: empty, `today`, `tomorrow`, a weekday, `+3d`, `+2w`,
/// `2026-11-02`, or `11-02`, optionally followed by `HH:MM`; a time alone is today.
pub(crate) fn parse_when(
    text: &str,
    zone: Tz,
    today: NaiveDate,
) -> Result<Option<HubTime>, String> {
    let text = text.trim().to_lowercase();
    if text.is_empty() {
        return Ok(None);
    }
    let mut words: Vec<&str> = text.split_whitespace().collect();
    let time = match words
        .last()
        .and_then(|word| NaiveTime::parse_from_str(word, "%H:%M").ok())
    {
        Some(time) => {
            words.pop();
            Some(time)
        }
        None => None,
    };
    let date = match words.as_slice() {
        [] => today,
        ["today" | "tod"] => today,
        ["tomorrow" | "tom"] => today.succ_opt().ok_or("Date out of range")?,
        [word] => {
            if let Some(count) = word.strip_prefix('+') {
                let (number, unit) = count.split_at(count.len().saturating_sub(1));
                let number: i64 = number.parse().map_err(|_| "Use +3d or +2w".to_owned())?;
                let days = match unit {
                    "d" => number,
                    "w" => number * 7,
                    _ => return Err("Use +3d or +2w".into()),
                };
                today
                    .checked_add_signed(Duration::days(days))
                    .ok_or("Date out of range")?
            } else if let Some(weekday) = weekday(word) {
                let mut day = today.succ_opt().ok_or("Date out of range")?;
                while day.weekday() != weekday {
                    day = day.succ_opt().ok_or("Date out of range")?;
                }
                day
            } else if let Ok(date) = NaiveDate::parse_from_str(word, "%Y-%m-%d") {
                date
            } else if let Ok(date) =
                NaiveDate::parse_from_str(&format!("{}-{word}", today.year()), "%Y-%m-%d")
            {
                date
            } else {
                return Err(format!("Can't read \u{201c}{word}\u{201d} as a date"));
            }
        }
        _ => return Err("Use one date and an optional time, as tomorrow 14:00".into()),
    };
    Ok(Some(match time {
        Some(time) => {
            let local = date.and_time(time);
            let at = zone
                .from_local_datetime(&local)
                .earliest()
                .ok_or_else(|| format!("{} does not exist in {}", local, zone.name()))?;
            HubTime::Moment(at.with_timezone(&Utc), zone)
        }
        None => HubTime::Day(date, zone),
    }))
}

fn weekday(word: &str) -> Option<Weekday> {
    const NAMES: [(&str, Weekday); 7] = [
        ("monday", Weekday::Mon),
        ("tuesday", Weekday::Tue),
        ("wednesday", Weekday::Wed),
        ("thursday", Weekday::Thu),
        ("friday", Weekday::Fri),
        ("saturday", Weekday::Sat),
        ("sunday", Weekday::Sun),
    ];
    (word.len() >= 3)
        .then(|| {
            NAMES
                .iter()
                .find(|(name, _)| name.starts_with(word))
                .map(|(_, day)| *day)
        })
        .flatten()
}

#[derive(Clone, Debug)]
pub(crate) struct Task {
    id: String,
    /// The version this view is based on; an edit naming an older one conflicts.
    hash: String,
    title: String,
    details: String,
    status: Status,
    priority: Priority,
    scheduled: Option<HubTime>,
    deadline: Option<HubTime>,
    snoozed_until: Option<DateTime<Utc>>,
    next_reminder: Option<DateTime<Utc>>,
    /// Muxscope projects; none makes the task personal. The first is where it groups.
    projects: Vec<String>,
}

impl Task {
    fn parse(value: &Value, zone: Tz) -> Option<Self> {
        let instant = |key: &str| {
            value[key]
                .as_str()
                .and_then(|text| DateTime::parse_from_rfc3339(text).ok())
                .map(|at| at.with_timezone(&Utc))
        };
        Some(Self {
            id: value["id"].as_str().filter(|id| !id.is_empty())?.to_owned(),
            hash: value["hash"]
                .as_str()
                .filter(|hash| !hash.is_empty())?
                .to_owned(),
            title: value["title"].as_str()?.to_owned(),
            details: value["details"].as_str().unwrap_or_default().to_owned(),
            status: Status::parse(value["status"].as_str().unwrap_or_default()),
            priority: Priority::parse(value["priority"].as_str().unwrap_or_default()),
            scheduled: HubTime::parse(&value["scheduled"], zone),
            deadline: HubTime::parse(&value["deadline"], zone),
            snoozed_until: instant("snoozed_until"),
            next_reminder: instant("next_reminder"),
            projects: value["project_ids"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|project| project.as_str().map(str::to_owned))
                .collect(),
        })
    }

    fn active(&self) -> bool {
        Status::ACTIVE.contains(&self.status)
    }

    fn overdue(&self, now: DateTime<Utc>) -> bool {
        self.deadline
            .as_ref()
            .is_some_and(|deadline| deadline.end() <= now)
    }

    fn snoozed(&self, now: DateTime<Utc>) -> bool {
        self.snoozed_until.is_some_and(|until| until > now)
    }

    /// When the task next matters: its deadline, or else its start.
    fn due(&self) -> Option<DateTime<Utc>> {
        self.deadline
            .as_ref()
            .map(HubTime::end)
            .or_else(|| self.scheduled.as_ref().map(HubTime::start))
    }
}

/// The hub's tasks as one complete snapshot.
pub(crate) struct TaskList {
    tasks: Vec<Task>,
    zone: Tz,
    /// Captures still waiting for the Master to interpret.
    pending: usize,
    names: HashMap<String, String>,
}

impl TaskList {
    pub(crate) fn parse(snapshot: &Value) -> Result<Self, String> {
        // A partly unreadable vault is never shown as a shorter list.
        if snapshot["complete"] != true || !snapshot["tasks"].is_array() {
            return Err("Some personal tasks could not be read".into());
        }
        let zone = snapshot["timezone"]
            .as_str()
            .and_then(|zone| zone.parse().ok())
            .unwrap_or(Tz::UTC);
        Ok(Self {
            tasks: snapshot["tasks"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|task| Task::parse(task, zone))
                .collect(),
            zone,
            pending: snapshot["pending"].as_array().map_or(0, Vec::len),
            names: snapshot["project_names"]
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(id, name)| Some((id.clone(), name.as_str()?.to_owned())))
                .collect(),
        })
    }

    /// Unfinished tasks filed under a project.
    pub(crate) fn open_in(&self, project: &str) -> usize {
        self.tasks
            .iter()
            .filter(|task| task.active() && task.projects.iter().any(|p| p == project))
            .count()
    }

    fn name<'a>(&'a self, project: &'a str) -> &'a str {
        self.names.get(project).map_or(project, String::as_str)
    }

    /// The overview's tasks: unfinished and awake, overdue or due or starting
    /// by the end of today, the most pressing first.
    pub(crate) fn today(&self, now: DateTime<Utc>) -> Value {
        let today = now.with_timezone(&self.zone).date_naive();
        let end = day_start(today.succ_opt().unwrap_or(today), self.zone);
        let items: Vec<Value> = self
            .ordered(now)
            .into_iter()
            .filter(|task| !task.snoozed(now) && task.due().is_some_and(|due| due <= end))
            .map(|task| {
                let time = task.deadline.as_ref().or(task.scheduled.as_ref());
                json!({
                    "id": task.id,
                    "title": task.title,
                    "project": task.projects.first().map(|project| self.name(project)),
                    "due_ms": task.due().map(|due| due.timestamp_millis()),
                    "all_day": matches!(time, Some(HubTime::Day(..))),
                    "deadline": task.deadline.is_some(),
                    "overdue": task.overdue(now),
                })
            })
            .collect();
        json!({"available":true,"timezone":self.zone.name(),"items":items,
            "pending":self.pending,"message":null})
    }

    /// Overdue first, then by deadline or start, then priority; undated last.
    fn ordered(&self, now: DateTime<Utc>) -> Vec<&Task> {
        let mut tasks: Vec<_> = self.tasks.iter().filter(|task| task.active()).collect();
        tasks.sort_by(|a, b| {
            b.overdue(now)
                .cmp(&a.overdue(now))
                .then_with(|| match (a.due(), b.due()) {
                    (Some(x), Some(y)) => x.cmp(&y),
                    (Some(_), None) => std::cmp::Ordering::Less,
                    (None, Some(_)) => std::cmp::Ordering::Greater,
                    (None, None) => std::cmp::Ordering::Equal,
                })
                .then_with(|| b.priority.cmp(&a.priority))
                .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
        });
        tasks
    }

    /// Personal tasks first, then each project by name.
    fn grouped(&self, now: DateTime<Utc>) -> Vec<(Option<&str>, Vec<&Task>)> {
        let all = self.ordered(now);
        let mut projects: Vec<&str> = all
            .iter()
            .filter_map(|task| task.projects.first().map(String::as_str))
            .collect();
        projects.sort_by_key(|project| self.name(project).to_lowercase());
        projects.dedup();
        std::iter::once(None)
            .chain(projects.into_iter().map(Some))
            .filter_map(|project| {
                let tasks: Vec<_> = all
                    .iter()
                    .copied()
                    .filter(|task| task.projects.first().map(String::as_str) == project)
                    .collect();
                (!tasks.is_empty()).then_some((project, tasks))
            })
            .collect()
    }

    /// The tasks on a day in the hub's zone: overdue (on today), whole-day
    /// dates, then timed ones. A passed start of an unfinished task moves to today.
    fn agenda(&self, day: NaiveDate, now: DateTime<Utc>) -> Vec<Entry<'_>> {
        let zone = self.zone;
        let today = now.with_timezone(&zone).date_naive();
        let mut entries = Vec::new();
        for task in self.tasks.iter().filter(|task| task.active()) {
            if day == today
                && let Some(deadline) = &task.deadline
                && deadline.date(zone) < today
            {
                entries.push(Entry {
                    task,
                    kind: EntryKind::Deadline,
                    time: None,
                    late: true,
                });
            }
            if day == today
                && let Some(start) = &task.scheduled
                && start.date(zone) < today
            {
                entries.push(Entry {
                    task,
                    kind: EntryKind::Start,
                    time: None,
                    late: false,
                });
            }
            for (kind, time) in [
                (EntryKind::Start, &task.scheduled),
                (EntryKind::Deadline, &task.deadline),
            ] {
                let Some(time) = time else { continue };
                if time.date(zone) != day || (time.date(zone) < today) {
                    continue;
                }
                entries.push(Entry {
                    task,
                    kind,
                    time: match time {
                        HubTime::Day(..) => None,
                        HubTime::Moment(at, _) => Some(*at),
                    },
                    late: kind == EntryKind::Deadline && task.overdue(now),
                });
            }
        }
        entries.sort_by(|a, b| {
            b.late
                .cmp(&a.late)
                .then_with(|| a.time.is_some().cmp(&b.time.is_some()))
                .then_with(|| a.time.cmp(&b.time))
                .then_with(|| a.task.title.cmp(&b.task.title))
        });
        entries
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum EntryKind {
    Start,
    Deadline,
}

/// A task on a calendar day: when it starts or is due, at an hour or all day.
struct Entry<'a> {
    task: &'a Task,
    kind: EntryKind,
    time: Option<DateTime<Utc>>,
    late: bool,
}

/// Whether a `services` listing has a plugin serving tasks.
pub(crate) fn served(listing: &Value) -> bool {
    listing["services"].as_array().is_some_and(|services| {
        services
            .iter()
            .any(|service| service["name"] == muxscope_protocol::tasks::SERVICE)
    })
}

/// The tasks feed as the chooser last read it.
#[derive(Default)]
pub(crate) enum Hub {
    /// No plugin serves tasks, or not this chooser's tmux socket.
    #[default]
    Off,
    Ready(TaskList),
    Failed(String),
}

impl Hub {
    pub(crate) fn list(&self) -> Option<&TaskList> {
        match self {
            Self::Ready(list) => Some(list),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Snooze {
    Hour,
    Evening,
    Tomorrow,
    Week,
}

impl Snooze {
    fn until(self, zone: Tz, now: DateTime<Utc>) -> DateTime<Utc> {
        let today = now.with_timezone(&zone).date_naive();
        let at = |day: NaiveDate, hour| {
            zone.from_local_datetime(&day.and_hms_opt(hour, 0, 0).unwrap_or_default())
                .earliest()
                .map_or(now + Duration::hours(1), |at| at.with_timezone(&Utc))
        };
        let tomorrow = today.succ_opt().unwrap_or(today);
        match self {
            Self::Hour => now + Duration::hours(1),
            Self::Evening => {
                let evening = at(today, 18);
                if evening > now + Duration::minutes(15) {
                    evening
                } else {
                    at(tomorrow, 18)
                }
            }
            Self::Tomorrow => at(tomorrow, 9),
            Self::Week => {
                let mut day = tomorrow;
                while day.weekday() != Weekday::Mon {
                    day = day.succ_opt().unwrap_or(day);
                }
                at(day, 9)
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Act {
    New,
    Edit,
    Done,
    Reopen,
    SnoozeMenu,
    PriorityMenu,
    StatusMenu,
    Snooze(Snooze),
    Unsnooze,
    Priority(Priority),
    Status(Status),
    Cancel,
    Today,
    Refresh,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    List,
    Week,
}

const LABELS: [&str; 7] = [
    "Title", "Notes", "Starts", "Due", "Priority", "Status", "Projects",
];

/// The new-task or edit form. Dates are explicit, so words in the title are never read as dates.
struct Editor {
    task: Option<Task>,
    title: String,
    notes: String,
    starts: String,
    due: String,
    projects: String,
    priority: Priority,
    status: Status,
    selected: usize,
}

impl Editor {
    fn new(task: Option<&Task>) -> Self {
        Self {
            title: task.map(|t| t.title.clone()).unwrap_or_default(),
            notes: task.map(|t| t.details.clone()).unwrap_or_default(),
            starts: task
                .and_then(|t| t.scheduled.as_ref())
                .map(HubTime::text)
                .unwrap_or_default(),
            due: task
                .and_then(|t| t.deadline.as_ref())
                .map(HubTime::text)
                .unwrap_or_default(),
            projects: task.map(|t| t.projects.join(", ")).unwrap_or_default(),
            priority: task.map_or(Priority::Normal, |t| t.priority),
            status: task.map_or(Status::Open, |t| t.status),
            task: task.cloned(),
            selected: 0,
        }
    }

    fn text(&mut self, field: usize) -> Option<&mut String> {
        match field {
            0 => Some(&mut self.title),
            1 => Some(&mut self.notes),
            2 => Some(&mut self.starts),
            3 => Some(&mut self.due),
            6 => Some(&mut self.projects),
            _ => None,
        }
    }

    /// A date field's value, keeping an unchanged original exactly.
    fn when(&self, field: usize, zone: Tz) -> Result<Option<HubTime>, String> {
        let (text, original) = match field {
            2 => (
                &self.starts,
                self.task.as_ref().and_then(|t| t.scheduled.as_ref()),
            ),
            _ => (
                &self.due,
                self.task.as_ref().and_then(|t| t.deadline.as_ref()),
            ),
        };
        if let Some(original) = original
            && original.text() == text.trim()
        {
            return Ok(Some(original.clone()));
        }
        parse_when(text, zone, today(zone))
    }

    /// The hub patch for this form: title and both dates always, other fields when changed.
    fn patch(&self, zone: Tz) -> Result<Map<String, Value>, String> {
        let title = self.title.trim();
        if title.is_empty() {
            return Err("Enter a title".into());
        }
        let starts = self.when(2, zone).map_err(|e| format!("Starts: {e}"))?;
        let due = self.when(3, zone).map_err(|e| format!("Due: {e}"))?;
        let mut patch = Map::new();
        patch.insert("title".into(), json!(title));
        patch.insert("scheduled".into(), starts.map_or(Value::Null, |t| t.json()));
        patch.insert("deadline".into(), due.map_or(Value::Null, |t| t.json()));
        let task = self.task.as_ref();
        if self.priority != task.map_or(Priority::Normal, |t| t.priority) {
            patch.insert("priority".into(), json!(self.priority.as_str()));
        }
        if self.status != task.map_or(Status::Open, |t| t.status) {
            patch.insert("status".into(), json!(self.status.as_str()));
        }
        let notes = self.notes.trim();
        if notes.len() > 16 * 1024 {
            return Err("Notes are limited to 16 KiB".into());
        }
        if notes != task.map_or("", |t| t.details.as_str()) {
            patch.insert("details".into(), json!(notes));
        }
        let projects: Vec<&str> = self
            .projects
            .split(',')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .collect();
        if projects
            != task.map_or_else(Vec::new, |t| {
                t.projects.iter().map(String::as_str).collect()
            })
        {
            patch.insert("project_ids".into(), json!(projects));
        }
        Ok(patch)
    }
}

enum Page {
    Main,
    Menu(dialog::Menu<Act>),
    Edit(Box<Editor>),
}

/// The tasks screen: a grouped list or a week calendar, with task actions.
pub(crate) struct Screen {
    /// The chooser's tmux server, whose worker holds the hub.
    socket: std::path::PathBuf,
    refresh: Option<mpsc::SyncSender<()>>,
    view: View,
    /// The selected task's ID.
    selected: Option<String>,
    /// The calendar's day; today until moved.
    day: Option<NaiveDate>,
    entry: usize,
    page: Page,
    message: String,
    failed: bool,
    pending: Option<mpsc::Receiver<Result<Value, String>>>,
    sent: Option<(Act, Option<Task>)>,
    /// Completed here and kept visible so they can be reopened.
    finished: Vec<Task>,
}

fn mutation_id() -> String {
    let id = muxscope_protocol::process::uuid().unwrap_or_else(|_| {
        format!(
            "{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        )
    });
    format!("tui-{id}")
}

impl Screen {
    pub(crate) fn new(socket: &std::path::Path, refresh: Option<mpsc::SyncSender<()>>) -> Self {
        Self {
            socket: socket.to_owned(),
            refresh,
            view: View::List,
            selected: None,
            day: None,
            entry: 0,
            page: Page::Main,
            message: String::new(),
            failed: false,
            pending: None,
            sent: None,
            finished: Vec::new(),
        }
    }

    pub(crate) fn busy(&self) -> bool {
        self.pending.is_some()
    }

    /// Opens on the week calendar instead of the list.
    pub(crate) fn calendar(mut self) -> Self {
        self.view = View::Week;
        self
    }

    /// Selects one task, as when opened from the overview.
    pub(crate) fn select_task(&mut self, id: &str) {
        self.selected = Some(id.to_owned());
    }

    /// Selects the first task of a project, as when opened from its header.
    pub(crate) fn select_project(&mut self, hub: &Hub, project: &str) {
        if let Some(list) = hub.list()
            && let Some(task) = list
                .ordered(Utc::now())
                .into_iter()
                .find(|task| task.projects.first().is_some_and(|p| p == project))
        {
            self.selected = Some(task.id.clone());
        }
    }

    #[cfg(test)]
    pub(crate) fn set_pending_for_test(&mut self, receiver: mpsc::Receiver<Result<Value, String>>) {
        self.pending = Some(receiver);
    }

    fn send(&mut self, act: Act, task: Option<&Task>, patch: Map<String, Value>) {
        let mut request = json!({"mutation_id": mutation_id(), "patch": patch});
        if let Some(task) = task {
            request["id"] = json!(task.id);
            request["expected_hash"] = json!(task.hash);
        }
        // The tasks plugin checks the change with the same validator as the app's.
        let socket = self.socket.clone();
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let result = crate::server::shared(&socket)
                .and_then(|server| {
                    server.call(
                        "service_call",
                        json!({"service": muxscope_protocol::tasks::SERVICE,
                            "method": muxscope_protocol::tasks::TASK_MUTATE, "args": request}),
                    )
                })
                .map_err(|error| format!("{error:#}"));
            let _ = sender.send(result);
        });
        self.pending = Some(receiver);
        self.sent = Some((act, task.cloned()));
        self.message = "Saving…".into();
        self.failed = false;
    }

    pub(crate) fn poll(&mut self) {
        let Some(receiver) = &self.pending else {
            return;
        };
        let result = match receiver.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err("The hub request stopped".into()),
        };
        self.pending = None;
        let (act, task) = self.sent.take().unwrap_or((Act::Refresh, None));
        match result {
            Ok(value) => {
                let title = task.as_ref().map_or("", |t| t.title.as_str());
                self.message = match act {
                    Act::New => "Task added".into(),
                    Act::Edit => "Saved".into(),
                    Act::Done => format!("Done: {title}. o reopens it"),
                    Act::Reopen => format!("Reopened {title}"),
                    Act::Snooze(_) => format!("Snoozed {title}"),
                    Act::Unsnooze => format!("{title} is no longer snoozed"),
                    Act::Priority(p) => format!("Priority {}", p.label().to_lowercase()),
                    Act::Status(s) => s.label().into(),
                    Act::Cancel => format!("Canceled {title}"),
                    _ => "Done".into(),
                };
                if act == Act::Done
                    && let Some(mut task) = task
                {
                    if let Some(hash) = value["hash"].as_str() {
                        hash.clone_into(&mut task.hash);
                    }
                    task.status = Status::Done;
                    self.finished.retain(|t| t.id != task.id);
                    self.finished.push(task);
                } else if act == Act::Reopen
                    && let Some(task) = task
                {
                    self.finished.retain(|t| t.id != task.id);
                }
                if matches!(self.page, Page::Edit(_)) {
                    self.page = Page::Main;
                }
            }
            Err(error) => {
                self.message = format!(
                    "{error}. It may or may not have applied; check the list before trying again."
                );
                self.failed = true;
            }
        }
        if let Some(refresh) = &self.refresh {
            let _ = refresh.try_send(());
        }
    }

    /// The task the current view has selected.
    fn current<'a>(&'a self, list: &'a TaskList) -> Option<(&'a Task, bool)> {
        let now = Utc::now();
        match self.view {
            View::List => {
                let ordered = self.list_tasks(list, now);
                self.selected
                    .as_ref()
                    .and_then(|id| ordered.iter().find(|(task, _)| &task.id == id))
                    .or_else(|| ordered.first())
                    .copied()
            }
            View::Week => {
                let entries = list.agenda(self.day(list), now);
                entries
                    .get(self.entry.min(entries.len().saturating_sub(1)))
                    .map(|entry| (entry.task, false))
            }
        }
    }

    /// Tasks in list order with whether each was finished here.
    fn list_tasks<'a>(&'a self, list: &'a TaskList, now: DateTime<Utc>) -> Vec<(&'a Task, bool)> {
        list.grouped(now)
            .into_iter()
            .flat_map(|(_, tasks)| tasks.into_iter().map(|task| (task, false)))
            .chain(self.finished.iter().map(|task| (task, true)))
            .collect()
    }

    fn day(&self, list: &TaskList) -> NaiveDate {
        self.day.unwrap_or_else(|| today(list.zone))
    }

    fn actions(&self, task: Option<(&Task, bool)>) -> Vec<dialog::Item<Act>> {
        use dialog::Item;
        let mut items = Vec::new();
        match task {
            Some((_, true)) => items.push(Item::new('o', "Reopen", Act::Reopen)),
            Some(_) => {
                items.push(Item::new('d', "Done", Act::Done));
                items.push(Item::new('e', "Edit", Act::Edit));
                items.push(Item::new('s', "Snooze…", Act::SnoozeMenu));
                items.push(Item::new('p', "Priority…", Act::PriorityMenu));
                items.push(Item::new('u', "Status…", Act::StatusMenu));
                items.push(Item::new('c', "Cancel task", Act::Cancel).danger());
            }
            None => {}
        }
        items.push(Item::new('n', "New task", Act::New));
        if self.view == View::Week {
            items.push(Item::new('t', "Today", Act::Today));
        }
        items.push(Item::new('r', "Refresh", Act::Refresh));
        items
    }

    fn perform(&mut self, act: Act, list: &TaskList) {
        use dialog::Item;
        self.page = Page::Main;
        let selected = self.current(list).map(|(task, _)| task.clone());
        let task = selected.as_ref();
        let field = |key: &str, value: Value| {
            let mut patch = Map::new();
            patch.insert(key.into(), value);
            patch
        };
        let needs_task = !matches!(act, Act::New | Act::Today | Act::Refresh);
        if needs_task && task.is_none() {
            return;
        }
        let title = task.map_or(String::new(), |t| t.title.clone());
        match act {
            Act::New => self.page = Page::Edit(Box::new(Editor::new(None))),
            Act::Edit => self.page = Page::Edit(Box::new(Editor::new(task))),
            Act::Done => self.send(act, task, field("status", json!("done"))),
            Act::Reopen => self.send(act, task, field("status", json!("open"))),
            Act::Cancel => self.send(act, task, field("status", json!("canceled"))),
            Act::Status(status) => self.send(act, task, field("status", json!(status.as_str()))),
            Act::Priority(priority) => {
                self.send(act, task, field("priority", json!(priority.as_str())))
            }
            // Snoozing changes only the snooze; deadlines and starts stay where they are.
            Act::Snooze(choice) => {
                let until = choice.until(list.zone, Utc::now());
                self.send(
                    act,
                    task,
                    field(
                        "snoozed_until",
                        json!(until.to_rfc3339_opts(SecondsFormat::Secs, true)),
                    ),
                )
            }
            Act::Unsnooze => self.send(act, task, field("snoozed_until", Value::Null)),
            Act::SnoozeMenu => {
                let mut items = vec![
                    Item::new('1', "In an hour", Act::Snooze(Snooze::Hour)),
                    Item::new('2', "This evening", Act::Snooze(Snooze::Evening)),
                    Item::new('3', "Tomorrow morning", Act::Snooze(Snooze::Tomorrow)),
                    Item::new('4', "Next week", Act::Snooze(Snooze::Week)),
                ];
                if task.is_some_and(|t| t.snoozed(Utc::now())) {
                    items.push(Item::new('0', "Stop snoozing", Act::Unsnooze));
                }
                self.page = Page::Menu(dialog::Menu::new(format!("Snooze {title}"), items));
            }
            Act::PriorityMenu => {
                let current = task.map(|t| t.priority);
                let items = Priority::ALL
                    .iter()
                    .rev()
                    .zip(['4', '3', '2', '1'])
                    .map(|(p, key)| {
                        Item::new(key, p.label(), Act::Priority(*p)).checked(current == Some(*p))
                    })
                    .collect();
                self.page = Page::Menu(dialog::Menu::new("Priority", items));
            }
            Act::StatusMenu => {
                let current = task.map(|t| t.status);
                let items = Status::ACTIVE
                    .iter()
                    .zip(['o', 'i', 'b'])
                    .map(|(s, key)| {
                        Item::new(key, s.label(), Act::Status(*s)).checked(current == Some(*s))
                    })
                    .collect();
                self.page = Page::Menu(dialog::Menu::new("Status", items));
            }
            Act::Today => {
                self.day = None;
                self.entry = 0;
            }
            Act::Refresh => {
                if let Some(refresh) = &self.refresh {
                    let _ = refresh.try_send(());
                }
                self.message = "Refreshing…".into();
                self.failed = false;
            }
        }
    }

    pub(crate) fn paste(&mut self, text: &str) {
        if self.pending.is_some() {
            return;
        }
        if let Page::Edit(editor) = &mut self.page {
            let multiline = editor.selected == 1;
            if text
                .chars()
                .any(|c| c.is_control() && !(multiline && matches!(c, '\n' | '\t')))
            {
                self.message = "Paste contains unsupported control characters".into();
                self.failed = true;
                return;
            }
            let field = editor.selected;
            if let Some(value) = editor.text(field) {
                value.push_str(text);
            }
        }
    }

    /// Returns true when the screen closes.
    pub(crate) fn key(&mut self, key: KeyEvent, keys: &Keys, hub: &Hub) -> bool {
        if self.pending.is_some() {
            return false;
        }
        let action = keys.action(key);
        let plain = !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        let Some(list) = hub.list() else {
            return matches!(action, Some(Action::Cancel | Action::Quit));
        };
        if let Page::Menu(menu) = &mut self.page {
            match menu.key(key, keys) {
                dialog::Pick::Chosen(act) => self.perform(act, list),
                dialog::Pick::Closed => self.page = Page::Main,
                dialog::Pick::None => {}
            }
            return false;
        }
        if let Page::Edit(editor) = &mut self.page {
            let field = editor.selected;
            let choice = matches!(field, 4 | 5);
            if let KeyCode::Char(c) = key.code
                && plain
                && !choice
            {
                if let Some(value) = editor.text(field) {
                    value.push(c);
                }
                return false;
            }
            match action {
                Some(Action::Cancel) => {
                    self.page = Page::Main;
                    self.message.clear();
                    self.failed = false;
                }
                Some(Action::NextProject | Action::Down) => {
                    editor.selected = (field + 1) % LABELS.len()
                }
                Some(Action::PreviousProject | Action::Up) => {
                    editor.selected = (field + LABELS.len() - 1) % LABELS.len()
                }
                Some(Action::Collapse | Action::Expand | Action::ToggleBranch) if choice => {
                    let back = action == Some(Action::Collapse);
                    if field == 4 {
                        let i = Priority::ALL
                            .iter()
                            .position(|p| *p == editor.priority)
                            .unwrap_or(1);
                        editor.priority =
                            Priority::ALL[if back { (i + 3) % 4 } else { (i + 1) % 4 }];
                    } else {
                        let i = Status::ACTIVE
                            .iter()
                            .position(|s| *s == editor.status)
                            .unwrap_or(0);
                        editor.status =
                            Status::ACTIVE[if back { (i + 2) % 3 } else { (i + 1) % 3 }];
                    }
                }
                Some(Action::Backspace) => {
                    if let Some(value) = editor.text(field) {
                        value.pop();
                    }
                }
                Some(Action::ClearInput) => {
                    if let Some(value) = editor.text(field) {
                        value.clear();
                    }
                }
                Some(Action::Confirm) => match editor.patch(list.zone) {
                    Ok(patch) => {
                        let task = editor.task.clone();
                        let act = if task.is_some() { Act::Edit } else { Act::New };
                        self.send(act, task.as_ref(), patch);
                    }
                    Err(error) => {
                        self.message = error;
                        self.failed = true;
                    }
                },
                _ => {}
            }
            return false;
        }
        let now = Utc::now();
        match (self.view, action) {
            (_, Some(Action::Cancel | Action::Quit)) => return true,
            (_, Some(Action::NextProject | Action::PreviousProject)) => {
                self.view = if self.view == View::List {
                    View::Week
                } else {
                    View::List
                };
                return false;
            }
            (
                View::List,
                Some(
                    Action::Down
                    | Action::Up
                    | Action::PageDown
                    | Action::PageUp
                    | Action::First
                    | Action::Last,
                ),
            ) => {
                let tasks = self.list_tasks(list, now);
                let last = tasks.len().saturating_sub(1);
                let index = self
                    .selected
                    .as_ref()
                    .and_then(|id| tasks.iter().position(|(t, _)| &t.id == id))
                    .unwrap_or(0);
                let index = match action {
                    Some(Action::Down) => (index + 1).min(last),
                    Some(Action::Up) => index.saturating_sub(1),
                    Some(Action::PageDown) => (index + 10).min(last),
                    Some(Action::PageUp) => index.saturating_sub(10),
                    Some(Action::First) => 0,
                    _ => last,
                };
                self.selected = tasks.get(index).map(|(t, _)| t.id.clone());
                return false;
            }
            (
                View::Week,
                Some(Action::Collapse | Action::Expand | Action::PageDown | Action::PageUp),
            ) => {
                let days = match action {
                    Some(Action::Collapse) => -1,
                    Some(Action::Expand) => 1,
                    Some(Action::PageUp) => -7,
                    _ => 7,
                };
                self.day = self.day(list).checked_add_signed(Duration::days(days));
                self.entry = 0;
                return false;
            }
            (View::Week, Some(Action::Down | Action::Up)) => {
                let count = list.agenda(self.day(list), now).len();
                self.entry = if action == Some(Action::Down) {
                    (self.entry + 1).min(count.saturating_sub(1))
                } else {
                    self.entry.saturating_sub(1)
                };
                return false;
            }
            (View::Week, Some(Action::First)) => {
                self.perform(Act::Today, list);
                return false;
            }
            _ => {}
        }
        let current = self.current(list).map(|(task, done)| (task.clone(), done));
        if let Some((task, _)) = &current {
            self.selected = Some(task.id.clone());
        }
        let actions = self.actions(current.as_ref().map(|(task, done)| (task, *done)));
        if action == Some(Action::Confirm) {
            let title = current.as_ref().map_or("Tasks".to_owned(), |(task, _)| {
                dialog::head(&task.title, 40)
            });
            self.page = Page::Menu(dialog::Menu::new(title, actions));
        } else if let KeyCode::Char(c) = key.code
            && plain
            && let Some(item) = actions.iter().find(|item| item.key == c)
        {
            let act = item.value;
            self.perform(act, list);
        }
        false
    }

    fn due_text(task: &Task, zone: Tz, now: DateTime<Utc>) -> (String, Color) {
        let today = now.with_timezone(&zone).date_naive();
        let mut text = if let Some(deadline) = &task.deadline {
            let when = deadline.describe(zone, today);
            if task.overdue(now) {
                return (format!("overdue · {when}"), RED);
            }
            (
                format!("due {when}"),
                if deadline.date(zone) == today {
                    YELLOW
                } else {
                    MUTED
                },
            )
        } else if let Some(start) = &task.scheduled {
            let when = start.describe(zone, today);
            if start.date(zone) < today {
                (format!("since {when}"), MUTED)
            } else {
                (format!("starts {when}"), MUTED)
            }
        } else {
            (String::new(), MUTED)
        };
        if task.snoozed(now) {
            text.0 = if text.0.is_empty() {
                "snoozed".into()
            } else {
                format!("snoozed · {}", text.0)
            };
        }
        text
    }

    fn task_line(
        task: &Task,
        done: bool,
        active: bool,
        width: usize,
        zone: Tz,
        now: DateTime<Utc>,
    ) -> Line<'static> {
        let (mark, mark_color) = if done {
            Status::Done.mark()
        } else {
            task.status.mark()
        };
        let (flag, flag_color) = task.priority.mark();
        let (due, due_color) = if done {
            ("done".to_owned(), GREEN)
        } else {
            Self::due_text(task, zone, now)
        };
        let due_width = dialog::width(&due).min(width / 2);
        let title_width = width.saturating_sub(due_width + 7);
        let title = dialog::head(&dialog::one_line(&task.title), title_width);
        let pad = title_width.saturating_sub(dialog::width(&title));
        let line = Line::from(vec![
            Span::styled(if active { "▌" } else { " " }, Style::default().fg(BLUE)),
            Span::styled(format!("{mark} "), Style::default().fg(mark_color)),
            Span::styled(flag, Style::default().fg(flag_color)),
            Span::styled(
                title,
                Style::default()
                    .fg(if done || task.snoozed(now) { MUTED } else { FG })
                    .add_modifier(if done {
                        Modifier::CROSSED_OUT
                    } else {
                        Modifier::empty()
                    }),
            ),
            Span::raw(" ".repeat(pad + 1)),
            Span::styled(
                dialog::head(&due, due_width),
                Style::default().fg(due_color),
            ),
        ]);
        if active {
            line.style(Style::default().bg(SURFACE))
        } else {
            line
        }
    }

    fn details(task: &Task, list: &TaskList, now: DateTime<Utc>) -> Vec<Line<'static>> {
        let zone = list.zone;
        let today = now.with_timezone(&zone).date_naive();
        let (mark, color) = task.status.mark();
        let mut lines = vec![
            Line::styled(task.title.clone(), Style::default().fg(FG).bold()),
            Line::from(vec![
                Span::styled(
                    format!("{mark} {}", task.status.label()),
                    Style::default().fg(color),
                ),
                Span::styled("  ·  ", Style::default().fg(MUTED)),
                Span::styled(
                    format!("{} priority", task.priority.label()),
                    Style::default().fg(task.priority.mark().1),
                ),
            ]),
            Line::raw(""),
        ];
        let fact = |label: &str, value: String, color: Color| {
            dialog::fact(label, 9, Line::styled(value, Style::default().fg(color)))
        };
        if let Some(start) = &task.scheduled {
            lines.push(fact("Starts", start.describe(zone, today), FG));
        }
        if let Some(deadline) = &task.deadline {
            lines.push(fact(
                "Due",
                deadline.describe(zone, today),
                if task.overdue(now) { RED } else { FG },
            ));
        }
        if let Some(until) = task.snoozed_until.filter(|until| *until > now) {
            lines.push(fact(
                "Snoozed",
                format!(
                    "until {}",
                    HubTime::Moment(until, zone).describe(zone, today)
                ),
                MUTED,
            ));
        }
        if let Some(reminder) = task.next_reminder.filter(|at| *at > now) {
            lines.push(fact(
                "Reminder",
                HubTime::Moment(reminder, zone).describe(zone, today),
                FG,
            ));
        }
        lines.push(fact(
            "Projects",
            if task.projects.is_empty() {
                "personal".into()
            } else {
                task.projects
                    .iter()
                    .map(|p| list.name(p).to_owned())
                    .collect::<Vec<_>>()
                    .join(", ")
            },
            FG,
        ));
        if !task.details.is_empty() {
            lines.push(Line::raw(""));
            lines.push(dialog::heading("Notes"));
            lines.extend(
                task.details
                    .lines()
                    .map(|line| Line::styled(line.to_owned(), Style::default().fg(FG))),
            );
        }
        lines
    }

    fn draw_list(&self, frame: &mut Frame, area: Rect, list: &TaskList, now: DateTime<Utc>) {
        let wide = area.width >= 100;
        let panes = if wide {
            Layout::horizontal([Constraint::Percentage(58), Constraint::Min(1)]).split(area)
        } else {
            Layout::vertical([Constraint::Min(1), Constraint::Length(0)]).split(area)
        };
        let current = self.current(list).map(|(task, _)| task.id.clone());
        let width = usize::from(panes[0].width);
        let mut lines = Vec::new();
        let mut selected_line = 0;
        let mut add = |lines: &mut Vec<Line<'static>>, task: &Task, done: bool| {
            let active = current.as_ref() == Some(&task.id);
            if active {
                selected_line = lines.len();
            }
            lines.push(Self::task_line(task, done, active, width, list.zone, now));
        };
        for (index, (project, tasks)) in list.grouped(now).into_iter().enumerate() {
            if index > 0 {
                lines.push(Line::raw(""));
            }
            lines.push(dialog::heading(match project {
                Some(project) => list.name(project),
                None => "Personal",
            }));
            for task in tasks {
                add(&mut lines, task, false);
            }
        }
        if !self.finished.is_empty() {
            lines.push(Line::raw(""));
            lines.push(dialog::heading("Done just now"));
            for task in &self.finished {
                add(&mut lines, task, true);
            }
        }
        if lines.is_empty() {
            lines.push(Line::styled("Nothing to do.", Style::default().fg(MUTED)));
            lines.push(Line::styled("n adds a task.", Style::default().fg(MUTED)));
        }
        let height = usize::from(panes[0].height).max(1);
        let offset = selected_line.saturating_sub(height.saturating_sub(2));
        frame.render_widget(
            Paragraph::new(lines).scroll((offset.min(u16::MAX as usize) as u16, 0)),
            panes[0],
        );
        if wide && let Some((task, _)) = self.current(list) {
            let block = Block::default()
                .borders(Borders::LEFT)
                .border_style(Style::default().fg(SURFACE));
            let inner = block.inner(panes[1]);
            frame.render_widget(block, panes[1]);
            let inner = Rect::new(
                inner.x + 2,
                inner.y,
                inner.width.saturating_sub(2),
                inner.height,
            );
            frame.render_widget(
                Paragraph::new(Self::details(task, list, now)).wrap(Wrap { trim: false }),
                inner,
            );
        }
    }

    fn entry_line(entry: &Entry, zone: Tz, width: usize, active: bool) -> Line<'static> {
        // Deadlines are flagged; passed ones are red.
        let (mark, color) = match (entry.kind, entry.late) {
            (EntryKind::Deadline, true) => ("⚑ ", RED),
            (EntryKind::Deadline, false) => ("⚑ ", YELLOW),
            _ if entry.time.is_some() => ("", BLUE),
            _ => ("• ", MUTED),
        };
        let time = entry
            .time
            .map(|at| format!("{} ", at.with_timezone(&zone).format("%H:%M")))
            .unwrap_or_default();
        let used = dialog::width(mark) + dialog::width(&time) + 1;
        let line = Line::from(vec![
            Span::styled(if active { "▌" } else { " " }, Style::default().fg(BLUE)),
            Span::styled(mark, Style::default().fg(color)),
            Span::styled(time, Style::default().fg(BLUE)),
            Span::styled(
                dialog::head(
                    &dialog::one_line(&entry.task.title),
                    width.saturating_sub(used),
                ),
                Style::default().fg(FG),
            ),
        ]);
        if active {
            line.style(Style::default().bg(SURFACE))
        } else {
            line
        }
    }

    fn draw_week(&self, frame: &mut Frame, area: Rect, list: &TaskList, now: DateTime<Utc>) {
        let zone = list.zone;
        let today = now.with_timezone(&zone).date_naive();
        let day = self.day(list);
        let monday = day - Duration::days(i64::from(day.weekday().num_days_from_monday()));
        let week: Vec<NaiveDate> = (0..7).map(|i| monday + Duration::days(i)).collect();
        let selected = self
            .entry
            .min(list.agenda(day, now).len().saturating_sub(1));
        let areas = Layout::vertical([
            Constraint::Length(2),
            Constraint::Min(1),
            Constraint::Length(2),
        ])
        .split(area);
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    monday.format("%B %Y").to_string(),
                    Style::default().fg(FG).bold(),
                ),
                Span::styled(
                    format!(
                        "  ·  week of {}  ·  {}",
                        monday.format("%-d %b"),
                        zone.name()
                    ),
                    Style::default().fg(MUTED),
                ),
            ])),
            areas[0],
        );
        // Wide terminals show the week; narrow ones a day strip and the chosen day.
        if areas[1].width >= TIME_GUTTER + 7 * 16 {
            self.draw_timeline(frame, areas[1], list, &week, day, selected, now);
        } else {
            let mut strip = Vec::new();
            for date in &week {
                let count = list.agenda(*date, now).len();
                let chosen = *date == day;
                let style = Style::default()
                    .fg(if *date == today {
                        BLUE
                    } else if chosen {
                        FG
                    } else {
                        MUTED
                    })
                    .bg(if chosen { SURFACE } else { Color::Reset });
                strip.push(Span::styled(
                    format!(
                        " {} {} {}",
                        &date.format("%a").to_string()[..2],
                        date.format("%-d"),
                        "•".repeat(count.min(3))
                    ),
                    style,
                ));
                strip.push(Span::raw(" "));
            }
            let rows =
                Layout::vertical([Constraint::Length(2), Constraint::Min(1)]).split(areas[1]);
            frame.render_widget(Paragraph::new(Line::from(strip)), rows[0]);
            self.draw_timeline(frame, rows[1], list, &[day], day, selected, now);
        }
        if let Some((task, _)) = self.current(list) {
            let (due, color) = Self::due_text(task, zone, now);
            let mut spans = vec![Span::styled(
                dialog::one_line(&task.title).into_owned(),
                Style::default().fg(FG).bold(),
            )];
            if !due.is_empty() {
                spans.push(Span::styled(format!("  {due}"), Style::default().fg(color)));
            }
            if let Some(project) = task.projects.first() {
                spans.push(Span::styled(
                    format!("  · {}", list.name(project)),
                    Style::default().fg(MUTED),
                ));
            }
            frame.render_widget(
                Paragraph::new(Line::from(spans)).wrap(Wrap { trim: true }),
                areas[2],
            );
        }
    }

    /// Day columns: a heading, the all-day entries, then one row per hour.
    #[allow(clippy::too_many_arguments)]
    fn draw_timeline(
        &self,
        frame: &mut Frame,
        area: Rect,
        list: &TaskList,
        days: &[NaiveDate],
        chosen: NaiveDate,
        selected: usize,
        now: DateTime<Utc>,
    ) {
        use chrono::Timelike;
        let zone = list.zone;
        let local_now = now.with_timezone(&zone);
        let today = local_now.date_naive();
        let agendas: Vec<Vec<Entry>> = days.iter().map(|day| list.agenda(*day, now)).collect();
        let hour = |entry: &Entry| entry.time.map(|at| at.with_timezone(&zone).hour());
        let untimed = agendas
            .iter()
            .map(|entries| entries.iter().filter(|e| hour(e).is_none()).count())
            .max()
            .unwrap_or(0);
        let all_day = untimed.min(6);
        // Working hours, widened to every timed entry and the current hour.
        let mut first = 8;
        let mut last = 20;
        for entry in agendas.iter().flatten() {
            if let Some(h) = hour(entry) {
                first = first.min(h);
                last = last.max(h);
            }
        }
        if days.contains(&today) {
            first = first.min(local_now.hour());
            last = last.max(local_now.hour());
        }
        let used = 2 + all_day + usize::from(all_day > 0);
        let rows = usize::from(area.height).saturating_sub(used).max(1);
        // Spare rows show more of the day, earlier and later in turn.
        while ((last - first + 1) as usize) < rows && (first > 0 || last < 23) {
            if last < 23 {
                last += 1;
            }
            if ((last - first + 1) as usize) < rows && first > 0 {
                first -= 1;
            }
        }
        if (last - first + 1) as usize > rows {
            // Keep the selection, or else the current hour, in view.
            let focus = agendas[days.iter().position(|d| *d == chosen).unwrap_or(0)]
                .get(selected)
                .and_then(hour)
                .or_else(|| days.contains(&today).then(|| local_now.hour()))
                .unwrap_or(first);
            let span = rows as u32;
            first = focus.saturating_sub(span / 2).clamp(first, last + 1 - span);
            last = first + span - 1;
        }
        let gutter = Rect::new(area.x, area.y, TIME_GUTTER, area.height);
        let mut gutter_lines = vec![Line::raw(""), Line::raw("")];
        if all_day > 0 {
            gutter_lines.push(Line::styled("all day", Style::default().fg(MUTED)));
            gutter_lines.extend((1..=all_day).map(|_| Line::raw("")));
        }
        for h in first..=last {
            let current = days.contains(&today) && h == local_now.hour();
            gutter_lines.push(Line::styled(
                format!("{}{h:02}:00", if current { "▸" } else { " " }),
                Style::default().fg(if current { BLUE } else { MUTED }),
            ));
        }
        frame.render_widget(Paragraph::new(gutter_lines), gutter);
        let body = Rect::new(
            area.x + TIME_GUTTER,
            area.y,
            area.width.saturating_sub(TIME_GUTTER),
            area.height,
        );
        let columns = Layout::horizontal(vec![Constraint::Ratio(1, days.len() as u32); days.len()])
            .split(body);
        for ((column, date), entries) in columns.iter().zip(days).zip(&agendas) {
            let is_today = *date == today;
            let picked = *date == chosen;
            let width = usize::from(column.width.saturating_sub(1));
            let active = |index: usize| picked && index == selected;
            let mut lines = vec![
                Line::styled(
                    format!(
                        "{} {}{}",
                        date.format("%a"),
                        date.format("%-d"),
                        if is_today { " •" } else { "" }
                    ),
                    Style::default()
                        .fg(if is_today {
                            BLUE
                        } else if picked {
                            FG
                        } else {
                            MUTED
                        })
                        .add_modifier(if picked {
                            Modifier::BOLD
                        } else {
                            Modifier::empty()
                        }),
                ),
                Line::raw(""),
            ];
            if all_day > 0 {
                let whole: Vec<_> = entries
                    .iter()
                    .enumerate()
                    .filter(|(_, e)| hour(e).is_none())
                    .collect();
                for (shown, (index, entry)) in whole.iter().enumerate().take(all_day) {
                    if shown + 1 == all_day && whole.len() > all_day {
                        lines.push(Line::styled(
                            format!(" +{} more", whole.len() - shown),
                            Style::default().fg(MUTED),
                        ));
                    } else {
                        lines.push(Self::entry_line(entry, zone, width, active(*index)));
                    }
                }
                lines.extend((whole.len().min(all_day)..all_day).map(|_| Line::raw("")));
                lines.push(Line::styled(
                    "─".repeat(width),
                    Style::default().fg(SURFACE),
                ));
            }
            for h in first..=last {
                let here: Vec<_> = entries
                    .iter()
                    .enumerate()
                    .filter(|(_, e)| hour(e) == Some(h))
                    .collect();
                let shown = here
                    .iter()
                    .find(|(index, _)| active(*index))
                    .or_else(|| here.first());
                lines.push(match shown {
                    Some((index, entry)) => {
                        let mut line = Self::entry_line(
                            entry,
                            zone,
                            width.saturating_sub(if here.len() > 1 { 3 } else { 0 }),
                            active(*index),
                        );
                        if here.len() > 1 {
                            line.spans.push(Span::styled(
                                format!(" +{}", here.len() - 1),
                                Style::default().fg(MUTED),
                            ));
                        }
                        line
                    }
                    None if is_today && h == local_now.hour() => {
                        Line::styled("┄".repeat(width), Style::default().fg(BLUE))
                    }
                    None => Line::raw(""),
                });
            }
            let style = if picked {
                Style::default().bg(Color::Rgb(30, 30, 46))
            } else {
                Style::default()
            };
            frame.render_widget(
                Paragraph::new(lines).style(style),
                Rect::new(
                    column.x,
                    column.y,
                    column.width.saturating_sub(1),
                    column.height,
                ),
            );
        }
    }

    fn draw_editor(&self, frame: &mut Frame, keys: &Keys, editor: &Editor, zone: Tz) {
        let priority = editor.priority.label();
        let status = editor.status.label();
        let fields = [
            dialog::Field::text(LABELS[0], &editor.title),
            dialog::Field::text(LABELS[1], &editor.notes),
            dialog::Field::text(LABELS[2], &editor.starts),
            dialog::Field::text(LABELS[3], &editor.due),
            dialog::Field::choice(LABELS[4], priority),
            dialog::Field::choice(LABELS[5], status),
            dialog::Field::text(LABELS[6], &editor.projects),
        ];
        let today = today(zone);
        let guide: Vec<Line> = match editor.selected {
            2 | 3 => {
                let reading = match editor.when(editor.selected, zone) {
                    Ok(Some(time)) => Line::styled(
                        match &time {
                            HubTime::Day(..) => format!("{}, all day", time.describe(zone, today)),
                            HubTime::Moment(..) => time.describe(zone, today),
                        },
                        Style::default().fg(GREEN),
                    ),
                    Ok(None) => Line::styled("No date", Style::default().fg(MUTED)),
                    Err(error) => Line::styled(error, Style::default().fg(YELLOW)),
                };
                vec![
                    reading,
                    Line::styled(
                        format!(
                            "today, tomorrow, fri, +3d, +2w, 2026-11-02 or 11-02, with an optional 14:30. Times are in {}.",
                            zone.name()
                        ),
                        Style::default().fg(MUTED),
                    ),
                ]
            }
            1 => vec![Line::styled(
                "Paste keeps line breaks.",
                Style::default().fg(MUTED),
            )],
            6 => vec![Line::styled(
                "Muxscope project names, separated by commas; none keeps it personal.",
                Style::default().fg(MUTED),
            )],
            _ => Vec::new(),
        };
        let screen = frame.area();
        let width = dialog::width_for(screen.width, 84);
        let columns = width.saturating_sub(4);
        let guide = Paragraph::new(guide).wrap(Wrap { trim: false });
        let guide_height = guide.line_count(columns) as u16;
        let notes = Paragraph::new(editor.notes.clone())
            .style(Style::default().fg(FG))
            .wrap(Wrap { trim: false });
        let notes_height = if editor.notes.contains('\n') {
            (notes.line_count(columns.saturating_sub(2)) as u16).min(6) + 2
        } else {
            0
        };
        let message =
            (!self.message.is_empty() && (self.failed || self.pending.is_some())).then(|| {
                dialog::status(
                    &self.message,
                    if self.failed {
                        dialog::Tone::Bad
                    } else {
                        dialog::Tone::Info
                    },
                )
            });
        let message_height = message.as_ref().map_or(0, |m| m.line_count(columns) as u16);
        let height = 7
            + notes_height
            + 1
            + guide_height
            + if message_height > 0 {
                message_height + 1
            } else {
                0
            }
            + 2
            + 2;
        let title = if editor.task.is_some() {
            "Edit task"
        } else {
            "New task"
        };
        let inner = dialog::modal(frame, title, width, height);
        let areas = Layout::vertical([
            Constraint::Length(7),
            Constraint::Length(notes_height),
            Constraint::Length(1),
            Constraint::Length(guide_height),
            Constraint::Length(if message_height > 0 {
                message_height + 1
            } else {
                0
            }),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(inner);
        frame.render_widget(
            Paragraph::new(dialog::fields(
                &fields,
                Some(editor.selected),
                self.pending.is_none(),
                areas[0].width,
            )),
            areas[0],
        );
        if notes_height > 0 {
            let block = Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(SURFACE))
                .title(Line::styled(" Notes ", Style::default().fg(MUTED)));
            let inner = block.inner(areas[1]);
            frame.render_widget(block, areas[1]);
            let total = notes.line_count(inner.width) as u16;
            frame.render_widget(notes.scroll((total.saturating_sub(inner.height), 0)), inner);
        }
        frame.render_widget(guide, areas[3]);
        if let Some(message) = message {
            frame.render_widget(
                message,
                Rect::new(areas[4].x, areas[4].y + 1, areas[4].width, message_height),
            );
        }
        let mut hints = vec![
            (keys.label(Action::Confirm), "save"),
            (keys.label(Action::NextProject), "next field"),
        ];
        if matches!(editor.selected, 4 | 5) {
            hints.push((
                format!(
                    "{}/{}",
                    keys.label(Action::Collapse),
                    keys.label(Action::Expand)
                ),
                "change",
            ));
        }
        hints.push((keys.label(Action::Cancel), "back"));
        frame.render_widget(Paragraph::new(dialog::hints(&hints)), areas[6]);
    }

    pub(crate) fn draw(&self, frame: &mut Frame, keys: &Keys, hub: &Hub) {
        let area = frame.area();
        let now = Utc::now();
        let title = match hub.list() {
            Some(list) => {
                let open = list.tasks.iter().filter(|t| t.active()).count();
                let late = list
                    .tasks
                    .iter()
                    .filter(|t| t.active() && t.overdue(now))
                    .count();
                let mut title = format!("Tasks · {open} open");
                if late > 0 {
                    title.push_str(&format!(" · {late} overdue"));
                }
                if list.pending > 0 {
                    title.push_str(&format!(
                        " · {} capture{} waiting for the Master",
                        list.pending,
                        if list.pending == 1 { "" } else { "s" }
                    ));
                }
                title
            }
            None => "Tasks".into(),
        };
        let inner = dialog::modal(frame, &title, area.width, area.height);
        let regions = Layout::vertical([
            Constraint::Length(2),
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .split(inner);
        let tab = |name: &str, on: bool| {
            Span::styled(
                format!(" {name} "),
                if on {
                    Style::default().fg(BG_TEXT).bg(BLUE).bold()
                } else {
                    Style::default().fg(MUTED)
                },
            )
        };
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                tab("List", self.view == View::List),
                Span::raw(" "),
                tab("Week", self.view == View::Week),
                Span::styled(
                    format!("   {} switches", keys.label(Action::NextProject)),
                    Style::default().fg(MUTED),
                ),
            ])),
            regions[0],
        );
        let Some(list) = hub.list() else {
            let (text, tone) = match hub {
                Hub::Failed(error) => (format!("Personal tasks are unavailable: {error}"), dialog::Tone::Bad),
                _ => (
                    "Tasks need a plugin that serves them, such as personal-hub, and the chooser on the worker's tmux server.".to_owned(),
                    dialog::Tone::Info,
                ),
            };
            frame.render_widget(dialog::status(&text, tone), regions[1]);
            frame.render_widget(
                Paragraph::new(dialog::action_hints(keys, &[(Action::Cancel, "close")])),
                regions[3],
            );
            return;
        };
        match self.view {
            View::List => self.draw_list(frame, regions[1], list, now),
            View::Week => self.draw_week(frame, regions[1], list, now),
        }
        if !self.message.is_empty() && !matches!(self.page, Page::Edit(_)) {
            frame.render_widget(
                dialog::status(
                    &self.message,
                    if self.failed {
                        dialog::Tone::Bad
                    } else if self.pending.is_some() {
                        dialog::Tone::Info
                    } else {
                        dialog::Tone::Good
                    },
                ),
                regions[2],
            );
        }
        let current = self.current(list);
        let actions = self.actions(current);
        let letters: Vec<(String, String)> = actions
            .iter()
            .map(|item| {
                (
                    item.key.to_string(),
                    item.label.trim_end_matches('…').to_lowercase(),
                )
            })
            .collect();
        let letters: Vec<_> = letters
            .into_iter()
            .filter(|(key, _)| matches!(key.as_str(), "o" | "d" | "e" | "s" | "n" | "t"))
            .collect();
        let mut hints = vec![(keys.label(Action::Confirm), "all actions")];
        if self.view == View::Week {
            hints.push((
                format!(
                    "{}/{}",
                    keys.label(Action::Collapse),
                    keys.label(Action::Expand)
                ),
                "day",
            ));
        }
        hints.extend(letters.iter().map(|(k, l)| (k.clone(), l.as_str())));
        hints.push((keys.label(Action::Cancel), "close"));
        frame.render_widget(Paragraph::new(dialog::hints(&hints)), regions[3]);
        match &self.page {
            Page::Main => {}
            Page::Menu(menu) => menu.draw(frame, keys),
            Page::Edit(editor) => self.draw_editor(frame, keys, editor, list.zone),
        }
    }
}

/// Columns for the calendar's hour labels.
const TIME_GUTTER: u16 = 8;

/// Dark text on a highlighted tab.
const BG_TEXT: Color = dialog::BG;

impl crate::ui::Screen for Screen {
    fn poll(&mut self) {
        Screen::poll(self);
    }

    fn busy(&self) -> bool {
        Screen::busy(self)
    }

    /// Abort leaves the chooser unless a change is still out.
    fn key(
        &mut self,
        key: KeyEvent,
        context: &crate::ui::ScreenContext,
        _hosts: &crate::host::Hosts,
    ) -> crate::ui::Keyed {
        if context.keys.action(key) == Some(Action::Abort) && !Screen::busy(self) {
            crate::ui::Keyed::Quit
        } else if Screen::key(self, key, context.keys, context.hub) {
            crate::ui::Keyed::Close
        } else {
            crate::ui::Keyed::Stay
        }
    }

    fn paste(&mut self, text: &str) {
        Screen::paste(self, text);
    }

    fn draw(&self, frame: &mut Frame, context: &crate::ui::ScreenContext) {
        Screen::draw(self, frame, context.keys, context.hub);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn athens() -> Tz {
        "Europe/Athens".parse().unwrap()
    }

    fn snapshot() -> Value {
        json!({
            "complete": true,
            "timezone": "Europe/Athens",
            "pending": [{}],
            "project_names": {"muxscope": "Muxscope"},
            "tasks": [
                {"id": "late", "hash": "h1", "title": "Pay invoice", "status": "open", "priority": "normal",
                 "deadline": {"date": "2026-10-20", "zone": "Europe/Athens"}, "project_ids": []},
                {"id": "call", "hash": "h2", "title": "Call", "status": "in_progress", "priority": "urgent",
                 "scheduled": {"instant": "2026-10-26T12:30:00Z", "zone": "Europe/Athens"}, "project_ids": ["muxscope"]},
                {"id": "plan", "hash": "h3", "title": "Plan", "status": "open", "priority": "high",
                 "scheduled": {"date": "2026-10-22", "zone": "Europe/Athens"}, "project_ids": ["muxscope"]},
                {"id": "idea", "hash": "h4", "title": "Someday", "status": "open", "priority": "low", "project_ids": []},
                {"id": "gone", "hash": "h5", "title": "Old", "status": "done", "priority": "low", "project_ids": []},
                {"id": "broken", "title": "No hash"}
            ]
        })
    }

    #[test]
    fn incomplete_snapshots_are_never_shown_as_shorter_lists() {
        assert!(TaskList::parse(&json!({"complete": false, "tasks": []})).is_err());
        let list = TaskList::parse(&snapshot()).unwrap();
        assert_eq!(list.tasks.len(), 5);
        assert_eq!(list.pending, 1);
        assert_eq!(list.open_in("muxscope"), 2);
        assert_eq!(list.name("muxscope"), "Muxscope");
    }

    #[test]
    fn list_groups_personal_first_and_orders_overdue_then_due_then_priority() {
        let list = TaskList::parse(&snapshot()).unwrap();
        let now = parse_at("2026-10-26T08:00:00Z");
        let groups: Vec<(Option<&str>, Vec<&str>)> = list
            .grouped(now)
            .into_iter()
            .map(|(p, tasks)| (p, tasks.iter().map(|t| t.id.as_str()).collect()))
            .collect();
        assert_eq!(
            groups,
            vec![
                (None, vec!["late", "idea"]),
                (Some("muxscope"), vec!["plan", "call"])
            ]
        );
    }

    #[test]
    fn overview_tasks_are_those_due_or_starting_by_the_end_of_today() {
        let mut snapshot = snapshot();
        snapshot["tasks"].as_array_mut().unwrap().extend([
            json!({"id": "tomorrow", "hash": "h6", "title": "Later", "status": "open", "priority": "normal",
                "deadline": {"date": "2026-10-27", "zone": "Europe/Athens"}, "project_ids": []}),
            json!({"id": "asleep", "hash": "h7", "title": "Snoozed", "status": "open", "priority": "normal",
                "deadline": {"date": "2026-10-21", "zone": "Europe/Athens"},
                "snoozed_until": "2026-10-27T06:00:00Z", "project_ids": []}),
        ]);
        let list = TaskList::parse(&snapshot).unwrap();
        let today = list.today(parse_at("2026-10-26T08:00:00Z"));
        let ids: Vec<_> = today["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|task| task["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["late", "plan", "call"]);
        assert_eq!(today["items"][0]["overdue"], true);
        assert_eq!(today["items"][0]["all_day"], true);
        assert_eq!(today["items"][2]["project"], "Muxscope");
        assert_eq!(today["items"][2]["all_day"], false);
        assert_eq!(today["pending"], 1);
    }

    #[test]
    fn agenda_moves_passed_starts_and_overdue_deadlines_to_today() {
        let list = TaskList::parse(&snapshot()).unwrap();
        let now = parse_at("2026-10-26T08:00:00Z");
        let today = NaiveDate::from_ymd_opt(2026, 10, 26).unwrap();
        let entries: Vec<(&str, EntryKind, bool, bool)> = list
            .agenda(today, now)
            .iter()
            .map(|e| (e.task.id.as_str(), e.kind, e.time.is_some(), e.late))
            .collect();
        assert_eq!(
            entries,
            vec![
                ("late", EntryKind::Deadline, false, true),
                ("plan", EntryKind::Start, false, false),
                ("call", EntryKind::Start, true, false),
            ]
        );
        // A passed start leaves its own day.
        assert!(
            list.agenda(NaiveDate::from_ymd_opt(2026, 10, 22).unwrap(), now)
                .is_empty()
        );
    }

    #[test]
    fn typed_dates_read_in_the_hub_zone() {
        let zone = athens();
        let today = NaiveDate::from_ymd_opt(2026, 10, 26).unwrap(); // Monday
        let day = |y, m, d| {
            Some(HubTime::Day(
                NaiveDate::from_ymd_opt(y, m, d).unwrap(),
                zone,
            ))
        };
        assert_eq!(parse_when("", zone, today).unwrap(), None);
        assert_eq!(
            parse_when("tomorrow", zone, today).unwrap(),
            day(2026, 10, 27)
        );
        assert_eq!(parse_when("mon", zone, today).unwrap(), day(2026, 11, 2));
        assert_eq!(parse_when("Fri", zone, today).unwrap(), day(2026, 10, 30));
        assert_eq!(parse_when("+2w", zone, today).unwrap(), day(2026, 11, 9));
        assert_eq!(parse_when("11-02", zone, today).unwrap(), day(2026, 11, 2));
        assert_eq!(
            parse_when("2026-11-02 14:30", zone, today).unwrap(),
            Some(HubTime::Moment(parse_at("2026-11-02T12:30:00Z"), zone))
        );
        assert_eq!(
            parse_when("09:15", zone, today).unwrap(),
            Some(HubTime::Moment(parse_at("2026-10-26T07:15:00Z"), zone))
        );
        assert!(parse_when("someday", zone, today).is_err());
        assert!(parse_when("fri sat", zone, today).is_err());
        let moment = HubTime::Moment(parse_at("2026-11-02T12:30:00Z"), zone);
        assert_eq!(moment.text(), "2026-11-02 14:30");
        assert_eq!(
            moment.json(),
            json!({"instant": "2026-11-02T12:30:00Z", "zone": "Europe/Athens"})
        );
    }

    #[test]
    fn edits_state_dates_explicitly_and_send_only_changed_fields() {
        let list = TaskList::parse(&snapshot()).unwrap();
        let task = list.tasks.iter().find(|t| t.id == "call").unwrap();
        let mut editor = Editor::new(Some(task));
        let patch = editor.patch(list.zone).unwrap();
        assert_eq!(
            Value::Object(patch),
            json!({"title": "Call", "scheduled": task.scheduled.as_ref().unwrap().json(), "deadline": null})
        );
        editor.priority = Priority::Low;
        editor.projects = "muxscope, dot".into();
        editor.due = "2026-11-03".into();
        let patch = editor.patch(list.zone).unwrap();
        assert_eq!(patch["priority"], "low");
        assert_eq!(patch["project_ids"], json!(["muxscope", "dot"]));
        assert_eq!(
            patch["deadline"],
            json!({"date": "2026-11-03", "zone": "Europe/Athens"})
        );
        editor.title = "  ".into();
        assert!(editor.patch(list.zone).is_err());
        let fresh = Editor::new(None);
        assert!(fresh.patch(list.zone).is_err());
    }

    #[test]
    fn snoozes_land_on_hub_local_times() {
        let zone = athens();
        let now = parse_at("2026-10-30T16:00:00Z"); // Friday 18:00 in Athens
        assert_eq!(
            Snooze::Evening.until(zone, now),
            parse_at("2026-10-31T16:00:00Z")
        );
        assert_eq!(
            Snooze::Tomorrow.until(zone, now),
            parse_at("2026-10-31T07:00:00Z")
        );
        // Monday after the DST change is EET again.
        assert_eq!(
            Snooze::Week.until(zone, now),
            parse_at("2026-11-02T07:00:00Z")
        );
    }

    #[test]
    fn letters_open_menus_and_editors_without_contacting_the_hub() {
        let hub = Hub::Ready(TaskList::parse(&snapshot()).unwrap());
        let mut screen = Screen::new(std::path::Path::new("/unused"), None);
        let keys = Keys::default();
        let press = |c: char| KeyEvent::new(KeyCode::Char(c), KeyModifiers::empty());
        screen.key(press('j'), &keys, &hub);
        assert_eq!(screen.selected.as_deref(), Some("idea"));
        screen.key(press('s'), &keys, &hub);
        assert!(matches!(&screen.page, Page::Menu(menu) if menu.title.starts_with("Snooze")));
        screen.key(
            KeyEvent::new(KeyCode::Esc, KeyModifiers::empty()),
            &keys,
            &hub,
        );
        screen.key(press('e'), &keys, &hub);
        assert!(matches!(&screen.page, Page::Edit(editor) if editor.title == "Someday"));
        // Letters are text in the editor, never commands.
        screen.key(press('q'), &keys, &hub);
        assert!(matches!(&screen.page, Page::Edit(editor) if editor.title == "Somedayq"));
        screen.key(
            KeyEvent::new(KeyCode::Esc, KeyModifiers::empty()),
            &keys,
            &hub,
        );
        screen.key(
            KeyEvent::new(KeyCode::Tab, KeyModifiers::empty()),
            &keys,
            &hub,
        );
        assert!(screen.view == View::Week);
        assert!(!screen.busy());
        assert!(screen.key(press('q'), &keys, &hub));
    }

    #[test]
    fn a_pending_change_blocks_keys_and_an_error_is_never_retried() {
        let hub = Hub::Ready(TaskList::parse(&snapshot()).unwrap());
        let mut screen = Screen::new(std::path::Path::new("/unused"), None);
        let keys = Keys::default();
        let (sender, receiver) = mpsc::channel();
        screen.set_pending_for_test(receiver);
        assert!(!screen.key(
            KeyEvent::new(KeyCode::Esc, KeyModifiers::empty()),
            &keys,
            &hub
        ));
        sender.send(Err("timed out".into())).unwrap();
        screen.poll();
        assert!(!screen.busy() && screen.failed);
        assert!(screen.message.contains("may or may not have applied"));
    }

    fn parse_at(text: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(text)
            .unwrap()
            .with_timezone(&Utc)
    }
}
