//! Schedules: a grouped list with details and recent runs, an action menu, and
//! the editor. Backend requests never run on the input thread.
use crate::{
    dialog::{self, BLUE, FG, GREEN, MUTED, RED, SURFACE, YELLOW},
    keys::{Action, Keys},
    scheduling::{self, Command, Record, Run, Schedule},
};
use chrono::{DateTime, Local, Utc};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use muxscope_protocol::Provider;
use ratatui::{
    prelude::*,
    widgets::{Block, Borders, Paragraph, Wrap},
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::mpsc,
    time::Instant,
};

const FIELDS: [&str; 9] = [
    "Name",
    "When",
    "Provider",
    "Conversation",
    "Session ID",
    "Session file",
    "Folder",
    "Project",
    "Prompt",
];
const NEW_MODE: &str = "New agent each time";
/// What the When field takes for a schedule with no time of its own.
const ON_DEMAND_TEXT: &str = "on demand";
const ON_DEMAND: &str = "On demand: Run now, or a webhook";
const REUSE_MODE: &str = "Same agent each time";
const RESUME_MODE: &str = "Resume one conversation";
/// The Conversation field's choices, in the order Right cycles them.
const MODES: [&str; 3] = ["new", "reuse", "existing"];

enum Confirmation {
    Recover(String),
    Remove(String),
    RunNow(String),
    Start,
    Stop,
}
impl Confirmation {
    fn command(self) -> Command {
        match self {
            Self::Recover(id) => Command::Enable {
                id,
                acknowledge_uncertain: true,
            },
            Self::Remove(id) => Command::Remove { id },
            Self::RunNow(id) => Command::RunNow { id },
            Self::Start => Command::Start,
            Self::Stop => Command::Stop,
        }
    }
    fn title(&self) -> &'static str {
        match self {
            Self::Recover(_) => "Acknowledge and enable?",
            Self::Remove(_) => "Delete this schedule?",
            Self::RunNow(_) => "Run now?",
            Self::Start => "Start the worker?",
            Self::Stop => "Stop the worker?",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Act {
    Edit,
    New,
    RunNow,
    Enable,
    Pause,
    Acknowledge,
    Delete,
    StartWorker,
    StopWorker,
}

enum Page {
    List,
    Actions(dialog::Menu<Act>),
    Edit,
    Confirm(Confirmation, String),
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    Attention,
    Active,
    Off,
    Finished,
}
impl Group {
    fn title(self) -> &'static str {
        match self {
            Self::Attention => "Needs your check",
            Self::Active => "Active",
            Self::Off => "Paused",
            Self::Finished => "Finished",
        }
    }
}

fn group(record: &Record, now: DateTime<Utc>) -> Group {
    if record.recovery_needed {
        Group::Attention
    } else if finished(record, now) {
        Group::Finished
    } else if record.schedule.enabled {
        Group::Active
    } else {
        Group::Off
    }
}

/// Schedules in display order: grouped, then by name.
fn ordered(records: &[Record], now: DateTime<Utc>) -> Vec<(Group, &Record)> {
    let mut list: Vec<_> = records.iter().map(|r| (group(r, now), r)).collect();
    list.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.schedule.id.cmp(&b.1.schedule.id))
    });
    list
}

/// The worker's schedule tool for a command, with the confirmed configuration
/// it must still match. Optional fields are omitted, never null.
fn tool(command: Command, expected: Option<&Schedule>) -> anyhow::Result<(&'static str, Value)> {
    let update = matches!(command, Command::Update { .. });
    let (method, mut params) = match command {
        Command::Add {
            id,
            cron,
            at,
            on_demand,
            timezone,
            provider,
            session_id,
            new,
            reuse,
            reuse_from,
            session_file,
            cwd,
            tmux_session,
            prompt,
        }
        | Command::Update {
            id,
            cron,
            at,
            on_demand,
            timezone,
            provider,
            session_id,
            new,
            reuse,
            reuse_from,
            session_file,
            cwd,
            tmux_session,
            prompt,
        } => {
            let mut params = json!({"id": id, "new": new, "cwd": cwd,
                "tmux_session": tmux_session, "prompt": prompt});
            if reuse {
                params["reuse"] = json!(true);
            }
            if let Some(key) = reuse_from {
                params["reuse_from"] = json!(key);
            }
            if on_demand {
                params["on_demand"] = json!(true);
            }
            for (key, value) in [
                ("cron", cron),
                ("at", at),
                ("timezone", timezone),
                ("provider", provider),
                ("session_id", session_id),
                ("session_file", session_file),
            ] {
                if let Some(value) = value {
                    params[key] = json!(value);
                }
            }
            (
                if update {
                    "update_schedule"
                } else {
                    "create_schedule"
                },
                params,
            )
        }
        Command::Enable {
            id,
            acknowledge_uncertain,
        } => (
            "enable_schedule",
            json!({"id": id, "acknowledge_uncertain": acknowledge_uncertain}),
        ),
        Command::Disable { id } => ("disable_schedule", json!({"id": id})),
        Command::Remove { id } => ("delete_schedule", json!({"id": id})),
        Command::RunNow { id } => ("run_schedule", json!({"id": id})),
        Command::Start => ("start_scheduler", json!({})),
        Command::Stop => ("stop_scheduler", json!({})),
        _ => anyhow::bail!("The schedules screen does not send this command"),
    };
    if let Some(expected) = expected {
        params["expected"] = serde_json::to_value(expected)?;
    }
    Ok((method, params))
}

/// A run status in words; a sent prompt is not the agent finishing the work.
fn run_label(status: &str) -> (&str, Color) {
    match status {
        "succeeded" | "submitted" => ("Prompt sent", GREEN),
        "suppressed" => ("Skipped", MUTED),
        "failed" => ("Failed", RED),
        "uncertain" => ("Outcome unknown", YELLOW),
        "" => ("Unknown", MUTED),
        other => (other, FG),
    }
}

/// A local time, relative to today where that reads better.
fn when(at: DateTime<Utc>) -> String {
    let local = at.with_timezone(&Local);
    let today = Local::now().date_naive();
    let date = local.date_naive();
    let time = local.format("%H:%M");
    match (date - today).num_days() {
        0 => format!("today {time}"),
        1 => format!("tomorrow {time}"),
        -1 => format!("yesterday {time}"),
        _ if local.format("%Y").to_string() == today.format("%Y").to_string() => {
            format!("{} {time}", local.format("%a %-d %b"))
        }
        _ => format!("{} {time}", local.format("%a %-d %b %Y")),
    }
}

fn number(text: &str) -> Option<u32> {
    (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

/// Common cron patterns in words; anything else stays as cron.
pub(crate) fn describe_cron(cron: &str) -> Option<String> {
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
    let Some(minute) = number(f[0]) else {
        if f.iter().all(|x| *x == "*") {
            return Some("Every minute".into());
        }
        if let Some(step) = f[0].strip_prefix("*/").and_then(number)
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
    let hour = number(f[1]).filter(|h| *h < 24)?;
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
                    .map(|d| number(d).filter(|d| *d <= 7).map(|d| DAYS[d as usize % 7]))
                    .collect::<Option<Vec<_>>>()?;
                Some(format!("Every {} at {time}", names.join(", ")))
            }
        };
    }
    if f[4] == "*" {
        let day = number(f[2]).filter(|d| (1..=31).contains(d))?;
        return Some(format!("Monthly on day {day} at {time}"));
    }
    None
}

/// The timing of a schedule in words.
fn timing(schedule: &Schedule) -> String {
    if schedule.at.is_none() && schedule.cron.is_none() {
        return ON_DEMAND.into();
    }
    if let Some(at) = &schedule.at {
        return match scheduling::parse_at(at) {
            Ok(at) => format!("Once, {}", when(at)),
            Err(_) => format!("Once at {at}"),
        };
    }
    let cron = schedule.cron.as_deref().unwrap_or("invalid timing");
    let words = describe_cron(cron).unwrap_or_else(|| format!("cron {cron}"));
    format!(
        "{words} ({})",
        schedule.timezone.as_deref().unwrap_or("UTC")
    )
}

