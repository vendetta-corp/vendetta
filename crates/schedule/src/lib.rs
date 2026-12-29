//! Schedules as the scheduler keeps and lists them (`schedule_snapshot`), and
//! their timing: five-field cron in a named zone, one-time instants, when each
//! next runs, and common patterns in words. The worker's scheduler and the TUI
//! share them.
mod plain;

pub use plain::parse_plain_at;

use anyhow::{Context, Result, bail, ensure};
use chrono::{Datelike, SecondsFormat, TimeZone, Timelike, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{fs, path::Path};

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, schemars::JsonSchema)]
pub struct Schedule {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cron: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    /// IANA zone the cron fields are evaluated in; UTC when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
    pub enabled: bool,
    pub provider: String,
    pub session_id: Option<String>,
    pub session_file: Option<String>,
    /// Each run prompts the conversation the first one started, which the
    /// record remembers as `conversation`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reuse: bool,
    pub cwd: String,
    pub tmux_session: String,
    pub prompt: String,
    /// A plugin's schedule that prompts the configured Master's exact
    /// conversation, checked again as it runs.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub master: bool,
    /// A plugin's schedule asks its plugin's service right before it submits;
    /// `{eligible: false}` suppresses the run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guard: Option<Guard>,
    /// Declared in a project's `vendetta.toml`, which it is kept in step with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
    /// Kept by this supervised plugin (`schedule_upsert`); its id begins
    /// with the plugin's name and `-`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<String>,
    /// Start a new agent headless (without a terminal) when true, or regular (in a terminal) when
    /// false; absent takes the computer's default. Only for a schedule that starts a new agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headless: Option<bool>,
    /// A project record its runs start in, on a place, instead of `cwd`
    /// and `tmux_session`, which it leaves empty.
    #[serde(flatten, default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<Placement>,
}

/// Where a schedule naming a project runs: the checkout on `place` (its
/// default place when absent), in `subdir`, cloned there first when it has
/// none, as `create_agent` places a launch by record.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, schemars::JsonSchema)]
#[schemars(rename = "SchedulePlacement")]
pub struct Placement {
    pub project_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subdir: Option<String>,
    /// The host the project's own container place is made on, when a run
    /// makes it.
    #[serde(rename = "host", default, skip_serializing_if = "Option::is_none")]
    pub on_host: Option<String>,
}

/// The service method a plugin's schedule asks before each submission.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, schemars::JsonSchema)]
#[schemars(rename = "ScheduleGuard")]
#[serde(deny_unknown_fields)]
pub struct Guard {
    pub service: String,
    pub method: String,
    #[serde(default)]
    pub args: Value,
}

/// Where a schedule comes from, when not from the owner: a project file.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, schemars::JsonSchema)]
#[schemars(rename = "ScheduleSource")]
#[serde(deny_unknown_fields)]
pub struct Source {
    /// `file`.
    pub kind: String,
    /// The project folder whose `vendetta.toml` declares it.
    pub folder: String,
    /// Its id in the file.
    pub id: String,
    /// The declared agent it prompts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The turn a run starts in that agent alerts nobody unless it flags its reply
    /// (`vendetta agent notify`), as a team update's turn.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quiet: bool,
}

/// The conversation a reusing schedule's runs go to.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, schemars::JsonSchema)]
#[schemars(rename = "ScheduleConversation")]
pub struct Conversation {
    pub provider: String,
    pub session_id: String,
    pub conversation_key: String,
    /// Its transcript, where the agent that started it wrote it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_file: Option<String>,
    /// When a run started it.
    pub since_ms: i64,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, schemars::JsonSchema)]
