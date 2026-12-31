//! Key routing, list/search/dialog navigation, and preview panel input for `ChatView`.
use super::{
    ChatAction, ChatView, Dialog, Focus, Outcome, Start, chat_actions, jobs, list, nav, now_ms,
    planning, queue, snooze, transcript, usage,
};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use vendetta_kit::logins::KitLoginEntry;
use vendetta_kit::models::AgentState;
use vendetta_kit::waiting;

impl ChatView {
    pub(crate) fn paste(&mut self, text: &str) {
        if let Some(dialog) = self.dialog.as_mut() {
            match dialog {
                Dialog::DenyWords { words, .. } => {
                    words.push_str(&crate::dialog::one_line(text));
                }
                Dialog::Rename { name, .. } => {
                    name.push_str(&crate::dialog::one_line(text));
                }
                Dialog::Picture { input, .. } => {
                    input.push_str(&crate::dialog::one_line(text));
                }
                Dialog::Agents(agents) => agents.paste(&crate::dialog::one_line(text)),
                Dialog::NewGroup(group) => group.paste(&crate::dialog::one_line(text)),
                _ => {}
            }
            return;
        }
        match self.focus {
            Focus::Search if self.model.log.shown => {
                self.search_saved(|query| query.push_str(&crate::dialog::one_line(text)));
            }
            _ if self.model.log.shown => {}
            Focus::Composer => {
                if !self.paste_files(text) {
                    self.composer.paste(text);
                }
            }
            Focus::Search => {
                self.filter.query.push_str(&crate::dialog::one_line(text));
                self.rebuild();
            }
            Focus::List | Focus::Chat if self.model.open.is_some() => {
                self.focus = Focus::Composer;
                if !self.paste_files(text) {
                    self.composer.paste(text);
                }
            }
            _ => {}
        }
        if self.focus == Focus::Composer
            && let Some(topic) = self.composer_topic.clone()
        {
            self.remember_draft(&topic);
            self.drafts.save(false);
        }
    }

    pub(crate) fn key(&mut self, key: KeyEvent) -> Outcome {
        let outcome = self.handle(key);
        self.deliver();
        self.flush();
        outcome
    }

    pub(super) fn handle(&mut self, key: KeyEvent) -> Outcome {
        self.model.toast = None;
        if self.help {
            // Arrows and pages scroll the overlay; any other key closes it.
            let by: isize = match key.code {
                KeyCode::Down | KeyCode::Char('j') => 1,
                KeyCode::Up | KeyCode::Char('k') => -1,
                KeyCode::PageDown | KeyCode::Char(' ') => 10,
                KeyCode::PageUp => -10,
                KeyCode::Home => isize::MIN / 2,
                KeyCode::End => isize::MAX / 2,
                _ => {
                    self.help = false;
                    return Outcome::Stay;
                }
            };
            self.help_scroll = (self.help_scroll as isize).saturating_add(by).max(0) as usize;
            return Outcome::Stay;
        }
        if let Some(Dialog::Hosts(picker)) = &mut self.dialog {
            let picked = picker.key(key);
            return self.host_picked(picked);
        }
        if self.dialog.is_some() {
            self.dialog_key(key);
            return Outcome::Stay;
        }
        if self.chat_menu.is_some() {
            return self.chat_menu_key(key);
        }
        if self.reading_key(key) {
            return Outcome::Stay;
        }
        if matches!(self.start, Start::Planning(_) | Start::Off(_)) {
            return match self.keys.action(key, false) {
                Some(ChatAction::CheatSheet) => {
                    self.help = true;
                    self.help_scroll = 0;
                    Outcome::Stay
                }
                Some(ChatAction::Connect) => self.pick_host(None),
                Some(ChatAction::RetryHistory) => {
                    if let Start::Off(off) = &mut self.start
                        && off.again.is_none()
                    {
                        off.again = Some(planning(self.wake.clone(), self.chosen.clone()));
                    }
                    Outcome::Stay
                }
                _ => Outcome::Stay,
            };
        }
        if self.focus == Focus::List {
            self.list_key_at = Some(std::time::Instant::now());
        }
        match self.focus {
            Focus::Search if self.model.log.shown => {
                self.saved_search_key(key);
                return Outcome::Stay;
            }
            Focus::Search => return self.search_key(key),
            Focus::Composer => return self.composer_key(key),
            Focus::List | Focus::Chat => {}
        }
        let page = self.page.take();
        // After `g`, a plugin page's letter opens it on the Overview.
        if std::mem::take(&mut self.going) {
            if let KeyCode::Char(c) = key.code
                && key.modifiers.is_empty()
            {
                match self.nav_letters().into_iter().find(|n| n.letter == c) {
                    Some(nav) => {
                        return Outcome::Page {
                            plugin: nav.plugin,
                            page: nav.page,
                        };
                    }
                    None => self.model.toast = Some((format!("No plugin page has {c}."), true)),
                }
            }
            return Outcome::Stay;
        }
        if self.model.log.shown {
            return self.saved_key(key, page);
        }
        // Rename and Delete are the terminal's own fixed keys.
        if key.modifiers.is_empty() {
            match key.code {
                KeyCode::F(2) => return self.rename(),
                KeyCode::Delete => return self.delete(),
                _ => {}
            }
        }
        match self.keys.action(key, false) {
            Some(ChatAction::Row(digit)) => {
                let digit = char::from(b'0' + digit);
                // In the open chat a digit presses the card's button.
                if page.is_none() && self.focus == Focus::Chat && self.pick_card(digit) {
                    return Outcome::Stay;
                }
                self.open_row(list::row_index(page, digit));
                Outcome::Stay
            }
            // A page letter waits for its digit.
            Some(ChatAction::ListPage(letter)) => {
                self.page = Some(letter);
                Outcome::Stay
            }
            Some(action) => self.act(action),
            None => {
                self.navigate(key);
                Outcome::Stay
            }
        }
    }

