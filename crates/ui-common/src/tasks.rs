//! Personal tasks as the `tasks` service's projection gives them (docs/protocol.md,
//! "Tasks"): their dates in named zones, order, and each day's agenda. The TUI's
//! tasks screen and the worker's overview read them.
use chrono::{
    DateTime, Datelike, Duration, NaiveDate, NaiveTime, SecondsFormat, TimeZone, Utc, Weekday,
};
use chrono_tz::Tz;
use serde_json::{Value, json};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Status {
    Open,
    InProgress,
    Blocked,
    Done,
    Canceled,
}

impl Status {
    pub const ACTIVE: [Self; 3] = [Self::Open, Self::InProgress, Self::Blocked];

    pub fn parse(text: &str) -> Self {
        match text {
            "in_progress" => Self::InProgress,
            "blocked" => Self::Blocked,
            "done" => Self::Done,
            "canceled" => Self::Canceled,
            _ => Self::Open,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::InProgress => "in_progress",
            Self::Blocked => "blocked",
            Self::Done => "done",
            Self::Canceled => "canceled",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::InProgress => "In progress",
            Self::Blocked => "Blocked",
            Self::Done => "Done",
            Self::Canceled => "Canceled",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Priority {
    Low,
    Normal,
    High,
    Urgent,
}

impl Priority {
    pub const ALL: [Self; 4] = [Self::Low, Self::Normal, Self::High, Self::Urgent];

    pub fn parse(text: &str) -> Self {
        match text {
            "low" => Self::Low,
            "high" => Self::High,
            "urgent" => Self::Urgent,
            _ => Self::Normal,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Normal => "normal",
            Self::High => "high",
            Self::Urgent => "urgent",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Low => "Low",
            Self::Normal => "Normal",
            Self::High => "High",
            Self::Urgent => "Urgent",
        }
    }
}

/// A hub date: a whole day, or an exact moment, in a named time zone.
#[derive(Clone, Debug, PartialEq)]
pub enum HubTime {
    Day(NaiveDate, Tz),
    Moment(DateTime<Utc>, Tz),
}

/// The first instant of a local day; a day starting in a DST gap begins after it.
pub fn day_start(date: NaiveDate, zone: Tz) -> DateTime<Utc> {
    let midnight = date.and_time(NaiveTime::MIN);
    (0..3)
        .find_map(|hour| {
            zone.from_local_datetime(&(midnight + Duration::hours(hour)))
                .earliest()
        })
        .map_or_else(|| midnight.and_utc(), |at| at.with_timezone(&Utc))
}

impl HubTime {
    pub fn parse(value: &Value, fallback: Tz) -> Option<Self> {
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

    pub fn json(&self) -> Value {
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

    pub fn start(&self) -> DateTime<Utc> {
        match self {
            Self::Day(date, zone) => day_start(*date, *zone),
            Self::Moment(at, _) => *at,
        }
    }

    /// When a deadline passes: the end of a whole day, or the moment.
    pub fn end(&self) -> DateTime<Utc> {
        match self {
            Self::Day(date, zone) => day_start(date.succ_opt().unwrap_or(*date), *zone),
            Self::Moment(at, _) => *at,
        }
    }

    /// The day this falls on: a whole day is a date in its own zone.
    pub fn date(&self, zone: Tz) -> NaiveDate {
        match self {
            Self::Day(date, _) => *date,
            Self::Moment(at, _) => at.with_timezone(&zone).date_naive(),
        }
    }

    /// The editor's text for this time.
    pub fn text(&self) -> String {
        match self {
            Self::Day(date, _) => date.format("%Y-%m-%d").to_string(),
            Self::Moment(at, zone) => at.with_timezone(zone).format("%Y-%m-%d %H:%M").to_string(),
        }
    }

    pub fn describe(&self, zone: Tz, today: NaiveDate) -> String {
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

pub fn day_label(date: NaiveDate, today: NaiveDate) -> String {
    match (date - today).num_days() {
        0 => "today".into(),
        1 => "tomorrow".into(),
        -1 => "yesterday".into(),
        _ if date.year() == today.year() => date.format("%a %-d %b").to_string(),
        _ => date.format("%a %-d %b %Y").to_string(),
    }
}

pub fn today(zone: Tz) -> NaiveDate {
    Utc::now().with_timezone(&zone).date_naive()
}

/// Reads a typed date: empty, `today`, `tomorrow`, a weekday, `+3d`, `+2w`,
/// `2026-11-02`, or `11-02`, optionally followed by `HH:MM`; a time alone is today.
pub fn parse_when(text: &str, zone: Tz, today: NaiveDate) -> Result<Option<HubTime>, String> {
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

pub fn weekday(word: &str) -> Option<Weekday> {
    pub const NAMES: [(&str, Weekday); 7] = [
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
pub struct Task {
    pub id: String,
    /// The version this view is based on; an edit naming an older one conflicts.
    pub hash: String,
    pub title: String,
    pub details: String,
    pub status: Status,
    pub priority: Priority,
    pub scheduled: Option<HubTime>,
    pub deadline: Option<HubTime>,
    pub snoozed_until: Option<DateTime<Utc>>,
    pub next_reminder: Option<DateTime<Utc>>,
    /// Muxscope projects; none makes the task personal. The first is where it groups.
    pub projects: Vec<String>,
}

impl Task {
    pub fn parse(value: &Value, zone: Tz) -> Option<Self> {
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

    pub fn active(&self) -> bool {
        Status::ACTIVE.contains(&self.status)
    }

    pub fn overdue(&self, now: DateTime<Utc>) -> bool {
        self.deadline
            .as_ref()
            .is_some_and(|deadline| deadline.end() <= now)
    }

    pub fn snoozed(&self, now: DateTime<Utc>) -> bool {
        self.snoozed_until.is_some_and(|until| until > now)
    }

    /// When the task next matters: its deadline, or else its start.
    pub fn due(&self) -> Option<DateTime<Utc>> {
        self.deadline
            .as_ref()
            .map(HubTime::end)
            .or_else(|| self.scheduled.as_ref().map(HubTime::start))
    }
}

/// The hub's tasks as one complete snapshot.
pub struct TaskList {
    pub tasks: Vec<Task>,
    pub zone: Tz,
    /// Captures still waiting for the Master to interpret.
    pub pending: usize,
    pub names: HashMap<String, String>,
}

impl TaskList {
    pub fn parse(snapshot: &Value) -> Result<Self, String> {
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
    pub fn open_in(&self, project: &str) -> usize {
        self.tasks
            .iter()
            .filter(|task| task.active() && task.projects.iter().any(|p| p == project))
            .count()
    }

    pub fn name<'a>(&'a self, project: &'a str) -> &'a str {
        self.names.get(project).map_or(project, String::as_str)
    }

    /// The overview's tasks: unfinished and awake, overdue or due or starting
    /// by the end of today, the most pressing first.
    pub fn today(&self, now: DateTime<Utc>) -> Value {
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
    pub fn ordered(&self, now: DateTime<Utc>) -> Vec<&Task> {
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
    pub fn grouped(&self, now: DateTime<Utc>) -> Vec<(Option<&str>, Vec<&Task>)> {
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
    pub fn agenda(&self, day: NaiveDate, now: DateTime<Utc>) -> Vec<Entry<'_>> {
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
pub enum EntryKind {
    Start,
    Deadline,
}

/// A task on a calendar day: when it starts or is due, at an hour or all day.
pub struct Entry<'a> {
    pub task: &'a Task,
    pub kind: EntryKind,
    pub time: Option<DateTime<Utc>>,
    pub late: bool,
}
