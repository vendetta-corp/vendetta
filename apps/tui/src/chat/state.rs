//! List ordering/holding, draft persistence, conversation lookup, and panel state for `ChatView`.
use super::{ByChat, ChatName, ChatView, Focus, KeyNames, Lifecycle, composer, drafts, hold, list};
use vendetta_kit::models::Topic;

impl ChatView {
    /// Whether the list's rows keep their order: a key went to it within
    /// [`hold`].
    pub(super) fn holding(&self) -> bool {
        self.focus == Focus::List && self.list_key_at.is_some_and(|at| at.elapsed() < hold())
    }

    /// The rows again after a frame: while the list holds its order, the
    /// same chats stay where they were; one added or gone lists them anew.
    pub(super) fn relist(&mut self) {
        if self.holding() {
            let rows = list::rows(&self.model, &self.filter);
            // The same chats where they were, each as it is now: a chat that
            // exited changes its band, not which chat it is.
            let kept: Option<Vec<list::Row>> = (rows.len() == self.rows.len())
                .then(|| {
                    self.rows
                        .iter()
                        .map(|old| rows.iter().find(|row| row.same_place(old)).cloned())
                        .collect()
                })
                .flatten();
            if let Some(kept) = kept {
                self.held = kept != rows;
                self.rows = kept;
                self.restore_drafts();
                return;
            }
        }
        self.held = false;
        self.rebuild();
    }

    /// Moves the selected chat one slot up (`delta < 0`) or down (`delta > 0`)
    /// among its siblings, synced to all apps: those of its depth beneath the
    /// same manager in its band (pinned, declared, live, exited).
    pub(super) fn reorder_selected(&mut self, delta: isize) {
        let Some(list::Row::Chat { topic, .. }) = self.rows.get(self.selected).cloned() else {
            return;
        };
        if self
            .model
            .chat
            .state
            .topics
            .get(&topic)
            .is_some_and(|t| t.master)
        {
            return;
        }
        // Find section bounds surrounding `self.selected`.
        let sec_start = (0..=self.selected)
            .rev()
            .find(|&i| matches!(self.rows[i], list::Row::Section { .. }))
            .map_or(0, |i| i + 1);
        let sec_end = ((self.selected + 1)..self.rows.len())
            .find(|&i| matches!(self.rows[i], list::Row::Section { .. }))
            .unwrap_or(self.rows.len());
        let section: Vec<(String, (u32, Option<vendetta_app_wire::ListBand>))> = (sec_start
            ..sec_end)
            .filter_map(|i| match &self.rows[i] {
                list::Row::Chat { topic, depth, band } => Some((topic.clone(), (*depth, *band))),
                list::Row::Section { .. } => None,
            })
            .collect();
        let places: Vec<_> = section.iter().map(|(_, place)| *place).collect();
        let siblings: Vec<String> =
            vendetta_list_order::siblings(&places, self.selected - sec_start)
                .into_iter()
                .map(|at| section[at].0.clone())
                .collect();
        let Some(pos) = siblings.iter().position(|t| t == &topic) else {
            return;
        };
        let target = if delta < 0 {
            if pos == 0 {
                return;
            }
            pos - 1
        } else {
            if pos + 1 >= siblings.len() {
                return;
            }
            pos + 1
        };
        let mut next = siblings;
        next.swap(pos, target);
        self.model.reorder_agents(next);
        self.list_key_at = None;
        self.rebuild();
        if let Some(new_idx) = self
            .rows
            .iter()
            .position(|r| r.topic() == Some(topic.as_str()))
        {
            self.selected = new_idx;
        }
    }

    pub(super) fn rebuild(&mut self) {
        self.held = false;
        self.restore_drafts();
        let selected = self.rows.get(self.selected).cloned();
        self.rows = list::rows(&self.model, &self.filter);
        if let Some(selected) = selected
            && let Some(index) = self.rows.iter().position(|row| *row == selected)
        {
            self.selected = index;
        }
        self.selected = crate::select::within(self.selected, self.rows.len());
    }