    /// What Usage & context's chat's agent can switch to, and its provider:
    /// none until its provider is read, or where it can't switch live.
    pub(super) fn usage_choices(&self, topic: &str) -> Option<(usage::Choices, String)> {
        let info = &self.model.infos.get(topic)?.read.as_ref()?.0;
        let provider = info.provider.clone();
        let model = info.model.as_ref().map_or("", |model| &model.id);
        let choices = usage::choices(&provider, model, self.model.topic(topic)?)?;
        Some((choices, provider))
    }

    /// The logins Usage & context's chat's agent can go on with, the one it
    /// runs on selected: none until its login is read, or where none is to pick.
    pub(super) fn usage_logins(&self, topic: &str) -> Vec<KitLoginEntry> {
        let read = self
            .model
            .infos
            .get(topic)
            .and_then(|info| info.read.as_ref());
        let (Some((info, _)), Some(topic)) = (read, self.model.topic(topic)) else {
            return Vec::new();
        };
        if !vendetta_kit::chat_menu::login_offered(
            &vendetta_kit::chat_menu::Chat::of(topic),
            self.model.unreachable(topic).is_some(),
            self.model.chat.state.features.restart_login,
        ) {
            return Vec::new();
        }
        let host = topic.worker.as_ref().map(|worker| worker.name.clone());
        crate::launch_options::running_logins(&vendetta_kit::logins::Running {
            provider: info.provider.clone(),
            worker: topic
                .worker
                .as_ref()
                .filter(|worker| self.own_worker() != Some(worker.id.as_str()))
                .and(host.clone()),
            login: info.login,
            logins: info.logins.clone(),
            host,
            ..Default::default()
        })
    }

    /// The plugins' pages by letter, as the worker gives them.
    pub(crate) fn nav_letters(&self) -> Vec<nav::NavLetter> {
        nav::letters(&self.model.contributions)
    }

    /// The chat Rename and Delete act on: in the list, its selected row;
    /// else the open chat.
    pub(super) fn acted_on(&self) -> Option<String> {
        match self.focus {
            Focus::List => self.selected_topic().or_else(|| self.model.open.clone()),
            _ => self.model.open.clone().or_else(|| self.selected_topic()),
        }
    }

    pub(super) fn rename(&mut self) -> Outcome {
        if let Some(topic) = self.acted_on() {
            let name = self
                .model
                .topic(&topic)
                .map(|t| t.title.clone())
                .unwrap_or_default();
            self.dialog = Some(Dialog::Rename { topic, name });
        }
        Outcome::Stay
    }

    pub(super) fn delete(&mut self) -> Outcome {
        let mut topics: Vec<String> = self.picked.iter().cloned().collect();
        topics.sort();
        if topics.is_empty() {
            topics.extend(self.acted_on());
        }
        if !topics.is_empty() {
            self.dialog = Some(Dialog::Delete { topics });
        }
        Outcome::Stay
    }