/// Splits the editor's timing text: `at <RFC 3339>`, five cron fields and an
/// optional sixth word naming the zone, or `on demand`, which is neither.
fn split_timing(timing: &str) -> (Option<String>, Option<String>, Option<String>) {
    let timing = timing.trim();
    if timing.eq_ignore_ascii_case(ON_DEMAND_TEXT) {
        return (None, None, None);
    }
    if let Some(at) = timing.strip_prefix("at ") {
        return (None, Some(at.trim().to_owned()), None);
    }
    let words: Vec<_> = timing.split_whitespace().collect();
    match words.split_at_checked(5) {
        Some((fields, [zone])) => (Some(fields.join(" ")), None, Some((*zone).to_owned())),
        _ => (Some(timing.to_owned()), None, None),
    }
}

pub(crate) struct Manager {
    page: Page,
    selected: usize,
    fields: Vec<String>,
    /// Session ID and file kept aside while the editor is in new-agent mode.
    stash: [String; 2],
    /// The editor's starting point for a new schedule.
    blank: Vec<String>,
    id: Option<String>,
    saved: Option<Vec<String>>,
    record: Option<Schedule>,
    message: String,
    failed: bool,
    pending: Option<mpsc::Receiver<Result<serde_json::Value, String>>>,
    sent: Option<Act>,
    saving: bool,
    scroll: usize,
    refresh_after: Instant,
    socket: PathBuf,
}
impl Manager {
    fn fields_of(seed: &Schedule) -> Vec<String> {
        vec![
            seed.id.clone(),
            match (&seed.at, &seed.cron) {
                (Some(at), _) => format!("at {at}"),
                (None, None) => ON_DEMAND_TEXT.into(),
                (None, Some(cron)) => match &seed.timezone {
                    Some(zone) => format!("{cron} {zone}"),
                    None => cron.clone(),
                },
            },
            seed.provider.clone(),
            if seed.session_id.is_some() {
                "existing".into()
            } else if seed.reuse {
                "reuse".into()
            } else {
                "new".into()
            },
            seed.session_id.clone().unwrap_or_default(),
            seed.session_file.clone().unwrap_or_default(),
            seed.cwd.clone(),
            seed.tmux_session.clone(),
            seed.prompt.clone(),
        ]
    }

    /// Opens on the list with `seed` selected, or for a new schedule, on the
    /// editor seeded from the chooser's selection.
    pub(crate) fn new(seed: Schedule, existing: bool, socket: &Path) -> Self {
        let record = existing.then(|| seed.clone());
        let fields = Self::fields_of(&seed);
        let blank = if existing {
            let mut blank = fields.clone();
            blank[0].clear();
            blank[1] = match seed.timezone.clone().or_else(crate::scheduling::local_zone) {
                Some(zone) => format!("0 9 * * * {zone}"),
                None => "0 9 * * *".into(),
            };
            blank[3] = "new".into();
            blank[4].clear();
            blank[5].clear();
            blank[8].clear();
            blank
        } else {
            fields.clone()
        };
        Self {
            page: if existing { Page::List } else { Page::Edit },
            selected: 0,
            record,
            saved: existing.then(|| fields.clone()),
            fields,
            stash: Default::default(),
            blank,
            id: existing.then_some(seed.id),
            message: String::new(),
            failed: false,
            pending: None,
            sent: None,
            saving: false,
            scroll: 0,
            refresh_after: Instant::now(),
            socket: socket.to_owned(),
        }
    }
    pub(crate) fn busy(&self) -> bool {
        self.pending.is_some()
    }
    #[cfg(test)]
    pub(crate) fn set_pending_for_test(
        &mut self,
        receiver: mpsc::Receiver<Result<serde_json::Value, String>>,
    ) {
        self.pending = Some(receiver);
    }

    fn send(&mut self, command: Command) {
        let socket = self.socket.clone();
        let expected = self.record.clone().filter(|_| {
            matches!(
                &command,
                Command::RunNow { .. }
                    | Command::Remove { .. }
                    | Command::Enable { .. }
                    | Command::Disable { .. }
                    | Command::Update { .. }
            )
        });
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        self.message = "Working…".into();
        self.failed = false;
        std::thread::spawn(move || {
            let result = tool(command, expected.as_ref())
                .and_then(|(method, params)| crate::server::shared(&socket)?.call(method, params));
            let _ = tx.send(result.map_err(|e| format!("{e:#}")));
        });
    }

    fn select(&mut self, record: &Record) {
        if self.id.as_ref() == Some(&record.schedule.id)
            && self.record.as_ref() == Some(&record.schedule)
        {
            return;
        }
        let changed = self.id.as_ref() != Some(&record.schedule.id);
        self.id = Some(record.schedule.id.clone());
        self.record = Some(record.schedule.clone());
        self.fields = Self::fields_of(&record.schedule);
        self.saved = Some(self.fields.clone());
        if changed {
            self.message.clear();
        }
    }

    pub(crate) fn refresh(&mut self, records: &[Record], observed_at: Instant) {
        if observed_at <= self.refresh_after
            || !matches!(self.page, Page::List | Page::Actions(_))
            || self.pending.is_some()
        {
            return;
        }
        let found = match &self.id {
            Some(id) => records.iter().find(|r| &r.schedule.id == id),
            None => ordered(records, Utc::now()).first().map(|(_, r)| *r),
        };
        let Some(record) = found else {
            return;
        };
        if self.record.as_ref() == Some(&record.schedule) {
            return;
        }
        self.select(record);
    }