    /// Each chat's unread replies, for the switcher's rows.
    pub(crate) fn unread_by_chat(&self) -> ByChat<usize> {
        let mut out = ByChat::default();
        for topic in self.model.chat.state.topics.values() {
            let unread = self.model.unread(&topic.id);
            if unread > 0 {
                out.insert(ChatName::of(topic), unread);
            }
        }
        out
    }

    /// What the owner did with each chat, and its git.
    pub(crate) fn lifecycle_by_chat(&self) -> ByChat<Lifecycle> {
        let mut out = ByChat::default();
        for topic in self.model.chat.state.topics.values() {
            let lifecycle = Lifecycle {
                topic: topic.id.clone(),
                snoozed_until_ms: topic.snoozed_until_ms,
                settled: topic.settled.is_some(),
                git: topic.git,
            };
            out.insert(ChatName::of(topic), lifecycle);
        }
        out
    }

    /// This worker's id in its coordinator's fleet, once known.
    pub(crate) fn own_worker(&self) -> Option<&str> {
        self.model.own_worker.as_deref()
    }

    /// The worker's id as last read: one it had not learned when Chats
    /// started, or that changed since.
    pub(crate) fn set_own_worker(&mut self, id: &str) {
        if self.own_worker() != Some(id) {
            self.model.own_worker = Some(id.to_owned());
        }
    }

    /// The names of the agent whose conversation is `key`.
    pub(crate) fn names(&self, key: &str) -> KeyNames {
        KeyNames::of(key, self.own_worker())
    }

    pub(crate) fn open(&self) -> Option<&Topic> {
        self.model.topic(self.model.open.as_deref()?)
    }

    /// What names the open chat's agent: none with no chat open.
    pub(crate) fn open_name(&self) -> Option<ChatName> {
        self.open().map(ChatName::of)
    }

    /// The message to write in the owner's editor, once Alt+Shift+E asked.
    pub(crate) fn take_edit(&mut self) -> Option<String> {
        std::mem::take(&mut self.edit_wanted).then(|| self.composer.text().to_owned())
    }

    /// What came back from the owner's editor: the box's new text, what it
    /// names kept; an editor that failed leaves it as it was.
    pub(crate) fn edited(&mut self, edited: anyhow::Result<Option<String>>) {
        match edited {
            Ok(Some(text)) => {
                let mentioned = self.composer.mentioned().to_vec();
                self.composer.restore(&text, mentioned);
                self.focus = Focus::Composer;
                if let Some(topic) = self.composer_topic.clone() {
                    self.remember_draft(&topic);
                    self.drafts.save(false);
                }
            }
            Ok(None) => {
                self.model.toast = Some((
                    "The editor quit with an error; the message is as it was.".into(),
                    true,
                ));
            }
            Err(error) => self.model.toast = Some((format!("{error:#}"), true)),
        }
        self.generation += 1;
    }

    /// Takes this view's images off the screen while another program has it.
    pub(crate) fn hide_images(&mut self) {
        self.images.clear();
        self.generation += 1;
    }

    /// Opens a chat: its draft in the composer, read, its commands asked for.
    pub(crate) fn open_chat(&mut self, topic: &str) {
        self.leave_saved();
        if let Some(open) = self.model.open.clone().filter(|open| open != topic) {
            self.previous_chat = Some(open);
        }
        self.keep_draft();
        self.model.open_chat(topic);
        let ui = self.model.ui(topic);
        let draft = ui.draft.clone();
        let reply = ui.reply_to.clone();
        let mentioned = ui.mentioned.clone();
        self.composer.restore(&draft, mentioned);
        self.composer.reply_to = reply;
        self.composer.answering = false;
        self.composer_topic = Some(topic.to_owned());
        if draft.contains('@') {
            self.model.ask_people(topic);
        }
        self.generation += 1;
        if let Some(index) = self.rows.iter().position(|row| row.topic() == Some(topic)) {
            self.selected = index;
        }
        self.focus = Focus::Chat;
        // Its card came just now, even where it was seen before.
        self.asked = None;
        self.moved = false;
        self.flush();
    }