    /// Whether keys go to text being typed: the message box or the search.
    /// Ctrl+C in the message box: empties it when it holds text, which the
    /// next Ctrl+C would quit with. False when there was none.
    pub(crate) fn clear_box(&mut self) -> bool {
        if self.focus != Focus::Composer || !self.composer.clear() {
            return false;
        }
        if let Some(topic) = self.composer_topic.clone() {
            self.remember_draft(&topic);
            self.drafts.save(true);
        }
        self.model.toast = Some((
            "Cleared · Ctrl+Z brings it back; Ctrl+C again quits".into(),
            false,
        ));
        true
    }

    pub(crate) fn typing(&self) -> bool {
        matches!(self.focus, Focus::Composer | Focus::Search)
    }

    /// Enter on a selected `edits_link` (`vendetta://page/diff/work-…`) opens
    /// that plugin page directly in the chooser.
    pub(super) fn open_edit_link(&self) -> Option<Outcome> {
        let topic = self.model.open.as_deref()?;
        let id = self.model.chats.get(topic)?.view.selected.as_deref()?;
        let url = id.strip_prefix(transcript::EDIT_LINK_PREFIX)?;
        let (plugin, page) = vendetta_kit::ui::diff::page_link(url)?;
        Some(Outcome::Page { plugin, page })
    }

    /// Enter on the selected folded run, live edit card, expandable tool row,
    /// approval settled or longer than its card shows, or answered question
    /// opens or closes it; true when it was one.
    pub(super) fn toggle_selected(&mut self) -> bool {
        let Some(topic) = self.reading() else {
            return false;
        };
        let Some(id) = self.model.ui(&topic).view.selected.clone() else {
            return false;
        };
        if let Some(key) = transcript::tool_part_key(&id).map(str::to_owned) {
            let opening = {
                let unfolded = &mut self.model.ui(&topic).view.unfolded;
                if unfolded.remove(&id) {
                    false
                } else {
                    unfolded.insert(id);
                    true
                }
            };
            if opening {
                self.model.request_tool_detail(&topic, &key);
            }
            self.generation += 1;
            return true;
        }
        let foldable = id.starts_with("responses-")
            || id.starts_with(transcript::EDIT_PREFIX)
            || self.held_message(&id).is_some_and(|message| {
                let pending = self.drawn.as_ref().is_some_and(|d| {
                    d.transcript
                        .cards
                        .iter()
                        .any(|c| c.message == id && !c.choices.is_empty())
                });
                vendetta_kit::rows::is_resolved_question(&message)
                    || transcript::is_team_update(&message)
                    || message.answered.is_some()
                    || message.approval.as_ref().is_some_and(|a| {
                        !pending || vendetta_kit::approval::card(a, None, false).folds()
                    })
            });
        if !foldable {
            return false;
        }
        let unfolded = &mut self.model.ui(&topic).view.unfolded;
        if !unfolded.remove(&id) {
            unfolded.insert(id);
        }
        self.generation += 1;
        true
    }

