//! The Personal Hub's tasks as the panel shows them: unfinished and not
//! snoozed, overdue first, then by deadline or start, then priority.
use chrono::{DateTime, Datelike, Duration, NaiveDate, NaiveTime, TimeZone, Utc};
use chrono_tz::Tz;
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Open,
    InProgress,
    Blocked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    Low,
    Normal,
    High,
    Urgent,
}

/// A whole day in a zone, or a moment shown in its own zone.
#[derive(Clone, Debug, PartialEq, Eq)]
enum When {
    Day(NaiveDate, Tz),
    Moment(DateTime<Utc>, Tz),
}

impl When {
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

    fn date(&self, zone: Tz) -> NaiveDate {
        match self {
            Self::Day(date, _) => *date,
            Self::Moment(at, _) => at.with_timezone(&zone).date_naive(),
        }
    }

    fn describe(&self, today: NaiveDate) -> String {
        match self {
            Self::Day(date, _) => day_label(*date, today),
            Self::Moment(at, own) => {
                let local = at.with_timezone(own);
                format!(
                    "{} {}",
                    day_label(local.date_naive(), today),
                    local.format("%H:%M")
                )
            }
        }
    }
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

fn day_label(date: NaiveDate, today: NaiveDate) -> String {
    match (date - today).num_days() {
        0 => "today".into(),
        1 => "tomorrow".into(),
        -1 => "yesterday".into(),
        _ if date.year() == today.year() => date.format("%a %-d %b").to_string(),
        _ => date.format("%a %-d %b %Y").to_string(),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    pub title: String,
    pub status: Status,
    pub priority: Priority,
    scheduled: Option<When>,
    deadline: Option<When>,
    snoozed_until: Option<DateTime<Utc>>,
    /// The project it is filed under, by name; none for a personal task.
    pub project: Option<String>,
}

/// How urgent the date line is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Due {
    None,
    Later,
    Today,
    Overdue,
}

impl Task {
    fn overdue(&self, now: DateTime<Utc>) -> bool {
        self.deadline
            .as_ref()
            .is_some_and(|deadline| deadline.end() <= now)
    }

    fn due(&self) -> Option<DateTime<Utc>> {
        self.deadline
            .as_ref()
            .map(When::end)
            .or_else(|| self.scheduled.as_ref().map(When::start))
    }

