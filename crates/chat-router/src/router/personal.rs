//! Master task projection, personal destination routing, and tracked schedule run receipts.

use super::{Agent, Destination, Router, TASKS_RECHECK};
use crate::StyledText;
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::time::Instant;

impl Router {
    /// Whether a plugin serves the `tasks` service, as `services` said at
    /// most [`TASKS_RECHECK`] ago.
    fn tasks_served(&self) -> bool {
        if let Some((at, served)) = self.tasks_served.get()
            && at.elapsed() < TASKS_RECHECK
        {
            return served;
        }
        let served = self
            .worker()
            .call("services", json!({}))
            .is_ok_and(|listed| {
                listed["services"].as_array().is_some_and(|services| {
                    services
                        .iter()
                        .any(|service| service["name"] == vendetta_protocol::tasks::SERVICE)
                })
            });
        self.tasks_served.set(Some((Instant::now(), served)));
        served
    }

    /// The owner's chat with the Master, while a plugin serves tasks: its
    /// messages carry them.
    pub(super) fn personal_destination(&self, destination: &Destination) -> bool {
        self.master_destination(destination) && self.tasks_served()
    }

    /// The owner's chat with the configured Master, whose schedule runs a
    /// plugin may hold back or acknowledge.
    pub(crate) fn master_destination(&self, destination: &Destination) -> bool {
        if !self.transport.capabilities().owner_chat || !self.has_master {
            return false;
        }
        let Some((conversation, process)) = &self.personal_master else {
            return false;
        };
        let mut masters = self.state.topics.iter().filter(|topic| {
            &topic.conversation_key == conversation
                && &topic.process_key == process
                && !topic.deleted
                && !topic.superseded
        });
        let Some(master) = masters.next() else {
            return false;
        };
        masters.next().is_none() && master.destination.as_ref() == Some(destination)
    }

    /// Whether Master's messages carry the personal task list. The app shows
    /// tasks on their own screen, so its messages do not.
    pub(super) fn lists_tasks(&self, destination: &Destination) -> bool {
        !self.transport.capabilities().shows_tasks && self.personal_destination(destination)
    }

    pub(super) fn personal_footer(&self) -> StyledText {
        personal_projection(self.worker().call(
            "service_call",
            crate::backend::tasks_call(vendetta_protocol::tasks::PROJECTION, json!({})),
        ))
    }

    /// The service that answers for a plugin schedule's runs: one of the
    /// plugin whose name prefixes the schedule's id, serving `run_status`.
    fn run_service(&self, schedule: &str) -> Result<Option<String>> {
        let listed = self.worker().call("services", json!({}))?;
        Ok(listed["services"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|service| {
                service["plugin"].as_str().is_some_and(|plugin| {
                    schedule
                        .strip_prefix(plugin)
                        .is_some_and(|rest| rest.starts_with('-'))
                }) && service["methods"]
                    .as_array()
                    .is_some_and(|methods| methods.iter().any(|m| m["name"] == "run_status"))
            })
            .and_then(|service| service["name"].as_str().map(str::to_owned)))
    }

    /// A schedule run's delivery for this conversation, from its plugin:
    /// `{status, eligible}`, or none for a run no plugin tracks.
    fn run_status(&self, schedule: &str, agent: &Agent) -> Result<Option<(String, Value)>> {
        let Some(service) = self.run_service(schedule)? else {
            return Ok(None);
        };
        let reply = self.worker().call(
            "service_call",
            json!({"service": service, "method": "run_status", "args":
                {"schedule": schedule, "provider": agent.provider, "session_id": agent.session_id}}),
        )?;
        Ok(reply["status"].as_str().map(|status| {
            (
                service,
                json!({"status": status, "eligible": reply["eligible"]}),
            )
        }))
    }

    /// Whether a schedule run's output may reach the owner: an untracked
    /// run's always may; a tracked one only while submitted and eligible.
    pub(super) fn reminder_eligible(&self, schedule: &str, agent: &Agent) -> Result<bool> {
        let Some((_, status)) = self.run_status(schedule, agent)? else {
            return Ok(true);
        };
        let status_text = status["status"].as_str().unwrap_or_default();
        if matches!(status_text, "delivered" | "suppressed" | "uncertain") {
            return Ok(false);
        }
        ensure!(status_text == "submitted", "Schedule run is not submitted");
        status["eligible"]
            .as_bool()
            .context("Invalid schedule run eligibility")
    }

    pub(super) fn reminder_receipt(
        &mut self,
        schedule: &str,
        status: &str,
        agent: &Agent,
    ) -> Result<()> {
        let Some((service, current)) = self.run_status(schedule, agent)? else {
            return Ok(());
        };
        let current = current["status"].as_str().unwrap_or_default();
        if matches!(current, "delivered" | "suppressed" | "uncertain") {
            return Ok(());
        }
        ensure!(current == "submitted", "Schedule run is not submitted");
        self.commit_durable()?;
        self.worker().call(
            "service_call",
            json!({"service": service, "method": "run_receipt",
                "args": {"schedule": schedule, "status": status}}),
        )?;
        Ok(())
    }
}

