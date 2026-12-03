//! The message box: multi-line text with a cursor, wrapped to its width
//! and growing to a third of the chat's height, the message it replies to
//! above it, and the chat's slash commands (the kit's `commands`) while a
//! command name is typed: ↑ ↓ highlight one, Tab or Enter on it completes
//! it, Esc closes the menu. Enter sends, Shift+Enter, Alt+Enter, and Ctrl+J
//! start a line, Ctrl+Enter (extended keys) or Alt+Q queue, Esc leaves.
//! Attached files are chips above the text: ↑ from its first line picks
//! one, ← → move between them, Del or Backspace removes it, and Backspace
//! in an empty box removes the last.
use super::attach::{self, Attachment};
use super::images::{self, Images};
use super::keymap::{ChatKeys, Key};
use super::markdown::{clip, dim};
use crate::dialog::{BLUE, FG, SURFACE};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use std::cell::RefCell;
use std::ops::Range;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
use vendetta_kit::commands;

/// What a key in the message box asks of the chat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ComposerAction {
    /// Only the cursor or the menu moved, or the key means nothing here.
    None,
    Send,
    Queue,
    Leave,
    Stop,
    /// The text changed.
    Changed,
    /// A chip was removed.
    Removed,
}

/// How many commands the menu shows at once.
const MENU_ROWS: usize = 6;

#[derive(Default)]
pub(crate) struct Composer {
    /// The message replied to: its ID and the quote shown above the box.
    pub reply_to: Option<(String, String)>,
    text: String,
    /// A byte offset in `text`, on a character's boundary.
    cursor: usize,
    /// The command highlighted with ↑ ↓; none until an arrow picks one, so
    /// Enter still sends what is typed.
    active: Option<usize>,
    /// The text the menu was closed at with Esc; it stays closed while it is.
    dismissed: Option<String>,
    /// The command names the menu last showed, best first.
    shown: RefCell<Vec<String>>,
    /// Files going with the message, as chips above the text.
    attachments: Vec<Attachment>,
    /// The chip picked, for Del.
    chip: Option<usize>,
}

impl Composer {
    pub(crate) fn new() -> Composer {
        Composer::default()
    }

    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    pub(crate) fn attachments(&self) -> &[Attachment] {
        &self.attachments
    }

    /// Adds `files` as chips, all or none: refused past the app's limits.
    pub(crate) fn attach(&mut self, files: Vec<Attachment>) -> Result<(), String> {
        let mut all = self.attachments.clone();
        all.extend(files.iter().cloned());
        if let Err(error) = attach::plan(&all) {
            for file in &files {
                file.discard();
            }
            return Err(error.to_string());
        }
        self.attachments = all;
        self.chip = None;
        Ok(())
    }

    /// The chips, taken to send; their files stay until sent.
    pub(crate) fn take_attachments(&mut self) -> Vec<Attachment> {
        self.chip = None;
        std::mem::take(&mut self.attachments)
    }

    /// Removes chip `at`, and a clipboard image's copy with it.
    fn remove_chip(&mut self, at: usize) -> Attachment {
        let removed = self.attachments.remove(at);
        removed.discard();
        // The next chip stays picked, or the one before the last.
        self.chip = match self.chip {
            Some(_) if !self.attachments.is_empty() => Some(at.min(self.attachments.len() - 1)),
            _ => None,
        };
        removed
    }

    /// The chips' keys while one is picked; `None` when the key goes on to the text.
    fn chip_key(&mut self, event: KeyEvent) -> Option<ComposerAction> {
        let chip = self.chip?;
        match event.code {
            KeyCode::Left => self.chip = Some(chip.saturating_sub(1)),
            KeyCode::Right => self.chip = Some((chip + 1).min(self.attachments.len() - 1)),
            KeyCode::Delete | KeyCode::Backspace => {
                self.remove_chip(chip);
                return Some(ComposerAction::Removed);
            }
            KeyCode::Down | KeyCode::Esc => self.chip = None,
            _ => {
                self.chip = None;
                return None;
            }
        }
        Some(ComposerAction::None)
    }

    pub(crate) fn set_text(&mut self, text: &str) {
        self.text = text.replace("\r\n", "\n");
        self.cursor = self.text.len();
        self.active = None;
        self.dismissed = None;
    }

    /// Pasted text goes in at the cursor as typed, line breaks and all.
    pub(crate) fn paste(&mut self, text: &str) {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        self.insert(&text);
    }

    fn insert(&mut self, text: &str) {
        self.text.insert_str(self.cursor, text);
        self.cursor += text.len();
        self.active = None;
    }