    pub(super) fn act(&mut self, action: ChatAction) -> Outcome {
        let open = self.model.open.clone();
        match action {
            ChatAction::AlwaysAllow => {
                if self.focus == Focus::Chat {
                    self.pick_always();
                }
            }
            ChatAction::SearchChats => self.focus = Focus::Search,
            ChatAction::AllChats => self.show_saved(),
            ChatAction::NewAgent => return self.new_agent(),
            ChatAction::SelectAgents => {
                if let Some(topic) = self.selected_topic()
                    && !self.picked.remove(&topic)
                {
                    self.picked.insert(topic);
                }
            }
            ChatAction::MarkAllRead => self.model.mark_all_read(),
            ChatAction::MarkRead => {
                if let Some(topic) = open.or_else(|| self.selected_topic()) {
                    self.model.mark_read(&topic);
                }
            }
            ChatAction::Master | ChatAction::TalkToMaster => {
                let master = self
                    .model
                    .chat
                    .state
                    .topics
                    .values()
                    .filter(|t| t.master)
                    .max_by_key(|t| self.model.chat.activity(t))
                    .map(|t| t.id.clone());
                match master {
                    Some(master) => {
                        self.open_chat(&master);
                        if action == ChatAction::TalkToMaster {
                            self.focus = Focus::Composer;
                        }
                    }
                    None => self.model.toast = Some(("No Master chat yet.".into(), false)),
                }
            }
            ChatAction::Chats => {
                self.filter.project = None;
                self.focus = Focus::List;
                self.rebuild();
            }
            ChatAction::History => return Outcome::History,
            ChatAction::Tree | ChatAction::Projects => {
                self.filter.layout = if action == ChatAction::Tree {
                    list::Layout::Tree
                } else {
                    list::Layout::Projects
                };
                self.filter.project = None;
                self.rebuild();
            }
            ChatAction::NextChat | ChatAction::PreviousChat => {
                self.step_chat(action == ChatAction::NextChat);
            }
            ChatAction::NextWaiting | ChatAction::PreviousWaiting => {
                self.step_waiting(action == ChatAction::NextWaiting);
            }
            ChatAction::FocusComposer => {
                if self.focus == Focus::List {
                    self.open_selected();
                } else if self.focus == Focus::Chat
                    && let Some(page) = self.open_edit_link()
                {
                    return page;
                } else if open.is_some()
                    && !(self.focus == Focus::Chat
                        && (self.toggle_selected() || self.open_attachments()))
                {
                    self.focus = Focus::Composer;
                }
            }
            ChatAction::SendDraft => self.send(false),
            ChatAction::AttachFile => self.prompt_file(),
            ChatAction::PasteImage => self.paste_clipboard(),
            ChatAction::CloseChat => {
                if open.is_some() {
                    self.close_chat();
                } else if !self.filter.query.is_empty() || self.filter.project.is_some() {
                    self.filter.query.clear();
                    self.filter.project = None;
                    self.rebuild();
                }
            }
            ChatAction::Back => {
                // The chat open before, to flip between two, as the apps' Back.
                if let Some(previous) = self
                    .previous_chat
                    .clone()
                    .filter(|previous| self.model.topic(previous).is_some())
                {
                    self.open_chat(&previous);
                } else if self.focus == Focus::Chat {
                    self.focus = Focus::List;
                } else if self.filter.project.is_some() {
                    self.filter.project = None;
                    self.rebuild();
                }
            }
            ChatAction::CheatSheet => {
                self.help = true;
                self.help_scroll = 0;
            }
            ChatAction::Overview => return Outcome::Overview,
            ChatAction::Tasks => return Outcome::Tasks,
            ChatAction::Calendar => return Outcome::Calendar,
            ChatAction::Schedules => return Outcome::Schedules,
            ChatAction::Reply => self.reply(),
            ChatAction::MessageActions => self.open_menu(),
            ChatAction::CopyMessage => self.copy_message(),
            ChatAction::FindInChat => self.start_find(),
            ChatAction::GoToPage => {
                self.going = true;
                self.model.toast = Some(("A plugin page's letter…".into(), false));
            }
            ChatAction::MoveUp => {
                if self.focus == Focus::List {
                    self.reorder_selected(-1);
                }
            }
            ChatAction::MoveDown => {
                if self.focus == Focus::List {
                    self.reorder_selected(1);
                }
            }
            ChatAction::Stop => {
                if let Some(topic) = open {
                    self.stop(&topic);
                }
            }
            ChatAction::Queue => {
                let read_only = open
                    .as_deref()
                    .and_then(|topic| self.model.topic(topic))
                    .and_then(|topic| self.model.unreachable(topic));
                if let Some(note) = read_only {
                    self.model.toast = Some((note, true));
                } else if self.open_group().is_some() {
                    self.model.toast = Some((vendetta_kit::group::NO_QUEUE.into(), false));
                } else if let Some(topic) = open {
                    self.dialog = Some(Dialog::Queue(queue::QueueDialog::new(&topic)));
                }
            }
            ChatAction::Jobs => {
                if self.open_group().is_some() {
                    self.model.toast = Some((vendetta_kit::group::NO_TERMINAL.into(), false));
                } else if let Some(topic) = open {
                    self.dialog = Some(Dialog::Jobs(jobs::JobsDialog::new(&topic)));
                }
            }
            ChatAction::RetryHistory => {
                let started = open
                    .as_deref()
                    .is_some_and(|topic| self.model.retry_start(topic));
                if !started {
                    self.model.retry_live();
                }
            }
            ChatAction::ToggleView => {
                return Outcome::Hide {
                    chat: self.open_name(),
                };
            }
            ChatAction::OpenPane => return self.terminal(),
            ChatAction::Connect => return self.pick_host(None),
            ChatAction::ChatActions => self.open_chat_menu(),
            ChatAction::Switcher => return Outcome::Switcher,
            ChatAction::SelectPrevious | ChatAction::SelectNext => {
                let by = if action == ChatAction::SelectNext {
                    1
                } else {
                    -1
                };
                match self.focus {
                    Focus::Chat => self.select_message(by),
                    _ => self.move_selection(by),
                }
            }
            ChatAction::ScrollUp
            | ChatAction::ScrollDown
            | ChatAction::HalfPageUp
            | ChatAction::HalfPageDown
            | ChatAction::LineUp
            | ChatAction::LineDown => {
                let page = self.height.max(1) as isize;
                let height = match action {
                    ChatAction::HalfPageUp | ChatAction::HalfPageDown => (page / 2).max(1),
                    ChatAction::LineUp | ChatAction::LineDown => 1,
                    _ => page,
                };
                let up = matches!(
                    action,
                    ChatAction::ScrollUp | ChatAction::HalfPageUp | ChatAction::LineUp
                );
                match self.focus {
                    Focus::Chat => self.scroll(if up { height } else { -height }),
                    _ => self.move_selection(if up { -height } else { height }),
                }
            }
            ChatAction::Top => match self.focus {
                Focus::Chat => self.scroll(isize::MAX / 2),
                _ => self.move_selection(isize::MIN / 2),
            },
            ChatAction::Bottom => match self.focus {
                Focus::Chat => {
                    if let Some(topic) = self.reading() {
                        let view = &mut self.model.ui(&topic).view;
                        view.scroll = 0;
                        view.selected = None;
                        self.generation += 1;
                        self.mark_read();
                    }
                }
                _ => self.move_selection(isize::MAX / 2),
            },
            // Handled before an action is looked up.
            ChatAction::Row(_) | ChatAction::ListPage(_) => {}
        }
        Outcome::Stay
    }