// Optional presentation cleanup only: authorization comes from the real inbound
// transcript association, never from assistant text or a quoted task.
pub(super) fn reminder_marker(text: &str) -> Option<(&str, &str)> {
    vendetta_protocol::schedule_run::parse(text)
}

pub(super) fn strip_reminder_marker<'a>(text: &'a str, associated_key: Option<&str>) -> &'a str {
    reminder_marker(text)
        .filter(|(key, _)| Some(*key) == associated_key)
        .map_or(text, |(_, body)| body)
}

/// Validate the whole canonical snapshot before displaying any task.
pub(crate) fn personal_projection(snapshot: Result<Value>) -> StyledText {
    use chrono::Datelike;

    #[derive(Deserialize)]
    struct Snapshot {
        generation: String,
        complete: bool,
        errors: Vec<String>,
        timezone: String,
        as_of: String,
        tasks: Vec<Task>,
        #[serde(default)]
        project_names: HashMap<String, String>,
        #[serde(default)]
        presentation_warnings: Vec<String>,
    }
    #[derive(Deserialize)]
    struct Temporal {
        instant: Option<String>,
        date: Option<String>,
        zone: String,
        local: Option<String>,
        sort_instant: Option<String>,
    }
    fn date_label(date: chrono::NaiveDate, year: i32) -> String {
        date.format(if date.year() == year {
            "%-d %b"
        } else {
            "%-d %b %Y"
        })
        .to_string()
    }
    fn instant_label(
        instant: chrono::DateTime<chrono::FixedOffset>,
        zone: chrono_tz::Tz,
        year: i32,
    ) -> String {
        let local = instant.with_timezone(&zone);
        local
            .format(if local.year() == year {
                "%-d %b, %H:%M"
            } else {
                "%-d %b %Y, %H:%M"
            })
            .to_string()
    }
    impl Temporal {
        fn resolve(&self, zone: chrono_tz::Tz, year: i32) -> Result<(i64, String)> {
            ensure!(!self.zone.is_empty(), "Missing temporal timezone");
            match (&self.instant, &self.date) {
                (Some(instant), None) => {
                    let instant = chrono::DateTime::parse_from_rfc3339(instant)?;
                    let timestamp = instant.timestamp_millis();
                    let local = self.local.as_deref().context("Missing local task time")?;
                    ensure!(
                        parse_instant(local)? == timestamp,
                        "Inconsistent local task time"
                    );
                    Ok((timestamp, instant_label(instant, zone, year)))
                }
                (None, Some(date)) => {
                    let date = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d")?;
                    let timestamp = parse_instant(
                        self.sort_instant
                            .as_deref()
                            .context("Missing date-only sort boundary")?,
                    )?;
                    // A date-only deadline is a calendar date, not an instant
                    // to shift when displaying it in another timezone.
                    Ok((timestamp, date_label(date, year)))
                }
                _ => bail!("Invalid task temporal value"),
            }
        }
    }
    #[derive(Deserialize)]
    struct Task {
        id: String,
        title: String,
        status: String,
        priority: Option<Value>,
        project_ids: Option<Vec<String>>,
        deadline: Option<Temporal>,
        scheduled: Option<Temporal>,
        snoozed_until: Option<String>,
        next_reminder: Option<String>,
        created_at: Option<String>,
        #[serde(skip)]
        sort_key: (bool, i64, i64, i64),
        #[serde(skip)]
        display_times: [Option<String>; 4],
    }
    fn parse_instant(value: &str) -> Result<i64> {
        Ok(chrono::DateTime::parse_from_rfc3339(value)?.timestamp_millis())
    }
    fn priority_rank(priority: Option<&Value>) -> Result<i64> {
        let Some(priority) = priority else {
            return Ok(2);
        };
        if let Some(number) = priority.as_i64() {
            return Ok(number);
        }
        let text = priority.as_str().context("Invalid task priority")?;
        Ok(match text.trim() {
            "critical" | "urgent" => 0,
            "high" => 1,
            "" | "normal" | "medium" => 2,
            "low" => 3,
            _ => 4,
        })
    }
    fn single_line(value: &str) -> String {
        let mut line = String::with_capacity(value.len());
        for word in value.split_whitespace() {
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
        line
    }
    fn has_project_prefix(title: &str, name: &str) -> bool {
        let title = title.to_lowercase();
        let name = name.to_lowercase();
        title.starts_with(&format!("[{name}]"))
            || title.strip_prefix(&name).is_some_and(|rest| {
                rest.is_empty() || rest.trim_start().starts_with([':', '-', '–', '—', '/'])
            })
    }
    let parsed = snapshot.and_then(|value| {
        let mut snapshot: Snapshot = serde_json::from_value(value)?;
        ensure!(
            snapshot.complete && snapshot.errors.is_empty() && !snapshot.generation.is_empty(),
            "Personal task source is incomplete"
        );
        let zone: chrono_tz::Tz = snapshot.timezone.parse()?;
        let as_of = chrono::DateTime::parse_from_rfc3339(&snapshot.as_of)?;
        let now = as_of.timestamp_millis();
        let year = as_of.with_timezone(&zone).year();
        let mut ids = HashSet::new();
        for task in &mut snapshot.tasks {
            ensure!(
                !task.id.is_empty()
                    && !task.title.trim().is_empty()
                    && !task.status.is_empty()
                    && ids.insert(task.id.as_str()),
                "Personal task source is invalid"
            );
            let deadline = task
                .deadline
                .as_ref()
                .map(|t| t.resolve(zone, year))
                .transpose()?;
            let scheduled = task
                .scheduled
                .as_ref()
                .map(|t| t.resolve(zone, year))
                .transpose()?;
            for (index, value) in [&task.snoozed_until, &task.next_reminder]
                .into_iter()
                .enumerate()
            {
                if let Some(value) = value.as_deref().filter(|value| !value.trim().is_empty()) {
                    let instant = chrono::DateTime::parse_from_rfc3339(value)?;
                    task.display_times[index + 2] = Some(instant_label(instant, zone, year));
                }
            }
            let created = task
                .created_at
                .as_deref()
                .map(parse_instant)
                .transpose()?
                .unwrap_or(i64::MAX);
            task.sort_key = (
                !deadline
                    .as_ref()
                    .is_some_and(|(deadline, _)| *deadline < now),
                deadline
                    .as_ref()
                    .into_iter()
                    .chain(scheduled.as_ref())
                    .map(|(at, _)| *at)
                    .min()
                    .unwrap_or(i64::MAX),
                priority_rank(task.priority.as_ref())?,
                created,
            );
            task.display_times[0] = deadline.map(|(_, label)| label);
            task.display_times[1] = scheduled.map(|(_, label)| label);
        }
        snapshot
            .tasks
            .retain(|task| !matches!(task.status.as_str(), "done" | "canceled" | "cancelled"));
        snapshot.tasks.sort_by(|left, right| {
            left.sort_key
                .cmp(&right.sort_key)
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(snapshot)
    });
    let mut text = StyledText::default();
    text.push_bold("To-dos");
    match parsed {
        Ok(snapshot) => {
            if snapshot.tasks.is_empty() {
                text.push("\nNo active tasks.");
            }
            let mut missing_projects = !snapshot.presentation_warnings.is_empty();
            for task in snapshot.tasks {
                let title = single_line(&task.title);
                text.push("\n- ");
                text.push(&title);
                let mut has_details = false;
                let mut detail = |label: &str, value: &str| {
                    text.push(if has_details { " · " } else { "\n  " });
                    text.push(label);
                    text.push(value);
                    has_details = true;
                };
                for (label, value) in ["Due ", "Starts ", "Snoozed until ", "Remind "]
                    .into_iter()
                    .zip(&task.display_times)
                {
                    if let Some(value) = value {
                        detail(label, value);
                    }
                }
                if !task.sort_key.0 {
                    detail("", "overdue");
                }
                if !matches!(task.status.as_str(), "open" | "pending" | "todo" | "active") {
                    detail("", &task.status.replace('_', " "));
                }
                match task.priority.as_ref() {
                    Some(Value::String(priority))
                        if !matches!(priority.trim(), "" | "normal" | "medium") =>
                    {
                        detail("Priority: ", priority.trim());
                    }
                    Some(Value::Number(priority)) if priority.as_i64() != Some(2) => {
                        detail("Priority: ", &priority.to_string());
                    }
                    _ => {}
                }
                let mut shown = HashSet::new();
                for id in task
                    .project_ids
                    .as_deref()
                    .unwrap_or_default()
                    .iter()
                    .filter(|id| !id.trim().is_empty())
                {
                    match snapshot
                        .project_names
                        .get(id)
                        .filter(|name| !name.trim().is_empty() && *name != id)
                    {
                        Some(name) if shown.insert(name) => {
                            let name = single_line(name);
                            if !has_project_prefix(&title, &name) {
                                detail("", &name);
                            }
                        }
                        Some(_) => {}
                        None => missing_projects = true,
                    }
                }
            }
            if missing_projects {
                text.push("\nSome project names are unavailable.");
            }
        }
        Err(_) => text.push("\nTasks unavailable: the source is incomplete or unreadable."),
    }
    text
}
