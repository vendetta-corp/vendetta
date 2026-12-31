//! Composer input handling, `@` mentions, sending, replies, card choices, and transcript scrolling.
use super::{
    CardHit, ChatView, ComposerAction, Dialog, Focus, Outcome, Reading, composer, model, transcript,
};
use crossterm::event::KeyEvent;
use std::collections::HashSet;
use std::ops::Range;
use std::time::Instant;
use vendetta_kit::chat_row;
use vendetta_kit::mention_menu::{self, MentionChat, MentionMenuInput, MentionRow, MentionTask};
use vendetta_kit::mentions;
use vendetta_kit::models::{AgentState, Topic};
use vendetta_ui_common::icons::{Icon, IconSet};

impl ChatView {
    pub(super) fn composer_key(&mut self, key: KeyEvent) -> Outcome {
        // Chords the box does not read itself act as anywhere else.
        if let Some(action) = self.keys.action(key, true) {
            return self.act(action);
        }
        let action = self.composer.key(key, &self.keys);
        match action {
            ComposerAction::Send => self.send(false),
            ComposerAction::Queue => self.send(true),
            // Esc drops a reply first, as the apps' does; again, it leaves.
            ComposerAction::Leave if self.composer.reply_to.is_some() => self.cancel_reply(),
            ComposerAction::Leave => self.focus = Focus::Chat,
            ComposerAction::Editor => self.edit_wanted = true,
            ComposerAction::Stop => {
                if let Some(topic) = self.model.open.clone() {
                    self.stop(&topic);
                }
            }
            ComposerAction::RecallOlder | ComposerAction::RecallNewer => {
                if let Some(topic) = self.model.open.clone() {
                    let sent = self.sent(&topic);
                    let older = matches!(action, ComposerAction::RecallOlder);
                    self.composer.recall(&sent, older);
                }
            }
            ComposerAction::Changed => {
                if self.composer.text().contains('@') {
                    self.model.ask_tasks();
                    if let Some(topic) = self.model.open.clone() {
                        self.model.ask_people(&topic);
                    }
                }
                if let Some(topic) = self.composer_topic.clone() {
                    self.remember_draft(&topic);
                    self.drafts.save(false);
                }
            }
            ComposerAction::None | ComposerAction::Removed => {}
        }
        Outcome::Stay
    }