    /// Keys no binding names: Right opens the selected row, Left leaves the chat.
    pub(super) fn navigate(&mut self, key: KeyEvent) {
        match (self.focus, key.code) {
            (Focus::List, KeyCode::Right) => self.open_selected(),
            (Focus::Chat, KeyCode::Left) => self.focus = Focus::List,
            _ => {}
        }
    }

    pub(super) fn move_selection(&mut self, by: isize) {
        if self.model.log.shown {
            let chats = self.model.log_list().chats.len();
            let selected = &mut self.model.log.selected;
            *selected = crate::select::step(*selected, by, chats);
            return;
        }
        self.selected = crate::select::step(self.selected, by, self.rows.len());
    }

    pub(super) fn selected_topic(&self) -> Option<String> {
        self.rows.get(self.selected)?.topic().map(str::to_owned)
    }

    pub(super) fn open_selected(&mut self) {
        match self.rows.get(self.selected).cloned() {
            Some(list::Row::Chat { topic, .. }) => self.open_chat(&topic),
            Some(list::Row::Section { title, .. })
                if self.filter.layout == list::Layout::Projects =>
            {
                self.filter.project = Some(title);
                self.selected = 0;
                self.rebuild();
            }
            _ => {}
        }
    }

    /// Opens the `index`th chat row, as its key says.
    pub(super) fn open_row(&mut self, index: Option<usize>) {
        let Some(index) = index else {
            return;
        };
        let topic = self
            .rows
            .iter()
            .filter_map(list::Row::topic)
            .nth(index)
            .map(str::to_owned);
        if let Some(topic) = topic {
            self.open_chat(&topic);
        }
    }

    pub(super) fn step_chat(&mut self, forward: bool) {
        let chats: Vec<&str> = self.rows.iter().filter_map(list::Row::topic).collect();
        if chats.is_empty() {
            return;
        }
        let at = self
            .model
            .open
            .as_deref()
            .or(self.rows.get(self.selected).and_then(list::Row::topic))
            .and_then(|topic| chats.iter().position(|t| *t == topic));
        let next = match (at, forward) {
            (None, _) => 0,
            (Some(at), true) => crate::select::down(at, chats.len()),
            (Some(at), false) => at.saturating_sub(1),
        };
        let topic = chats[next].to_owned();
        self.open_chat(&topic);
    }

