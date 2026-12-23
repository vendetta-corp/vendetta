//! Page mark drafts, inline composer state, delivery, and mark status helpers.
use super::{
    Composer, Outcome, Screen, Sending, Shown, actions::send_text, list, text, worker::Worker,
    worker::page_from,
};
use crate::{closed::Boxed, keys::Action, plugin_page::View};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::{Value, json};
use vendetta_kit::{
    diffs::{self, Draft},
    page_marks,
    ui::Page,
};

impl Screen {
    pub(super) fn marks_key(shown: &Shown) -> String {
        format!("page_marks:{}/{}", shown.plugin, shown.page)
    }

    /// This viewer's mark drafts on a page, as they were left.
    pub(super) fn kept_drafts(&self, shown: &Shown) -> Vec<Draft> {
        if !self.remembers {
            return Vec::new();
        }
        serde_json::from_value(crate::ui::remembered_value(&Self::marks_key(shown)))
            .unwrap_or_default()
    }

    pub(super) fn save_drafts(&mut self) {
        let (Some(view), Some(shown)) = (&mut self.view, &self.shown) else {
            return;
        };
        view.changed();
        if self.remembers {
            crate::ui::remember_value(
                &Self::marks_key(shown),
                if view.drafts.is_empty() {
                    Value::Null
                } else {
                    serde_json::to_value(&view.drafts).unwrap_or_default()
                },
            );
        }
    }

    /// Drafts whose place left the page go, with a word.
    pub(super) fn prune_drafts(&mut self) {
        let Some(view) = &mut self.view else {
            return;
        };
        let before = view.drafts.len();
        let nodes = &view.page.nodes;
        view.drafts.retain(|draft| {
            nodes.get(&draft.node).is_some_and(|node| {
                diffs::mark_of(node).is_some()
                    && draft.line.is_none_or(|line| {
                        node["lines"]
                            .as_array()
                            .is_some_and(|lines| draft.end_line.unwrap_or(line) < lines.len())
                    })
            })
        });
        let gone = before - view.drafts.len();
        if gone > 0 {
            self.status = Some((
                if gone == 1 {
                    "A mark's place left the page.".into()
                } else {
                    "Some marks' places left the page.".into()
                },
                true,
            ));
            self.save_drafts();
        }
    }

    /// Where a mark is, in words: its file and its lines, or the whole file.
    pub(super) fn place(
        view: &View,
        node: &str,
        line: Option<usize>,
        end_line: Option<usize>,
    ) -> String {
        let Some(found) = view.node(node) else {
            return node.to_owned();
        };
        let mark = diffs::mark_of(found);
        let file = if found["kind"] == "diff_file" {
            Some(found)
        } else {
            view.page.nodes.values().find(|other| {
                other["kind"] == "diff_file"
                    && other["children"]
                        .as_array()
                        .is_some_and(|children| children.iter().any(|child| child == node))
            })
        };
        let named = file
            .and_then(|file| file["path"].as_str())
            .map(str::to_owned)
            .or_else(|| mark.as_ref().map(|mark| mark.item.clone()))
            .unwrap_or_else(|| node.to_owned());
        let at = mark
            .and_then(|mark| diffs::mark_where(&mark, line, end_line))
            .unwrap_or_else(|| "whole file".into());
        format!("{named} · {at}")
    }

    /// `m` or Enter on a line or a file: a line starts a pick and a second
    /// press writes its note; a line or file with a draft edits it.
    pub(super) fn mark(&mut self) {
        let Some(view) = &mut self.view else {
            return;
        };
        if !takes_marks(&view.page) {
            self.status = Some(("This page takes no marks.".into(), true));
            return;
        }
        let Some((key, item)) = view.spot() else {
            return;
        };
        let Some(node) = view.node(&key).cloned() else {
            return;
        };
        if diffs::mark_of(&node).is_none() {
            self.status = Some(("Select a diff line or a file to mark it.".into(), true));
            return;
        }
        let (line, end_line) = match (text(&node["kind"]), item) {
            ("diff_file", None) => (None, None),
            ("diff_hunk", Some(line)) => match view.marking.take() {
                Some((node, anchor)) if node == key => {
                    let (line, end) = diffs::mark_range(anchor, line);
                    (Some(line), end)
                }
                _ => {
                    if let Some(index) = view
                        .drafts
                        .iter()
                        .position(|draft| draft.node == key && draft.line == Some(line))
                    {
                        return self.edit_draft(index);
                    }
                    view.marking = Some((key, line));
                    self.status = Some((
                        "Move to take more lines, then m or Enter to write the note; Esc cancels."
                            .into(),
                        false,
                    ));
                    return;
                }
            },
            _ => {
                self.status = Some(("Select a diff line or a file to mark it.".into(), true));
                return;
            }
        };
        if line.is_none()
            && let Some(index) = view
                .drafts
                .iter()
                .position(|draft| draft.node == key && draft.line.is_none())
        {
            return self.edit_draft(index);
        }
        let place = Self::place(view, &key, line, end_line);
        self.composer = Some(Composer {
            node: key,
            line,
            end_line,
            draft: None,
            place,
            text: String::new(),
        });
    }