    /// The menu of what the @ typed can name, as the apps' orders and narrows
    /// it: a shared chat's other people and the message's photos, the agents
    /// of the project chosen, then the tasks.
    pub(super) fn mentions(&self, icons: &IconSet, now_ms: i64) -> composer::MentionMenu {
        let Some(term) = self.composer.mention_query() else {
            return composer::MentionMenu::default();
        };
        let open = self.model.open.as_deref();
        let people = open.and_then(|topic| self.model.people.get(topic));
        let mut first: Vec<composer::Mention> = people
            .into_iter()
            .flatten()
            .map(|(name, shown)| composer::Mention {
                kind: "person",
                id: name.clone(),
                name: shown.clone(),
                details: Vec::new(),
            })
            .collect();
        let group = self.open_group().map(|(topic, group)| (&topic.id, group));
        let members = group.and_then(|(id, _)| self.model.group_view(id));
        let members = members.map(|view| view.members).unwrap_or_default();
        first.extend(members.iter().map(|member| composer::Mention {
            kind: "member",
            id: member.no.to_string(),
            name: member.name.clone(),
            details: vec!["In this group".to_owned()],
        }));
        first.extend(self.composer.photo_mentions());
        let state = &self.model.chat.state;
        let is_member = |id: &str| members.iter().any(|it| it.topic.as_deref() == Some(id));
        let chats = state.topics.values().filter(|chat| match chat.master {
            _ if chat.group_chat.is_some() || is_member(&chat.id) => false,
            // One Master, as the list has it.
            true => state.list.master.as_ref() == Some(&chat.id),
            false => !chat.title.trim().is_empty(),
        });
        let mut chats: Vec<MentionChat> = chats.map(|chat| self.mention_chat(chat)).collect();
        let mut tasks: Vec<&(String, String, String)> = self.model.tasks.iter().collect();
        // Written after an @, each of these would ask an agent of the group.
        if let Some((_, group)) = group {
            let is_free = |titles: Vec<String>| {
                let read = vendetta_kit::group::read_as_members(group, &titles);
                move |at: u32| !read.contains(&at)
            };
            let free = is_free(chats.iter().map(|chat| chat.title.clone()).collect());
            let mut at = 0..;
            chats.retain(|_| at.next().is_some_and(&free));
            let free = is_free(tasks.iter().map(|(_, title, _)| title.clone()).collect());
            let mut at = 0..;
            tasks.retain(|_| at.next().is_some_and(&free));
        }
        let choice = self.composer.mention_choice();
        let input = MentionMenuInput {
            sections: state.list.sections.iter().map(|s| s.id.clone()).collect(),
            chats,
            tasks: (tasks.iter())
                .map(|(_, title, project)| MentionTask {
                    title: title.clone(),
                    project: project.clone(),
                })
                .collect(),
            first: first.iter().map(|m| m.name.clone()).collect(),
            open: open.map(str::to_owned),
            chosen: choice.project,
            term: term.to_owned(),
            older: choice.older,
            now_ms,
        };
        let menu = mention_menu::menu(&input);
        let named = |mention| composer::MentionRow::Named {
            mention,
            glyph: None,
            age: String::new(),
        };
        let everywhere = menu.chosen == mention_menu::ALL;
        let row = |row| match row {
            MentionRow::First { index } => named(first[index as usize].clone()),
            MentionRow::Chat { index } => self.mention_row(
                &input.chats[index as usize],
                term,
                everywhere,
                icons,
                now_ms,
            ),
            MentionRow::Task { index } => {
                let (id, title, project) = tasks[index as usize];
                named(composer::Mention {
                    kind: "task",
                    id: id.clone(),
                    name: title.clone(),
                    details: vec!["Task".to_owned(), project.clone()],
                })
            }
            MentionRow::Older { count } => composer::MentionRow::Older(count),
            MentionRow::Elsewhere { count } => composer::MentionRow::Elsewhere(count),
        };
        composer::MentionMenu {
            rows: menu.rows.into_iter().map(row).collect(),
            projects: menu.projects,
            chosen: menu.chosen,
            over: menu.over,
        }
    }

    /// An agent's row; its project is said where the bar shows every one's,
    /// its harness when that is what was typed.
    fn mention_row(
        &self,
        chat: &MentionChat,
        term: &str,
        everywhere: bool,
        icons: &IconSet,
        now_ms: i64,
    ) -> composer::MentionRow {
        let state = AgentState::parse(&chat.state);
        let shown = super::list::shown(Some(state));
        let glyph = shown.map_or(icons.get(Icon::Exited), |shown| shown.icon(icons));
        let age = chat_row::known(Some(chat.active_ms));
        let age = age.map(|since| chat_row::waited(since, now_ms));
        let mut details = Vec::new();
        if !mention_menu::marks(&chat.harness, term).is_empty() {
            details.push(chat.harness.clone());
        }
        details.push(chat.computer.clone());
        if everywhere {
            details.push(chat.project_title.clone());
        }
        if !chat.manager.is_empty() {
            details.push(format!("under {}", chat.manager));
        }
        details.retain(|detail| !detail.is_empty());
        composer::MentionRow::Named {
            mention: composer::Mention {
                kind: "agent",
                id: chat.topic.clone(),
                name: chat.title.clone(),
                details,
            },
            glyph: Some((glyph, crate::plugin_page::state_color(shown))),
            age: match (state, age) {
                (AgentState::Exited, Some(age)) => format!("ended {age}"),
                (AgentState::Exited, None) => "ended".to_owned(),
                (_, age) => age.unwrap_or_default(),
            },
        }
    }