    /// The command name being typed, while the menu may show.
    fn query(&self) -> Option<&str> {
        commands::typing(&self.text).filter(|_| self.dismissed.as_deref() != Some(&self.text))
    }

    fn pick(&mut self, name: &str) -> ComposerAction {
        self.set_text(&format!("/{name} "));
        ComposerAction::Changed
    }

    pub(crate) fn key(&mut self, event: KeyEvent, keys: &ChatKeys) -> ComposerAction {
        let key = Key::of(event);
        let plain = !event
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SHIFT);
        if let Some(action) = self.chip_key(event) {
            return action;
        }
        if plain && !self.attachments.is_empty() {
            // ↑ on the first line picks the last chip; Backspace in an empty box removes it.
            if event.code == KeyCode::Up && self.line_start() == 0 && self.query().is_none() {
                self.chip = Some(self.attachments.len() - 1);
                return ComposerAction::None;
            }
            if event.code == KeyCode::Backspace && self.text.is_empty() {
                self.remove_chip(self.attachments.len() - 1);
                return ComposerAction::Removed;
            }
        }
        let shown = self.shown.borrow().clone();
        if self.query().is_some() && !shown.is_empty() {
            match event.code {
                KeyCode::Esc => {
                    self.dismissed = Some(self.text.clone());
                    return ComposerAction::None;
                }
                KeyCode::Up | KeyCode::Down if plain => {
                    let count = shown.len();
                    let down = event.code == KeyCode::Down;
                    self.active = Some(match self.active {
                        None if down => 0,
                        None => count - 1,
                        Some(at) if down => (at + 1) % count,
                        Some(at) => (at + count - 1) % count,
                    });
                    return ComposerAction::None;
                }
                KeyCode::Tab if plain => {
                    let at = self.active.unwrap_or(0).min(shown.len() - 1);
                    return self.pick(&shown[at]);
                }
                KeyCode::Enter if plain && self.active.is_some() => {
                    let at = self.active.unwrap_or(0).min(shown.len() - 1);
                    return self.pick(&shown[at]);
                }
                _ => {}
            }
        }
        let composer = &keys.composer;
        if composer.send.contains(&key) {
            return ComposerAction::Send;
        }
        if composer.newline.contains(&key) {
            self.insert("\n");
            return ComposerAction::Changed;
        }
        if composer.queue.contains(&key) {
            return ComposerAction::Queue;
        }
        if composer.leave.contains(&key) {
            return ComposerAction::Leave;
        }
        if composer.stop.contains(&key) {
            return ComposerAction::Stop;
        }
        self.edit(event)
    }

    fn edit(&mut self, event: KeyEvent) -> ComposerAction {
        let ctrl = event.modifiers.contains(KeyModifiers::CONTROL);
        let alt = event.modifiers.contains(KeyModifiers::ALT);
        let before = self.text.len();
        let moved = |this: &mut Composer, to: usize| {
            this.cursor = to;
            ComposerAction::None
        };
        match event.code {
            KeyCode::Char(c) if !ctrl && !alt => {
                self.insert(c.encode_utf8(&mut [0; 4]));
                return ComposerAction::Changed;
            }
            KeyCode::Char('a') if ctrl => return moved(self, self.line_start()),
            KeyCode::Char('e') if ctrl => return moved(self, self.line_end()),
            KeyCode::Char('b') if alt => return moved(self, self.word_back()),
            KeyCode::Char('f') if alt => return moved(self, self.word_forward()),
            KeyCode::Left if ctrl || alt => return moved(self, self.word_back()),
            KeyCode::Right if ctrl || alt => return moved(self, self.word_forward()),
            KeyCode::Left => return moved(self, self.previous_char()),
            KeyCode::Right => return moved(self, self.next_char()),
            KeyCode::Home => return moved(self, self.line_start()),
            KeyCode::End => return moved(self, self.line_end()),
            KeyCode::Up => return moved(self, self.vertical(false)),
            KeyCode::Down => return moved(self, self.vertical(true)),
            KeyCode::Char('u') if ctrl => self.delete(self.line_start()..self.cursor),
            KeyCode::Char('k') if ctrl => {
                // At a line's end, the line break goes.
                let end = if self.cursor == self.line_end() {
                    self.next_char()
                } else {
                    self.line_end()
                };
                self.delete(self.cursor..end);
            }
            KeyCode::Char('w') if ctrl => self.delete(self.word_back()..self.cursor),
            KeyCode::Backspace if ctrl || alt => self.delete(self.word_back()..self.cursor),
            KeyCode::Char('h') if ctrl => self.delete(self.previous_char()..self.cursor),
            KeyCode::Backspace => self.delete(self.previous_char()..self.cursor),
            KeyCode::Char('d') if alt => self.delete(self.cursor..self.word_forward()),
            KeyCode::Delete if ctrl || alt => self.delete(self.cursor..self.word_forward()),
            KeyCode::Char('d') if ctrl => self.delete(self.cursor..self.next_char()),
            KeyCode::Delete => self.delete(self.cursor..self.next_char()),
            _ => return ComposerAction::None,
        }
        if self.text.len() == before {
            ComposerAction::None
        } else {
            ComposerAction::Changed
        }
    }

    fn delete(&mut self, range: Range<usize>) {
        if range.is_empty() {
            return;
        }
        self.cursor = range.start;
        self.text.replace_range(range, "");
        self.active = None;
    }

    fn previous_char(&self) -> usize {
        self.text[..self.cursor]
            .char_indices()
            .next_back()
            .map_or(0, |(at, _)| at)
    }

    fn next_char(&self) -> usize {
        self.text[self.cursor..]
            .chars()
            .next()
            .map_or(self.cursor, |c| self.cursor + c.len_utf8())
    }

    fn line_start(&self) -> usize {
        self.text[..self.cursor].rfind('\n').map_or(0, |at| at + 1)
    }

    fn line_end(&self) -> usize {
        self.text[self.cursor..]
            .find('\n')
            .map_or(self.text.len(), |at| self.cursor + at)
    }

    /// The start of the word before the cursor, past the spaces before it.
    fn word_back(&self) -> usize {
        let before = &self.text[..self.cursor];
        let trimmed = before.trim_end();
        trimmed
            .char_indices()
            .rev()
            .find(|(_, c)| c.is_whitespace())
            .map_or(0, |(at, c)| at + c.len_utf8())
    }

    /// The end of the word after the cursor, past the spaces before it.
    fn word_forward(&self) -> usize {
        let after = &self.text[self.cursor..];
        let skipped = after.len() - after.trim_start().len();
        let word = &after[skipped..];
        let end = word.find(char::is_whitespace).unwrap_or(word.len());
        self.cursor + skipped + end
    }

    /// The same column of the line above or below; the text's start or end past it.
    fn vertical(&self, down: bool) -> usize {
        let start = self.line_start();
        let column = self.text[start..self.cursor].chars().count();
        let target = if down {
            let end = self.line_end();
            if end == self.text.len() {
                return end;
            }
            end + 1
        } else {
            if start == 0 {
                return 0;
            }
            self.text[..start - 1].rfind('\n').map_or(0, |at| at + 1)
        };
        let line_end = self.text[target..]
            .find('\n')
            .map_or(self.text.len(), |at| target + at);
        self.text[target..line_end]
            .char_indices()
            .nth(column)
            .map_or(line_end, |(at, _)| target + at)
    }

    /// The text's rows at `width` columns, as byte ranges: lines wrap at a
    /// space when one fits, else mid-word.
    fn rows(&self, width: usize) -> Vec<Range<usize>> {
        let width = width.max(1);
        let mut rows = Vec::new();
        let mut line_start = 0;
        for line in self.text.split('\n') {
            let mut start = line_start;
            let end = line_start + line.len();
            loop {
                let mut used = 0;
                let mut cut = end;
                let mut space = None;
                for (at, c) in self.text[start..end].char_indices() {
                    let w = c.width().unwrap_or(0);
                    if used + w > width {
                        cut = start + at;
                        break;
                    }
                    used += w;
                    if c == ' ' {
                        space = Some(start + at + 1);
                    }
                }
                if cut == end {
                    rows.push(start..end);
                    break;
                }
                let cut = space.filter(|&s| s > start).unwrap_or(cut.max(start + 1));
                rows.push(start..cut);
                start = cut;
            }
            line_start = end + 1;
        }
        rows
    }

    /// The box's height at `width` for a chat `chat_height` rows tall: its
    /// rule, the quote replied to, and its text's rows, at most a third of
    /// the chat (three rows at least).
    pub(crate) fn height(&self, width: u16, chat_height: u16, images: &Images) -> u16 {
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
        images: &Images,
    ) -> Option<Position> {
        if area.width < 4 || area.height == 0 {
            return None;
        }
        let width = usize::from(area.width);
        let mut lines = vec![Line::styled("─".repeat(width), dim())];
        lines.extend(self.chip_lines(area.width, images));
        if let Some((_, quote)) = &self.reply_to {
            let lead = "↩ Replying to ";
            let room = width.saturating_sub(lead.width() + 1);
            let first = quote.lines().next().unwrap_or("");
            lines.push(Line::from(vec![
                Span::styled(lead, Style::default().fg(BLUE)),
                Span::styled(clip(first, room), dim()),
            ]));
        }
        let inner = width.saturating_sub(2);
        let rows = self.rows(inner);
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
        if self.text.is_empty() {
            let hint = if self.attachments.is_empty() {
                "Message · / for commands"
            } else {
                "Add a message, or Enter to send"
            };
            lines.push(Line::from(vec![
                Span::styled("› ", Style::default().fg(BLUE)),
                Span::styled(hint, dim()),
            ]));
        } else {
            for (at, row) in rows.iter().enumerate().skip(first).take(room) {
                let lead = if at == 0 { "› " } else { "  " };
                lines.push(Line::from(vec![
                    Span::styled(lead, Style::default().fg(BLUE)),
                    Span::styled(self.text[row.clone()].to_owned(), Style::default().fg(FG)),
                ]));
            }
        }
        frame.render_widget(Paragraph::new(lines), area);
        let y = area.y + (head + cursor_row - first) as u16;
        let x = area.x + 2 + cursor_column.min(inner) as u16;
        self.draw_menu(frame, area, commands);
        (y < area.bottom()).then(|| Position::new(x.min(area.right().saturating_sub(1)), y))
    }

    /// The matching commands above the box, the highlighted one marked.
    fn draw_menu(&self, frame: &mut Frame, area: Rect, commands: &[(String, String)]) {
        let matches = self.matches(commands);
        *self.shown.borrow_mut() = matches.iter().map(|&at| commands[at].0.clone()).collect();
        if matches.is_empty() {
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
        let height = (shown.len() as u16).min(area.y);
        if height == 0 {
            return;
        }
        let rect = Rect::new(area.x, area.y - height, area.width, height);
        let width = usize::from(area.width);
        let query = self.query().unwrap_or("");
        let lines: Vec<Line<'static>> = shown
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
                let room = width.saturating_sub(used + 2);
                if room > 4 && !description.is_empty() {
                    spans.push(Span::styled("  ", base));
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
        frame.render_widget(Clear, rect);
        frame.render_widget(Paragraph::new(lines), rect);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;

    fn press(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    fn typed(composer: &mut Composer, keys: &ChatKeys, text: &str) {
        for c in text.chars() {
            composer.key(press(KeyCode::Char(c), KeyModifiers::empty()), keys);
        }
    }

    fn screen(
        composer: &Composer,
        commands: &[(String, String)],
        width: u16,
        height: u16,
    ) -> Vec<String> {
        let mut terminal = ratatui::Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| {
                let box_height = composer.height(width, height * 3, &Images::new(None));
                let area = Rect::new(0, height - box_height, width, box_height);
                let _ = composer.draw(frame, area, commands, &Images::new(None));
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect()
    }

    #[test]
    fn editing_keys() {
        let keys = ChatKeys::default();
        let mut composer = Composer::new();
        typed(&mut composer, &keys, "hello big world");
        assert_eq!(
            composer.key(press(KeyCode::Char('w'), KeyModifiers::CONTROL), &keys),
            ComposerAction::Changed
        );
        assert_eq!(composer.text(), "hello big ");
        composer.key(press(KeyCode::Left, KeyModifiers::ALT), &keys);
        composer.key(press(KeyCode::Char('k'), KeyModifiers::CONTROL), &keys);
        assert_eq!(composer.text(), "hello ");
        composer.key(press(KeyCode::Home, KeyModifiers::empty()), &keys);
        typed(&mut composer, &keys, ">");
        assert_eq!(composer.text(), ">hello ");
        composer.key(press(KeyCode::End, KeyModifiers::empty()), &keys);
        // Shift+Enter, Alt+Enter, and Ctrl+J start a new line.
        for newline in [
            press(KeyCode::Enter, KeyModifiers::SHIFT),
            press(KeyCode::Enter, KeyModifiers::ALT),
            press(KeyCode::Char('j'), KeyModifiers::CONTROL),
        ] {
            assert_eq!(composer.key(newline, &keys), ComposerAction::Changed);
        }
        assert_eq!(composer.text(), ">hello \n\n\n");
        typed(&mut composer, &keys, "end");
        // Up and Down keep the column where the line has it.
        composer.set_text("abcdef\nxyz");
        composer.key(press(KeyCode::Up, KeyModifiers::empty()), &keys);
        typed(&mut composer, &keys, "!");
        assert_eq!(composer.text(), "abc!def\nxyz");
        composer.key(press(KeyCode::Down, KeyModifiers::empty()), &keys);
        typed(&mut composer, &keys, "?");
        assert_eq!(composer.text(), "abc!def\nxyz?");
        composer.key(press(KeyCode::Char('u'), KeyModifiers::CONTROL), &keys);
        assert_eq!(composer.text(), "abc!def\n");
        composer.key(press(KeyCode::Backspace, KeyModifiers::empty()), &keys);
        composer.key(press(KeyCode::Char('a'), KeyModifiers::CONTROL), &keys);
        composer.paste("a\r\nb");
        assert_eq!(composer.text(), "a\nbabc!def");
    }

    #[test]
    fn send_queue_leave_and_stop() {
        let keys = ChatKeys::default();
        let mut composer = Composer::new();
        let at =
            |composer: &mut Composer, code, modifiers| composer.key(press(code, modifiers), &keys);
        assert_eq!(
            at(&mut composer, KeyCode::Enter, KeyModifiers::empty()),
            ComposerAction::Send
        );
        assert_eq!(
            at(&mut composer, KeyCode::Enter, KeyModifiers::CONTROL),
            ComposerAction::Queue
        );
        assert_eq!(
            at(&mut composer, KeyCode::Char('q'), KeyModifiers::ALT),
            ComposerAction::Queue
        );
        assert_eq!(
            at(&mut composer, KeyCode::Esc, KeyModifiers::empty()),
            ComposerAction::Leave
        );
        assert_eq!(
            at(&mut composer, KeyCode::Char('x'), KeyModifiers::CONTROL),
            ComposerAction::Stop
        );
        assert_eq!(
            at(&mut composer, KeyCode::Left, KeyModifiers::empty()),
            ComposerAction::None
        );
    }

    fn commands() -> Vec<(String, String)> {
        [
            ("compact", "Compact the conversation"),
            ("clear", "Start over"),
            ("model", "Pick a model"),
            ("review", "Review changes"),
        ]
        .iter()
        .map(|(n, d)| ((*n).to_owned(), (*d).to_owned()))
        .collect()
    }

    #[test]
    fn the_slash_menu_picks_a_command() {
        let keys = ChatKeys::default();
        let mut composer = Composer::new();
        typed(&mut composer, &keys, "/c");
        let shown = screen(&composer, &commands(), 40, 8);
        assert_eq!(shown[2], "/clear  Start over");
        assert_eq!(shown[3], "/compact  Compact the conversation");
        assert_eq!(shown[7], "› /c");
        // Enter sends what is typed until an arrow highlights a command.
        assert_eq!(
            composer.key(press(KeyCode::Enter, KeyModifiers::empty()), &keys),
            ComposerAction::Send
        );
        composer.key(press(KeyCode::Down, KeyModifiers::empty()), &keys);
        composer.key(press(KeyCode::Down, KeyModifiers::empty()), &keys);
        assert_eq!(
            composer.key(press(KeyCode::Enter, KeyModifiers::empty()), &keys),
            ComposerAction::Changed
        );
        assert_eq!(composer.text(), "/compact ");
        let shown = screen(&composer, &commands(), 40, 8);
        assert!(!shown.iter().any(|line| line.starts_with("/clear")));
        // Tab completes the best match; Esc closes the menu, not the box.
        composer.set_text("/rev");
        screen(&composer, &commands(), 40, 8);
        composer.key(press(KeyCode::Tab, KeyModifiers::empty()), &keys);
        assert_eq!(composer.text(), "/review ");
        composer.set_text("/m");
        screen(&composer, &commands(), 40, 8);
        assert_eq!(
            composer.key(press(KeyCode::Esc, KeyModifiers::empty()), &keys),
            ComposerAction::None
        );
        let shown = screen(&composer, &commands(), 40, 8);
        assert!(!shown.iter().any(|line| line.starts_with("/model")));
        assert_eq!(
            composer.key(press(KeyCode::Esc, KeyModifiers::empty()), &keys),
            ComposerAction::Leave
        );
    }

    #[test]
    fn it_wraps_grows_and_quotes_the_reply() {
        let keys = ChatKeys::default();
        let mut composer = Composer::new();
        composer.reply_to = Some(("12".to_owned(), "The plan has three parts".to_owned()));
        typed(&mut composer, &keys, "one two three four five six seven");
        assert_eq!(composer.height(20, 60, &Images::new(None)), 5);
        // A third of a short chat, three rows at least.
        assert_eq!(composer.height(20, 9, &Images::new(None)), 3);
        let shown = screen(&composer, &[], 20, 6);
        assert_eq!(
            shown,
            [
                "",
                "────────────────────",
                "↩ Replying to The p",
                "› one two three",
                "  four five six",
                "  seven",
            ]
        );
    }
}
