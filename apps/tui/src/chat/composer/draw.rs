//! Rendering for the composer box, attachment chips, and slash/mention menus.

use super::{Composer, MENTIONS, MENU_ROWS, Mention};
use crate::chat::attach::Attachment;
use crate::chat::images::{self, Images};
use crate::chat::markdown::{clip, dim};
use crate::dialog::{BLUE, FG, SURFACE};
use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use unicode_width::UnicodeWidthStr;
use vendetta_kit::{commands, mentions};

impl Composer {
    /// The box's height at `width` for a chat `chat_height` rows tall: its
    /// rule, the quote replied to, and its text's rows, at most a third of
    /// the chat (three rows at least).
    pub(crate) fn height(&self, width: u16, chat_height: u16, images: &Images) -> u16 {
        // Full height leaves the chat its title and one row.
        if self.expanded {
            return chat_height.saturating_sub(3).max(3);
        }
        let rows = self.rows(usize::from(width.saturating_sub(2))).len() as u16;
        let chips = self.chip_lines(width, images).len() as u16;
        let wanted = 1 + u16::from(self.reply_to.is_some()) + rows.max(1);
        wanted.min((chat_height / 3).max(3)) + chips
    }

    /// The chips' key for their thumbnails.
    pub(crate) fn thumb_key(attachment: &Attachment) -> String {
        format!("file:{}", attachment.path.display())
    }

