//! Keyboard-only schedule manager. Backend requests never run on the input thread.
use crate::{
    keys::{Action, Keys},
    scheduling::{self, Command, Record, Schedule},
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    prelude::*,
    widgets::{Block, Borders, Clear, Paragraph},
};
use std::{path::Path, sync::mpsc, time::Instant};

const FIELDS: [&str; 9] = [
    "ID",
    "Timing (cron [IANA zone]/at RFC3339)",
    "Provider",
    "Mode (existing/new)",
    "Exact session ID",
    "Session file (optional)",
    "Working directory",
    "Project (tmux_session)",
    "Prompt",
];
const MENU: [&str; 12] = [
    "Edit schedule",
    "Create schedule",
    "History",
    "Enable",
    "Pause",
    "Acknowledge recovery + enable",
    "Delete",
    "Run now",
    "Start worker",
    "Stop worker",
    "Worker status",
    "Back",
];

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
}

enum Page {
    Menu,
    Edit,
    Confirm(Confirmation, String),
    Output(String),
}
pub(crate) struct Manager {
    page: Page,
    selected: usize,
    fields: Vec<String>,
    id: Option<String>,
    saved: Option<Vec<String>>,
    record: Option<Schedule>,
    message: String,
    pending: Option<mpsc::Receiver<Result<serde_json::Value, String>>>,
    saving: bool,
    scroll: usize,
    refresh_after: Instant,
}
impl Manager {
    pub(crate) fn new(seed: Schedule, existing: bool) -> Self {
        let record = existing.then(|| seed.clone());
        let fields = vec![
            seed.id.clone(),
            seed.at.map(|at| format!("at {at}")).unwrap_or_else(|| {
                let cron = seed.cron.unwrap_or_default();
                match seed.timezone {
                    Some(zone) => format!("{cron} {zone}"),
                    None => cron,
                }
            }),
            seed.provider,
            if seed.session_id.is_some() {
                "existing".into()
            } else {
                "new".into()
            },
            seed.session_id.unwrap_or_default(),
            seed.session_file.unwrap_or_default(),
            seed.cwd,
            seed.tmux_session,
            seed.prompt,
        ];
        Self {
            page: if existing { Page::Menu } else { Page::Edit },
            selected: 0,
            record,
            saved: existing.then(|| fields.clone()),
            fields,
            id: existing.then_some(seed.id),
            message: String::new(),
            pending: None,
            saving: false,
            scroll: 0,
            refresh_after: Instant::now(),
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

    fn send(&mut self, socket: &Path, command: Command) {
        let socket = socket.to_owned();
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
        std::thread::spawn(move || {
            let result = if let Some(expected) = expected {
                scheduling::request_confirmed(&socket, command, &expected)
            } else {
                scheduling::request(&socket, command)
            };
            let _ = tx.send(result.map_err(|e| e.to_string()));
        });
    }
    pub(crate) fn refresh(&mut self, records: &[Record], observed_at: Instant) {
        if observed_at <= self.refresh_after
            || !matches!(self.page, Page::Menu)
            || self.pending.is_some()
        {
            return;
        }
        let Some(record) = self
            .id
            .as_ref()
            .and_then(|id| records.iter().find(|r| &r.schedule.id == id))
        else {
            return;
        };
        if self.record.as_ref() == Some(&record.schedule) {
            return;
        }
        let fresh = Self::new(record.schedule.clone(), true);
        self.record = fresh.record;
        self.fields = fresh.fields;
        self.saved = fresh.saved;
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
        match result {
            Ok(value) => {
                if let Ok(schedule) = serde_json::from_value::<Schedule>(
                    value.get("schedule").unwrap_or(&value).clone(),
                ) {
                    self.record = Some(schedule);
                }
                self.message = "Request completed".into();
                if self.saving {
                    self.id = Some(self.fields[0].clone());
                    self.saved = Some(self.fields.clone());
                    self.page = Page::Menu;
                    self.selected = 0;
                } else {
                    self.page = Page::Output(
                        serde_json::to_string_pretty(&value).unwrap_or_else(|e| e.to_string()),
                    );
                    self.scroll = 0;
                }
                if value.get("removed").is_some() {
                    self.id = None;
                    self.saved = None;
                }
            }
            Err(error) => self.message = error,
        }
        self.saving = false;
    }
    fn save(&mut self, socket: &Path) {
        let f = &self.fields;
        if !matches!(f[3].as_str(), "existing" | "new") {
            self.message = "Mode must be existing or new".into();
            return;
        }
        if f[3] == "existing" && f[4].trim().is_empty() {
            self.message = "Existing mode requires an exact conversation ID".into();
            return;
        }
        if f[3] == "new" && (!f[4].is_empty() || !f[5].is_empty()) {
            self.message = "New mode requires empty session ID and session file".into();
            return;
        }
        if [0, 1, 2, 6, 7, 8].iter().any(|i| f[*i].trim().is_empty()) {
            self.message = "ID, timing, provider, cwd, tmux name and prompt are required".into();
            return;
        }
        let id = f[0].clone();
        let timing = f[1].trim();
        // A sixth word after the five cron fields names its time zone.
        let (cron, at, timezone) = if let Some(at) = timing.strip_prefix("at ") {
            (None, Some(at.trim().to_owned()), None)
        } else {
            let words: Vec<_> = timing.split_whitespace().collect();
            match words.split_at_checked(5) {
                Some((fields, [zone])) => (Some(fields.join(" ")), None, Some((*zone).to_owned())),
                _ => (Some(timing.to_owned()), None, None),
            }
        };
        let provider = f[2].clone();
        let new = f[3] == "new";
        let session_id = (!new).then(|| f[4].clone());
        let session_file = (!f[5].is_empty()).then(|| f[5].clone());
        let cwd = f[6].clone().into();
        let tmux_session = f[7].clone();
        let prompt = f[8].clone();
        let command = if self.id.is_some() {
            Command::Update {
                id,
                cron,
                at,
                timezone,
                provider: Some(provider),
                new,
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
                timezone,
                provider: Some(provider),
                new,
                session_id,
                session_file,
                cwd,
                tmux_session,
                prompt,
            }
        };
        self.saving = true;
        self.send(socket, command);
    }
    pub(crate) fn paste(&mut self, text: &str) {
        if matches!(self.page, Page::Edit)
            && self.pending.is_none()
            && !(self.selected == 0 && self.id.is_some())
        {
            let prompt = self.selected == 8;
            if text
                .chars()
                .any(|c| c.is_control() && !(prompt && matches!(c, '\n' | '\t')))
            {
                self.message = "Paste contains unsupported control characters".into();
                return;
            }
            self.fields[self.selected].push_str(text);
        }
    }
    pub(crate) fn key(&mut self, key: KeyEvent, keys: &Keys, socket: &Path) -> bool {
        if self.pending.is_some() {
            return false;
        }
        let action = keys.action(key);
        if matches!(self.page, Page::Edit) {
            // Printable keys are always text here, even when rebound to commands.
            if let KeyCode::Char(c) = key.code
                && !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            {
                self.paste(&c.to_string());
                return false;
            }
            match action {
                Some(Action::Cancel) => {
                    if let Some(saved) = &self.saved {
                        self.fields.clone_from(saved);
                        self.id = Some(saved[0].clone());
                    } else {
                        self.id = None;
                    }
                    self.page = Page::Menu;
                    self.selected = 0;
                    self.message.clear();
                }
                Some(Action::NextProject | Action::Down) => {
                    self.selected = (self.selected + 1) % FIELDS.len()
                }
                Some(Action::PreviousProject | Action::Up) => {
                    self.selected = (self.selected + FIELDS.len() - 1) % FIELDS.len()
                }
                Some(Action::Backspace) if !(self.selected == 0 && self.id.is_some()) => {
                    self.fields[self.selected].pop();
                }
                Some(Action::Confirm) => self.save(socket),
                _ => {}
            }
            return false;
        }
        if action == Some(Action::Cancel) {
            if matches!(self.page, Page::Menu) {
                return true;
            }
            self.page = Page::Menu;
            self.selected = 0;
            return false;
        }
        if matches!(self.page, Page::Output(_)) {
            match action {
                Some(Action::Down | Action::PageDown) => {
                    self.scroll = self.scroll.saturating_add(1)
                }
                Some(Action::Up | Action::PageUp) => self.scroll = self.scroll.saturating_sub(1),
                Some(Action::Confirm) => {
                    self.page = Page::Menu;
                    self.selected = 0;
                }
                _ => {}
            }
            return false;
        }
        if matches!(self.page, Page::Confirm(..)) {
            match action {
                Some(Action::Down | Action::PageDown) => {
                    self.scroll = self.scroll.saturating_add(1)
                }
                Some(Action::Up | Action::PageUp) => self.scroll = self.scroll.saturating_sub(1),
                _ => {}
            }
            if action == Some(Action::Confirm)
                && let Page::Confirm(command, _) = std::mem::replace(&mut self.page, Page::Menu)
            {
                self.send(socket, command.command());
            }
            return false;
        }
        match action {
            Some(Action::First) => self.selected = 0,
            Some(Action::Last) => self.selected = MENU.len() - 1,
            Some(Action::Down | Action::NextProject) => {
                self.selected = (self.selected + 1) % MENU.len()
            }
            Some(Action::Up | Action::PreviousProject) => {
                self.selected = (self.selected + MENU.len() - 1) % MENU.len()
            }
            Some(Action::Confirm) => {
                self.scroll = 0;
                let id = self.id.clone();
                if matches!(self.selected, 5..=7)
                    && let Some(record) = &self.record
                {
                    self.fields = Self::new(record.clone(), true).fields;
                }
                if matches!(self.selected, 0 | 3..=7) && id.is_none() {
                    self.message = "Select or create a schedule first".into();
                    return false;
                }
                let command = match self.selected {
                    0 => {
                        self.page = Page::Edit;
                        self.selected = 0;
                        return false;
                    }
                    1 => {
                        self.id = None;
                        self.fields[0].clear();
                        self.page = Page::Edit;
                        self.selected = 0;
                        return false;
                    }
                    2 => Command::History { id },
                    3 => Command::Enable {
                        id: id.unwrap(),
                        acknowledge_uncertain: false,
                    },
                    4 => Command::Disable { id: id.unwrap() },
                    5 => {
                        self.page = Page::Confirm(
                            Confirmation::Recover(id.clone().unwrap()),
                            format!(
                                "Acknowledge uncertain occurrence for {} and enable future runs? Reconcile previous delivery first; no replay. A consumed one-off stays disabled.\n{}",
                                id.unwrap(),
                                self.target_description()
                            ),
                        );
                        return false;
                    }
                    6 => {
                        self.page = Page::Confirm(
                            Confirmation::Remove(id.clone().unwrap()),
                            format!(
                                "Delete schedule {}? History is retained.\n{}",
                                id.unwrap(),
                                self.target_description()
                            ),
                        );
                        return false;
                    }
                    7 => {
                        self.page = Page::Confirm(
                            Confirmation::RunNow(id.clone().unwrap()),
                            format!(
                                "Dispatch {} NOW, even if paused? A one-off is consumed; it will not run again automatically.\n{}",
                                id.unwrap(),
                                self.target_description()
                            ),
                        );
                        return false;
                    }
                    8 => {
                        self.page = Page::Confirm(
                            Confirmation::Start,
                            format!(
                                "Start worker for {}? All enabled schedules on this socket may dispatch, including overdue unclaimed one-offs.",
                                socket.display()
                            ),
                        );
                        return false;
                    }
                    9 => {
                        self.page = Page::Confirm(
                            Confirmation::Stop,
                            format!(
                                "Stop worker for {}? This does not cancel an in-flight dispatch.",
                                socket.display()
                            ),
                        );
                        return false;
                    }
                    10 => Command::Status,
                    _ => return true,
                };
                self.send(socket, command);
            }
            _ => {}
        }
        false
    }
    fn target_description(&self) -> String {
        format!(
            "Provider {}, mode {}, exact ID {}, session file {}, tmux {}, cwd {}, prompt: {}",
            self.fields[2],
            self.fields[3],
            self.fields[4],
            self.fields[5],
            self.fields[7],
            self.fields[6],
            self.fields[8]
        )
    }
    pub(crate) fn draw(&self, frame: &mut Frame, keys: &Keys, running: bool, records: &[Record]) {
        let area = frame.area();
        frame.render_widget(Clear, area);
        let block = Block::default()
            .borders(Borders::ALL)
            .style(
                Style::default()
                    .bg(Color::Rgb(24, 24, 37))
                    .fg(Color::Rgb(205, 214, 244)),
            )
            .title(format!(
                " Schedule {} · worker {} ",
                self.fields[3],
                if running { "running" } else { "stopped" }
            ));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let regions = Layout::vertical([
            Constraint::Min(1),
            Constraint::Length(2),
            Constraint::Length(2),
        ])
        .split(inner);
        let timing_help = if matches!(self.page, Page::Edit) && self.selected == 1 {
            " · at needs Z/offset, no fractions"
        } else {
            ""
        };
        let help = format!(
            "{} save/open · {} cancel{}\n{} fields · {}/{} scroll",
            keys.label(Action::Confirm),
            keys.label(Action::Cancel),
            timing_help,
            keys.label(Action::NextProject),
            keys.label(Action::Up),
            keys.label(Action::Down)
        );
        frame.render_widget(Paragraph::new(help), regions[2]);
        let message = if self.message.is_empty() {
            self.id
                .as_ref()
                .and_then(|id| records.iter().find(|r| &r.schedule.id == id))
                .map(row_label)
                .unwrap_or_else(|| "New schedules are enabled; worker start is separate.".into())
        } else {
            self.message.clone()
        };
        frame.render_widget(
            Paragraph::new(message)
                .style(Style::default().fg(Color::Yellow))
                .wrap(ratatui::widgets::Wrap { trim: false }),
            regions[1],
        );
        match &self.page {
            Page::Edit | Page::Menu => {
                let count = if matches!(self.page, Page::Edit) {
                    FIELDS.len()
                } else {
                    MENU.len()
                };
                let height = usize::from(regions[0].height).max(1);
                let offset = self.selected.saturating_sub(height - 1);
                for index in offset..count.min(offset + height) {
                    let active = index == self.selected;
                    let text = if matches!(self.page, Page::Edit) {
                        let label =
                            format!("{}{}: ", if active { ">" } else { " " }, FIELDS[index]);
                        let available =
                            usize::from(regions[0].width).saturating_sub(label.chars().count() + 1);
                        let displayed = display_field(&self.fields[index]);
                        let value = if active {
                            tail_fitting(&displayed, available)
                        } else {
                            &displayed
                        };
                        format!("{label}{value}{}", if active { "▏" } else { "" })
                    } else {
                        format!("{}{}", if active { "> " } else { "  " }, MENU[index])
                    };
                    frame.render_widget(
                        Paragraph::new(text).style(if active {
                            Style::default().fg(Color::Cyan).bold()
                        } else {
                            Style::default()
                        }),
                        Rect::new(
                            regions[0].x,
                            regions[0].y + (index - offset) as u16,
                            regions[0].width,
                            1,
                        ),
                    );
                }
            }
            Page::Confirm(_, text) | Page::Output(text) => {
                let paragraph =
                    Paragraph::new(text.as_str()).wrap(ratatui::widgets::Wrap { trim: false });
                let max = paragraph
                    .line_count(regions[0].width)
                    .saturating_sub(usize::from(regions[0].height));
                let scroll = self.scroll.min(max).min(u16::MAX as usize) as u16;
                frame.render_widget(paragraph.scroll((scroll, 0)), regions[0]);
            }
        }
    }
}
fn display_field(value: &str) -> std::borrow::Cow<'_, str> {
    if !value.contains(['\n', '\t']) {
        return std::borrow::Cow::Borrowed(value);
    }
    let mut displayed = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '\n' => displayed.push_str("\\n"),
            '\t' => displayed.push_str("\\t"),
            _ => displayed.push(character),
        }
    }
    std::borrow::Cow::Owned(displayed)
}