#[schemars(rename = "ScheduleOutcome")]
pub struct Outcome {
    pub at_ms: i64,
    pub occurrence: String,
    pub status: String,
    /// The run ended: `status` is its last word, not a run under way.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub finished: bool,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, schemars::JsonSchema)]
#[schemars(rename = "ScheduleRecord")]
pub struct Record {
    pub schedule: Schedule,
    pub created_minute: i64,
    pub last_claimed_minute: Option<i64>,
    #[serde(default)]
    pub last_claimed_at: Option<String>,
    pub last_outcome: Option<Outcome>,
    #[serde(default)]
    pub recovery_needed: bool,
    /// A reusing schedule's conversation, once a run started one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<Conversation>,
    /// With a coordinator: the one worker that fires it, as the
    /// coordinator chose it. None alone: this worker fires it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<Target>,
}

/// The worker a coordinated schedule runs on. `epoch` rises whenever the
/// coordinator moves it, and a claim at any other epoch is refused.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, schemars::JsonSchema)]
#[schemars(rename = "ScheduleTarget")]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub worker: String,
    pub epoch: u64,
    /// A project schedule's place as that worker names it (`host` or one
    /// of its sandboxes): its `place` without the worker. None: its default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
}

/// Names the schedule only: a prompt never reaches a log.
impl std::fmt::Debug for Record {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Record")
            .field("id", &self.schedule.id)
            .field("target", &self.target)
            .finish_non_exhaustive()
    }
}

/// Names the schedule only: a prompt never reaches a log.
impl std::fmt::Debug for Schedule {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Schedule")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl Record {
    /// The exact conversation a run targets: the configured one, or the one a
    /// reusing schedule remembers.
    pub fn target(&self) -> Option<&str> {
        self.schedule.session_id.as_deref().or(self
            .conversation
            .as_ref()
            .filter(|_| self.schedule.reuse)
            .map(|conversation| conversation.session_id.as_str()))
    }
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "SchedulesSnapshot")]
pub struct Snapshot {
    pub records: Vec<Record>,
    pub running: bool,
    /// The most recent runs, newest first.
    pub runs: Vec<Run>,
}

/// A past occurrence, for display.
#[derive(Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "ScheduleRun")]
pub struct Run {
    pub id: String,
    pub started_ms: i64,
    pub status: String,
    pub error: Option<String>,
}

/// One occurrence as the scheduler keeps it: `schedule_history`'s entries.
#[derive(Serialize, Deserialize, Clone, schemars::JsonSchema)]
#[schemars(rename = "ScheduleEvent")]
pub struct History {
    pub id: String,
    /// `minute:MINUTE`, `at:INSTANT`, `manual:NONCE`, or a trigger's
    /// `SOURCE:NAME:RUN`.
    pub occurrence: String,
    pub scheduled_minute: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_at: Option<String>,
    pub started_ms: i64,
    pub finished_ms: Option<i64>,
    pub provider: String,
    pub session_id: Option<String>,
    pub status: String,
    /// What the worker answered the run's dispatch, as it gave it.
    pub receipt: Option<Value>,
    pub error: Option<String>,
}

/// The scheduler process that runs schedules.
#[derive(Serialize, Deserialize, Clone, schemars::JsonSchema)]
#[schemars(rename = "SchedulerWorker")]
pub struct Worker {
    pub pid: u32,
    /// Its process start time, by which it is known again.
    pub start: String,
    pub id: String,
}

/// Whether the scheduler runs: `start_scheduler` and `stop_scheduler`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "SchedulerRunning")]
pub struct Running {
    pub running: bool,
    /// The scheduler a start just started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
}

/// `scheduler_status`: whether the scheduler runs, and every schedule.
#[derive(Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "SchedulerState")]
pub struct Status {
    pub running: bool,
    pub worker: Option<Worker>,
    pub schedules: Vec<StatusRecord>,
    /// Now, in UTC and in this host's zone, RFC 3339.
    pub now: String,
    pub local_now: String,
}

/// A schedule's record, with when it next runs and its cron in words.
#[derive(Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "ScheduleStatusRecord")]
pub struct StatusRecord {
    #[serde(flatten)]
    pub record: Record,
    /// RFC 3339; none for one that runs no more.
    pub next_run: Option<String>,
    pub description: Option<String>,
}

/// A schedule as `create_schedule` and `update_schedule` saved it, with the
/// conversation it reuses.
#[derive(Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "SavedSchedule")]
pub struct Saved {
    #[serde(flatten)]
    pub schedule: Schedule,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<Conversation>,
}