    pub(super) fn keep_draft(&mut self) {
        if let Some(topic) = self.composer_topic.take() {
            let text = self.composer.text().to_owned();
            let reply = self.composer.reply_to.clone();
            let mentioned = self.composer.mentioned().to_vec();
            self.remember_draft(&topic);
            self.drafts.save(true);
            let ui = self.model.ui(&topic);
            ui.draft = text;
            ui.reply_to = reply;
            ui.mentioned = mentioned;
        }
    }

    /// Keeps the composer's draft, its reply and what it names, as `topic`'s
    /// for the next run.
    pub(super) fn remember_draft(&mut self, topic: &str) {
        let draft = drafts::Draft {
            text: self.composer.text().to_owned(),
            reply_to: self.composer.reply_to.clone(),
            mentions: self
                .composer
                .mentioned()
                .iter()
                .map(|m| (m.kind.to_owned(), m.id.clone(), m.name.clone()))
                .collect(),
        };
        if self.model.topic(topic).is_some() {
            self.drafts.set(topic, draft);
        }
    }

    /// Puts refused words back in `topic`'s message box, before what was typed since.
    pub(super) fn give_back(&mut self, topic: &str, text: String) {
        let joined = |typed: &str| match typed.trim() {
            "" => text.clone(),
            _ => format!("{text}\n\n{typed}"),
        };
        if self.model.open.as_deref() == Some(topic) {
            let words = joined(self.composer.text());
            self.composer.set_text(&words);
        } else {
            let mut draft = self.drafts.get(topic).cloned().unwrap_or_default();
            draft.text = joined(&draft.text);
            self.drafts.set(topic, draft);
        }
    }

    /// Drops `topic`'s kept draft, as it went.
    pub(super) fn forget_draft(&mut self, topic: &str) {
        self.drafts.set(topic, drafts::Draft::default());
    }

    /// Puts the drafts kept from an earlier run into the chats that have none.
    pub(super) fn restore_drafts(&mut self) {
        if self.drafts.kept.is_empty() {
            return;
        }
        let found: Vec<(String, drafts::Draft)> = self
            .model
            .chat
            .state
            .topics
            .keys()
            .filter_map(|id| Some((id.clone(), self.drafts.get(id)?.clone())))
            .collect();
        for (topic, draft) in found {
            let mentioned: Vec<composer::Mention> = draft
                .mentions
                .iter()
                .filter_map(|(kind, id, name)| {
                    Some(composer::Mention {
                        kind: composer::Mention::kind_of(kind)?,
                        id: id.clone(),
                        name: name.clone(),
                        details: Vec::new(),
                    })
                })
                .collect();
            if self.composer_topic.as_deref() == Some(topic.as_str()) {
                if self.composer.text().is_empty() {
                    self.composer.restore(&draft.text, mentioned);
                    self.composer.reply_to = draft.reply_to;
                }
                continue;
            }
            let ui = self.model.ui(&topic);
            if ui.draft.is_empty() {
                ui.draft = draft.text;
                ui.reply_to = draft.reply_to;
                ui.mentioned = mentioned;
            }
        }
    }

    /// Writes the drafts at once, as the chooser closes.
    pub(crate) fn save_drafts(&mut self) {
        if let Some(topic) = self.composer_topic.clone() {
            self.remember_draft(&topic);
        }
        self.drafts.save(true);
    }

    pub(super) fn close_chat(&mut self) {
        self.keep_draft();
        if let Some(open) = self.model.open.take() {
            self.model.clear_tool_details(&open);
            self.previous_chat = Some(open);
        }
        self.drawn = None;
        self.focus = Focus::List;
    }