    fn mention_chat(&self, chat: &Topic) -> MentionChat {
        let state = &self.model.chat.state;
        let group = chat.group.as_ref().and_then(|id| state.groups.get(id));
        let mut managers = chat.managers.iter().filter_map(|id| self.model.topic(id));
        MentionChat {
            topic: chat.id.clone(),
            title: match chat.master {
                true => "Master".to_owned(),
                false => chat.title.clone(),
            },
            project: chat.group.clone().filter(|_| group.is_some()),
            project_title: group.map_or("Other".to_owned(), |g| g.title()),
            computer: vendetta_kit::place::full(
                chat.worker.as_ref().map(|worker| worker.name.clone()),
                chat.sandbox.as_ref().map(|sandbox| sandbox.name.clone()),
            )
            .unwrap_or_default(),
            manager: managers
                .find(|manager| !manager.master)
                .map_or(String::new(), |manager| manager.title.clone()),
            harness: chat
                .provider
                .as_deref()
                .map(crate::harnesses::name)
                .unwrap_or_default(),
            state: chat.state.name().to_owned(),
            active_ms: self.model.chat.activity(chat),
        }
    }

    /// The people of the open shared chat the message names, by name, making
    /// it a note; and what keeps it from going as one.
    pub(super) fn note_people(&self) -> (Vec<String>, Option<&'static str>) {
        let people = self
            .model
            .open
            .as_ref()
            .and_then(|topic| self.model.people.get(topic));
        let Some(people) = people.filter(|p| !p.is_empty()) else {
            return (Vec::new(), None);
        };
        let shown: Vec<&str> = people.iter().map(|(_, shown)| shown.as_str()).collect();
        let named: Vec<String> = mentions::people_named(self.composer.text(), &shown)
            .into_iter()
            .map(|at| people[at].0.clone())
            .collect();
        if named.is_empty() {
            return (named, None);
        }
        let attached = !self.composer.attachments().is_empty();
        let reply = self.composer.reply_to.is_some();
        let held = match (attached, reply) {
            (true, true) => Some("Remove the attachments and the reply to send it as a note."),
            (true, false) => Some("Remove the attachments to send it as a note."),
            (false, true) => Some("Cancel the reply to send it as a note."),
            (false, false) => None,
        };
        (named, held)
    }

    /// What the owner sent to a chat, newest first, for Up to recall.
    pub(super) fn sent(&self, topic: &str) -> Vec<String> {
        let mut sent: Vec<String> = Vec::new();
        for message in self.model.chat.drawn(topic).iter().rev() {
            let text = message.text.trim();
            if message.is_own() && !text.is_empty() && sent.last().is_none_or(|last| last != text) {
                sent.push(text.to_owned());
            }
        }
        sent
    }

    /// Sends the composer's text to the open chat, or queues it for after
    /// the agent's turn. To a new agent still starting, a send waits here.
    pub(super) fn send(&mut self, queue: bool) {
        let Some(topic) = self.model.open.clone() else {
            return;
        };
        let text = self.composer.text().trim().to_owned();
        let attached = !self.composer.attachments().is_empty();
        if text.is_empty() && !attached {
            return;
        }
        if let Some(note) = self
            .model
            .topic(&topic)
            .and_then(|t| self.model.read_only(t))
        {
            self.model.toast = Some((note, true));
            return;
        }
        if queue && self.open_group().is_some() {
            self.model.toast = Some((vendetta_kit::group::NO_QUEUE.into(), false));
            return;
        }
        // Naming a person of a shared chat makes it a note for its people,
        // never the agent: text alone, no reply, never queued.
        let (people, held) = self.note_people();
        if !people.is_empty() {
            if let Some(held) = held {
                self.model.toast = Some((held.into(), true));
            } else if !text.is_empty() && !self.model.noting(&topic) {
                self.model.note(&topic, &text, &people);
            }
            return;
        }
        let starting = self.model.topic(&topic).is_some_and(|t| t.start.is_some());
        let named = self.composer.references();
        if queue && (starting || attached) {
            let why = if starting {
                "The agent is still starting. Enter sends it once that is ready."
            } else {
                "Attachments go with a send, not the queue."
            };
            self.model.toast = Some((why.into(), false));
            return;
        }
        if queue {
            self.model.queue_naming(&topic, &text, &named);
        } else {
            let reply = self.composer.reply_to.as_ref().map(|(id, _)| id.clone());
            let attachments = self.composer.attachments().to_vec();
            if self
                .model
                .send(&topic, &text, reply.as_deref(), &attachments, &named)
                .is_none()
            {
                return;
            }
            self.composer.take_attachments();
        }
        self.composer.set_text("");
        self.composer.reply_to = None;
        // A card answered in words: its next step takes the keys.
        if std::mem::take(&mut self.composer.answering) {
            self.focus = Focus::Chat;
        }
        self.forget_draft(&topic);
        self.drafts.save(true);
        let ui = self.model.ui(&topic);
        ui.draft.clear();
        ui.reply_to = None;
        ui.mentioned.clear();
        ui.view.scroll = 0;
        ui.view.selected = None;
        self.generation += 1;
    }