    /// The chooser's wording: due, overdue, starts, or since.
    pub fn when(&self, zone: Tz, now: DateTime<Utc>) -> (String, Due) {
        let today = now.with_timezone(&zone).date_naive();
        if let Some(deadline) = &self.deadline {
            let when = deadline.describe(today);
            if self.overdue(now) {
                return (format!("overdue · {when}"), Due::Overdue);
            }
            let due = if deadline.date(zone) == today {
                Due::Today
            } else {
                Due::Later
            };
            return (format!("due {when}"), due);
        }
        match &self.scheduled {
            Some(start) if start.date(zone) < today => {
                (format!("since {}", start.describe(today)), Due::Later)
            }
            Some(start) => (format!("starts {}", start.describe(today)), Due::Later),
            None => (String::new(), Due::None),
        }
    }
}

pub struct Tasks {
    pub tasks: Vec<Task>,
    pub zone: Tz,
}

impl Tasks {
    /// A snapshot only the hub calls complete; a partly unreadable vault is
    /// never shown as a shorter list.
    pub fn parse(snapshot: &Value, now: DateTime<Utc>) -> Result<Self, String> {
        if snapshot["complete"] != true || !snapshot["tasks"].is_array() {
            return Err("Some personal tasks could not be read".into());
        }
        let zone = snapshot["timezone"]
            .as_str()
            .and_then(|zone| zone.parse().ok())
            .unwrap_or(Tz::UTC);
        let names = &snapshot["project_names"];
        let mut tasks: Vec<Task> = snapshot["tasks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|task| parse(task, zone, names))
            .filter(|task| task.snoozed_until.is_none_or(|until| until <= now))
            .collect();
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
        Ok(Self { tasks, zone })
    }

    pub fn overdue(&self, now: DateTime<Utc>) -> usize {
        self.tasks.iter().filter(|task| task.overdue(now)).count()
    }
}

/// An unfinished task, or `None` for a finished or unreadable one.
fn parse(value: &Value, zone: Tz, names: &Value) -> Option<Task> {
    let status = match value["status"].as_str().unwrap_or_default() {
        "in_progress" => Status::InProgress,
        "blocked" => Status::Blocked,
        "done" | "canceled" => return None,
        _ => Status::Open,
    };
    let title: String = value["title"]
        .as_str()?
        .chars()
        .filter(|ch| !ch.is_control())
        .take(300)
        .collect();
    Some(Task {
        title: title.trim().to_owned(),
        status,
        priority: match value["priority"].as_str().unwrap_or_default() {
            "low" => Priority::Low,
            "high" => Priority::High,
            "urgent" => Priority::Urgent,
            _ => Priority::Normal,
        },
        scheduled: When::parse(&value["scheduled"], zone),
        deadline: When::parse(&value["deadline"], zone),
        snoozed_until: value["snoozed_until"]
            .as_str()
            .and_then(|text| DateTime::parse_from_rfc3339(text).ok())
            .map(|at| at.with_timezone(&Utc)),
        project: value["project_ids"]
            .as_array()
            .and_then(|projects| projects.first())
            .and_then(Value::as_str)
            .map(|project| names[project].as_str().unwrap_or(project).to_owned()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn snapshot() -> Value {
        json!({
            "complete": true,
            "timezone": "Europe/Athens",
            "project_names": {"muxscope": "Muxscope"},
            "tasks": [
                {"id": "1", "hash": "a", "title": "Someday", "status": "open", "project_ids": []},
                {"id": "2", "hash": "b", "title": "File taxes", "status": "open", "priority": "urgent",
                 "deadline": {"date": "2026-10-20", "zone": "Europe/Athens"}, "project_ids": []},
                {"id": "3", "hash": "c", "title": "Review HUD", "status": "in_progress",
                 "deadline": {"instant": "2026-10-27T15:30:00Z", "zone": "Europe/Athens"},
                 "project_ids": ["muxscope"]},
                {"id": "4", "hash": "d", "title": "Done already", "status": "done"},
                {"id": "5", "hash": "e", "title": "Later\nmaybe", "status": "blocked",
                 "scheduled": {"date": "2026-10-29", "zone": "Europe/Athens"}},
                {"id": "6", "hash": "f", "title": "Snoozed", "status": "open",
                 "snoozed_until": "2026-10-28T08:00:00Z"},
            ],
        })
    }

    #[test]
    fn unfinished_tasks_are_ordered_like_the_chooser() {
        let now = "2026-10-27T10:00:00Z".parse().unwrap();
        let tasks = Tasks::parse(&snapshot(), now).unwrap();
        let titles: Vec<_> = tasks.tasks.iter().map(|task| task.title.as_str()).collect();
        assert_eq!(
            titles,
            ["File taxes", "Review HUD", "Latermaybe", "Someday"]
        );
        assert_eq!(tasks.overdue(now), 1);
        let when = |index: usize| tasks.tasks[index].when(tasks.zone, now);
        assert_eq!(when(0), ("overdue · Tue 20 Oct".into(), Due::Overdue));
        assert_eq!(when(1), ("due today 17:30".into(), Due::Today));
        assert_eq!(when(2), ("starts Thu 29 Oct".into(), Due::Later));
        assert_eq!(when(3), (String::new(), Due::None));
        assert_eq!(tasks.tasks[1].project.as_deref(), Some("Muxscope"));
        assert_eq!(tasks.tasks[1].status, Status::InProgress);
        assert_eq!(tasks.tasks[0].priority, Priority::Urgent);
        // Once the snooze ends, the task is back.
        let later = "2026-10-28T09:00:00Z".parse().unwrap();
        assert_eq!(Tasks::parse(&snapshot(), later).unwrap().tasks.len(), 5);
    }

    #[test]
    fn an_incomplete_snapshot_is_an_error() {
        let now = Utc::now();
        assert!(Tasks::parse(&json!({"complete": false, "tasks": []}), now).is_err());
        assert!(Tasks::parse(&json!({"complete": true}), now).is_err());
    }
}
