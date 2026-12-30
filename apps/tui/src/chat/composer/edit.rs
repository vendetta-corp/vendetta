//! Composer key handling, cursor motion, line wrapping, and sent-message recall.

use super::{Composer, ComposerAction, Grouping};
use crate::chat::keymap::{ChatKeys, Key};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::ops::Range;
use unicode_width::UnicodeWidthChar;

impl Composer {
    pub(crate) fn key(&mut self, event: KeyEvent, keys: &ChatKeys) -> ComposerAction {
        let key = Key::of(event);
        let plain = !event
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SHIFT);
        if let Some(action) = self.mention_key(event) {
            return action;
        }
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
                        Some(at) if down => crate::select::next(at, count),
                        Some(at) => crate::select::previous(at, count),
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
            self.checkpoint(None);
            self.insert("\n");
            return ComposerAction::Changed;
        }
        if composer.queue.contains(&key) {
            return ComposerAction::Queue;
        }
        if composer.leave.contains(&key) {
            // A box that fills the chat goes back to its size first.
            if self.expanded {
                self.expanded = false;
                return ComposerAction::None;
            }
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
            this.grouping = None;
            ComposerAction::None
        };
        match event.code {
            KeyCode::Char(c) if !ctrl && !alt => {
                self.checkpoint(Some(Grouping::Typing));
                self.insert(c.encode_utf8(&mut [0; 4]));
                return ComposerAction::Changed;
            }
            KeyCode::Char('z') if ctrl => return self.undo(),
            KeyCode::Char('E') if alt => return ComposerAction::Editor,
            KeyCode::Char('e') if alt && event.modifiers.contains(KeyModifiers::SHIFT) => {
                return ComposerAction::Editor;
            }
            KeyCode::Char('e') if alt => {
                self.expanded = !self.expanded;
                return ComposerAction::None;
            }
            // At a line's start, the line break before it goes.
            KeyCode::Char('u') if ctrl && self.cursor == self.line_start() => {
                self.delete(self.previous_char()..self.cursor);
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
            KeyCode::Up if self.text.is_empty() || self.unchanged_recall().is_some() => {
                if self.vertical(false) == 0 && self.on_first_row() {
                    return ComposerAction::RecallOlder;
                }
                return moved(self, self.vertical(false));
            }
            KeyCode::Down if self.unchanged_recall().is_some() && self.on_last_row() => {
                return ComposerAction::RecallNewer;
            }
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

    /// The index of the sent message shown, while it is as recalled.
    fn unchanged_recall(&self) -> Option<usize> {
        self.recalled
            .as_ref()
            .filter(|(_, text)| *text == self.text)
            .map(|(at, _)| *at)
    }

    fn drawn_rows(&self) -> Vec<Range<usize>> {
        self.rows(self.drawn_width.get().unwrap_or(usize::MAX))
    }

    fn on_first_row(&self) -> bool {
        self.drawn_rows()
            .get(1)
            .is_none_or(|second| self.cursor < second.start)
    }

    fn on_last_row(&self) -> bool {
        self.drawn_rows()
            .last()
            .is_none_or(|last| self.cursor >= last.start)
    }

    /// Shows the sent message before or after the one recalled, from
    /// `sent`, newest first; past the newest, the empty box.
    pub(crate) fn recall(&mut self, sent: &[String], older: bool) {
        let at = self.unchanged_recall();
        let next = match (at, older) {
            (None, true) => 0,
            (Some(at), true) => at + 1,
            (None, false) | (Some(0), false) => {
                self.set_text("");
                return;
            }
            (Some(at), false) => at - 1,
        };
        let Some(text) = sent.get(next) else {
            return;
        };
        self.set_text(text);
        self.recalled = Some((next, self.text.clone()));
    }

    fn delete(&mut self, range: Range<usize>) {
        if range.is_empty() {
            return;
        }
        // One character at a time groups; a word or a line is a step of its own.
        let single = self.text[range.clone()].chars().count() == 1;
        self.checkpoint(single.then_some(Grouping::Deleting));
        self.cursor = range.start;
        self.text.replace_range(range, "");
        self.keep_dismissed();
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

    pub(super) fn line_start(&self) -> usize {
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

    /// The same column of the row above or below as drawn; the text's
    /// start or end past it.
    fn vertical(&self, down: bool) -> usize {
        let rows = self.rows(self.drawn_width.get().unwrap_or(usize::MAX));
        let at = rows
            .iter()
            .rposition(|row| row.start <= self.cursor)
            .unwrap_or(0);
        let column = unicode_width::UnicodeWidthStr::width(&self.text[rows[at].start..self.cursor]);
        let target = if down {
            match rows.get(at + 1) {
                Some(row) => row.clone(),
                None => return self.text.len(),
            }
        } else {
            match at.checked_sub(1) {
                Some(above) => rows[above].clone(),
                None => return 0,
            }
        };
        // A row that wraps ends where the next begins: stop before its last character.
        let wraps = target.end < self.text.len() && self.text.as_bytes()[target.end] != b'\n';
        let last = if wraps {
            self.text[target.clone()]
                .char_indices()
                .next_back()
                .map_or(target.start, |(i, _)| target.start + i)
        } else {
            target.end
        };
        let mut used = 0;
        for (i, c) in self.text[target.start..last].char_indices() {
            let w = c.width().unwrap_or(0);
            if used + w > column {
                return target.start + i;
            }
            used += w;
        }
        last
    }

    /// The text's rows at `width` columns, as byte ranges: lines wrap at a
    /// space when one fits, else mid-word.
    pub(super) fn rows(&self, width: usize) -> Vec<Range<usize>> {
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
}