    pub(super) fn edit_draft(&mut self, index: usize) {
        let Some(view) = &self.view else {
            return;
        };
        let Some(draft) = view.drafts.get(index) else {
            return;
        };
        self.composer = Some(Composer {
            node: draft.node.clone(),
            line: draft.line,
            end_line: draft.end_line,
            draft: Some(index),
            place: Self::place(view, &draft.node, draft.line, draft.end_line),
            text: draft.note.clone(),
        });
    }

    /// Typing the note; Enter keeps it (an edited one emptied goes), Esc
    /// drops what was typed.
    pub(super) fn composer_key(&mut self, key: KeyEvent, action: Option<Action>) {
        let Some(composer) = &mut self.composer else {
            return;
        };
        if let KeyCode::Char(character) = key.code
            && crate::keys::plain(&key)
        {
            if composer.text.chars().count() < page_marks::MAX_NOTE {
                composer.text.push(character);
            }
            return;
        }
        match action {
            Some(Action::Cancel) => self.composer = None,
            Some(Action::Backspace) => {
                composer.text.pop();
            }
            Some(Action::ClearInput) => composer.text.clear(),
            Some(Action::Confirm) => self.keep_note(),
            _ => {}
        }
    }

    pub(super) fn keep_note(&mut self) {
        let Some(composer) = self.composer.take() else {
            return;
        };
        let Some(view) = &mut self.view else {
            return;
        };
        let note = composer.text.trim().to_owned();
        let words = match composer.draft {
            Some(index) if note.is_empty() => {
                if index < view.drafts.len() {
                    view.drafts.remove(index);
                }
                format!("Mark {} deleted.", index + 1)
            }
            Some(index) => {
                if let Some(draft) = view.drafts.get_mut(index) {
                    draft.note = note;
                }
                format!("Mark {} kept.", index + 1)
            }
            None if note.is_empty() => {
                self.composer = Some(composer);
                self.status = Some(("Write a note for the agent first.".into(), true));
                return;
            }
            None if view.drafts.len() >= page_marks::MAX_MARKS => {
                self.status = Some((
                    format!(
                        "At most {} marks in one send; send these first.",
                        page_marks::MAX_MARKS
                    ),
                    true,
                ));
                return;
            }
            None => {
                view.drafts.push(Draft {
                    node: composer.node,
                    line: composer.line,
                    end_line: composer.end_line,
                    note,
                });
                format!("Mark {} kept.", view.drafts.len())
            }
        };
        self.save_drafts();
        self.status = Some((words, false));
    }

    pub(super) fn open_sending(&mut self) {
        let Some(view) = &mut self.view else {
            return;
        };
        let Some(shown) = self.shown.clone() else {
            return;
        };
        let unsent = self.closed.unsent(&Self::marks_key(&shown));
        view.drafts.splice(0..0, unsent.marks);
        if view.drafts.is_empty() {
            self.status = Some(("Mark a line or a file first.".into(), true));
            return;
        }
        self.sending = Some(Sending {
            shown,
            text: unsent.text,
            selected: 0,
            sending: None,
        });
        self.save_drafts();
    }

    /// Typing the message, the arrows choosing a mark (Enter on it edits it,
    /// Delete deletes it), Ctrl+s or Enter on the message sends them.
    pub(super) fn sending_key(&mut self, key: KeyEvent, action: Option<Action>) {
        let count = self.view.as_ref().map_or(0, |view| view.drafts.len());
        let Some(sending) = &mut self.sending else {
            return;
        };
        if sending.sending.is_some() {
            if action == Some(Action::Cancel) {
                // Its marks go with it; unsent, they are in it again.
                if self.shown.as_ref() == Some(&sending.shown)
                    && let Some(view) = &mut self.view
                {
                    view.drafts.clear();
                }
                self.sending = None;
                self.save_drafts();
            }
            return;
        }
        // The message is row `count`, after the marks.
        let on_message = sending.selected >= count;
        if let KeyCode::Char(character) = key.code
            && crate::keys::plain(&key)
        {
            sending.selected = count;
            sending.text.push(character);
            return;
        }
        if key.code == KeyCode::Char('s') && key.modifiers.contains(KeyModifiers::CONTROL) {
            return self.send_marks();
        }
        if key.code == KeyCode::Delete && !on_message {
            let index = sending.selected;
            if let Some(view) = &mut self.view
                && index < view.drafts.len()
            {
                view.drafts.remove(index);
            }
            self.save_drafts();
            if count <= 1 {
                self.sending = None;
            }
            return;
        }
        match action {
            Some(Action::Cancel) => self.sending = None,
            Some(Action::Up) => sending.selected = sending.selected.saturating_sub(1),
            Some(Action::Down) => sending.selected = (sending.selected + 1).min(count),
            Some(Action::Backspace) if on_message => {
                sending.text.pop();
            }
            Some(Action::ClearInput) if on_message => sending.text.clear(),
            Some(Action::Confirm) if on_message => self.send_marks(),
            Some(Action::Confirm) => {
                let index = sending.selected;
                self.sending = None;
                self.edit_draft(index);
            }
            _ => {}
        }
    }