    /// Drops the reply the message box is set to, keeping its text.
    pub(super) fn cancel_reply(&mut self) {
        self.composer.reply_to = None;
        self.composer.answering = false;
        if let Some(topic) = self.composer_topic.clone() {
            self.model.ui(&topic).reply_to = None;
            self.remember_draft(&topic);
            self.drafts.save(true);
        }
    }

    pub(super) fn reply(&mut self) {
        let Some(topic) = self.model.open.clone() else {
            return;
        };
        let Some(id) = self.model.ui(&topic).view.selected.clone() else {
            self.model.toast = Some(("Select a message first (↑/↓).".into(), false));
            return;
        };
        let message = self.model.chat.shown(Some(&topic), &id);
        let quote = message
            .as_ref()
            .map(|m| m.text.lines().next().unwrap_or_default().to_owned())
            .unwrap_or_default();
        if message.is_none() && self.open_group().is_some() {
            let own = "It is answered on its card, or in its own chat.";
            self.model.toast = Some((own.into(), false));
            return;
        }
        // Drawn from the message log, it is named by its row.
        let id = message.and_then(|m| m.row).unwrap_or(id);
        self.composer.reply_to = Some((id, quote));
        self.composer.answering = false;
        self.focus = Focus::Composer;
    }

    /// Ctrl+X: ends a running turn, as the apps' Stop button; else stops the
    /// agent after asking, or forces a stop that did not end it.
    pub(super) fn stop(&mut self, topic: &str) {
        let Some(chat) = self.model.topic(topic) else {
            return;
        };
        if chat.group_chat.is_some() {
            // It has no agent of its own to stop.
            let stops = self.model.group_view(topic).is_some_and(|view| view.stops);
            if stops && !self.model.interrupting(topic) {
                self.model.interrupt(topic);
            }
            return;
        }
        if chat.shared.is_some() {
            self.model.toast = Some(("Stopping it stays with its sharer.".into(), true));
            return;
        }
        if let Some(note) = self.model.unreachable(chat) {
            self.model.toast = Some((note, true));
            return;
        }
        if chat.state == AgentState::Running && chat.stopping_ms.is_none() {
            // One interrupt at a time, as the apps' Stop waits for its answer.
            if !self.model.interrupting(topic) {
                self.model.interrupt(topic);
            }
        } else if chat.state != AgentState::Exited {
            self.dialog = Some(Dialog::Stop {
                topic: topic.to_owned(),
            });
        }
    }

    /// The open chat's card a digit answers, as last drawn: the selected
    /// message's, else the newest. Several in a group stand where each was asked, the newest
    /// anywhere: then the selected alone.
    fn asking_card(&self) -> Option<&CardHit> {
        let open = self.model.open.as_deref()?;
        let drawn = self.drawn.as_ref().filter(|drawn| drawn.topic == open)?;
        let selected = self.model.chats.get(open)?.view.selected.as_deref();
        let cards = &drawn.transcript.cards;
        selected
            .and_then(|id| cards.iter().find(|card| card.message == id))
            .or_else(|| {
                let mut newest = cards.iter().rev().filter(|_| !drawn.transcript.several);
                newest.find(|card| !card.choices.is_empty())
            })
    }

