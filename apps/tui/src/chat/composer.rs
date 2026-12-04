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
use std::cell::{Cell, RefCell};
use std::ops::Range;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
use vendetta_kit::{commands, mentions};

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
    /// Write it in the owner's editor.
    Editor,
    /// Up in an empty box, or on the first row of a message recalled and
    /// unchanged: the chat's sent message before it.
    RecallOlder,
    /// Down on the last row of a message recalled and unchanged: the one
    /// after it, or the empty box after the newest.
    RecallNewer,
    /// A chip was removed.
    Removed,
}

/// How many commands the menu shows at once.
const MENU_ROWS: usize = 6;

#[derive(Default)]
pub(crate) struct Composer {
    /// The message replied to: its ID and the quote shown above the box.
    pub reply_to: Option<(String, String)>,
    /// The reply answers a question card in the owner's words.
    pub answering: bool,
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
    /// The text's width when last drawn, which Up and Down move by; none
    /// before the first draw, when they move by lines.
    drawn_width: Cell<Option<usize>>,
    /// The sent message recalled, newest first, and its text as recalled.
    recalled: Option<(usize, String)>,
    /// The text and cursor before each change, for Ctrl+Z; typing groups by word.
    undo: Vec<(String, usize)>,
    /// What the last change was, while the next of the same kind joins it.
    grouping: Option<Grouping>,
    /// The box fills the chat (Alt+E), as the apps' Expand.
    pub expanded: bool,
    /// The agent or task highlighted in the @ menu.
    mention_active: usize,
    /// The agents and tasks the @ menu last showed.
    shown_mentions: RefCell<Vec<Mention>>,
    /// The agents and tasks picked into the text, for the server's references.
    mentioned: Vec<Mention>,
    /// Files going with the message, as chips above the text.
    attachments: Vec<Attachment>,
    /// The chip picked, for Del.
    chip: Option<usize>,
}

/// An agent or task the message can name with @, as the apps' `Mention`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Mention {
    /// `agent`, `task`, `photo`, or `person`.
    pub kind: &'static str,
    /// The chat's topic, or the task's ID.
    pub id: String,
    pub name: String,
    /// Its project, and an agent's provider.
    pub details: Vec<String>,
}

impl Mention {
    /// The kind a kept draft names, as the wire has it.
    pub(crate) fn kind_of(kind: &str) -> Option<&'static str> {
        ["agent", "task", "photo", "person"]
            .into_iter()
            .find(|known| *known == kind)
    }
}

/// How many matches the @ menu holds, as the apps'.
const MENTIONS: usize = 30;