/// What `delete_schedule` removed.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "RemovedSchedule")]
pub struct Removed {
    pub removed: String,
}

/// What one schedule's run came to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct RunOutcome {
    pub id: String,
    /// Such as `succeeded`, `failed`, `uncertain`, `disabled`, `stale`, or
    /// `elsewhere` for one another worker fires.
    pub status: String,
    /// `elsewhere`: the worker that fires it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worker: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// When a draft timing would next run and its cron in words.
#[derive(Clone, Debug, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[schemars(rename = "SchedulePreview")]
pub struct Preview {
    /// RFC 3339; none when it never runs.
    pub next_run: Option<String>,
    pub description: Option<String>,
}

pub fn parse_at(value: &str) -> Result<chrono::DateTime<Utc>> {
    // Reject even zero-valued fractional notation rather than rounding it.
    ensure!(
        !value.contains(['.', ',']),
        "One-time timestamp must use whole seconds"
    );
    ensure!(
        !value.ends_with("-00:00"),
        "One-time timestamp must have a known UTC offset"
    );
    let at = chrono::DateTime::parse_from_rfc3339(value)
        .context("One-time timestamp must be RFC3339 with explicit Z or UTC offset")?;
    ensure!(
        at.nanosecond() == 0,
        "One-time timestamp must use whole seconds"
    );
    Ok(at.with_timezone(&Utc))
}
pub struct Field {
    values: u64,
    wildcard: bool,
}

impl Field {
    fn parse(text: &str, min: u32, max: u32, sunday: bool) -> Result<Self> {
        ensure!(!text.is_empty(), "Empty cron field");
        let mut values = 0u64;
        for item in text.split(',') {
            let (range, step) = match item.split_once('/') {
                Some((range, step)) => (range, number(step)?),
                None => (item, 1),
            };
            ensure!(step > 0 && step <= max - min + 1, "Cron step out of range");
            let (first, last) = if range == "*" {
                (min, max)
            } else if let Some((first, last)) = range.split_once('-') {
                (number(first)?, number(last)?)
            } else {
                let first = number(range)?;
                (first, if item.contains('/') { max } else { first })
            };
            ensure!(
                first >= min && last <= max && first <= last,
                "Cron range out of bounds"
            );
            for value in (first..=last).step_by(step as usize) {
                values |= 1u64 << if sunday && value == 7 { 0 } else { value };
            }
        }
        // Vixie-style semantics: a leading '*' makes this field wildcard even
        // with steps; enumerating the full range is still a restricted field.
        Ok(Self {
            values,
            wildcard: text.starts_with('*'),
        })
    }

    pub fn contains(&self, value: u32) -> bool {
        self.values & (1u64 << value) != 0
    }
}

fn number(value: &str) -> Result<u32> {
    ensure!(
        !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()),
        "Cron supports numeric fields only"
    );
    value.parse().context("Cron integer out of range")
}

pub struct Cron {
    minute: Field,
    hour: Field,
    day: Field,
    month: Field,
    weekday: Field,
}

impl Cron {
    pub fn parse(text: &str) -> Result<Self> {
        let fields: Vec<_> = text.split_whitespace().collect();
        ensure!(
            fields.len() == 5,
            "Cron requires five fields: minute hour day month weekday"
        );
        // Name the field and its bounds, so a typo is easy to find.
        let field = |index: usize, name: &str, min: u32, max: u32, sunday: bool| {
            Field::parse(fields[index], min, max, sunday)
                .with_context(|| format!("Cron {name} must be {min}–{max}: {}", fields[index]))
        };
        Ok(Self {
            minute: field(0, "minute", 0, 59, false)?,
            hour: field(1, "hour", 0, 23, false)?,
            day: field(2, "day", 1, 31, false)?,
            month: field(3, "month", 1, 12, false)?,
            weekday: field(4, "weekday", 0, 7, true)?,
        })
    }

    /// Whether the cron matches `minute`, in UTC.
    pub fn matches(&self, minute: i64) -> bool {
        self.due(minute, None)
    }