    /// Opens the chat of an agent the switcher names, by its conversation
    /// key, and on a coordinator its worker's id: false when no chat has it yet.
    /// The chat of the conversation `key` names, when the app lists it.
    pub(crate) fn conversation_topic(&self, key: &str) -> Option<String> {
        self.model.topic_of(&self.names(key))
    }

    /// Marks the chat of the conversation `key` names as read: false when
    /// the app doesn't list it.
    pub(crate) fn mark_conversation_read(&mut self, key: &str) -> bool {
        let Some(topic) = self.conversation_topic(key) else {
            return false;
        };
        self.model.mark_read(&topic);
        self.flush();
        true
    }

    /// Marks every chat as read.
    pub(crate) fn mark_all_read(&mut self) {
        self.model.mark_all_read();
        self.flush();
    }

    pub(crate) fn open_conversation(&mut self, key: &str) -> bool {
        let found = self.conversation_topic(key);
        match found {
            Some(topic) => {
                self.open_chat(&topic);
                true
            }
            None => {
                // It opens where chats do, once it is listed.
                self.leave_saved();
                self.model.want(self.names(key));
                self.model.wanted_topic = None;
                self.sought = Some(key.to_owned());
                self.write_sought = false;
                false
            }
        }
    }

    /// Opens a conversation's chat as `open_conversation` does, its message
    /// box taking the keys: until it is listed no other chat has them.
    pub(crate) fn write_conversation(&mut self, key: &str) -> bool {
        let found = self.open_conversation(key);
        if found {
            // One asked for before does not take the keys from it.
            self.model.wanted = None;
            self.model.wanted_topic = None;
            self.write();
        } else {
            self.close_open();
            self.write_sought = true;
        }
        found
    }

    /// Opens the chat waited for once it is listed; true when it did. The keys
    /// stay where they are, unless its message box was asked for.
    pub(super) fn open_sought(&mut self) -> bool {
        let Some(topic) = self.model.take_wanted() else {
            return false;
        };
        let focus = self.focus;
        self.open_chat(&topic);
        self.focus = if std::mem::take(&mut self.write_sought) {
            Focus::Composer
        } else {
            focus
        };
        true
    }

    /// Why the chat last asked for won't be listed: its agent runs on another
    /// computer than the one the app shows alone.
    pub(crate) fn sought_elsewhere(&self) -> Option<String> {
        let endpoints = self.model.endpoints.as_ref()?;
        let key = self.sought.as_deref()?;
        let runs_on = vendetta_protocol::worker_identity(key).map(|(worker, _)| worker);
        let runs_on = runs_on.or(self.own_worker())?;
        (endpoints.paired_worker() != Some(runs_on)).then(|| endpoints.elsewhere_note())?
    }

    /// The transcript's lines from the bottom it shows, and whether it is at the end.
    pub(super) fn at_bottom(&self) -> bool {
        let Some(topic) = self.model.open.as_deref() else {
            return false;
        };
        self.model
            .chats
            .get(topic)
            .is_none_or(|ui| ui.view.scroll == 0)
    }

    /// The open chat, read while the owner sees it.
    pub(super) fn mark_read(&mut self) {
        if let Some(topic) = self.model.open.clone().filter(|_| self.looking()) {
            self.model.mark_read(&topic);
            self.flush();
        }
    }

    // MARK: Keys

    /// Shows no chat, for the preview while its agent's chat is not listed yet.
    pub(crate) fn close_open(&mut self) {
        if self.model.open.is_some() {
            self.close_chat();
        }
    }

    /// The message box of the open chat takes the keys.
    pub(crate) fn write(&mut self) {
        if self.model.open.is_some() {
            self.focus = Focus::Composer;
        }
    }

    /// Scrolls the open chat from the preview, up when `by` is positive;
    /// zero goes to the newest message.
    pub(crate) fn scroll_panel(&mut self, by: isize) {
        if by == 0 {
            if let Some(topic) = self.model.open.clone() {
                self.model.ui(&topic).view.scroll = 0;
                self.mark_read();
            }
        } else {
            self.scroll(by);
        }
        self.flush();
    }
}
