//! Drawing chooser overlays: help, jump switcher, rename prompt, and modal frames.

use super::*;

impl App {
    /// The confirmations and name prompt that show over both the tree and
    /// the overview: closing, stopping, and naming.
    pub(in crate::ui) fn draw_mode_overlay(&mut self, frame: &mut Frame) {
        match &self.mode {
            Mode::Kill {
                deletion,
                elsewhere,
                ..
            } => {
                let (deletion, elsewhere) = (deletion.clone(), elsewhere.len());
                self.draw_deletion(frame, &deletion, elsewhere);
            }
            Mode::Stop(targets) => {
                let targets = targets.clone();
                self.draw_stop(frame, &targets);
            }
            Mode::Restart {
                target,
                force,
                headless,
            } => {
                let (target, force, headless) = (target.clone(), *force, *headless);
                self.draw_restart(frame, &target, force, headless);
            }
            Mode::Name { .. } => self.draw_name(frame),
            Mode::Peek(_) => self.draw_peek(frame),
            Mode::Approve(_) => self.draw_approve(frame),
            _ => {}
        }
    }

    pub(in crate::ui) fn overlay_width(&self, area: Rect, max_width: u16) -> u16 {
        if self.config.compact.active(area.width, area.height) {
            area.width.min(max_width)
        } else {
            area.width.saturating_sub(4).min(max_width)
        }
    }

    /// Whether [`Self::overlay`] shows all of `lines` at once.
    pub(in crate::ui) fn overlay_fits(&self, area: Rect, lines: &[Line], max_width: u16) -> bool {
        let compact = self.config.compact.active(area.width, area.height);
        let width = self.overlay_width(area, max_width).saturating_sub(2);
        let rows = Paragraph::new(lines.to_vec())
            .wrap(Wrap { trim: false })
            .line_count(width);
        rows + 2 <= usize::from(area.height.saturating_sub(if compact { 0 } else { 2 }))
    }

