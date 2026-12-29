//! Schedule editor state, validation, saving, and modal rendering.

use super::format::{
    Command, ON_DEMAND, ON_DEMAND_TEXT, cron_words, split_timing, target_providers, when,
};
use super::{Manager, Page};
use crate::{
    dialog::{self, FG, GREEN, MUTED, YELLOW},
    keys::{Action, Keys},
};
use chrono::Utc;
use ratatui::{
    prelude::*,
    widgets::{Paragraph, Wrap},
};
use std::path::PathBuf;
use vendetta_protocol::rpc::schedules as rpc;
use vendetta_schedule::{self as scheduling, Record, Schedule};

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
const REUSE_MODE: &str = "Same agent each time";
const RESUME_MODE: &str = "Resume one conversation";
/// The Conversation field's choices, in the order Right cycles them.
const MODES: [&str; 3] = ["new", "reuse", "existing"];

impl Manager {
    pub(super) fn fields_of(seed: &Schedule) -> Vec<String> {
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

    /// The project and place an opened schedule runs in, kept as it is
    /// saved: its form has no folder or project of its own.
    fn placement(&self) -> Option<&vendetta_schedule::Placement> {
        self.id.as_ref()?;
        self.record.as_ref()?.placement.as_ref()
    }

    /// What keeps the form from saving, and the field to fix it in.
    pub(super) fn validate(&self) -> Result<(), (usize, String)> {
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

    pub(super) fn save(&mut self) {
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
            let headless = if session_id.is_some() {
                None
            } else {
                self.record.as_ref().and_then(|record| record.headless)
            };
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
                headless,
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
                headless: None,
                expected: None,
            })
        };
        self.saving = true;
        self.send(command);
    }

    /// The editor's fields in order, with session fields only for resuming one
    /// conversation.
    pub(super) fn visible(&self) -> Vec<usize> {
        (0..FIELDS.len())
            .filter(|i| self.fields[3] == "existing" || !matches!(i, 4 | 5))
            .collect()
    }

    pub(super) fn locked(&self, field: usize) -> bool {
        field == 0 && self.id.is_some()
    }

    pub(super) fn choice(field: usize) -> bool {
        matches!(field, 2 | 3)
    }

    pub(super) fn cycle(&mut self, backwards: bool) {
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

    pub(super) fn draw_edit(&self, frame: &mut Frame, keys: &Keys) {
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
            let block =
                crate::dialog::plain_box(Line::styled(" Prompt ", Style::default().fg(MUTED)));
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
    pub(super) fn draft(&self) -> Schedule {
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
            headless: None,
            placement: None,
        }
    }
}
