//! Schedules: a grouped list with details and recent runs, an action menu, and
//! the editor. Backend requests never run on the input thread.

mod draw;
mod editor;
mod format;
mod runs;

pub(crate) use format::{cron_words, row_label};

use crate::{
    dialog,
    keys::{Action, Keys},
};
use chrono::Utc;
use crossterm::event::{KeyCode, KeyEvent};
use format::{Command, Confirmation, ordered, run_label, tool};
use ratatui::Frame;
use std::{
    path::{Path, PathBuf},
    sync::mpsc,
    time::Instant,
};
use vendetta_schedule::{Record, Schedule};

#[cfg(test)]
use format::{ON_DEMAND, split_timing, timing};
#[cfg(test)]
use vendetta_protocol::rpc::schedules as rpc;
#[cfg(test)]
use vendetta_schedule as scheduling;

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
    /// The selected schedule's past runs, every worker's.
    runs: runs::Runs,
    socket: PathBuf,
    /// `?`: the keys, over the list.
    help: bool,
}

impl Manager {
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
        let runs = match existing {
            true => runs::Runs::of(&seed.id),
            false => runs::Runs::default(),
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
            runs,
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
        self.runs.want(record);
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
        if let Some(record) = self.current(records) {
            self.runs.want(record);
        }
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
        self.runs.poll(&self.socket);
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

#[cfg(test)]
mod tests;