    pub(in crate::ui) fn help_text(&self, area: Rect, legend: &str) -> Text<'static> {
        let inner = usize::from(self.overlay_width(area, 140).saturating_sub(4));
        let sections = self.config.keys.sections();
        let key_width = sections
            .iter()
            .flat_map(|(_, rows)| rows.iter().map(|(key, _)| Span::raw(key.as_str()).width()))
            .max()
            .unwrap_or(0)
            .min(16);
        let two = inner >= 90;
        let column = if two { (inner - 3) / 2 } else { inner };
        let aligned = column >= key_width + 14;
        let render = |(title, rows): &(&str, Vec<(String, &str)>)| {
            let mut lines = vec![Line::styled(
                title.to_uppercase(),
                Style::default().fg(SECTION),
            )];
            for (key, description) in rows {
                if !aligned {
                    lines.push(Line::from(vec![
                        Span::styled(key.clone(), Style::default().fg(BLUE)),
                        Span::styled(format!("  {description}"), Style::default().fg(FG)),
                    ]));
                    continue;
                }
                // Wrap descriptions inside their column, under the description.
                let room = column - key_width - 2;
                let mut chunks = vec![String::new()];
                for word in description.split(' ') {
                    let last = chunks.last_mut().unwrap();
                    if !last.is_empty() && Span::raw(last.as_str()).width() + 1 + word.len() > room
                    {
                        chunks.push(word.to_owned());
                    } else {
                        if !last.is_empty() {
                            last.push(' ');
                        }
                        last.push_str(word);
                    }
                }
                for (index, chunk) in chunks.into_iter().enumerate() {
                    let key = if index == 0 { key.as_str() } else { "" };
                    let pad = key_width.saturating_sub(Span::raw(key).width());
                    lines.push(Line::from(vec![
                        Span::styled(
                            format!("{key}{}", " ".repeat(pad)),
                            Style::default().fg(BLUE),
                        ),
                        Span::styled(format!("  {chunk}"), Style::default().fg(FG)),
                    ]));
                }
            }
            lines.push(Line::raw(""));
            lines
        };
        let mut lines: Vec<Line<'static>> = Vec::new();
        if two {
            let left: Vec<_> = [0, 1, 5]
                .iter()
                .filter_map(|i| sections.get(*i))
                .flat_map(render)
                .collect();
            let right: Vec<_> = [2, 3, 4]
                .iter()
                .filter_map(|i| sections.get(*i))
                .flat_map(render)
                .collect();
            for index in 0..left.len().max(right.len()) {
                let mut spans = left.get(index).cloned().unwrap_or_default().spans;
                let used: usize = spans.iter().map(Span::width).sum();
                spans.push(Span::raw(" ".repeat(column.saturating_sub(used) + 3)));
                spans.extend(right.get(index).cloned().unwrap_or_default().spans);
                lines.push(Line::from(spans));
            }
        } else {
            lines.extend(sections.iter().flat_map(render));
        }
        lines.extend(
            legend
                .lines()
                .map(|line| Line::styled(line.to_owned(), Style::default().fg(MUTED))),
        );
        Text::from(lines)
    }

    /// The jump dialog: what is typed, the entries it ranks, and its keys.
    pub(in crate::ui) fn draw_switcher(
        &mut self,
        frame: &mut Frame,
        switcher: &super::switcher::Switcher,
    ) {
        use crate::dialog::{BLUE, FG, MUTED as DIM, SURFACE};
        let shown = self.switcher_shown(&switcher.query);
        let area = frame.area();
        let compact = self.config.compact.active(area.width, area.height);
        let width = crate::dialog::width_for(area.width, 90);
        let list = (shown.len().max(1) as u16).min(
            area.height
                .saturating_sub(if compact { 4 } else { 10 })
                .max(1),
        );
        let inner = crate::dialog::modal(frame, "Jump to an agent or project", width, list + 4);
        let columns = usize::from(inner.width);
        let input = format!("{}█", switcher.query);
        let prompt = if switcher.query.is_empty() {
            Line::from(vec![
                Span::styled("█", Style::default().fg(FG)),
                Span::styled(" Agent or project", Style::default().fg(DIM)),
            ])
        } else {
            Line::styled(
                crate::dialog::tail(&input, columns).to_owned(),
                Style::default().fg(FG),
            )
        };
        frame.render_widget(
            Paragraph::new(prompt),
            Rect::new(inner.x, inner.y, inner.width, 1),
        );
        let rows = Rect::new(
            inner.x,
            inner.y + 1,
            inner.width,
            inner.height.saturating_sub(2),
        );
        let visible = usize::from(rows.height);
        let first = switcher.active.saturating_sub(visible.saturating_sub(1));
        let mut lines = Vec::new();
        if shown.is_empty() {
            lines.push(Line::styled(
                if switcher.query.is_empty() {
                    "Nothing to jump to yet."
                } else {
                    "Nothing matches."
                },
                Style::default().fg(DIM),
            ));
        }
        for (index, entry) in shown.iter().enumerate().skip(first).take(visible) {
            let (glyph, color) = match entry.shown {
                Some(shown) => (shown.icon(&self.icons), shown.color()),
                None if entry.exited => (self.icons.get(Icon::Exited), DIM),
                None => (self.icons.get(Icon::Collapsed), BLUE),
            };
            let place = if matches!(entry.goal, super::switcher::Goal::Project(_)) {
                "project".to_owned()
            } else if entry.exited {
                format!("{} · exited", entry.project)
            } else {
                entry.project.clone()
            };
            let room = columns.saturating_sub(crate::dialog::width(glyph) + 2);
            let place = crate::dialog::head(&clean(&place), room / 3);
            let title_room = room.saturating_sub(crate::dialog::width(&place) + 1);
            let title = crate::dialog::head(&clean(&entry.title), title_room);
            let gap =
                room.saturating_sub(crate::dialog::width(&title) + crate::dialog::width(&place));
            let line = Line::from(vec![
                Span::styled(format!("{glyph} "), Style::default().fg(color)),
                Span::styled(
                    title,
                    Style::default().fg(if entry.exited { DIM } else { FG }),
                ),
                Span::raw(" ".repeat(gap + 1)),
                Span::styled(place, Style::default().fg(DIM)),
            ]);
            lines.push(if index == switcher.active {
                line.style(Style::default().bg(SURFACE))
            } else {
                line
            });
        }
        frame.render_widget(Paragraph::new(lines), rows);
        let keys = &self.config.keys;
        let hint = crate::dialog::hints(&[
            (
                format!(
                    "{}/{}",
                    keys.first_label(Action::Up),
                    keys.first_label(Action::Down)
                ),
                "choose",
            ),
            (keys.label(Action::Confirm), "open"),
            (keys.label(Action::Cancel), "close"),
        ]);
        frame.render_widget(
            Paragraph::new(hint),
            Rect::new(
                inner.x,
                inner.y + inner.height.saturating_sub(1),
                inner.width,
                1,
            ),
        );
    }

    /// The agent's new name being typed, over the tree or the overview.
    pub(in crate::ui) fn draw_name(&mut self, frame: &mut Frame) {
        let Mode::Name { input, .. } = &self.mode else {
            return;
        };
        let text = format!(
            "{input}█\nEvery app shows this name; saved empty, the agent's own title returns.\n{} saves · {} clears · {} cancels",
            self.config.keys.label(Action::Confirm),
            self.config.keys.label(Action::ClearInput),
            self.config.keys.label(Action::Cancel)
        );
        self.overlay(frame, "Rename agent", text, 78);
    }

    pub(in crate::ui) fn overlay<'a>(
        &mut self,
        frame: &mut Frame,
        title: &str,
        content: impl Into<Text<'a>>,
        max_width: u16,
    ) {
        let area = frame.area();
        let compact = self.config.compact.active(area.width, area.height);
        let w = self.overlay_width(area, max_width);
        let paragraph = Paragraph::new(content).wrap(Wrap { trim: false });
        let lines = paragraph
            .line_count(w.saturating_sub(2))
            .min(u16::MAX as usize) as u16;
        let h = lines
            .saturating_add(2)
            .min(area.height.saturating_sub(if compact { 0 } else { 2 }));
        if matches!(self.mode, Mode::Help) {
            self.help_max_scroll = lines.saturating_sub(h.saturating_sub(2));
            self.help_scroll = self.help_scroll.min(self.help_max_scroll);
        }
        let rect = Rect::new(
            area.x + (area.width - w) / 2,
            area.y + (area.height - h) / 2,
            w,
            h,
        );
        // Help longer than the screen says how far it has been read.
        let position = (matches!(self.mode, Mode::Help) && self.help_max_scroll > 0).then(|| {
            let shown = (self.help_scroll + h.saturating_sub(2)).min(lines);
            let more = if self.help_scroll < self.help_max_scroll {
                format!("{} more · ", self.config.keys.label(Action::Down))
            } else {
                String::new()
            };
            Line::styled(
                format!(" {more}{shown}/{lines} "),
                Style::default().fg(MUTED),
            )
            .right_aligned()
        });
        crate::dialog::scrim(frame, rect);
        let mut block = Block::default()
            .borders(Borders::TOP | Borders::BOTTOM)
            .border_set(crate::dialog::BLANK)
            .padding(ratatui::widgets::Padding::horizontal(1))
            .title(Line::styled(
                format!(" {title} "),
                Style::default().fg(SECONDARY),
            ));
        if let Some(position) = position {
            block = block.title_bottom(position);
        }
        frame.render_widget(
            paragraph
                .scroll((
                    if matches!(self.mode, Mode::Help) {
                        self.help_scroll
                    } else {
                        0
                    },
                    0,
                ))
                .block(block)
                .style(Style::default().fg(FG).bg(RAISED))
                .wrap(Wrap { trim: false }),
            rect,
        );
    }
}