    /// Whether this UTC minute is an occurrence in the given zone. A wall-clock
    /// minute repeated by a backward shift fires once, and minutes skipped by a
    /// forward shift fire at the first minute after the gap.
    pub fn due(&self, minute: i64, zone: Option<chrono_tz::Tz>) -> bool {
        let Some(now) = minute
            .checked_mul(60)
            .and_then(|seconds| Utc.timestamp_opt(seconds, 0).single())
        else {
            return false;
        };
        let Some(zone) = zone else {
            return self.wall(now.naive_utc());
        };
        let local = now.with_timezone(&zone).naive_local();
        let previous = (now - chrono::Duration::minutes(1))
            .with_timezone(&zone)
            .naive_local();
        if self.wall(local) {
            return zone
                .from_local_datetime(&local)
                .earliest()
                .is_some_and(|first| first == now);
        }
        let mut skipped = previous + chrono::Duration::minutes(1);
        while skipped < local {
            if self.wall(skipped) {
                return true;
            }
            skipped += chrono::Duration::minutes(1);
        }
        false
    }

    pub fn wall(&self, now: chrono::NaiveDateTime) -> bool {
        self.minute.contains(now.minute()) && self.hour.contains(now.hour()) && self.date(now)
    }

    pub fn date(&self, now: chrono::NaiveDateTime) -> bool {
        let dom = self.day.contains(now.day());
        let dow = self.weekday.contains(now.weekday().num_days_from_sunday());
        let day = if self.day.wildcard || self.weekday.wildcard {
            dom && dow
        } else {
            dom || dow
        };
        self.month.contains(now.month()) && day
    }
}

/// This sandbox's IANA time zone, which new schedules start in so that a
/// typed hour is local: `TZ` when it names one, else where `/etc/localtime`
/// links, on Linux and macOS alike.
pub fn local_zone() -> Option<String> {
    vendetta_instance::var("TZ")
        .ok()
        .map(|zone| zone.trim_start_matches(':').to_owned())
        .filter(|zone| zone.parse::<chrono_tz::Tz>().is_ok())
        .or_else(|| zone_of_link(&fs::read_link("/etc/localtime").ok()?))
}

/// The zone a `/etc/localtime` link names, from the path after `zoneinfo/`.
pub fn zone_of_link(target: &Path) -> Option<String> {
    let (_, zone) = target.to_str()?.split_once("zoneinfo/")?;
    zone.parse::<chrono_tz::Tz>().ok()?;
    Some(zone.to_owned())
}

/// When a schedule next runs by itself, for display. Paused, recovering, and
/// consumed schedules have none; an overdue one-off runs at the worker's next tick.
pub fn next_run(record: &Record, now: chrono::DateTime<Utc>) -> Option<chrono::DateTime<Utc>> {
    let schedule = &record.schedule;
    if !schedule.enabled || record.recovery_needed {
        return None;
    }
    if let Some(at) = &schedule.at {
        return (record.last_claimed_at.as_ref() != Some(at))
            .then(|| parse_at(at).ok())
            .flatten();
    }
    let cron = Cron::parse(schedule.cron.as_deref()?).ok()?;
    next_cron(&cron, zone(schedule).ok()?, now)
}

/// When a draft timing would next run and its cron in words, for an editor;
/// an invalid cron, time, or time zone is an error that explains it.
pub fn preview(cron: Option<&str>, at: Option<&str>, timezone: Option<&str>) -> Result<Preview> {
    let now = Utc::now();
    let next = match (cron, at) {
        (Some(cron), None) => {
            let parsed = Cron::parse(cron)?;
            let zone = timezone
                .map(|name| {
                    name.parse::<chrono_tz::Tz>()
                        .map_err(|_| anyhow::anyhow!("Unknown IANA time zone: {name}"))
                })
                .transpose()?;
            next_cron(&parsed, zone, now)
        }
        (None, Some(at)) => {
            ensure!(
                timezone.is_none(),
                "A time zone applies only to cron schedules"
            );
            Some(parse_at(at)?)
        }
        _ => bail!("Choose exactly one nonempty timing choice: cron or at"),
    };
    Ok(Preview {
        next_run: next.map(|at| at.to_rfc3339_opts(SecondsFormat::Secs, true)),
        description: cron.and_then(describe_cron),
    })
}