    /// No card is the one a key answers: true when that is as several ask, which it says.
    fn asks_which(&mut self) -> bool {
        let several = (self.drawn.as_ref())
            .is_some_and(|drawn| drawn.transcript.several && !drawn.transcript.cards.is_empty());
        if several {
            let says = "Several cards wait: select one, then answer.";
            self.model.toast = Some((says.into(), true));
        }
        several
    }

    /// Notes when the card a digit answers came to stand there, once drawn,
    /// and drops any open confirmation whose card offer changed or vanished.
    pub(super) fn watch_card(&mut self) {
        let stale = match &self.dialog {
            Some(Dialog::Press {
                topic,
                message,
                data,
                says,
                ..
            }) => !self.card_still_offers(topic.as_deref(), message, data, says.as_deref()),
            Some(Dialog::DenyWords {
                topic,
                message,
                data,
                ..
            }) => !self.card_still_offers(topic.as_deref(), message, data, None),
            _ => false,
        };
        if stale {
            self.dialog = None;
        }
        let moved = std::mem::take(&mut self.moved);
        let known = self.asked.as_ref().map(|(card, _)| card);
        let now = match (self.asking_card(), known) {
            (Some(card), Some(known)) if card.same(known) => return,
            (card, _) => card.cloned(),
        };
        // One the owner selected was on screen, read, when they did.
        let selected = moved
            && self
                .model
                .open
                .as_deref()
                .and_then(|open| self.model.chats.get(open)?.view.selected.as_deref())
                .is_some_and(|id| now.as_ref().is_some_and(|card| card.message == id));
        self.asked = now.map(|card| (card, (!selected).then(Instant::now)));
    }

    /// Whether `lines` are on screen, and whether all of them are: more than
    /// fit are by their end.
    fn in_sight(&self, lines: &Range<usize>) -> (bool, bool) {
        let seen = self.drawn.as_ref().map_or(0..0, |drawn| drawn.seen.clone());
        let ends = lines.end <= seen.end;
        let whole = ends && lines.start >= seen.start;
        (whole || (ends && lines.len() > seen.len()), whole)
    }

