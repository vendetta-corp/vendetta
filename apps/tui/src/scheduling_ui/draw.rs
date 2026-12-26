//! Rendering for the schedules list, detail pane, confirmations, and key help overlay.

use super::format::{FILE_MARK, Group, file_note, group, ordered, run_label, timing, when};
use super::{Manager, Page};
use crate::{
    dialog::{self, BLUE, FG, GREEN, MUTED, RED, SURFACE, YELLOW},
    keys::{Action, Keys},
};
use chrono::{DateTime, Utc};
use ratatui::{
    prelude::*,
    widgets::{Block, Borders, Paragraph, Wrap},
};
use vendetta_schedule::{self as scheduling, Record, Run};

impl Manager {
    fn details(&self, record: &Record, runs: &[Run], width: u16) -> Vec<Line<'static>> {
        let schedule = &record.schedule;
        let now = Utc::now();
        let mut lines = vec![Line::from(vec![
            Span::styled(schedule.id.clone(), Style::default().fg(FG)),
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
        lines.extend(self.runs.lines(&schedule.id, runs, usize::from(width)));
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
                .border_set(crate::dialog::BLANK)
        } else {
            Block::default()
                .borders(Borders::TOP)
                .border_set(crate::dialog::BLANK)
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