pub fn next_cron(
    cron: &Cron,
    zone: Option<chrono_tz::Tz>,
    now: chrono::DateTime<Utc>,
) -> Option<chrono::DateTime<Utc>> {
    let mut minute = now.timestamp().div_euclid(60) + 1;
    // Long enough for a leap day, bounded by skipping whole hours and days.
    let end = minute + 5 * 366 * 24 * 60;
    while minute < end {
        if cron.due(minute, zone) {
            return Utc.timestamp_opt(minute * 60, 0).single();
        }
        let instant = Utc.timestamp_opt(minute * 60, 0).single()?;
        let local = match zone {
            Some(zone) => instant.with_timezone(&zone).naive_local(),
            None => instant.naive_utc(),
        };
        let into_day = local.hour() * 60 + local.minute();
        minute += i64::from(if !cron.date(local) {
            24 * 60 - into_day
        } else if !cron.hour.contains(local.hour()) {
            60 - local.minute()
        } else {
            1
        });
    }
    None
}

pub fn zone(schedule: &Schedule) -> Result<Option<chrono_tz::Tz>> {
    schedule
        .timezone
        .as_deref()
        .map(|name| {
            name.parse::<chrono_tz::Tz>()
                .map_err(|_| anyhow::anyhow!("Unknown IANA time zone: {name}"))
        })
        .transpose()
}

fn cron_number(text: &str) -> Option<u32> {
    (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

/// Common cron patterns in words; anything else stays as cron.
pub fn describe_cron(cron: &str) -> Option<String> {
    const DAYS: [&str; 7] = [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ];
    let f: Vec<_> = cron.split_whitespace().collect();
    if f.len() != 5 {
        return None;
    }
    let Some(minute) = cron_number(f[0]) else {
        if f.iter().all(|x| *x == "*") {
            return Some("Every minute".into());
        }
        if let Some(step) = f[0].strip_prefix("*/").and_then(cron_number)
            && f[1..].iter().all(|x| *x == "*")
        {
            return Some(format!("Every {step} minutes"));
        }
        return None;
    };
    if minute > 59 {
        return None;
    }
    if f[1..].iter().all(|x| *x == "*") {
        return Some(format!("Every hour at :{minute:02}"));
    }
    let hour = cron_number(f[1]).filter(|h| *h < 24)?;
    if f[3] != "*" {
        return None;
    }
    let time = format!("{hour:02}:{minute:02}");
    if f[2] == "*" {
        return match f[4] {
            "*" => Some(format!("Every day at {time}")),
            "1-5" => Some(format!("Weekdays at {time}")),
            "0,6" | "6,0" | "6-7" => Some(format!("Weekends at {time}")),
            days => {
                let names = days
                    .split(',')
                    .map(|d| {
                        cron_number(d)
                            .filter(|d| *d <= 7)
                            .map(|d| DAYS[d as usize % 7])
                    })
                    .collect::<Option<Vec<_>>>()?;
                Some(format!("Every {} at {time}", names.join(", ")))
            }
        };
    }
    if f[4] == "*" {
        let day = cron_number(f[2]).filter(|d| (1..=31).contains(d))?;
        return Some(format!("Monthly on day {day} at {time}"));
    }
    None
}

pub fn completed(record: &Record) -> bool {
    record.schedule.at.is_some() && record.schedule.at == record.last_claimed_at
}

/// One-time schedules that will not run again: completed, or paused past their time.
pub fn finished(record: &Record, now: chrono::DateTime<chrono::Utc>) -> bool {
    !record.recovery_needed
        && (completed(record)
            || (!record.schedule.enabled
                && record
                    .schedule
                    .at
                    .as_deref()
                    .and_then(|at| parse_at(at).ok())
                    .is_some_and(|at| at <= now)))
}