    /// Picks a choice of the open chat's card by its number: the selected
    /// message's card, else the newest ([`Self::asking_card`]). It answers only what is read: a card
    /// out of sight is shown first, one that just came waits a moment, and
    /// what allows a request not all on screen asks over all of it.
    pub(super) fn pick_card(&mut self, digit: char) -> bool {
        let Some(index) = digit.to_digit(10).filter(|d| *d > 0) else {
            return false;
        };
        // With no chat open, as after its deletion, a digit is the list's.
        let Some(open) = &self.model.open else {
            return false;
        };
        // None is meant for a chat not drawn yet.
        if self.drawn.as_ref().is_none_or(|drawn| drawn.topic != *open) {
            return true;
        }
        let Some(card) = self.asking_card().cloned() else {
            return self.asks_which();
        };
        let Some(choice) = card.choices.get(index as usize - 1) else {
            return false;
        };
        let (in_sight, whole) = self.in_sight(&card.lines);
        let held = self.asked.as_ref().is_some_and(|(asked, since)| {
            asked.same(&card) && since.is_some_and(|at| at.elapsed() < self.answer_guard)
        });
        if held || !in_sight {
            if !in_sight {
                self.show_lines(&card.lines);
                self.asked = Some((card, Some(Instant::now())));
            }
            self.model.toast = Some(("Read the card, then answer.".into(), true));
            return true;
        }
        if let Some(prompt) = &choice.words {
            self.dialog = Some(Dialog::DenyWords {
                topic: card.topic.clone(),
                message: card.message.clone(),
                data: choice.data.clone(),
                title: prompt.title.clone(),
                prompt: prompt.prompt.clone(),
                action: prompt.action.clone(),
                words: String::new(),
            });
        } else if choice.role.as_deref() == Some("reply") {
            self.answers_elsewhere(&card, choice);
            // Other / custom and the note: the reply to the card is the answer.
            self.model
                .press(card.topic.as_deref(), &card.message, &choice.data);
            // Quoting the question, as the apps do.
            let question = self
                .model
                .chat
                .shown(card.topic.as_deref(), &card.message)
                .and_then(|m| {
                    // Its prompt is the step's heading, then the question.
                    let prompt = m.question.as_ref()?.prompt.clone();
                    prompt
                        .lines()
                        .rfind(|l| !l.trim().is_empty())
                        .map(str::to_owned)
                })
                .unwrap_or_else(|| choice.label.clone());
            self.composer.reply_to = Some((card.message.clone(), question));
            self.composer.answering = true;
            self.focus = Focus::Composer;
        } else if let Some(first) = choice.first.as_ref().filter(|f| f.always || !whole) {
            self.dialog = Some(Dialog::Press {
                topic: card.topic.clone(),
                message: card.message.clone(),
                data: choice.data.clone(),
                says: None,
                opened: Instant::now(),
                reading: Box::new(Reading::new(&first.call)),
                always: false,
            });
        } else {
            if choice.toggles
                && let Some(print) = self
                    .model
                    .chat
                    .shown(card.topic.as_deref(), &card.message)
                    .map(|message| transcript::card_print(&message))
                && let Some(topic) = self.model.open.clone()
            {
                // The router answers a toggle with a toast: the tick is kept here.
                let toggled = &mut self.model.ui(&topic).view.toggled;
                let entry = toggled
                    .entry(card.message.clone())
                    .or_insert_with(|| (print, HashSet::new()));
                if entry.0 != print {
                    *entry = (print, HashSet::new());
                }
                if !entry.1.remove(&choice.data) {
                    entry.1.insert(choice.data.clone());
                }
                self.generation += 1;
            }
            self.model
                .press(card.topic.as_deref(), &card.message, &choice.data);
        }
        true
    }

    /// Always allow on the open chat's approval card: shows the rules it saves
    /// whole before a second press confirms.
    pub(super) fn pick_always(&mut self) -> bool {
        let Some(open) = &self.model.open else {
            return false;
        };
        if self.drawn.as_ref().is_none_or(|drawn| drawn.topic != *open) {
            return true;
        }
        let Some(card) = self.asking_card().cloned() else {
            return self.asks_which();
        };
        let Some(always) = card.always.clone() else {
            return false;
        };
        let (in_sight, _) = self.in_sight(&card.lines);
        let held = self.asked.as_ref().is_some_and(|(asked, since)| {
            asked.same(&card) && since.is_some_and(|at| at.elapsed() < self.answer_guard)
        });
        if held || !in_sight {
            if !in_sight {
                self.show_lines(&card.lines);
                self.asked = Some((card, Some(Instant::now())));
            }
            self.model.toast = Some(("Read the card, then answer.".into(), true));
            return true;
        }
        self.dialog = Some(Dialog::Press {
            topic: card.topic.clone(),
            message: card.message.clone(),
            data: always.always.data.clone(),
            says: Some(always.always.says.clone()),
            opened: Instant::now(),
            reading: Box::new(Reading::always(&always.call, &always.always)),
            always: true,
        });
        true
    }

    /// Whether the message still offers the exact button (and, for Always allow,
    /// the exact rule text) that was shown when the confirmation opened.
    pub(super) fn card_still_offers(
        &self,
        topic: Option<&str>,
        message: &str,
        data: &str,
        says: Option<&str>,
    ) -> bool {
        let Some(found) = self.model.chat.shown(topic, message) else {
            return false;
        };
        let Some(approval) = &found.approval else {
            return false;
        };
        let card = vendetta_kit::approval::card(approval, found.always.as_ref(), found.deny_words);
        if !card.open || card.note.is_some() {
            return false;
        }
        match says {
            Some(shown_says) => card
                .always
                .is_some_and(|a| a.data == data && a.says == shown_says),
            None => found
                .buttons
                .iter()
                .flatten()
                .any(|button| button.data == data),
        }
    }