    /// Tab: opens the next chat needing the owner (`waiting::next`), every
    /// chat of the layout counted whatever the search shows.
    /// Ctrl+R's label, as the owner bound it.
    pub(super) fn retry_label(&self) -> String {
        self.keys
            .labels(ChatAction::RetryHistory)
            .first()
            .cloned()
            .unwrap_or_else(|| "Ctrl+R".into())
    }

    pub(super) fn step_waiting(&mut self, forward: bool) {
        let all = list::Filter {
            layout: self.filter.layout,
            ..list::Filter::default()
        };
        let chats: Vec<waiting::Waiting> = list::rows(&self.model, &all)
            .iter()
            .filter_map(list::Row::topic)
            .filter_map(|id| self.model.topic(id))
            .map(|topic| waiting::Waiting {
                id: topic.id.clone(),
                state: (self.model.state_of(topic).unwrap_or(AgentState::Unknown))
                    .counted(topic.group_chat.is_some()),
                unread: self.model.unread(&topic.id),
                muted: topic.muted,
            })
            .collect();
        // From the open chat, else from the top of the list.
        let current = self.model.open.clone();
        match waiting::next(&chats, current.as_deref(), forward) {
            Some(topic) => {
                let topic = topic.to_owned();
                if !self.filter.query.is_empty()
                    && !self
                        .rows
                        .iter()
                        .any(|row| row.topic() == Some(topic.as_str()))
                {
                    self.filter.query.clear();
                    self.rebuild();
                }
                self.open_chat(&topic);
            }
            None => self.model.toast = Some(("Nothing else needs you.".into(), false)),
        }
    }

    pub(super) fn search_key(&mut self, key: KeyEvent) -> Outcome {
        match key.code {
            KeyCode::Esc => {
                self.filter.query.clear();
                self.focus = Focus::List;
            }
            KeyCode::Enter => self.focus = Focus::List,
            KeyCode::Down => {
                self.focus = Focus::List;
                self.move_selection(1);
            }
            KeyCode::Backspace => {
                self.filter.query.pop();
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.filter.query.clear()
            }
            KeyCode::Char(c) if crate::keys::plain(&key) => self.filter.query.push(c),
            _ => return Outcome::Stay,
        }
        self.rebuild();
        // The first chat that matches is the one Enter opens.
        if let Some(first) = self.rows.iter().position(|row| row.topic().is_some()) {
            self.selected = first;
        }
        Outcome::Stay
    }

    /// The mouse wheel: over the transcript it scrolls it, over the list it
    /// moves the list's selection, three lines a notch as the switcher's.
    pub(crate) fn mouse(&mut self, mouse: crossterm::event::MouseEvent) {
        use crossterm::event::MouseEventKind;
        let by: isize = match mouse.kind {
            MouseEventKind::ScrollUp => 3,
            MouseEventKind::ScrollDown => -3,
            _ => return,
        };
        // What a dialog asks to be read scrolls, not the chat behind it.
        if let Some(Dialog::Press { reading, .. }) = &mut self.dialog {
            reading.scroll(-by as i32);
            return;
        }
        let at = ratatui::layout::Position::new(mouse.column, mouse.row);
        if self.transcript_area.contains(at) && self.reading().is_some() {
            self.scroll(by);
        } else if self.list_area.contains(at) {
            self.move_selection(-by);
        }
    }

    pub(super) fn new_agent(&mut self) -> Outcome {
        let topic = self
            .model
            .open
            .clone()
            .or_else(|| self.selected_topic())
            .and_then(|t| self.model.topic(&t).cloned());
        let section = self
            .rows
            .get(..=self.selected)
            .unwrap_or(&self.rows)
            .iter()
            .rev()
            .find_map(|row| match row {
                list::Row::Section { id, .. } => Some(id.clone()),
                list::Row::Chat { .. } => None,
            });
        // The section of chats in no project, and Chats with none yet, name no group.
        let group = topic
            .as_ref()
            .and_then(|t| t.group.clone())
            .or_else(|| section.clone())
            .and_then(|id| self.model.chat.state.groups.get(&id));
        if let Some((name, by)) = group.and_then(|g| Some((&g.name, g.shared_by.as_ref()?))) {
            return Outcome::NewSharedAgent {
                project: name.clone(),
                by: by.clone(),
            };
        }
        // A project with no chats yet has no group: its section's id names it.
        let empty = section.as_deref().filter(|_| topic.is_none());
        let project = match group {
            Some(group) => &group.name,
            None => empty
                .and_then(|id| id.strip_prefix("project:"))
                .unwrap_or_default(),
        }
        .to_owned();
        let cwd = topic
            .and_then(|t| t.checkout)
            .map(|c| c.path)
            .unwrap_or_default();
        Outcome::NewAgent { project, cwd }
    }