    pub(crate) fn poll(&mut self) {
        let Some(rx) = &self.pending else { return };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err("Scheduler request worker disconnected".into())
            }
        };
        self.pending = None;
        // A scan started before completion may still contain the pre-mutation record.
        self.refresh_after = Instant::now();
        let sent = self.sent.take();
        match result {
            Ok(value) => {
                if let Ok(schedule) = serde_json::from_value::<Schedule>(
                    value.get("schedule").unwrap_or(&value).clone(),
                ) {
                    self.record = Some(schedule);
                }
                self.message = match sent {
                    _ if self.saving => "Saved".into(),
                    Some(Act::Enable) => "Enabled".into(),
                    Some(Act::Pause) => "Paused".into(),
                    Some(Act::Acknowledge) => "Acknowledged; future runs are enabled".into(),
                    Some(Act::Delete) => "Deleted; its run history stays".into(),
                    Some(Act::StartWorker) => "Worker started".into(),
                    Some(Act::StopWorker) => "Worker stopped".into(),
                    Some(Act::RunNow) => {
                        let status = value["outcomes"][0]["status"].as_str().unwrap_or_default();
                        format!("Ran now: {}", run_label(status).0)
                    }
                    _ => "Done".into(),
                };
                if self.saving {
                    self.id = Some(self.fields[0].clone());
                    self.saved = Some(self.fields.clone());
                    self.page = Page::List;
                    self.selected = 0;
                }
                if value.get("removed").is_some() {
                    self.id = None;
                    self.saved = None;
                    self.record = None;
                }
            }
            Err(error) => {
                self.message = error;
                self.failed = true;
            }
        }
        self.saving = false;
    }

    /// What keeps the form from saving, and the field to fix it in.
    fn validate(&self) -> Result<(), (usize, String)> {
        let f = &self.fields;
        if !MODES.contains(&f[3].as_str()) {
            return Err((
                3,
                "Choose a new agent, the same agent, or one conversation to resume".into(),
            ));
        }
        if f[3] == "existing" && f[4].trim().is_empty() {
            return Err((4, "Resuming needs the exact conversation ID".into()));
        }
        // A new or reused agent's form hides the session fields.
        if f[3] != "existing" && (!f[4].is_empty() || !f[5].is_empty()) {
            return Err((
                3,
                "Only resuming one conversation takes a session ID or file".into(),
            ));
        }
        if f[3] == "reuse"
            && !Provider::parse(&f[2]).is_some_and(crate::schedule_dispatch::resumable)
        {
            return Err((
                2,
                "The same agent each time needs omp, Codex, or Claude Code".into(),
            ));
        }
        for (index, what) in [
            (0, "a name"),
            (1, "a time"),
            (2, "a provider"),
            (6, "a folder"),
            (7, "a project"),
            (8, "a prompt"),
        ] {
            if f[index].trim().is_empty() {
                return Err((index, format!("Enter {what}")));
            }
        }
        Ok(())
    }

    fn save(&mut self) {
        if let Err((field, message)) = self.validate() {
            self.selected = field;
            self.message = message;
            self.failed = true;
            return;
        }
        let f = &self.fields;
        let id = f[0].clone();
        let (cron, at, timezone) = split_timing(&f[1]);
        let on_demand = cron.is_none() && at.is_none();
        let provider = f[2].clone();
        let new = f[3] == "new";
        let reuse = f[3] == "reuse";
        let session_id = (f[3] == "existing").then(|| f[4].clone());
        let session_file = (!f[5].is_empty()).then(|| f[5].clone());
        let cwd = f[6].clone().into();
        let tmux_session = f[7].clone();
        let prompt = f[8].clone();
        let command = if self.id.is_some() {
            Command::Update {
                id,
                cron,
                at,
                on_demand,
                timezone,
                provider: Some(provider),
                new,
                reuse,
                reuse_from: None,
                session_id,
                session_file,
                cwd,
                tmux_session,
                prompt,
            }
        } else {
            Command::Add {
                id,
                cron,
                at,
                on_demand,
                timezone,
                provider: Some(provider),
                new,
                reuse,
                reuse_from: None,
                session_id,
                session_file,
                cwd,
                tmux_session,
                prompt,
            }
        };
        self.saving = true;
        self.send(command);
    }

    /// The editor's fields in order, with session fields only for resuming one
    /// conversation.
    fn visible(&self) -> Vec<usize> {
        (0..FIELDS.len())
            .filter(|i| self.fields[3] == "existing" || !matches!(i, 4 | 5))
            .collect()
    }

    fn locked(&self, field: usize) -> bool {
        field == 0 && self.id.is_some()
    }

    fn choice(field: usize) -> bool {
        matches!(field, 2 | 3)
    }

    fn cycle(&mut self, backwards: bool) {
        match self.selected {
            2 => {
                let reusable: Vec<Provider> = crate::providers::LAUNCHABLE
                    .into_iter()
                    .filter(|provider| crate::schedule_dispatch::resumable(*provider))
                    .collect();
                let choices: &[Provider] = match self.fields[3].as_str() {
                    "new" => &crate::providers::LAUNCHABLE,
                    "reuse" => &reusable,
                    _ => &Provider::ALL,
                };
                let count = choices.len();
                let next = match choices.iter().position(|p| p.as_str() == self.fields[2]) {
                    Some(i) if backwards => (i + count - 1) % count,
                    Some(i) => (i + 1) % count,
                    None => 0,
                };
                self.fields[2] = choices[next].to_string();
            }
            3 => {
                let count = MODES.len();
                let next = match MODES.iter().position(|mode| *mode == self.fields[3]) {
                    Some(i) if backwards => (i + count - 1) % count,
                    Some(i) => (i + 1) % count,
                    None => 0,
                };
                // Session fields wait aside while a mode without them is chosen.
                if self.fields[3] == "existing" {
                    self.stash = [
                        std::mem::take(&mut self.fields[4]),
                        std::mem::take(&mut self.fields[5]),
                    ];
                }
                self.fields[3] = MODES[next].into();
                if self.fields[3] == "existing" {
                    let [id, file] = std::mem::take(&mut self.stash);
                    self.fields[4] = id;
                    self.fields[5] = file;
                }
            }
            _ => {}
        }
        self.message.clear();
    }

    pub(crate) fn paste(&mut self, text: &str) {
        if matches!(self.page, Page::Edit)
            && self.pending.is_none()
            && !self.locked(self.selected)
            && !Self::choice(self.selected)
        {
            let prompt = self.selected == 8;
            if text
                .chars()
                .any(|c| c.is_control() && !(prompt && matches!(c, '\n' | '\t')))
            {
                self.message = "Paste contains unsupported control characters".into();
                self.failed = true;
                return;
            }
            self.fields[self.selected].push_str(text);
            if !self.failed {
                self.message.clear();
            }
        }
    }

    /// The actions that apply to the selected schedule and the worker.
    fn actions(&self, record: Option<&Record>, running: bool) -> Vec<dialog::Item<Act>> {
        use dialog::Item;
        let mut items = Vec::new();
        if let Some(record) = record {
            // A plugin keeps its own schedules up to date.
            let plugin = record.schedule.plugin.is_some();
            // A project file's schedule changes only with its file.
            let file = record.schedule.source.is_some();
            if record.recovery_needed {
                items.push(Item::new('a', "Acknowledge and enable", Act::Acknowledge));
            }
            {
                if !file && !plugin {
                    items.push(Item::new('e', "Edit", Act::Edit));
                }
                if !record.recovery_needed {
                    items.push(Item::new('r', "Run now", Act::RunNow));
                }
                if record.schedule.enabled {
                    items.push(Item::new('p', "Pause", Act::Pause));
                } else if !record.recovery_needed && !completed(record) {
                    items.push(Item::new('p', "Enable", Act::Enable));
                }
                if !file {
                    items.push(Item::new('d', "Delete", Act::Delete).danger());
                }
            }
        }
        items.push(Item::new('n', "New schedule", Act::New));
        items.push(if running {
            Item::new('w', "Stop worker", Act::StopWorker)
        } else {
            Item::new('w', "Start worker", Act::StartWorker)
        });
        items
    }

    fn target_description(&self) -> String {
        let f = &self.fields;
        let conversation = match f[3].as_str() {
            "new" => "a new agent".to_owned(),
            "reuse" => "the same agent each time".to_owned(),
            _ => format!("conversation {}", f[4]),
        };
        format!(
            "{} · {conversation}\nProject {} · {}\nPrompt: {}",
            f[2], f[7], f[6], f[8]
        )
    }

    fn perform(&mut self, act: Act) {
        self.scroll = 0;
        self.page = Page::List;
        if matches!(act, Act::RunNow | Act::Delete | Act::Acknowledge)
            && let Some(record) = &self.record
        {
            self.fields = Self::fields_of(record);
        }
        let needs_id = !matches!(act, Act::New | Act::StartWorker | Act::StopWorker);
        if needs_id && self.id.is_none() {
            self.message = "Select or create a schedule first".into();
            self.failed = true;
            return;
        }
        let id = self.id.clone().unwrap_or_default();
        let confirm = |confirmation, text: String| Page::Confirm(confirmation, text);
        match act {
            Act::Edit => {
                self.page = Page::Edit;
                self.selected = 1;
                self.message.clear();
            }
            Act::New => {
                self.id = None;
                self.record = None;
                self.fields = self.blank.clone();
                self.stash = Default::default();
                self.page = Page::Edit;
                self.selected = 0;
                self.message.clear();
            }
            Act::Enable | Act::Pause => {
                self.sent = Some(act);
                self.send(if act == Act::Enable {
                    Command::Enable {
                        id,
                        acknowledge_uncertain: false,
                    }
                } else {
                    Command::Disable { id }
                });
            }
            Act::Acknowledge => {
                self.page = confirm(
                    Confirmation::Recover(id.clone()),
                    format!(
                        "Only after checking the agent: did the last prompt for {id} arrive? Acknowledging never sends it again, and future runs are enabled. A one-time schedule that already ran stays off.\n\n{}",
                        self.target_description()
                    ),
                );
            }
            Act::Delete => {
                self.page = confirm(
                    Confirmation::Remove(id.clone()),
                    format!(
                        "Removes {id}. Its run history stays.\n\n{}",
                        self.target_description()
                    ),
                );
            }
            Act::RunNow => {
                self.page = confirm(
                    Confirmation::RunNow(id.clone()),
                    format!(
                        "Sends the prompt for {id} once now, even if paused. A one-time schedule is used up and will not run again by itself.\n\n{}",
                        self.target_description()
                    ),
                );
            }
            Act::StartWorker => {
                self.page = confirm(
                    Confirmation::Start,
                    format!(
                        "Starts the worker for {}. Every enabled schedule on this socket may run, including overdue one-time schedules.",
                        self.socket.display()
                    ),
                );
            }
            Act::StopWorker => {
                self.page = confirm(
                    Confirmation::Stop,
                    format!(
                        "Stops the worker for {}. A run already in progress still finishes.",
                        self.socket.display()
                    ),
                );
            }
        }
    }

    /// The record the list has selected, or the first when none is. A just
    /// saved schedule the last snapshot lacks selects nothing, so an action can
    /// never reach a different schedule.
    fn current<'a>(&self, records: &'a [Record]) -> Option<&'a Record> {
        let list = ordered(records, Utc::now());
        match &self.id {
            Some(id) => list.iter().find(|(_, r)| &r.schedule.id == id),
            None => list.first(),
        }
        .map(|(_, r)| *r)
    }

    pub(crate) fn key(
        &mut self,
        key: KeyEvent,
        keys: &Keys,
        records: &[Record],
        running: bool,
    ) -> bool {
        if self.pending.is_some() {
            return false;
        }
        let action = keys.action(key);
        let plain = !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        match self.page {
            Page::Edit => {
                let field = self.selected;
                // Printable keys are text in text fields, even when rebound to commands.
                if let KeyCode::Char(c) = key.code
                    && plain
                    && !Self::choice(field)
                {
                    if !self.locked(field) {
                        self.paste(&c.to_string());
                    }
                    return false;
                }
                let visible = self.visible();
                let position = visible.iter().position(|i| *i == field).unwrap_or(0);
                match action {
                    Some(Action::Cancel) => {
                        if let Some(saved) = &self.saved {
                            self.fields.clone_from(saved);
                            self.id = Some(saved[0].clone());
                        } else {
                            self.id = None;
                        }
                        self.page = Page::List;
                        self.selected = 0;
                        self.message.clear();
                        self.failed = false;
                        if self.id.is_none()
                            && let Some(record) = self.current(records)
                        {
                            let record = record.clone();
                            self.select(&record);
                        }
                    }
                    Some(Action::NextProject | Action::Down) => {
                        self.selected = visible[(position + 1) % visible.len()]
                    }
                    Some(Action::PreviousProject | Action::Up) => {
                        self.selected = visible[(position + visible.len() - 1) % visible.len()]
                    }
                    Some(Action::Collapse | Action::Expand | Action::ToggleBranch)
                        if Self::choice(field) =>
                    {
                        self.cycle(action == Some(Action::Collapse))
                    }
                    Some(Action::Backspace) if !self.locked(field) && !Self::choice(field) => {
                        self.fields[field].pop();
                    }
                    Some(Action::ClearInput) if !self.locked(field) && !Self::choice(field) => {
                        self.fields[field].clear();
                    }
                    Some(Action::Confirm) => self.save(),
                    _ => {}
                }
                false
            }
            Page::Actions(ref mut menu) => {
                match menu.key(key, keys) {
                    dialog::Pick::Chosen(act) => self.perform(act),
                    dialog::Pick::Closed => self.page = Page::List,
                    dialog::Pick::None => {}
                }
                false
            }
            Page::Confirm(..) => {
                match action {
                    Some(Action::Down | Action::PageDown) => {
                        self.scroll = self.scroll.saturating_add(1)
                    }
                    Some(Action::Up | Action::PageUp) => {
                        self.scroll = self.scroll.saturating_sub(1)
                    }
                    Some(Action::Cancel | Action::Quit) => self.page = Page::List,
                    Some(Action::Confirm) => {
                        if let Page::Confirm(confirmation, _) =
                            std::mem::replace(&mut self.page, Page::List)
                        {
                            self.sent = Some(match confirmation {
                                Confirmation::Recover(_) => Act::Acknowledge,
                                Confirmation::Remove(_) => Act::Delete,
                                Confirmation::RunNow(_) => Act::RunNow,
                                Confirmation::Start => Act::StartWorker,
                                Confirmation::Stop => Act::StopWorker,
                            });
                            self.send(confirmation.command());
                        }
                    }
                    _ => {}
                }
                false
            }
            Page::List => {
                let list = ordered(records, Utc::now());
                let index = self
                    .id
                    .as_ref()
                    .and_then(|id| list.iter().position(|(_, r)| &r.schedule.id == id));
                let last = list.len().saturating_sub(1);
                let target = match action {
                    Some(Action::Cancel | Action::Quit) => return true,
                    Some(Action::Down) => Some(index.map_or(0, |i| (i + 1).min(last))),
                    Some(Action::Up) => Some(index.map_or(0, |i| i.saturating_sub(1))),
                    Some(Action::PageDown) => Some(index.map_or(0, |i| (i + 10).min(last))),
                    Some(Action::PageUp) => Some(index.map_or(0, |i| i.saturating_sub(10))),
                    Some(Action::First) => Some(0),
                    Some(Action::Last) => Some(last),
                    _ => None,
                };
                if let Some(target) = target {
                    if let Some((_, record)) = list.get(target) {
                        self.select(record);
                    }
                    return false;
                }
                // Only a different selection reloads here; a newer version of
                // the same schedule arrives through refresh, which ignores
                // snapshots older than the last change.
                let record = self.current(records).cloned();
                if let Some(record) = &record
                    && self.id.as_ref() != Some(&record.schedule.id)
                {
                    self.select(record);
                }
                let record = record.map(|mut record| {
                    if let Some(current) =
                        self.record.as_ref().filter(|r| r.id == record.schedule.id)
                    {
                        record.schedule = current.clone();
                    }
                    record
                });
                let actions = self.actions(record.as_ref(), running);
                if action == Some(Action::Confirm) {
                    let title = record
                        .as_ref()
                        .map_or("Schedules".to_owned(), |r| r.schedule.id.clone());
                    self.page = Page::Actions(dialog::Menu::new(title, actions));
                } else if let KeyCode::Char(c) = key.code
                    && plain
                    && let Some(item) = actions.iter().find(|item| item.key == c)
                {
                    self.perform(item.value);
                }
                false
            }
        }
    }

    fn details(&self, record: &Record, runs: &[Run], width: u16) -> Vec<Line<'static>> {
        let schedule = &record.schedule;
        let now = Utc::now();
        let mut lines = vec![Line::from(vec![
            Span::styled(schedule.id.clone(), Style::default().fg(FG).bold()),
            Span::raw("  "),
            match group(record, now) {
                Group::Attention => Span::styled("needs your check", Style::default().fg(RED)),
                Group::Active => Span::styled("enabled", Style::default().fg(GREEN)),
                Group::Off => Span::styled("paused", Style::default().fg(MUTED)),
                Group::Finished => Span::styled("finished", Style::default().fg(MUTED)),
            },
        ])];
        if let Some(plugin) = &schedule.plugin {
            lines.push(Line::styled(
                format!("The {plugin} plugin keeps this schedule up to date."),
                Style::default().fg(MUTED),
            ));
        }
        if let Some(source) = &schedule.source {
            lines.push(Line::styled(
                format!("{FILE_MARK} {}", file_note(source)),
                Style::default().fg(MUTED),
            ));
        }
        if record.recovery_needed {
            let last = record.last_outcome.as_ref().map(|outcome| {
                (
                    run_label(&outcome.status).0.to_owned(),
                    DateTime::from_timestamp_millis(outcome.at_ms).map(when),
                )
            });
            let text = match last {
                Some((label, Some(at))) => format!(
                    "The last run ({at}) ended as \u{201c}{label}\u{201d}. Check whether its prompt reached the agent, then acknowledge with a."
                ),
                _ => "The last run did not finish cleanly. Check whether its prompt reached the agent, then acknowledge with a.".into(),
            };
            lines.push(Line::raw(""));
            lines.push(Line::styled(text, Style::default().fg(YELLOW)));
        }
        let fact = |label: &str, value: String| dialog::fact(label, 12, Line::raw(value));
        lines.push(Line::raw(""));
        lines.push(dialog::heading("When"));
        lines.push(fact("Timing", timing(schedule)));
        if let Some(cron) = &schedule.cron {
            lines.push(fact("Cron", cron.clone()));
        }
        let next = scheduling::next_run(record, now);
        lines.push(fact(
            "Next run",
            match next {
                Some(at) if at <= now => "at the worker's next check".into(),
                Some(at) => when(at),
                None if completed(record) => "already ran".into(),
                None if schedule.cron.is_none() && schedule.at.is_none() => {
                    "when run now, or by a webhook".into()
                }
                None => "none while paused".into(),
            },
        ));
        lines.push(Line::raw(""));
        lines.push(dialog::heading("Agent"));
        lines.push(fact(
            "Conversation",
            match (&schedule.session_id, &record.conversation) {
                (Some(id), _) => format!("resumes {id}"),
                (None, Some(conversation)) if schedule.reuse => {
                    let since = DateTime::from_timestamp_millis(conversation.since_ms)
                        .map(|at| format!(", started {}", when(at)))
                        .unwrap_or_default();
                    format!(
                        "the same agent each time: {}{since}",
                        conversation.session_id
                    )
                }
                (None, None) if schedule.reuse => {
                    "the same agent each time; the next run starts it".into()
                }
                (None, _) => "a new agent each time".into(),
            },
        ));
        lines.push(fact(
            "Provider",
            Provider::parse(&schedule.provider).map_or(schedule.provider.clone(), |p| {
                dialog::provider_name(p).to_owned()
            }),
        ));
        lines.push(fact("Project", schedule.tmux_session.clone()));
        // Home as ~, as the tree and the editor write it.
        lines.push(fact(
            "Folder",
            dialog::short_path(&schedule.cwd, usize::MAX),
        ));
        lines.push(Line::raw(""));
        lines.push(dialog::heading("Recent runs"));
        let mut recent = runs.iter().filter(|run| run.id == schedule.id).peekable();
        if recent.peek().is_none() {
            lines.push(Line::styled("No runs yet", Style::default().fg(MUTED)));
        }
        for run in recent.take(5) {
            let (label, color) = run_label(&run.status);
            let mut spans = vec![
                Span::styled(
                    format!(
                        "{:<20}",
                        DateTime::from_timestamp_millis(run.started_ms)
                            .map_or_else(String::new, when)
                    ),
                    Style::default().fg(MUTED),
                ),
                Span::styled(label.to_owned(), Style::default().fg(color)),
            ];
            if let Some(error) = &run.error {
                spans.push(Span::styled(
                    format!(
                        " · {}",
                        dialog::head(error, usize::from(width).saturating_sub(40).max(10))
                    ),
                    Style::default().fg(MUTED),
                ));
            }
            lines.push(Line::from(spans));
        }
        lines.push(Line::raw(""));
        lines.push(dialog::heading("Prompt"));
        for line in schedule.prompt.lines() {
            lines.push(Line::styled(line.to_owned(), Style::default().fg(FG)));
        }
        lines
    }

    fn draw_list(&self, frame: &mut Frame, area: Rect, records: &[Record], runs: &[Run]) {
        let now = Utc::now();
        let list = ordered(records, now);
        let selected = self.current(records).map(|r| r.schedule.id.clone());
        let wide = area.width >= 96;
        let panes = if wide {
            Layout::horizontal([
                Constraint::Length((area.width * 2 / 5).clamp(36, 56)),
                Constraint::Min(1),
            ])
            .split(area)
        } else {
            Layout::vertical([Constraint::Percentage(40), Constraint::Min(1)]).split(area)
        };
        let status = |record: &Record| match scheduling::next_run(record, now) {
            Some(at) if at > now => when(at),
            Some(_) => "due".into(),
            None => record
                .last_outcome
                .as_ref()
                .map(|o| run_label(&o.status).0.to_owned())
                .unwrap_or_default(),
        };
        let statuses: Vec<String> = list.iter().map(|(_, r)| status(r)).collect();
        let status_width = statuses
            .iter()
            .map(|s| dialog::width(s))
            .max()
            .unwrap_or(0)
            .min(usize::from(panes[0].width) / 2);
        let name_width = usize::from(panes[0].width).saturating_sub(status_width + 5);
        let mut lines = Vec::new();
        let mut selected_line = 0;
        let mut previous = None;
        for ((group, record), next) in list.iter().zip(statuses) {
            if previous != Some(*group) {
                if previous.is_some() {
                    lines.push(Line::raw(""));
                }
                lines.push(dialog::heading(group.title()));
                previous = Some(*group);
            }
            let active = selected.as_ref() == Some(&record.schedule.id);
            if active {
                selected_line = lines.len();
            }
            let (mark, color) = match group {
                Group::Attention => ("!", RED),
                Group::Active => ("●", GREEN),
                Group::Off => ("○", MUTED),
                Group::Finished => ("✓", MUTED),
            };
            // A project file's schedule is marked: it changes only with its file.
            let file = if record.schedule.source.is_some() {
                format!(" {FILE_MARK}")
            } else {
                String::new()
            };
            let name = dialog::head(
                &record.schedule.id,
                name_width.saturating_sub(dialog::width(&file)),
            );
            let pad = name_width.saturating_sub(dialog::width(&name) + dialog::width(&file));
            let line = Line::from(vec![
                Span::styled(if active { "▌" } else { " " }, Style::default().fg(BLUE)),
                Span::styled(format!("{mark} "), Style::default().fg(color)),
                Span::styled(
                    name,
                    Style::default().fg(if *group == Group::Finished { MUTED } else { FG }),
                ),
                Span::styled(file, Style::default().fg(MUTED)),
                Span::raw(" ".repeat(pad + 1)),
                Span::styled(
                    dialog::head(&next, status_width),
                    Style::default().fg(MUTED),
                ),
            ]);
            lines.push(if active {
                line.style(Style::default().bg(SURFACE))
            } else {
                line
            });
        }
        if list.is_empty() {
            lines.push(Line::styled(
                "No schedules yet.",
                Style::default().fg(MUTED),
            ));
            lines.push(Line::styled(
                "n creates one for the chooser's selection.",
                Style::default().fg(MUTED),
            ));
        }
        let height = usize::from(panes[0].height).max(1);
        let offset = selected_line.saturating_sub(height.saturating_sub(2));
        frame.render_widget(
            Paragraph::new(lines).scroll((offset.min(u16::MAX as usize) as u16, 0)),
            panes[0],
        );
        let detail_block = if wide {
            Block::default()
                .borders(Borders::LEFT)
                .border_style(Style::default().fg(SURFACE))
        } else {
            Block::default()
                .borders(Borders::TOP)
                .border_style(Style::default().fg(SURFACE))
        };
        let detail_area = detail_block.inner(panes[1]);
        frame.render_widget(detail_block, panes[1]);
        let detail_area = if wide {
            Rect::new(
                detail_area.x + 2,
                detail_area.y,
                detail_area.width.saturating_sub(2),
                detail_area.height,
            )
        } else {
            detail_area
        };
        if let Some(record) = self.current(records) {
            frame.render_widget(
                Paragraph::new(self.details(record, runs, detail_area.width))
                    .wrap(Wrap { trim: false }),
                detail_area,
            );
        }
    }

    fn draw_edit(&self, frame: &mut Frame, keys: &Keys) {
        let names: Vec<String> = self
            .fields
            .iter()
            .enumerate()
            .map(|(index, value)| match index {
                2 => Provider::parse(value)
                    .map_or(value.clone(), |p| dialog::provider_name(p).to_owned()),
                3 => match value.as_str() {
                    "new" => NEW_MODE,
                    "reuse" => REUSE_MODE,
                    _ => RESUME_MODE,
                }
                .to_owned(),
                _ => value.clone(),
            })
            .collect();
        let visible = self.visible();
        let fields: Vec<_> = visible
            .iter()
            .map(|i| {
                let label = FIELDS[*i];
                let field = if self.locked(*i) {
                    dialog::Field::fixed(label, &names[*i])
                } else if Self::choice(*i) {
                    dialog::Field::choice(label, &names[*i])
                } else {
                    dialog::Field::text(label, &names[*i])
                };
                if matches!(label, "Folder" | "Session file") {
                    field.path()
                } else {
                    field
                }
            })
            .collect();
        let focus = visible.iter().position(|i| *i == self.selected);
        let screen = frame.area();
        let width = dialog::width_for(screen.width, 96);
        let columns = width.saturating_sub(4);
        // Guidance for the focused field.
        let guide = match self.selected {
            1 => {
                let (cron, at, zone) = split_timing(&self.fields[1]);
                let reading = if cron.is_none() && at.is_none() {
                    Ok(ON_DEMAND.to_owned())
                } else if let Some(at) = at {
                    match scheduling::parse_at(&at) {
                        Ok(at) if at <= Utc::now() => Err(format!("{} has passed", when(at))),
                        Ok(at) => Ok(format!("Once, {}", when(at))),
                        Err(error) => Err(error.to_string()),
                    }
                } else {
                    let cron = cron.unwrap_or_default();
                    let draft = Record {
                        schedule: Schedule {
                            cron: Some(cron.clone()),
                            at: None,
                            timezone: zone.clone(),
                            enabled: true,
                            ..self.draft()
                        },
                        created_minute: 0,
                        last_claimed_minute: None,
                        last_claimed_at: None,
                        last_outcome: None,
                        recovery_needed: false,
                        conversation: None,
                    };
                    match scheduling::next_run(&draft, Utc::now()) {
                        Some(next) => Ok(format!(
                            "{} ({}) · next {}",
                            describe_cron(&cron).unwrap_or_else(|| format!("cron {cron}")),
                            zone.as_deref().unwrap_or("UTC"),
                            when(next)
                        )),
                        // The reason the cron or zone is refused.
                        None => Err(scheduling::preview(Some(&cron), None, zone.as_deref())
                            .err()
                            .map_or_else(
                                || "Not a valid cron and zone".into(),
                                |error| error.to_string(),
                            )),
                    }
                };
                vec![
                    match reading {
                        Ok(text) => Line::styled(text, Style::default().fg(GREEN)),
                        Err(text) => Line::styled(text, Style::default().fg(YELLOW)),
                    },
                    Line::styled(
                        "Cron: minute hour day month weekday, then an optional IANA zone, as 30 9 * * 1-5 Europe/Athens. Once: at 2026-11-02T09:00:00+02:00. Or: on demand.",
                        Style::default().fg(MUTED),
                    ),
                ]
            }
            3 => vec![Line::styled(
                "A new agent starts each time, the same agent gets every run, or the prompt resumes one exact conversation.",
                Style::default().fg(MUTED),
            )],
            4 => vec![Line::styled(
                "The exact provider conversation ID; it is never guessed.",
                Style::default().fg(MUTED),
            )],
            7 => vec![Line::styled(
                "The tmux session the agent runs in.",
                Style::default().fg(MUTED),
            )],
            8 => vec![Line::styled(
                "Sent as typed. Paste keeps line breaks.",
                Style::default().fg(MUTED),
            )],
            _ => Vec::new(),
        };
        let guide = Paragraph::new(guide).wrap(Wrap { trim: false });
        let guide_height = guide.line_count(columns) as u16;
        let prompt = Paragraph::new(self.fields[8].clone())
            .style(Style::default().fg(FG))
            .wrap(Wrap { trim: false });
        let prompt_height = if self.fields[8].is_empty() {
            0
        } else {
            (prompt.line_count(columns.saturating_sub(2)) as u16).min(8)
        };
        let message = (!self.message.is_empty()).then(|| {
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
        let title = match &self.id {
            Some(id) => format!("Edit {id}"),
            None => "New schedule".into(),
        };
        // Fields, any error, and the keys come first; guidance and the prompt
        // preview use the room that remains on small terminals.
        let wanted = fields.len() as u16
            + if message_height > 0 {
                message_height + 1
            } else {
                0
            }
            + 2
            + 1
            + guide_height
            + if prompt_height > 0 {
                prompt_height + 3
            } else {
                0
            };
        let inner = dialog::modal(frame, &title, width, wanted + 2);
        let mut room = inner.height.saturating_sub(1);
        let message_rows = if message_height > 0 {
            (message_height + 1).min(room.saturating_sub(1))
        } else {
            0
        };
        room = room.saturating_sub(message_rows);
        let field_rows = (fields.len() as u16).min(room.max(1));
        room = room.saturating_sub(field_rows);
        let guide_rows = if room > guide_height {
            guide_height + 1
        } else {
            0
        };
        room = room.saturating_sub(guide_rows);
        let prompt_rows = if prompt_height > 0 && room > 3 {
            (prompt_height + 3).min(room)
        } else {
            0
        };
        let areas = Layout::vertical([
            Constraint::Length(field_rows),
            Constraint::Length(prompt_rows),
            Constraint::Length(guide_rows),
            Constraint::Length(message_rows),
            Constraint::Min(0),
            Constraint::Length(1),
        ])
        .split(inner);
        // Keep the focused field in view when not every field fits.
        let offset = focus
            .unwrap_or(0)
            .saturating_sub(usize::from(field_rows).saturating_sub(1));
        let lines = dialog::fields(&fields, focus, self.pending.is_none(), areas[0].width);
        frame.render_widget(
            Paragraph::new(lines.into_iter().skip(offset).collect::<Vec<_>>()),
            areas[0],
        );
        if prompt_rows > 0 {
            let block = Block::bordered()
                .border_type(ratatui::widgets::BorderType::Rounded)
                .border_style(Style::default().fg(SURFACE))
                .title(Line::styled(" Prompt ", Style::default().fg(MUTED)));
            let area = Rect::new(areas[1].x, areas[1].y + 1, areas[1].width, prompt_rows - 1);
            let inner = block.inner(area);
            frame.render_widget(block, area);
            let total = prompt.line_count(inner.width) as u16;
            frame.render_widget(
                prompt.scroll((total.saturating_sub(inner.height), 0)),
                inner,
            );
        }
        if guide_rows > 0 {
            frame.render_widget(
                guide,
                Rect::new(areas[2].x, areas[2].y + 1, areas[2].width, guide_rows - 1),
            );
        }
        if let Some(message) = message {
            frame.render_widget(
                message,
                Rect::new(
                    areas[3].x,
                    areas[3].y + 1,
                    areas[3].width,
                    message_rows.saturating_sub(1),
                ),
            );
        }
        let choices = format!(
            "{}/{}",
            keys.label(Action::Collapse),
            keys.label(Action::Expand)
        );
        let mut hints = vec![
            (keys.label(Action::Confirm), "save"),
            (keys.label(Action::Cancel), "back"),
            (keys.label(Action::NextProject), "next field"),
        ];
        if Self::choice(self.selected) {
            hints.push((choices, "change"));
        }
        frame.render_widget(Paragraph::new(dialog::hints(&hints)), areas[5]);
    }

    /// The editor's fields as a schedule, for previews only.
    fn draft(&self) -> Schedule {
        let (cron, at, timezone) = split_timing(&self.fields[1]);
        Schedule {
            id: self.fields[0].clone(),
            cron,
            at,
            timezone,
            enabled: true,
            provider: self.fields[2].clone(),
            session_id: (self.fields[3] == "existing").then(|| self.fields[4].clone()),
            session_file: None,
            reuse: self.fields[3] == "reuse",
            cwd: self.fields[6].clone(),
            tmux_session: self.fields[7].clone(),
            prompt: self.fields[8].clone(),
            master: false,
            guard: None,
            source: None,
            plugin: None,
        }
    }

    pub(crate) fn draw(
        &self,
        frame: &mut Frame,
        keys: &Keys,
        running: bool,
        records: &[Record],
        runs: &[Run],
    ) {
        let area = frame.area();
        let title = format!(
            "Schedules · {} · worker {}",
            records.len(),
            if running { "running" } else { "stopped" }
        );
        let inner = dialog::modal(frame, &title, area.width, area.height);
        let regions = Layout::vertical([
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .split(inner);
        self.draw_list(frame, regions[0], records, runs);
        if !self.message.is_empty() {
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
                regions[1],
            );
        }
        let record = self.current(records);
        let mut hints = vec![(keys.label(Action::Confirm), "actions")];
        let letters: Vec<(String, String)> = self
            .actions(record, running)
            .into_iter()
            .map(|item| (item.key.to_string(), item.label.to_lowercase()))
            .collect();
        hints.extend(letters.iter().map(|(k, l)| (k.clone(), l.as_str())));
        hints.push((keys.label(Action::Cancel), "close"));
        frame.render_widget(Paragraph::new(dialog::hints(&hints)), regions[2]);
        match &self.page {
            Page::List => {}
            Page::Actions(menu) => menu.draw(frame, keys),
            Page::Edit => self.draw_edit(frame, keys),
            Page::Confirm(confirmation, text) => {
                let text = if self.message.is_empty() || !self.failed {
                    text.clone()
                } else {
                    format!("{text}\n\n{}", self.message)
                };
                dialog::confirm(
                    frame,
                    keys,
                    confirmation.title(),
                    &text,
                    self.scroll.min(u16::MAX as usize) as u16,
                );
            }
        }
    }
}

fn completed(record: &Record) -> bool {
    record.schedule.at.is_some() && record.schedule.at == record.last_claimed_at
}

/// One-time schedules that will not run again: completed, or paused past their time.
pub(crate) fn finished(record: &Record, now: chrono::DateTime<chrono::Utc>) -> bool {
    !record.recovery_needed
        && (completed(record)
            || (!record.schedule.enabled
                && record
                    .schedule
                    .at
                    .as_deref()
                    .and_then(|at| scheduling::parse_at(at).ok())
                    .is_some_and(|at| at <= now)))
}

/// Marks a schedule a project's `muxscope.toml` declares.
pub(crate) const FILE_MARK: &str = "≡";

/// Where a file schedule comes from, and how to change it.
pub(crate) fn file_note(source: &scheduling::Source) -> String {
    format!(
        "From {}/muxscope.toml ({}): edit the file to change or remove it; pause and run now stay here.",
        source.folder.trim_end_matches('/'),
        source.id
    )
}

pub(crate) fn row_label(record: &Record) -> String {
    let when = match (&record.schedule.at, &record.schedule.cron) {
        (Some(at), _) => format!("once {} · {at}", record.schedule.id),
        (None, None) => format!("{ON_DEMAND_TEXT} {}", record.schedule.id),
        (None, Some(cron)) => format!(
            "cron {} · {cron} {}",
            record.schedule.id,
            record.schedule.timezone.as_deref().unwrap_or("UTC")
        ),
    };
    format!(
        "{when}{} · {} · {}",
        if record.schedule.source.is_some() {
            format!(" {FILE_MARK}")
        } else {
            String::new()
        },
        if record.recovery_needed {
            "RECOVERY"
        } else if completed(record) {
            "completed"
        } else if record.schedule.enabled {
            "enabled"
        } else {
            "paused"
        },
        record
            .last_outcome
            .as_ref()
            .map_or("never run", |o| o.status.as_str())
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completed_edit_ignores_older_scans_but_accepts_later_external_edits() {
        let mut record = Record {
            schedule: Schedule {
                id: "review".into(),
                cron: None,
                at: Some("2099-01-01T09:00:00Z".into()),
                timezone: None,
                enabled: false,
                provider: "codex".into(),
                session_id: Some("exact-conversation".into()),
                session_file: None,
                reuse: false,
                cwd: "/tmp".into(),
                tmux_session: "project".into(),
                prompt: "Original prompt".into(),
                master: false,
                guard: None,
                source: None,
                plugin: None,
            },
            created_minute: 0,
            last_claimed_minute: None,
            last_claimed_at: None,
            last_outcome: None,
            recovery_needed: false,
            conversation: None,
        };
        let mut manager = Manager::new(record.schedule.clone(), true, Path::new("/unused"));
        let before_save = Instant::now();
        manager.fields[1] = "at 2099-02-01T09:00:00Z".into();
        manager.fields[8] = "Edited prompt".into();
        let mut saved = record.schedule.clone();
        saved.prompt.clone_from(&manager.fields[8]);
        saved.at = Some("2099-02-01T09:00:00Z".into());
        let (tx, rx) = mpsc::channel();
        manager.pending = Some(rx);
        manager.saving = true;
        tx.send(Ok(serde_json::to_value(&saved).unwrap())).unwrap();
        manager.poll();

        manager.refresh(std::slice::from_ref(&record), before_save);
        assert_eq!(manager.fields[8], "Edited prompt");
        assert_eq!(manager.record.as_ref().unwrap().prompt, "Edited prompt");
        assert_eq!(manager.saved.as_ref().unwrap()[8], "Edited prompt");
        assert_eq!(manager.fields[1], "at 2099-02-01T09:00:00Z");
        assert_eq!(manager.record.as_ref().unwrap().at, saved.at);

        record.schedule.prompt = "Later external edit".into();
        record.schedule.at = Some("2099-03-01T09:00:00Z".into());
        manager.refresh(
            &[record],
            manager.refresh_after + std::time::Duration::from_nanos(1),
        );
        assert_eq!(manager.fields[8], "Later external edit");
        assert_eq!(manager.fields[1], "at 2099-03-01T09:00:00Z");
        assert_eq!(
            manager.record.as_ref().unwrap().prompt,
            "Later external edit"
        );
    }

    fn record(id: &str) -> Record {
        Record {
            schedule: Schedule {
                id: id.into(),
                cron: Some("0 9 * * 1-5".into()),
                at: None,
                timezone: None,
                enabled: true,
                provider: "omp".into(),
                session_id: None,
                session_file: None,
                reuse: false,
                cwd: "/tmp".into(),
                tmux_session: "project".into(),
                prompt: "p".into(),
                master: false,
                guard: None,
                source: None,
                plugin: None,
            },
            created_minute: 0,
            last_claimed_minute: None,
            last_claimed_at: None,
            last_outcome: None,
            recovery_needed: false,
            conversation: None,
        }
    }

    #[test]
    fn saving_an_incomplete_form_moves_to_the_field_to_fix() {
        let mut manager = Manager::new(record("review").schedule, true, Path::new("/unused"));
        manager.fields[3] = "new".into();
        manager.fields[0].clear();
        manager.fields[8].clear();
        manager.selected = 3;
        manager.save();
        assert_eq!(
            (manager.selected, manager.message.as_str()),
            (0, "Enter a name")
        );
        manager.fields[0] = "review".into();
        manager.save();
        assert_eq!(
            (manager.selected, manager.message.as_str()),
            (8, "Enter a prompt")
        );
        manager.fields[3] = "existing".into();
        manager.save();
        assert_eq!(
            (manager.selected, manager.message.as_str()),
            (4, "Resuming needs the exact conversation ID")
        );
        assert!(manager.pending.is_none(), "nothing was sent");
    }

    #[test]
    fn cron_reads_as_words_only_for_common_patterns() {
        assert_eq!(describe_cron("0 9 * * 1-5").unwrap(), "Weekdays at 09:00");
        assert_eq!(describe_cron("5 * * * *").unwrap(), "Every hour at :05");
        assert_eq!(describe_cron("*/15 * * * *").unwrap(), "Every 15 minutes");
        assert_eq!(
            describe_cron("30 18 * * 1,3").unwrap(),
            "Every Monday, Wednesday at 18:30"
        );
        assert_eq!(
            describe_cron("0 9 1 * *").unwrap(),
            "Monthly on day 1 at 09:00"
        );
        assert!(describe_cron("0 9 1 1 *").is_none());
        assert!(describe_cron("0 9 * *").is_none());
    }

    #[test]
    fn actions_offer_only_what_applies_and_plugin_schedules_are_never_edited() {
        let manager = Manager::new(record("a").schedule, true, Path::new("/unused"));
        let keys = |record: &Record, running| -> String {
            manager
                .actions(Some(record), running)
                .iter()
                .map(|i| i.key)
                .collect()
        };
        let mut paused = record("a");
        paused.schedule.enabled = false;
        assert_eq!(keys(&record("a"), true), "erpdnw");
        assert!(
            manager
                .actions(Some(&paused), false)
                .iter()
                .any(|i| i.value == Act::Enable)
        );
        let mut recovering = paused.clone();
        recovering.recovery_needed = true;
        assert_eq!(keys(&recovering, true), "aednw");
        let mut kept = recovering.clone();
        kept.schedule.id = "hub-a".into();
        kept.schedule.plugin = Some("hub".into());
        assert_eq!(keys(&kept, false), "adnw");
        kept.recovery_needed = false;
        assert_eq!(keys(&kept, false), "rpdnw");
        // A project file's schedule: pause and run now, never edit or delete.
        let mut file = record("a");
        file.schedule.source = Some(scheduling::Source {
            kind: "file".into(),
            folder: "/p".into(),
            id: "nightly".into(),
            agent: None,
        });
        assert_eq!(keys(&file, true), "rpnw");
        file.recovery_needed = true;
        file.schedule.enabled = false;
        assert_eq!(keys(&file, true), "anw");
    }

    #[test]
    fn list_moves_through_groups_and_letters_open_pages_without_requests() {
        let mut attention = record("b-attention");
        attention.recovery_needed = true;
        let records = vec![record("c-active"), attention, record("a-active")];
        let mut manager = Manager::new(records[0].schedule.clone(), true, Path::new("/unused"));
        let keys = Keys::default();
        let press = |c: KeyCode| KeyEvent::new(c, KeyModifiers::empty());
        assert!(!manager.key(press(KeyCode::Home), &keys, &records, true));
        assert_eq!(manager.id.as_deref(), Some("b-attention"));
        manager.key(press(KeyCode::Down), &keys, &records, true);
        assert_eq!(manager.id.as_deref(), Some("a-active"));
        manager.key(press(KeyCode::Char('d')), &keys, &records, true);
        assert!(
            matches!(manager.page, Page::Confirm(Confirmation::Remove(ref id), _) if id == "a-active")
        );
        manager.key(press(KeyCode::Esc), &keys, &records, true);
        assert!(matches!(manager.page, Page::List));
        manager.key(press(KeyCode::Char('n')), &keys, &records, true);
        assert!(matches!(manager.page, Page::Edit) && manager.id.is_none());
        assert!(manager.fields[0].is_empty() && manager.fields[8].is_empty());
        manager.key(press(KeyCode::Esc), &keys, &records, true);
        assert!(manager.key(press(KeyCode::Esc), &keys, &records, true));
        assert!(!manager.busy());
    }

    #[test]
    fn conversation_choice_hides_and_restores_session_fields() {
        let mut seed = record("a").schedule;
        seed.session_id = Some("exact".into());
        let mut manager = Manager::new(seed, true, Path::new("/unused"));
        manager.page = Page::Edit;
        manager.selected = 3;
        let keys = Keys::default();
        let right = KeyEvent::new(KeyCode::Right, KeyModifiers::empty());
        manager.key(right, &keys, &[], true);
        assert_eq!(manager.fields[3], "new");
        assert!(manager.fields[4].is_empty() && !manager.visible().contains(&4));
        // Letters never become text in a choice field.
        manager.key(
            KeyEvent::new(KeyCode::Char('x'), KeyModifiers::empty()),
            &keys,
            &[],
            true,
        );
        assert_eq!(manager.fields[3], "new");
        manager.key(right, &keys, &[], true);
        assert_eq!(manager.fields[3], "reuse");
        assert!(manager.fields[4].is_empty() && !manager.visible().contains(&4));
        manager.key(right, &keys, &[], true);
        assert_eq!(
            (manager.fields[3].as_str(), manager.fields[4].as_str()),
            ("existing", "exact")
        );
        let left = KeyEvent::new(KeyCode::Left, KeyModifiers::empty());
        manager.key(left, &keys, &[], true);
        assert_eq!(manager.fields[3], "reuse");
    }

    #[test]
    fn the_same_agent_each_time_saves_as_reuse_for_resumable_providers() {
        let mut seed = record("daily").schedule;
        seed.reuse = true;
        let mut manager = Manager::new(seed, true, Path::new("/unused"));
        assert_eq!(manager.fields[3], "reuse");
        assert!(!manager.visible().contains(&4));
        assert!(manager.draft().reuse && manager.draft().session_id.is_none());
        manager.fields[2] = "opencode".into();
        assert_eq!(
            manager.validate().unwrap_err(),
            (
                2,
                "The same agent each time needs omp, Codex, or Claude Code".into()
            )
        );
        manager.fields[2] = "claude".into();
        assert!(manager.validate().is_ok());
        let (method, params) = tool(
            Command::Update {
                id: "daily".into(),
                cron: Some("0 9 * * *".into()),
                at: None,
                on_demand: false,
                timezone: None,
                provider: Some("claude".into()),
                session_id: None,
                new: false,
                reuse: true,
                reuse_from: None,
                session_file: None,
                cwd: "/tmp".into(),
                tmux_session: "project".into(),
                prompt: "p".into(),
            },
            None,
        )
        .unwrap();
        assert_eq!(method, "update_schedule");
        assert_eq!(
            (params["reuse"].clone(), params["new"].clone()),
            (json!(true), json!(false))
        );
        assert!(params.get("session_id").is_none());
    }

    #[test]
    fn on_demand_reads_and_saves_without_a_time_of_its_own() {
        let mut demand = record("hook");
        demand.schedule.cron = None;
        demand.schedule.timezone = None;
        assert_eq!(timing(&demand.schedule), ON_DEMAND);
        assert!(row_label(&demand).starts_with("on demand hook · "));
        let mut manager = Manager::new(demand.schedule, true, Path::new("/unused"));
        assert_eq!(manager.fields[1], "on demand");
        assert_eq!(split_timing(" On Demand "), (None, None, None));
        let draft = manager.draft();
        assert!(draft.cron.is_none() && draft.at.is_none());
        manager.fields[1] = "on demand".into();
        manager.save();
        assert!(manager.pending.is_some(), "saved");
    }

    #[test]
    fn a_saved_schedule_missing_from_the_snapshot_selects_nothing() {
        let records = vec![record("a-existing")];
        let mut manager = Manager::new(record("b-saved").schedule, true, Path::new("/unused"));
        assert!(manager.current(&records).is_none());
        // Its letters must not act on another schedule meanwhile.
        let keys = Keys::default();
        manager.key(
            KeyEvent::new(KeyCode::Char('d'), KeyModifiers::empty()),
            &keys,
            &records,
            true,
        );
        assert!(!matches!(manager.page, Page::Confirm(..)));
        manager.id = None;
        assert_eq!(manager.current(&records).unwrap().schedule.id, "a-existing");
    }
}