    pub(super) fn select_message(&mut self, by: isize) {
        let Some(topic) = self.reading() else {
            return;
        };
        let Some(drawn) = &self.drawn else {
            return;
        };
        let ids: Vec<(String, std::ops::Range<usize>)> = drawn.transcript.spans.clone();
        let total = drawn.transcript.lines.len();
        if ids.is_empty() {
            return;
        }
        let height = self.height.max(1);
        let view = &mut self.model.ui(&topic).view;
        let bottom = total.saturating_sub(view.scroll);
        let top = bottom.saturating_sub(height);
        // The marker of what is below covers the last line while scrolled.
        let seen = bottom - usize::from(view.scroll > 0 && bottom > top);
        let shows = |range: &std::ops::Range<usize>| range.start < seen && range.end > top;
        let whole = |range: &std::ops::Range<usize>| range.start >= top && range.end <= seen;
        // A selection scrolled out of sight starts again from what shows.
        let at = view
            .selected
            .as_ref()
            .and_then(|id| ids.iter().position(|(i, _)| i == id))
            .filter(|&at| shows(&ids[at].1));
        let next = match at {
            // Up from the lowest message showing, Down from the highest.
            None if by < 0 => ids
                .iter()
                .rposition(|(_, range)| whole(range))
                .or_else(|| ids.iter().rposition(|(_, range)| shows(range)))
                .unwrap_or(ids.len() - 1),
            None if view.scroll == 0 => return,
            None => match ids
                .iter()
                .position(|(_, range)| whole(range))
                .or_else(|| ids.iter().position(|(_, range)| shows(range)))
            {
                Some(first) => first,
                None => return,
            },
            Some(at) => {
                let next = at as isize + by;
                if next >= ids.len() as isize {
                    view.selected = None;
                    view.scroll = 0;
                    self.generation += 1;
                    return;
                }
                next.max(0) as usize
            }
        };
        view.selected = Some(ids[next].0.clone());
        self.moved = true;
        // Keep the selected message on screen.
        let range = &ids[next].1;
        let bottom = total.saturating_sub(view.scroll);
        let top = bottom.saturating_sub(height);
        if range.start < top {
            view.scroll = total.saturating_sub(range.start + height);
        } else if range.end > bottom {
            view.scroll = total.saturating_sub(range.end);
        }
        self.generation += 1;
    }

    /// Scrolls the transcript so that `lines` end at its foot, above the
    /// marker of what is below.
    fn show_lines(&mut self, lines: &Range<usize>) {
        let total = self
            .drawn
            .as_ref()
            .map_or(0, |drawn| drawn.transcript.lines.len());
        if let Some(topic) = self.model.open.clone() {
            self.model.ui(&topic).view.scroll = total.saturating_sub(lines.end + 1);
        }
        if self.at_bottom() {
            self.mark_read();
        }
    }

    /// shows more of the messages held, then asks Vendetta for older ones.
    pub(super) fn scroll(&mut self, by: isize) {
        let Some(topic) = self.reading() else {
            return;
        };
        let (total, earlier) = self
            .drawn
            .as_ref()
            .map_or((0, false), |d| (d.transcript.lines.len(), d.earlier));
        let height = self.height.max(1);
        let top = (total + self.notes).saturating_sub(height);
        let ui = self.model.ui(&topic);
        let wanted = (ui.view.scroll as isize + by).max(0) as usize;
        ui.view.scroll = wanted.min(top);
        if wanted > top || ui.view.scroll == top && by > 0 {
            if earlier {
                ui.window += model::WINDOW;
                self.generation += 1;
            } else if self.model.log.shown {
                self.older_saved();
            } else {
                self.model.load_older(&topic);
            }
        }
        if self.at_bottom() {
            self.mark_read();
        }
    }
}
