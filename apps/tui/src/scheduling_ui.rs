//! Schedules: a grouped list with details and recent runs, an action menu, and
//! the editor. Backend requests never run on the input thread.
use crate::{
    dialog::{self, BLUE, FG, GREEN, MUTED, RED, SURFACE, YELLOW},
    keys::{Action, Keys},
};
use chrono::{DateTime, Local, Utc};
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    prelude::*,
    widgets::{Block, Borders, Paragraph, Wrap},
};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::mpsc,
    time::Instant,
};
use vendetta_protocol::rpc::schedules as rpc;
use vendetta_schedule::{self as scheduling, Record, Run, Schedule};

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

/// What the schedules screen asks the worker.
#[derive(Debug)]
enum Command {
    Add(rpc::ScheduleConfig),
    Update(rpc::ScheduleConfig),
    Enable {
        id: String,
        acknowledge_uncertain: bool,
    },
    Disable {
        id: String,
    },
    Remove {
        id: String,
    },
    RunNow {
        id: String,
    },
    Start,
    Stop,
}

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
    } else if vendetta_schedule::finished(record, now) {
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
    let (method, mut params) = match command {
        Command::Add(config) => typed(rpc::CreateSchedule(config))?,
        Command::Update(config) => typed(rpc::UpdateSchedule(config))?,
        Command::Enable {
            id,
            acknowledge_uncertain,
        } => typed(rpc::EnableSchedule {
            id,
            acknowledge_uncertain,
            expected: None,
        })?,
        Command::Disable { id } => typed(rpc::DisableSchedule { id, expected: None })?,
        Command::Remove { id } => typed(rpc::DeleteSchedule { id, expected: None })?,
        Command::RunNow { id } => typed(rpc::RunSchedule { id, expected: None })?,
        Command::Start => typed(rpc::StartScheduler {})?,
        Command::Stop => typed(rpc::StopScheduler {})?,
    };
    if let Some(expected) = expected {
        params["expected"] = serde_json::to_value(expected)?;
    }
    Ok((method, params))
}

/// A typed request as its method and arguments.
fn typed<R: vendetta_protocol::rpc::Request>(request: R) -> anyhow::Result<(&'static str, Value)> {
    Ok((R::METHOD, request.params()?))
}

/// A run status in words, as the apps word it, and its colour; a sent prompt
/// is not the agent finishing the work.
fn run_label(status: &str) -> (String, Color) {
    let color = match status {
        "succeeded" | "submitted" => GREEN,
        "failed" => RED,
        "uncertain" => YELLOW,
        "suppressed" | "" => MUTED,
        _ => FG,
    };
    match status {
        "" => ("Unknown".into(), color),
        status => (vendetta_kit::schedules::run_label(status), color),
    }
}