    /// The chips, a row each, a photo's thumbnail beside it where the
    /// terminal draws images.
    fn chip_lines(&self, width: u16, images: &Images) -> Vec<Line<'static>> {
        let width = usize::from(width);
        let mut lines = Vec::new();
        for (at, attachment) in self.attachments.iter().enumerate() {
            let picked = self.chip == Some(at);
            let style = if picked {
                Style::default().bg(SURFACE).fg(FG)
            } else {
                Style::default().fg(FG)
            };
            let thumb = images
                .placement(&Self::thumb_key(attachment))
                .map(images::rows)
                .unwrap_or_default();
            let lead = thumb.first().map_or(0, Line::width);
            let hint = if picked { "  Del removes" } else { "" };
            let room = width.saturating_sub(lead + 3 + hint.width());
            let mut first = thumb.first().cloned().unwrap_or_default().spans;
            if !first.is_empty() {
                first.push(Span::raw(" "));
            }
            first.push(Span::styled(format!("{} ", attachment.kind.glyph()), style));
            first.push(Span::styled(clip(&attachment.chip(), room), style));
            first.push(Span::styled(hint, dim()));
            lines.push(Line::from(first));
            lines.extend(thumb.into_iter().skip(1));
        }
        lines
    }

    /// The commands matching what is typed, best first, as indexes of `commands`.
    fn matches(&self, commands: &[(String, String)]) -> Vec<usize> {
        let Some(query) = self.query() else {
            return Vec::new();
        };
        let pairs: Vec<(&str, &str)> = commands
            .iter()
            .map(|(name, description)| (name.as_str(), description.as_str()))
            .collect();
        commands::matching(query, &pairs)
            .into_iter()
            .map(|(at, _)| at)
            .collect()
    }

    /// The box in `area`; where its cursor goes, for the caller to show
    /// only while the box has the keys.
    pub(crate) fn draw(
        &self,
        frame: &mut Frame,
        area: Rect,
        commands: &[(String, String)],
        loading: bool,
        mentionable: &[Mention],
        images: &Images,
    ) -> Option<Position> {
        let focused = self.focused.get();
        if area.width < 4 || area.height == 0 {
            return None;
        }
        let width = usize::from(area.width);
        let inner = width.saturating_sub(2);
        let rows = self.rows(inner);
        let chips = self.chip_lines(area.width, images);
        let head = 1 + chips.len() + usize::from(self.reply_to.is_some());
        // More rows than show: how many lines the text holds, on the rule.
        self.rule_words.set(0);
        let rule = if rows.len() > usize::from(area.height).saturating_sub(head) {
            let count = self.text.split('\n').count();
            let mut words = format!(
                "─ {count} {} · Alt+E {} ",
                if count == 1 { "line" } else { "lines" },
                if self.expanded {
                    "smaller"
                } else {
                    "full height"
                }
            );
            // The editor's key where it fits.
            if words.width() + "· Alt+Shift+E editor ".width() < width {
                words.push_str("· Alt+Shift+E editor ");
            }
            self.rule_words.set(words.width());
            let rest = width.saturating_sub(words.width());
            clip(&format!("{words}{}", "─".repeat(rest)), width)
        } else {
            "─".repeat(width)
        };
        let mut lines = vec![Line::styled(rule, dim())];
        lines.extend(chips);
        if let Some((_, quote)) = &self.reply_to {
            let lead = "↩ Replying to ";
            let cancel = " · Esc cancels";
            let first = quote.lines().next().unwrap_or("");
            let room = width.saturating_sub(lead.width() + 1);
            // The way out shows while the quote leaves it room.
            let (quote, cancel) = if first.width() + cancel.width() <= room {
                (first.to_owned(), cancel)
            } else {
                (clip(first, room), "")
            };
            lines.push(Line::from(vec![
                Span::styled(lead, Style::default().fg(BLUE)),
                Span::styled(quote, dim()),
                Span::styled(cancel, dim()),
            ]));
        }
        self.drawn_width.set(Some(inner));
        let (cursor_row, cursor_column) = rows
            .iter()
            .enumerate()
            .rfind(|(_, row)| row.start <= self.cursor)
            .map_or((0, 0), |(at, row)| {
                let end = self.cursor.min(row.end);
                (at, self.text[row.start..end].width())
            });
        let room = usize::from(area.height).saturating_sub(lines.len()).max(1);
        let first = (cursor_row + 1).saturating_sub(room);
        let head = lines.len();
        // While the box has the keys: its fill a step lighter, its marker in the running tone.
        let marker = Style::default().fg(if focused {
            crate::dialog::GREEN
        } else {
            crate::dialog::FAINT
        });
        if focused {
            // Beneath the top rule only.
            let below = Rect {
                y: area.y + 1,
                height: area.height.saturating_sub(1),
                ..area
            };
            frame.render_widget(
                ratatui::widgets::Block::default()
                    .style(Style::default().bg(crate::dialog::SURFACE)),
                below,
            );
        }
        if self.text.is_empty() {
            let hint = if self.answering && self.reply_to.is_some() {
                "Your answer"
            } else if self.attachments.is_empty() {
                "Message · / for commands"
            } else {
                "Add a message, or Enter to send"
            };
            lines.push(Line::from(vec![
                Span::styled("› ", marker),
                Span::styled(hint, dim()),
            ]));
        } else {
            for (at, row) in rows.iter().enumerate().skip(first).take(room) {
                let lead = if at == 0 { "› " } else { "  " };
                lines.push(Line::from(vec![
                    Span::styled(lead, marker),
                    Span::styled(self.text[row.clone()].to_owned(), Style::default().fg(FG)),
                ]));
            }
        }
        frame.render_widget(Paragraph::new(lines), area);
        let y = area.y + (head + cursor_row - first) as u16;
        let x = area.x + 2 + cursor_column.min(inner) as u16;
        self.draw_menu(frame, area, commands, loading);
        self.draw_mentions(frame, area, mentionable);
        (y < area.bottom()).then(|| Position::new(x.min(area.right().saturating_sub(1)), y))
    }

    /// Whether the @ menu shows above the box.
    pub(crate) fn mention_open(&self) -> bool {
        self.mention_query().is_some()
    }

    /// Whether the command or @ menu shows above the box.
    pub(crate) fn menu_open(&self) -> bool {
        self.query().is_some() && !self.shown.borrow().is_empty() || self.mention_query().is_some()
    }

    /// Once the owner has moved the highlight it stays on that mention as the
    /// rows move, or on the nearest row when it is gone. Another word starts
    /// from its first row.
    fn follow_highlight(&self, matches: &[Mention], term: &str) {
        if self.mention_moved.borrow().as_deref() != Some(term) {
            return self.highlight_first();
        }
        let at = self.mention_active.get();
        let shown = self.shown_mentions.borrow();
        let row = shown.get(at).and_then(|held| {
            matches
                .iter()
                .position(|m| m.kind == held.kind && m.id == held.id)
        });
        self.mention_active
            .set(row.unwrap_or(at.min(matches.len().saturating_sub(1))));
    }

    /// The agents and tasks matching the @ word above the box, the
    /// highlighted one marked; what matches nothing says so, as the apps'.
    fn draw_mentions(&self, frame: &mut Frame, area: Rect, mentionable: &[Mention]) {
        let Some(term) = self.mention_query() else {
            self.shown_mentions.borrow_mut().clear();
            self.highlight_first();
            return;
        };
        let matches: Vec<Mention> = mentionable
            .iter()
            .filter(|m| {
                let mut fields = vec![m.name.as_str()];
                fields.extend(m.details.iter().map(String::as_str));
                mentions::matches(&fields, term)
            })
            .take(MENTIONS)
            .cloned()
            .collect();
        self.follow_highlight(&matches, term);
        *self.shown_mentions.borrow_mut() = matches.clone();
        let width = usize::from(area.width);
        let mut lines: Vec<Line<'static>> = Vec::new();
        if matches.is_empty() {
            let words = if term.is_empty() {
                "Nothing to mention".to_owned()
            } else {
                format!("Nothing matches “{term}”")
            };
            lines.push(Line::styled(words, dim()));
        }
        let active = self.mention_active.get();
        let first = (active + 1).saturating_sub(MENU_ROWS);
        let shown = matches.iter().enumerate().skip(first).take(MENU_ROWS);
        let column = matches
            .iter()
            .skip(first)
            .take(MENU_ROWS)
            .map(|m| m.name.width() + 1)
            .max()
            .unwrap_or(0)
            .min(width / 2);
        for (at, mention) in shown {
            let base = if at == active {
                Style::default().bg(SURFACE).fg(FG)
            } else {
                Style::default().fg(FG)
            };
            let name = format!("@{}", mention.name);
            let mut spans = vec![Span::styled(clip(&name, width), base)];
            let gap = column.saturating_sub(name.width()) + 2;
            let room = width.saturating_sub(name.width() + gap);
            let details = match mention.kind {
                "task" => {
                    let mut d = vec!["Task".to_owned()];
                    d.extend(mention.details.iter().cloned());
                    d
                }
                _ => mention.details.clone(),
            }
            .join(" · ");
            if room > 4 && !details.is_empty() {
                spans.push(Span::styled(" ".repeat(gap), base));
                spans.push(Span::styled(
                    clip(&details, room),
                    base.fg(crate::dialog::MUTED),
                ));
            }
            let pad = width.saturating_sub(spans.iter().map(|s| s.content.width()).sum());
            spans.push(Span::styled(" ".repeat(pad), base));
            lines.push(Line::from(spans));
        }
        if matches.len() > MENU_ROWS {
            lines.push(Line::styled(
                format!(
                    "{}–{} of {} · ↑↓ for more",
                    first + 1,
                    (first + MENU_ROWS).min(matches.len()),
                    matches.len()
                ),
                dim(),
            ));
        }
        let height = (lines.len() as u16).min(area.y);
        if height == 0 {
            return;
        }
        let rect = Rect::new(area.x, area.y - height, area.width, height);
        let skip = lines.len() - usize::from(height);
        frame.render_widget(Clear, rect);
        frame.render_widget(Paragraph::new(lines.split_off(skip)), rect);
    }

    /// The matching commands above the box, the highlighted one marked,
    /// their descriptions in one column, and which of how many show when
    /// more match than fit; "Loading commands…" while they are on their way.
    fn draw_menu(
        &self,
        frame: &mut Frame,
        area: Rect,
        commands: &[(String, String)],
        loading: bool,
    ) {
        let matches = self.matches(commands);
        *self.shown.borrow_mut() = matches.iter().map(|&at| commands[at].0.clone()).collect();
        let width = usize::from(area.width);
        if matches.is_empty() {
            if let Some(query) = self.query()
                && area.y > 0
            {
                let words = if loading {
                    "Loading commands…".to_owned()
                } else if commands.is_empty() {
                    "No commands in this chat".to_owned()
                } else {
                    format!("No command matches “/{query}”")
                };
                let rect = Rect::new(area.x, area.y - 1, area.width, 1);
                frame.render_widget(Clear, rect);
                frame.render_widget(Paragraph::new(Line::styled(words, dim())), rect);
            }
            return;
        }
        let active = self.active.map(|at| at.min(matches.len() - 1));
        // The window of rows that holds the highlighted one.
        let first = active.map_or(0, |at| (at + 1).saturating_sub(MENU_ROWS));
        let shown: Vec<usize> = matches
            .iter()
            .copied()
            .skip(first)
            .take(MENU_ROWS)
            .collect();
        let more = matches.len() > shown.len();
        let rows = shown.len() + usize::from(more);
        let height = (rows as u16).min(area.y);
        if height == 0 {
            return;
        }
        let rect = Rect::new(area.x, area.y - height, area.width, height);
        let query = self.query().unwrap_or("");
        // Descriptions start in one column, after the longest name shown.
        let column = shown
            .iter()
            .map(|&at| commands[at].0.width() + 1)
            .max()
            .unwrap_or(0)
            .min(width / 2);
        let mut lines: Vec<Line<'static>> = shown
            .iter()
            .enumerate()
            .map(|(row, &at)| {
                let (name, description) = &commands[at];
                let on = active == Some(first + row);
                let base = if on {
                    Style::default().bg(SURFACE).fg(FG)
                } else {
                    Style::default().fg(FG)
                };
                let mut spans = vec![Span::styled("/", base)];
                match commands::matched(name, query) {
                    Some(hit) => {
                        spans.push(Span::styled(name[..hit.start].to_owned(), base));
                        spans.push(Span::styled(
                            name[hit.clone()].to_owned(),
                            base.add_modifier(Modifier::BOLD).fg(BLUE),
                        ));
                        spans.push(Span::styled(name[hit.end..].to_owned(), base));
                    }
                    None => spans.push(Span::styled(name.clone(), base)),
                }
                let used = name.width() + 1;
                let gap = column.saturating_sub(used) + 2;
                let room = width.saturating_sub(used + gap);
                if room > 4 && !description.is_empty() {
                    spans.push(Span::styled(" ".repeat(gap), base));
                    spans.push(Span::styled(
                        clip(description, room),
                        base.fg(crate::dialog::MUTED),
                    ));
                }
                let pad = width.saturating_sub(spans.iter().map(|s| s.content.width()).sum());
                spans.push(Span::styled(" ".repeat(pad), base));
                Line::from(spans)
            })
            .collect();
        if more {
            lines.push(Line::styled(
                format!(
                    "{}–{} of {} · ↑↓ for more",
                    first + 1,
                    first + shown.len(),
                    matches.len()
                ),
                dim(),
            ));
        }
        let skip = lines.len().saturating_sub(usize::from(height));
        frame.render_widget(Clear, rect);
        frame.render_widget(Paragraph::new(lines.split_off(skip)), rect);
    }
}