    pub(super) fn dialog_key(&mut self, key: KeyEvent) {
        let Some(dialog) = self.dialog.as_mut() else {
            return;
        };
        if let Dialog::Queue(queue) = dialog {
            if !queue.key(key, &mut self.model) {
                self.dialog = None;
            }
            return;
        }
        if let Dialog::Agents(agents) = dialog {
            match agents.key(key, &mut self.model) {
                super::group::Asked::Stay => {}
                super::group::Asked::Close => self.dialog = None,
                super::group::Asked::Open(topic) => {
                    self.dialog = None;
                    self.open_chat(&topic);
                }
            }
            return;
        }
        if let Dialog::NewGroup(group) = dialog {
            if !group.key(key, &mut self.model) {
                self.dialog = None;
            }
            return;
        }
        if let Dialog::Jobs(view) = dialog {
            if !view.key(key) {
                self.dialog = None;
            }
            return;
        }
        if let Dialog::Usage(view) = dialog {
            let topic = view.topic.clone();
            let mut view = view.clone();
            let choices = self.usage_choices(&topic);
            let logins = self.usage_logins(&topic);
            let asked = view.key(key, choices.as_ref().map(|(c, _)| c), &logins);
            self.dialog = Some(Dialog::Usage(view));
            match asked {
                usage::Asked::Stay => {}
                usage::Asked::Close => self.dialog = None,
                usage::Asked::Refresh => self.model.read_info(&topic),
                usage::Asked::Choose { model, effort } => {
                    if let Some((_, provider)) = choices {
                        self.model.set_choice(&topic, &provider, &model, &effort);
                    }
                }
                usage::Asked::Login(login) => self.ask_login(&topic, &login),
            }
            return;
        }
        let confirm = key.code == KeyCode::Enter;
        if key.code == KeyCode::Esc {
            self.dialog = None;
            return;
        }
        if matches!(dialog, Dialog::Attach { .. }) {
            self.prompt_key(key);
            return;
        }
        match dialog {
            Dialog::DenyWords {
                topic,
                message,
                data,
                words,
                ..
            } => match key.code {
                KeyCode::Enter => {
                    let (topic, message, data, words) =
                        (topic.clone(), message.clone(), data.clone(), words.clone());
                    self.dialog = None;
                    if self.card_still_offers(topic.as_deref(), &message, &data, None) {
                        self.model
                            .press_with(topic.as_deref(), &message, &data, Some(&words));
                    }
                }
                KeyCode::Backspace => {
                    words.pop();
                }
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    words.clear()
                }
                KeyCode::Char(c) if crate::keys::plain(&key) => words.push(c),
                _ => {}
            },
            Dialog::Rename { topic, name } => match key.code {
                // A group has no name of its own to fall back to.
                KeyCode::Enter
                    if name.trim().is_empty()
                        && self
                            .model
                            .topic(topic)
                            .is_some_and(|t| t.group_chat.is_some()) => {}
                KeyCode::Enter => {
                    let (topic, name) = (topic.clone(), name.clone());
                    self.dialog = None;
                    self.model.rename(&topic, &name);
                }
                KeyCode::Backspace => {
                    name.pop();
                }
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => name.clear(),
                KeyCode::Char(c) if crate::keys::plain(&key) => name.push(c),
                _ => {}
            },
            Dialog::Picture { topic, input } => match key.code {
                KeyCode::Enter => {
                    let (topic, input) = (topic.clone(), input.clone());
                    match chat_actions::picture_args(&topic, &input) {
                        Ok(args) => {
                            self.dialog = None;
                            self.model
                                .agent_action(&topic, "avatar", args, Default::default());
                        }
                        Err(error) => self.model.toast = Some((error, true)),
                    }
                }
                KeyCode::Backspace => {
                    input.pop();
                }
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    input.clear()
                }
                KeyCode::Char(c) if crate::keys::plain(&key) => input.push(c),
                _ => {}
            },
            Dialog::Snooze(picker) => match picker.key(key, now_ms(), snooze::local_offset_min()) {
                snooze::Picked::Stay => {}
                snooze::Picked::Refused(why) => self.model.toast = Some((why, true)),
                snooze::Picked::Until(until_ms) => {
                    let topic = picker.topic.clone();
                    self.dialog = None;
                    self.model.agent_action(
                        &topic,
                        "snooze",
                        serde_json::json!({"topic": topic, "until_ms": until_ms}),
                        Default::default(),
                    );
                }
            },
            Dialog::Move(dialog) => {
                let in_turn = self.model.topic(&dialog.topic).is_some_and(|t| {
                    super::chat_move::in_turn(t, self.model.unreachable(t).is_some())
                });
                match dialog.key(key, in_turn, now_ms()) {
                    super::chat_move::Action::Stay => {}
                    super::chat_move::Action::Close => self.dialog = None,
                    action => self.run_move_action(action),
                }
            }
            Dialog::Managers(managers) => {
                if let Some(save) = managers.key(key, &self.model) {
                    self.dialog = None;
                    let (topic, picked, subject) = save;
                    self.model.agent_action(
                        &topic,
                        "managers",
                        serde_json::json!({"topic": topic, "managers": picked}),
                        subject,
                    );
                }
            }
            Dialog::Delete { topics } if confirm || key.code == KeyCode::Char('y') => {
                let topics = std::mem::take(topics);
                self.dialog = None;
                for topic in &topics {
                    self.model.delete(topic);
                    self.picked.remove(topic);
                }
            }
            Dialog::Stop { topic } if confirm || key.code == KeyCode::Char('y') => {
                let topic = topic.clone();
                self.dialog = None;
                self.model.stop(&topic);
            }
            // Only once its end was on screen, the answer guard has elapsed, and not from key repeat.
            Dialog::Press {
                reading, opened, ..
            } if (confirm || key.code == KeyCode::Char('y'))
                && key.kind != KeyEventKind::Repeat
                && opened.elapsed() >= self.answer_guard
                && reading.read() =>
            {
                if let Some(Dialog::Press {
                    topic,
                    message,
                    data,
                    says,
                    ..
                }) = self.dialog.take()
                    && self.card_still_offers(topic.as_deref(), &message, &data, says.as_deref())
                {
                    self.model.press(topic.as_deref(), &message, &data);
                }
            }
            Dialog::Press { reading, .. } => match key.code {
                KeyCode::Down | KeyCode::Char('j') => reading.scroll(1),
                KeyCode::Up | KeyCode::Char('k') => reading.scroll(-1),
                KeyCode::PageDown | KeyCode::Char(' ') => reading.page(true),
                KeyCode::PageUp => reading.page(false),
                _ => {}
            },
            Dialog::Confirm { .. } if confirm || key.code == KeyCode::Char('y') => {
                if let Some(Dialog::Confirm {
                    topic,
                    action,
                    args,
                    subject,
                    ..
                }) = self.dialog.take()
                {
                    self.model.agent_action(&topic, action, args, subject);
                }
            }
            _ => {}
        }
    }

    /// Keys from the preview: the open chat's, never the list's.
    pub(crate) fn panel_key(&mut self, key: KeyEvent) -> Outcome {
        if self.overlay_open() {
            return self.key(key);
        }
        if matches!(self.focus, Focus::List | Focus::Search) {
            self.focus = Focus::Chat;
        }
        match self.keys.action(key, self.focus == Focus::Composer) {
            // Closing it, or going back, returns to the agents.
            Some(ChatAction::CloseChat | ChatAction::Back) => Outcome::Hide { chat: None },
            // The list's keys have no list here: the Chats view takes them.
            Some(
                ChatAction::Chats
                | ChatAction::SearchChats
                | ChatAction::NextChat
                | ChatAction::PreviousChat
                | ChatAction::NextWaiting
                | ChatAction::PreviousWaiting
                | ChatAction::ListPage(_)
                | ChatAction::Master
                | ChatAction::TalkToMaster
                | ChatAction::Connect,
            ) => Outcome::ToChats(key),
            // A digit presses the open card's button, never opens a row.
            Some(ChatAction::Row(digit)) if self.focus == Focus::Chat => {
                self.pick_card(char::from(b'0' + digit));
                self.flush();
                Outcome::Stay
            }
            _ => self.key(key),
        }
    }
}