fn tail_fitting(text: &str, width: usize) -> &str {
    let mut used = 0;
    let mut start = text.len();
    let mut bytes = [0; 4];
    for (index, character) in text.char_indices().rev() {
        let columns = Span::raw(&*character.encode_utf8(&mut bytes)).width();
        if used + columns > width {
            break;
        }
        used += columns;
        start = index;
    }
    &text[start..]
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

pub(crate) fn row_label(record: &Record) -> String {
    format!(
        "{} {} · {}{} · {} · {}",
        if record.schedule.at.is_some() {
            "once"
        } else {
            "cron"
        },
        record.schedule.id,
        record
            .schedule
            .at
            .as_deref()
            .or(record.schedule.cron.as_deref())
            .unwrap_or("invalid timing"),
        if record.schedule.at.is_some() {
            String::new()
        } else {
            format!(" {}", record.schedule.timezone.as_deref().unwrap_or("UTC"))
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
                cwd: "/tmp".into(),
                tmux_session: "project".into(),
                prompt: "Original prompt".into(),
                hub: None,
            },
            created_minute: 0,
            last_claimed_minute: None,
            last_claimed_at: None,
            last_outcome: None,
            recovery_needed: false,
        };
        let mut manager = Manager::new(record.schedule.clone(), true);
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
}