    pub(super) fn send_marks(&mut self) {
        let worker = self.worker.clone();
        let Some(view) = &self.view else {
            return;
        };
        if let Some(problem) = diffs::drafts_problem(&view.drafts) {
            self.status = Some((format!("{problem}."), true));
            return;
        }
        let drafts = view.drafts.clone();
        let Some(sending) = &mut self.sending else {
            return;
        };
        let (shown, message) = (sending.shown.clone(), sending.text.clone());
        let boxed = Boxed {
            to: Self::marks_key(&shown),
            text: message.clone(),
            marks: drafts.clone(),
        };
        let work = move || {
            let worker = worker.own()?;
            deliver_marks(&worker, &shown.plugin, &shown.page, &drafts, &message)
        };
        sending.sending = Some(self.closed.send(boxed, work, |sent| sent));
    }

    /// Marks sent go from this page; refused, they stay to send again.
    pub(super) fn poll_marks(&mut self) -> Option<Outcome> {
        let result = self
            .sending
            .as_ref()
            .and_then(|sending| sending.sending.as_ref())
            .and_then(|receiver| receiver.try_recv().ok())?;
        match result {
            Ok(notice) => {
                let sent = self.sending.take().map(|sending| sending.shown);
                if let (Some(view), Some(sent)) = (&mut self.view, &sent)
                    && self.shown.as_ref() == Some(sent)
                {
                    view.drafts.clear();
                    view.marking = None;
                }
                if let Some(sent) = &sent
                    && self.remembers
                {
                    crate::ui::remember_value(&Self::marks_key(sent), Value::Null);
                }
                self.save_drafts();
                self.status = Some((notice, false));
            }
            Err((error, keep)) => {
                if keep {
                    if let Some(sending) = &mut self.sending {
                        sending.sending = None;
                    }
                } else {
                    self.sending = None;
                }
                self.status = Some((error, true));
            }
        }
        None
    }
}

/// Whether a page takes the owner's marks: its root names the agent's chat,
/// and some node has `mark`.
pub(super) fn takes_marks(page: &Page) -> bool {
    page.nodes
        .get(&page.root)
        .is_some_and(|root| !text(&root["chat_key"]).is_empty())
        && page
            .nodes
            .values()
            .any(|node| diffs::mark_of(node).is_some())
}

/// Sends the page's marks to the agent its root names, worded against the
/// page as the worker holds it now, as the apps' marks are.
pub(super) fn deliver_marks(
    worker: &Worker,
    plugin: &str,
    page_id: &str,
    drafts: &[Draft],
    message: &str,
) -> Result<String, (String, bool)> {
    let page = page_from(
        worker.call("ui_page", json!({"plugin": plugin, "page": page_id})),
        None,
    )
    .map_err(|error| (format!("Nothing was sent: {error}"), true))?
    .ok_or_else(|| {
        (
            "That page is gone; open it and mark it again.".to_owned(),
            true,
        )
    })?;
    let chat = page
        .nodes
        .get(&page.root)
        .and_then(|root| root["chat_key"].as_str())
        .filter(|chat| !chat.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| {
            (
                "This page names no agent for its marks; nothing was sent.".to_owned(),
                true,
            )
        })?;
    let marks = diffs::page_marks(plugin, page_id, drafts);
    let resolved = page_marks::resolve(&marks, |_, _| Ok(page.clone()))
        .map_err(|error| (format!("Not sent: {error}."), true))?;
    let prompt = page_marks::prompt(Some(message), &resolved.block);
    let listed = worker
        .call("list_agents", json!({}))
        .map_err(|error| (format!("Nothing was sent: {error}"), true))?;
    let agent = list(&listed["agents"])
        .iter()
        .find(|agent| agent["conversation_key"] == chat.as_str())
        .ok_or_else(|| {
            (
                "Its agent isn't running; resume it, then send the marks.".to_owned(),
                true,
            )
        })?;
    let title = match text(&agent["title"]) {
        "" => "the agent",
        title => title,
    };
    let count = drafts.len();
    send_text(worker, text(&agent["id"]), &prompt).map(|_| {
        format!(
            "Sent {count} {} to {title}.",
            if count == 1 { "mark" } else { "marks" }
        )
    })
}