/// A five-field cron in words, as the apps word it; an uncommon one as cron.
pub(crate) fn cron_words(cron: &str) -> String {
    match vendetta_kit::files::cron_words(cron) {
        words if words == "On cron" => format!("cron {cron}"),
        words => words,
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
    let words = cron_words(cron);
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
    /// `?`: the keys, over the list.
    help: bool,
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
            blank[1] = match seed.timezone.clone().or_else(vendetta_schedule::local_zone) {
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
            help: false,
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
                    | Command::Update(_)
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

    /// The project and place an opened schedule runs in, kept as it is
    /// saved: its form has no folder or project of its own.
    fn placement(&self) -> Option<&vendetta_schedule::Placement> {
        self.id.as_ref()?;
        self.record.as_ref()?.placement.as_ref()
    }

    /// What keeps the form from saving, and the field to fix it in.
    fn validate(&self) -> Result<(), (usize, String)> {
        let f = &self.fields;
        let placed = self.placement().is_some();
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
        let reusable = target_providers("reuse");
        if f[3] == "reuse" && !reusable.contains(&f[2]) {
            let names: Vec<String> = reusable
                .iter()
                .map(|id| crate::harnesses::name(id))
                .collect();
            return Err((
                2,
                format!("The same agent each time needs {}", names.join(", ")),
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
            if f[index].trim().is_empty() && !(placed && matches!(index, 6 | 7)) {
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
        let placement = self.placement().cloned();
        let (cwd, tmux_session) = match placement {
            Some(_) => (PathBuf::new(), String::new()),
            None => (cwd, tmux_session),
        };
        let (project_id, place, subdir, on_host) = match placement {
            Some(placement) => (
                Some(placement.project_id),
                placement.place,
                placement.subdir,
                placement.on_host,
            ),
            None => (None, None, None, None),
        };
        let command = if self.id.is_some() {
            Command::Update(rpc::ScheduleConfig {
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
                project_id: project_id.clone(),
                place: place.clone(),
                subdir: subdir.clone(),
                on_host: on_host.clone(),
                expected: None,
            })
        } else {
            Command::Add(rpc::ScheduleConfig {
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
                project_id,
                place,
                subdir,
                on_host,
                expected: None,
            })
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
                let choices = target_providers(&self.fields[3]);
                let count = choices.len();
                if count == 0 {
                    return;
                }
                let next = match choices.iter().position(|p| *p == self.fields[2]) {
                    Some(i) if backwards => crate::select::previous(i, count),
                    Some(i) => crate::select::next(i, count),
                    None => 0,
                };
                self.fields[2].clone_from(&choices[next]);
            }
            3 => {
                let count = MODES.len();
                let next = match MODES.iter().position(|mode| *mode == self.fields[3]) {
                    Some(i) if backwards => crate::select::previous(i, count),
                    Some(i) => crate::select::next(i, count),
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
                } else if !record.recovery_needed && !vendetta_schedule::completed(record) {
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
        let action = keys.action(key);
        if self.help {
            if matches!(action, Some(Action::Help | Action::Cancel | Action::Quit)) {
                self.help = false;
            }
            return false;
        }
        if self.pending.is_some() {
            return false;
        }
        let plain = crate::keys::plain(&key);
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
                        self.selected = visible[crate::select::next(position, visible.len())]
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
                    Some(Action::Help) => {
                        self.help = true;
                        return false;
                    }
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
                    run_label(&outcome.status).0,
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
                None if vendetta_schedule::completed(record) => "already ran".into(),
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
        lines.push(fact("Provider", crate::harnesses::name(&schedule.provider)));
        match &schedule.placement {
            Some(placement) => {
                lines.push(fact("Project", placement.project_id.clone()));
                lines.push(fact(
                    "Place",
                    placement
                        .place
                        .clone()
                        .unwrap_or_else(|| "its default".into()),
                ));
                if let Some(on_host) = &placement.on_host {
                    lines.push(fact("Host", on_host.clone()));
                }
                if let Some(subdir) = &placement.subdir {
                    lines.push(fact("Folder", subdir.clone()));
                }
            }
            None => {
                lines.push(fact("Project", schedule.tmux_session.clone()));
                // Home as ~, as the tree and the editor write it.
                lines.push(fact(
                    "Folder",
                    dialog::short_path(&schedule.cwd, usize::MAX),
                ));
            }
        }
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
                .map(|o| run_label(&o.status).0)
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
                2 => crate::harnesses::name(value),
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
                        target: None,
                    };
                    match scheduling::next_run(&draft, Utc::now()) {
                        Some(next) => Ok(format!(
                            "{} ({}) · next {}",
                            cron_words(&cron),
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
        let choices = keys.pair(Action::Collapse, Action::Expand);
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
            placement: None,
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
        hints.push((keys.label(Action::Help), "keys"));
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
        if self.help {
            let mut rows: Vec<(String, String)> = vec![
                (keys.pair(Action::Up, Action::Down), "Move".into()),
                (
                    keys.pair(Action::PageUp, Action::PageDown),
                    "Move by ten".into(),
                ),
                (
                    keys.pair(Action::First, Action::Last),
                    "First / last schedule".into(),
                ),
                (
                    keys.label(Action::Confirm),
                    "All of the schedule's actions".into(),
                ),
            ];
            rows.extend(
                self.actions(record, running)
                    .into_iter()
                    .map(|item| (item.key.to_string(), item.label.to_owned())),
            );
            rows.push((keys.label(Action::Help), "Keys / return".into()));
            rows.push((keys.label(Action::Cancel), "Close".into()));
            dialog::keys_overlay(frame, "Schedule keys", &rows, "");
        }
    }
}

/// Marks a schedule a project's `vendetta.toml` declares.
pub(crate) const FILE_MARK: &str = "≡";

/// Where a file schedule comes from, and how to change it.
pub(crate) fn file_note(source: &scheduling::Source) -> String {
    format!(
        "From {}/vendetta.toml ({}): edit the file to change or remove it; pause and run now stay here.",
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
        } else if vendetta_schedule::completed(record) {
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

impl crate::ui::Screen for Manager {
    fn poll(&mut self) {
        Manager::poll(self);
    }

    fn busy(&self) -> bool {
        Manager::busy(self)
    }

    /// Abort leaves the chooser unless a change is still out.
    fn key(
        &mut self,
        key: KeyEvent,
        context: &crate::ui::ScreenContext,
        _hosts: &crate::terminal::Terminals,
    ) -> crate::ui::Keyed {
        if context.keys.action(key) == Some(Action::Abort) && !Manager::busy(self) {
            crate::ui::Keyed::Quit
        } else if Manager::key(
            self,
            key,
            context.keys,
            context.schedules,
            context.scheduler_running,
        ) {
            crate::ui::Keyed::Close
        } else {
            crate::ui::Keyed::Stay
        }
    }

    fn paste(&mut self, text: &str) {
        Manager::paste(self, text);
    }

    fn draw(&self, frame: &mut Frame, context: &crate::ui::ScreenContext) {
        Manager::draw(
            self,
            frame,
            context.keys,
            context.scheduler_running,
            context.schedules,
            context.runs,
        );
    }
}

/// The providers a schedule's target can name, as the kit says for the
/// apps; resuming one conversation is the kit's `session`.
fn target_providers(mode: &str) -> Vec<String> {
    let listed = crate::harnesses::with(serde_json::to_string).unwrap_or_default();
    let target = if mode == "existing" { "session" } else { mode };
    vendetta_kit::schedules::target_providers(&vendetta_kit::harnesses::read(&listed), target)
}

#[cfg(test)]
mod tests;