/// How many changes Ctrl+Z goes back.
const UNDO: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Grouping {
    Typing,
    Deleting,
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
        // `@Photo N` names attachments by place: the removed one's name goes,
        // and those after it count one lower.
        let renamed = mentions::photo_removed(&self.text, at as u32 + 1);
        if renamed != self.text {
            self.text = renamed;
            self.cursor = self.text.len();
        }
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
        self.undo.clear();
        self.grouping = None;
        if self.text.is_empty() {
            self.expanded = false;
        }
        self.mentioned.clear();
        self.mention_active = 0;
    }

    /// The @ word being typed before the cursor, while the menu may show.
    fn mention_query(&self) -> Option<&str> {
        if self.query().is_some() || self.dismissed.as_deref() == Some(&self.text) {
            return None;
        }
        mentions::typing(&self.text[..self.cursor])
    }

    /// What the message names, kind and ID, once each: the agents and tasks
    /// picked, then its own photos named `@Photo N`, typed or picked. People
    /// make it a note instead (`people_named`).
    pub(crate) fn references(&self) -> Vec<(&'static str, String)> {
        let picked: Vec<&Mention> = self
            .mentioned
            .iter()
            .filter(|m| matches!(m.kind, "agent" | "task"))
            .collect();
        let named: Vec<(&str, &str, &str)> = picked
            .iter()
            .map(|m| (m.kind, m.id.as_str(), m.name.as_str()))
            .collect();
        let mut out: Vec<(&'static str, String)> = mentions::references(&self.text, &named)
            .into_iter()
            .map(|at| (picked[at].kind, picked[at].id.clone()))
            .collect();
        let photos: Vec<u32> = self
            .attachments
            .iter()
            .enumerate()
            .filter(|(_, a)| a.kind == attach::Kind::Photo)
            .map(|(at, _)| at as u32 + 1)
            .collect();
        out.extend(
            mentions::photo_references(&self.text, &photos)
                .into_iter()
                .map(|number| ("photo", number.to_string())),
        );
        out
    }

    /// The message's photos as the @ menu offers them, by their place among
    /// its attachments.
    pub(crate) fn photo_mentions(&self) -> Vec<Mention> {
        self.attachments
            .iter()
            .enumerate()
            .filter(|(_, a)| a.kind == attach::Kind::Photo)
            .map(|(at, a)| Mention {
                kind: "photo",
                id: (at + 1).to_string(),
                name: mentions::photo_name(at as u32 + 1),
                details: vec![a.name.clone()],
            })
            .collect()
    }

    /// What the message names so far, kept with its draft.
    pub(crate) fn mentioned(&self) -> &[Mention] {
        &self.mentioned
    }

    /// A draft's text and what it named, back in the box.
    pub(crate) fn restore(&mut self, text: &str, mentioned: Vec<Mention>) {
        self.set_text(text);
        self.mentioned = mentioned;
    }

    fn pick_mention(&mut self, mention: Mention) -> ComposerAction {
        self.checkpoint(None);
        let before = mentions::inserted(&mention.name, &self.text[..self.cursor]);
        let after = self.text[self.cursor..].to_owned();
        self.text = format!("{before}{after}");
        self.cursor = before.len();
        self.mention_active = 0;
        // A photo's or person's name stands for itself in the text.
        if matches!(mention.kind, "agent" | "task") {
            self.mentioned.push(mention);
        }
        ComposerAction::Changed
    }

    /// Pasted text goes in at the cursor as typed, line breaks and all.
    pub(crate) fn paste(&mut self, text: &str) {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        self.checkpoint(None);
        self.insert(&text);
    }

    /// Empties the box, as a shell's first Ctrl+C clears its line; Ctrl+Z
    /// brings the text back. False when there was none.
    pub(crate) fn clear(&mut self) -> bool {
        if self.text.is_empty() {
            return false;
        }
        self.checkpoint(None);
        self.text.clear();
        self.cursor = 0;
        self.active = None;
        self.mention_active = 0;
        true
    }

    /// Keeps the text as it is for Ctrl+Z, unless this change joins the last.
    fn checkpoint(&mut self, grouping: Option<Grouping>) {
        // A new word starts a new step: typing after a space.
        let word = grouping == Some(Grouping::Typing)
            && self.text[..self.cursor].ends_with(char::is_whitespace);
        if grouping.is_none() || grouping != self.grouping || word {
            if self.undo.len() == UNDO {
                self.undo.remove(0);
            }
            self.undo.push((self.text.clone(), self.cursor));
        }
        self.grouping = grouping;
    }

    fn undo(&mut self) -> ComposerAction {
        let Some((text, cursor)) = self.undo.pop() else {
            return ComposerAction::None;
        };
        self.text = text;
        self.cursor = cursor;
        self.active = None;
        self.grouping = None;
        ComposerAction::Changed
    }

    fn insert(&mut self, text: &str) {
        self.text.insert_str(self.cursor, text);
        self.cursor += text.len();
        self.active = None;
        self.mention_active = 0;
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
        let picks = self.shown_mentions.borrow().clone();
        if self.mention_query().is_some() {
            let count = picks.len();
            match event.code {
                KeyCode::Esc => {
                    self.dismissed = Some(self.text.clone());
                    return ComposerAction::None;
                }
                KeyCode::Up | KeyCode::Down if plain && count > 0 => {
                    let down = event.code == KeyCode::Down;
                    self.mention_active =
                        (self.mention_active + if down { 1 } else { count - 1 }) % count;
                    return ComposerAction::None;
                }
                // Tab or Enter names the highlighted one, as the apps' picker.
                KeyCode::Tab | KeyCode::Enter if plain && count > 0 => {
                    let at = self.mention_active.min(count - 1);
                    return self.pick_mention(picks[at].clone());
                }
                _ => {}
            }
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

    /// The same column of the row above or below as drawn; the text's
    /// start or end past it.
    fn vertical(&self, down: bool) -> usize {
        let rows = self.rows(self.drawn_width.get().unwrap_or(usize::MAX));
        let at = rows
            .iter()
            .rposition(|row| row.start <= self.cursor)
            .unwrap_or(0);
        let column = self.text[rows[at].start..self.cursor].width();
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
        if area.width < 4 || area.height == 0 {
            return None;
        }
        let width = usize::from(area.width);
        let inner = width.saturating_sub(2);
        let rows = self.rows(inner);
        let chips = self.chip_lines(area.width, images);
        let head = 1 + chips.len() + usize::from(self.reply_to.is_some());
        // More rows than show: how many lines the text holds, on the rule.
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
        if self.text.is_empty() {
            let hint = if self.answering && self.reply_to.is_some() {
                "Your answer"
            } else if self.attachments.is_empty() {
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

    /// The agents and tasks matching the @ word above the box, the
    /// highlighted one marked; what matches nothing says so, as the apps'.
    fn draw_mentions(&self, frame: &mut Frame, area: Rect, mentionable: &[Mention]) {
        let Some(term) = self.mention_query() else {
            self.shown_mentions.borrow_mut().clear();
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
        let active = self.mention_active.min(matches.len().saturating_sub(1));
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
        drawn(composer, commands, false, width, height)
    }

    fn drawn(
        composer: &Composer,
        commands: &[(String, String)],
        loading: bool,
        width: u16,
        height: u16,
    ) -> Vec<String> {
        let mut terminal = ratatui::Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| {
                let box_height = composer.height(width, height * 3, &Images::new(None));
                let area = Rect::new(0, height - box_height, width, box_height);
                let _ = composer.draw(frame, area, commands, loading, &[], &Images::new(None));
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
    fn up_and_down_move_by_the_rows_drawn() {
        let keys = ChatKeys::default();
        let mut composer = Composer::new();
        typed(
            &mut composer,
            &keys,
            "one two three four five six seven\nend",
        );
        // Drawn 20 wide: "› one two three" / "  four five six" / "  seven" / "  end".
        screen(&composer, &[], 20, 8);
        let up = |composer: &mut Composer| {
            composer.key(press(KeyCode::Up, KeyModifiers::empty()), &keys);
        };
        let down = |composer: &mut Composer| {
            composer.key(press(KeyCode::Down, KeyModifiers::empty()), &keys);
        };
        // From "end|" up to "seven", then the wrapped row above it.
        up(&mut composer);
        typed(&mut composer, &keys, "!");
        assert_eq!(composer.text(), "one two three four five six sev!en\nend");
        up(&mut composer);
        typed(&mut composer, &keys, "^");
        assert_eq!(composer.text(), "one two three four^ five six sev!en\nend");
        down(&mut composer);
        typed(&mut composer, &keys, "_");
        assert_eq!(composer.text(), "one two three four^ five six sev!e_n\nend");
        // Past the top row, the text's start; past the last, its end.
        up(&mut composer);
        up(&mut composer);
        up(&mut composer);
        typed(&mut composer, &keys, "<");
        assert!(composer.text().starts_with("<one"));
        for _ in 0..5 {
            down(&mut composer);
        }
        typed(&mut composer, &keys, ">");
        assert!(composer.text().ends_with("end>"));
    }

    #[test]
    fn up_in_an_empty_box_recalls_what_was_sent() {
        let keys = ChatKeys::default();
        let sent = [
            "newest".to_owned(),
            "two\nlines".to_owned(),
            "oldest".to_owned(),
        ];
        let mut composer = Composer::new();
        let key =
            |composer: &mut Composer, code| composer.key(press(code, KeyModifiers::empty()), &keys);
        let step = |composer: &mut Composer, code| {
            let action = key(composer, code);
            match action {
                ComposerAction::RecallOlder => composer.recall(&sent, true),
                ComposerAction::RecallNewer => composer.recall(&sent, false),
                _ => {}
            }
            action
        };
        assert_eq!(
            step(&mut composer, KeyCode::Up),
            ComposerAction::RecallOlder
        );
        assert_eq!(composer.text(), "newest");
        step(&mut composer, KeyCode::Up);
        assert_eq!(composer.text(), "two\nlines");
        // Inside a recalled message of two lines, Up first goes to its first line.
        assert_eq!(step(&mut composer, KeyCode::Up), ComposerAction::None);
        step(&mut composer, KeyCode::Up);
        assert_eq!(composer.text(), "oldest");
        // Past the oldest, it stays.
        step(&mut composer, KeyCode::Up);
        assert_eq!(composer.text(), "oldest");
        step(&mut composer, KeyCode::Down);
        assert_eq!(composer.text(), "two\nlines");
        step(&mut composer, KeyCode::Down);
        assert_eq!(composer.text(), "newest");
        step(&mut composer, KeyCode::Down);
        assert_eq!(composer.text(), "");
        // An edited recall is a draft: Up and Down move in it again.
        step(&mut composer, KeyCode::Up);
        typed(&mut composer, &keys, "!");
        assert_eq!(step(&mut composer, KeyCode::Up), ComposerAction::None);
        assert_eq!(step(&mut composer, KeyCode::Down), ComposerAction::None);
        assert_eq!(composer.text(), "newest!");
        // A draft is never replaced.
        composer.set_text("draft");
        assert_eq!(step(&mut composer, KeyCode::Up), ComposerAction::None);
        assert_eq!(composer.text(), "draft");
    }

    #[test]
    fn ctrl_z_undoes_by_word_and_ctrl_u_joins_lines() {
        let keys = ChatKeys::default();
        let mut composer = Composer::new();
        let ctrl = |composer: &mut Composer, c| {
            composer.key(press(KeyCode::Char(c), KeyModifiers::CONTROL), &keys)
        };
        typed(&mut composer, &keys, "hello big world");
        ctrl(&mut composer, 'z');
        assert_eq!(composer.text(), "hello big ");
        ctrl(&mut composer, 'z');
        assert_eq!(composer.text(), "hello ");
        typed(&mut composer, &keys, "there");
        composer.key(press(KeyCode::Backspace, KeyModifiers::empty()), &keys);
        composer.key(press(KeyCode::Backspace, KeyModifiers::empty()), &keys);
        assert_eq!(composer.text(), "hello the");
        // The two backspaces are one step.
        ctrl(&mut composer, 'z');
        assert_eq!(composer.text(), "hello there");
        composer.paste("\nsecond line");
        ctrl(&mut composer, 'u');
        assert_eq!(composer.text(), "hello there\n");
        // At a line's start, Ctrl+U takes the line break, then the line above.
        ctrl(&mut composer, 'u');
        assert_eq!(composer.text(), "hello there");
        ctrl(&mut composer, 'u');
        assert_eq!(composer.text(), "");
        ctrl(&mut composer, 'z');
        ctrl(&mut composer, 'z');
        ctrl(&mut composer, 'z');
        assert_eq!(composer.text(), "hello there\nsecond line");
        ctrl(&mut composer, 'z');
        assert_eq!(composer.text(), "hello there");
        // A new text starts over.
        composer.set_text("");
        assert_eq!(ctrl(&mut composer, 'z'), ComposerAction::None);
    }

    #[test]
    fn a_long_text_says_its_lines_and_alt_e_gives_it_the_chat() {
        let keys = ChatKeys::default();
        let mut composer = Composer::new();
        composer.paste(
            &(1..=40)
                .map(|n| format!("line {n}"))
                .collect::<Vec<_>>()
                .join("\n"),
        );
        let shown = screen(&composer, &[], 40, 8);
        assert!(
            shown[0].starts_with("─ 40 lines · Alt+E full height ─"),
            "{shown:#?}"
        );
        assert_eq!(composer.height(40, 30, &Images::new(None)), 10);
        composer.key(press(KeyCode::Char('e'), KeyModifiers::ALT), &keys);
        assert_eq!(composer.height(40, 30, &Images::new(None)), 27);
        // Esc first makes it smaller, then leaves the box.
        let esc = press(KeyCode::Esc, KeyModifiers::empty());
        assert_eq!(composer.key(esc, &keys), ComposerAction::None);
        assert_eq!(composer.height(40, 30, &Images::new(None)), 10);
        assert_eq!(composer.key(esc, &keys), ComposerAction::Leave);
        // A short text has a plain rule.
        composer.set_text("short");
        assert_eq!(screen(&composer, &[], 40, 4)[2], "─".repeat(40));
    }

    fn people() -> Vec<Mention> {
        let agent = |id: &str, name: &str, project: &str| Mention {
            kind: "agent",
            id: id.into(),
            name: name.into(),
            details: vec![project.into()],
        };
        vec![
            agent("t1", "Fix it", "vendetta"),
            agent("t2", "Review", "vendetta"),
            Mention {
                kind: "task",
                id: "task-1".into(),
                name: "Renew passport".into(),
                details: vec!["Personal".into()],
            },
        ]
    }

    #[test]
    fn at_names_an_agent_or_task_and_the_message_references_it() {
        let keys = ChatKeys::default();
        let mut composer = Composer::new();
        let drawn = |composer: &Composer, width, height| {
            let mut terminal = ratatui::Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| {
                    let area = Rect::new(0, height - 2, width, 2);
                    let _ = composer.draw(frame, area, &[], false, &people(), &Images::new(None));
                })
                .unwrap();
            let buffer = terminal.backend().buffer().clone();
            (0..height)
                .map(|y| {
                    (0..width)
                        .map(|x| buffer[(x, y)].symbol())
                        .collect::<String>()
                        .trim_end()
                        .to_owned()
                })
                .collect::<Vec<_>>()
        };
        typed(&mut composer, &keys, "ask @");
        let shown = drawn(&composer, 50, 8);
        assert_eq!(shown[3], "@Fix it          vendetta");
        assert_eq!(shown[5], "@Renew passport  Task · Personal");
        assert!(composer.mention_open());
        typed(&mut composer, &keys, "rev");
        let shown = drawn(&composer, 50, 8);
        assert_eq!(shown[5], "@Review  vendetta");
        // Enter names it, as the apps' picker; then it sends.
        assert_eq!(
            composer.key(press(KeyCode::Enter, KeyModifiers::empty()), &keys),
            ComposerAction::Changed
        );
        assert_eq!(composer.text(), "ask @Review ");
        typed(&mut composer, &keys, "and @pass");
        drawn(&composer, 50, 8);
        composer.key(press(KeyCode::Tab, KeyModifiers::empty()), &keys);
        assert_eq!(composer.text(), "ask @Review and @Renew passport ");
        assert_eq!(
            composer.references(),
            [("agent", "t2".to_owned()), ("task", "task-1".to_owned())]
        );
        // A name taken out of the text is no reference.
        composer.set_text("plain");
        assert!(composer.references().is_empty());
        // Nothing matching says so; Esc closes the menu, not the box.
        typed(&mut composer, &keys, " @zzz");
        let shown = drawn(&composer, 50, 8);
        assert_eq!(shown[5], "Nothing matches “zzz”");
        assert_eq!(
            composer.key(press(KeyCode::Esc, KeyModifiers::empty()), &keys),
            ComposerAction::None
        );
        assert!(!composer.mention_open());
        // An e-mail address is no mention.
        composer.set_text("me@home");
        assert!(!composer.mention_open());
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
        // Descriptions start in one column.
        assert_eq!(shown[2], "/clear    Start over");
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
    fn the_menu_says_which_of_how_many_show_and_when_it_loads() {
        let keys = ChatKeys::default();
        let many: Vec<(String, String)> = (1..=9)
            .map(|n| (format!("cmd{n}"), format!("Command {n}")))
            .collect();
        let mut composer = Composer::new();
        typed(&mut composer, &keys, "/c");
        let shown = screen(&composer, &many, 40, 12);
        assert_eq!(shown[3], "/cmd1  Command 1");
        assert_eq!(shown[9], "1–6 of 9 · ↑↓ for more");
        assert!(composer.menu_open());
        // The window follows the highlighted command.
        for _ in 0..8 {
            composer.key(press(KeyCode::Down, KeyModifiers::empty()), &keys);
        }
        let shown = screen(&composer, &many, 40, 12);
        assert_eq!(shown[3], "/cmd3  Command 3");
        assert_eq!(shown[9], "3–8 of 9 · ↑↓ for more");
        // Before the chat's commands arrive.
        let shown = drawn(&composer, &[], true, 40, 6);
        assert_eq!(shown[3], "Loading commands…");
        // A chat with none, or none matching, says so.
        let shown = drawn(&composer, &[], false, 40, 6);
        assert_eq!(shown[3], "No commands in this chat");
        let shown = drawn(&composer, &[("help".into(), "Help".into())], false, 40, 6);
        assert_eq!(shown[3], "No command matches “/c”");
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

    #[test]
    fn photos_are_named_by_place_and_renumbered_when_one_goes() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, bytes: &[u8]| {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            Attachment::from_path(&path).unwrap()
        };
        let png = b"\x89PNG\r\n\x1a\nphoto";
        let keys = ChatKeys::default();
        let mut composer = Composer::default();
        composer
            .attach(vec![
                file("a.png", png),
                file("notes.txt", b"words"),
                file("b.png", png),
            ])
            .unwrap();
        let offered: Vec<String> = composer
            .photo_mentions()
            .into_iter()
            .map(|m| m.name)
            .collect();
        assert_eq!(offered, ["Photo 1", "Photo 3"]);
        typed(
            &mut composer,
            &keys,
            "compare @Photo 3 with @Photo 1, not @Photo 2",
        );
        assert_eq!(
            composer.references(),
            [("photo", "1".to_owned()), ("photo", "3".to_owned())]
        );
        // The first photo goes: its name with it, the third becomes the second.
        composer.remove_chip(0);
        assert_eq!(composer.text(), "compare @Photo 2 with , not @Photo 1");
        assert_eq!(composer.references(), [("photo", "2".to_owned())]);
    }
}
