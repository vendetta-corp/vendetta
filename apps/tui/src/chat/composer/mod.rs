//! The message box: multi-line text with a cursor, wrapped to its width
//! and growing to a third of the chat's height, the message it replies to
//! above it, and the chat's slash commands (the kit's `commands`) while a
//! command name is typed: ↑ ↓ highlight one, Tab or Enter on it completes
//! it, Esc closes the menu. @ opens the menu of `mention_menu`. Enter sends,
//! Shift+Enter, Alt+Enter, and Ctrl+J start a line, Ctrl+Enter (extended
//! keys) or Alt+Q queue, Esc leaves.
//! Attached files are chips above the text: ↑ from its first line picks
//! one, ← → move between them, Del or Backspace removes it, and Backspace
//! in an empty box removes the last.

mod draw;
mod edit;
mod mention_menu;
#[cfg(test)]
mod tests;

use super::attach::{self, Attachment};
use crossterm::event::{KeyCode, KeyEvent};
pub(crate) use mention_menu::{MentionChoice, MentionMenu, MentionRow};
use std::cell::{Cell, RefCell};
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
    /// The cells its own words took on its rule when last drawn, from the left.
    pub(crate) rule_words: Cell<usize>,
    /// The box has the keys, as the caller says before drawing it.
    pub(crate) focused: Cell<bool>,
    /// The sent message recalled, newest first, and its text as recalled.
    recalled: Option<(usize, String)>,
    /// The text and cursor before each change, for Ctrl+Z; typing groups by word.
    undo: Vec<(String, usize)>,
    /// What the last change was, while the next of the same kind joins it.
    grouping: Option<Grouping>,
    /// The box fills the chat (Alt+E), as the apps' Expand.
    pub expanded: bool,
    /// The row highlighted in the @ menu, as last drawn.
    mention_active: Cell<usize>,
    /// The @ word the owner moved the highlight on; none leaves it on the first row.
    mention_moved: RefCell<Option<String>>,
    /// The names of the group's agents where the chat is a group, which end an @ typed by hand.
    pub members: Option<Vec<String>>,
    /// The @ menu as last drawn.
    mention_menu: RefCell<MentionMenu>,
    mention_choice: RefCell<MentionChoice>,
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
    /// `agent`, `task`, `photo`, `person`, or `member` of the group.
    pub kind: &'static str,
    /// The chat's topic, the task's ID, or the member's number.
    pub id: String,
    pub name: String,
    /// What tells it apart: an agent's computer, project and manager, a task's project.
    pub details: Vec<String>,
}

impl Mention {
    /// The kind a kept draft names, as the wire has it.
    pub(crate) fn kind_of(kind: &str) -> Option<&'static str> {
        ["agent", "task", "photo", "person", "member"]
            .into_iter()
            .find(|known| *known == kind)
    }
}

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
            KeyCode::Right => self.chip = Some(crate::select::down(chip, self.attachments.len())),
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
        self.mention_choice.take();
        self.highlight_first();
    }

    /// The @ menu's highlight back on its first row, until the owner moves it.
    fn highlight_first(&self) {
        self.mention_active.set(0);
        self.mention_moved.take();
    }

    /// A menu closed with Esc stays so while what was typed then stands.
    fn keep_dismissed(&mut self) {
        let text = &self.text;
        self.dismissed.take_if(|typed| !text.starts_with(&**typed));
    }

    /// What is typed after an @ before the cursor, while the menu may show.
    pub(crate) fn mention_query(&self) -> Option<&str> {
        // Closed with Esc, it stays so while this @'s words go on.
        let gone = self
            .dismissed
            .as_deref()
            .and_then(|d| self.text.strip_prefix(d));
        if self.query().is_some() || gone.is_some_and(|rest| !rest.contains('@')) {
            return None;
        }
        let picked = self.mentioned.iter().map(|m| m.name.as_str());
        let members = self.members.iter().flatten().map(String::as_str);
        let picked: Vec<&str> = picked.chain(members).collect();
        mentions::typing(&self.text[..self.cursor], &picked)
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

    /// The @ menu as last drawn.
    #[cfg(test)]
    pub(crate) fn shown_mentions(&self) -> MentionMenu {
        self.mention_menu.borrow().clone()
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
        self.mention_choice.take();
        self.highlight_first();
        self.mentioned.push(mention);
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
        self.keep_dismissed();
        self.cursor = 0;
        self.active = None;
        self.highlight_first();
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
        self.keep_dismissed();
        self.cursor = cursor;
        self.active = None;
        self.grouping = None;
        ComposerAction::Changed
    }

    fn insert(&mut self, text: &str) {
        self.text.insert_str(self.cursor, text);
        self.keep_dismissed();
        self.cursor += text.len();
        self.active = None;
        self.highlight_first();
    }

    /// The command name being typed, while the menu may show.
    fn query(&self) -> Option<&str> {
        let typing = commands::typing(&self.text).filter(|_| self.members.is_none());
        typing.filter(|_| self.dismissed.as_deref() != Some(&self.text))
    }

    fn pick(&mut self, name: &str) -> ComposerAction {
        self.set_text(&format!("/{name} "));
        ComposerAction::Changed
    }
}
