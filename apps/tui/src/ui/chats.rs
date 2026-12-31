//! The Chats view in the chooser: the switch between it and the agents,
//! its keys, and what it hands back to the chooser's own screens: New agent,
//! the overview, tasks, schedules, and an agent's terminal pane.
use super::*;
use crate::chat::{ByChat, ChatName, ChatView, KeyNames, Outcome};

impl App {
    /// Shows the Chats view, starting its link the first time.
    pub(super) fn show_chats(&mut self) {
        if self.chats.is_none() {
            self.chats = Some(self.new_chats());
        }
        self.name_chats_worker();
        self.chats_shown = true;
    }

    /// The Chats view, drawing images where the terminal does.
    pub(super) fn new_chats(&self) -> ChatView {
        let mut chats = ChatView::new(&self.config, self.wake.clone());
        chats.set_graphics(self.graphics);
        chats
    }

    /// The terminal's graphics, checked off the loop.
    pub(super) fn set_graphics(&mut self, graphics: Option<crate::graphics::Graphics>) {
        self.graphics = graphics;
        if let Some(chats) = self.chats.as_mut() {
            chats.set_graphics(graphics);
        }
    }

    /// Takes what an event says of the owner, before it acts: a key that
    /// leaves the chat on screen, or closes the chooser, says it was seen.
    pub(super) fn note_presence(&mut self, event: &Event, now: Instant) {
        self.presence.note(event, now);
        let here = self.presence.here(now);
        if let Some(chats) = self.chats.as_mut() {
            chats.set_here(here);
            chats.look(false);
        }
    }

    /// Flips between the agents and the chats.
    pub(super) fn toggle_chats(&mut self) {
        if self.chats_shown {
            self.chats_shown = false;
        } else {
            self.show_chats();
        }
    }

    /// The conversation key of the agent the selection names: a pane's
    /// agent, one outside every terminal, or a history entry's.
    pub(super) fn selected_conversation(&self) -> Option<String> {
        if let Some(pane) = self.selected_pane()
            && let Some(agent) = pane.agents.first()
        {
            return Some(live_key(
                agent.provider.as_str(),
                agent.pid,
                &agent.session_id,
            ));
        }
        // A sandbox's, a shared one's, or another worker's: its wrapped key.
        if let Some(sandbox) = self.selected_sandbox() {
            return Some(sandbox.conversation_key.clone());
        }
        if let Some(entry) = self.selected_entry() {
            return Some(live_key(&entry.provider, entry.pid, &entry.session_id));
        }
        let row = self.rows.get(self.selected)?;
        if let Some(key) = row.key.strip_prefix(ENDED_ROW) {
            return Some(key.to_owned());
        }
        row.agents
            .first()
            .and_then(|index| self.unplaced.get(*index))
            .map(|agent| live_key(agent.provider.as_str(), agent.pid, &agent.session_id))
    }

    /// The conversation key of `row`'s one agent: the worker's, else as
    /// `list_agents` derives it.
    pub(super) fn row_chat_key(&self, row: &Row) -> Option<String> {
        if row.kind == Kind::Session || row.archive.is_some() {
            return None;
        }
        self.row_conversation(row).or_else(|| {
            let mut agents = row_agents(row, &self.panes, &self.unplaced);
            match (agents.next(), agents.next()) {
                (Some(agent), None) => Some(live_key(
                    agent.provider.as_str(),
                    agent.pid,
                    &agent.session_id,
                )),
                _ => None,
            }
        })
    }

    /// What `by` keeps for the chat of the agent `key` names.
    pub(super) fn of_chat<'a, T>(&self, by: &'a ByChat<T>, key: &str) -> Option<&'a T> {
        by.get(&KeyNames::of(key, self.chats_own_worker()))
    }

    /// Unread replies in the chat of the agent `key` names, from
    /// `ChatView::unread_by_chat`.
    pub(super) fn chat_unread(&self, unread: &ByChat<usize>, key: &str) -> usize {
        self.of_chat(unread, key).copied().unwrap_or(0)
    }

    /// The conversation key of a live agent: a sandbox's, a shared one's or
    /// another worker's as wrapped here, since its session alone may also be
    /// this host's.
    pub(super) fn agent_key(&self, agent: &vendetta_protocol::agent::Agent) -> String {
        match self.sandbox(agent.pid) {
            Some(sandbox) => sandbox.conversation_key.clone(),
            None => {
                self.teams.key(agent).map(str::to_owned).unwrap_or_else(|| {
                    live_key(agent.provider.as_str(), agent.pid, &agent.session_id)
                })
            }
        }
    }

    /// Whether `chat` is of this very agent, not of its session's copy elsewhere.
    fn is_chat_of(&self, chat: &ChatName, agent: &vendetta_protocol::agent::Agent) -> bool {
        KeyNames::of(&self.agent_key(agent), self.chats_own_worker()).is(chat)
    }

    /// The selected agent's chat in the Chats view: `o`, or Enter, which
    /// writes in it (`write`).
    pub(super) fn open_agent_chat(&mut self, write: bool) {
        let Some(key) = self.selected_conversation().filter(|key| !key.is_empty()) else {
            self.error = "Select an agent to open its chat.".into();
            return;
        };
        self.show_chats();
        let chats = self.chats.as_mut().expect("shown");
        let opened = if write {
            chats.write_conversation(&key)
        } else {
            chats.open_conversation(&key)
        };
        if !opened {
            let listed_soon = || "Its chat opens as soon as the app lists it.".into();
            self.notice = chats.sought_elsewhere().unwrap_or_else(listed_soon);
        }
    }

    /// The pane of the agent whose chat is `chat`.
    pub(super) fn chat_pane(&self, chat: &ChatName) -> Option<TerminalRef> {
        self.panes
            .iter()
            .find(|pane| pane.agents.iter().any(|agent| self.is_chat_of(chat, agent)))
            .map(Pane::location)
    }

    /// The team model and effort dialog for the manager whose chat is `chat`,
    /// over the screen showing, by its conversation as the worker lists it:
    /// wherever it runs, in a pane or not.
    pub(super) fn chat_team_choices(
        &mut self,
        chat: &ChatName,
        name: String,
        terminals: &Terminals,
    ) {
        let own = self.chats_own_worker();
        let found = self
            .teams
            .managers
            .iter()
            .find(|key| KeyNames::of(key, own).is(chat));
        // Its project's workflows decide what Default shows.
        let project = self
            .panes
            .iter()
            .find(|pane| pane.agents.iter().any(|agent| self.is_chat_of(chat, agent)))
            .map(|pane| pane.project().to_owned())
            .or_else(|| {
                let agent = self
                    .unplaced
                    .iter()
                    .find(|agent| self.is_chat_of(chat, agent))?;
                Some(self.unplaced_project(agent))
            })
            .unwrap_or_default();
        match found {
            Some(key) => {
                self.team_dialog = Some(
                    crate::launch_ui::TeamDialog::new(key.clone(), name, project).load(terminals),
                );
            }
            None => {
                self.error = "Its team model and effort are set where it runs: in that worker's chooser or the apps.".into()
            }
        }
    }

    /// The selected agent's chat, read up to its newest reply.
    pub(super) fn mark_selected_read(&mut self) {
        let Some(key) = self.selected_conversation().filter(|key| !key.is_empty()) else {
            self.error = "Select an agent to mark its chat as read.".into();
            return;
        };
        match self
            .chats
            .as_mut()
            .map(|chats| chats.mark_conversation_read(&key))
        {
            Some(true) => {}
            Some(false) => self.notice = "Its chat isn't listed yet.".into(),
            None => self.notice = "Chats isn't connected yet.".into(),
        }
    }

    /// Every chat, read.
    pub(super) fn mark_all_read(&mut self) {
        match self.chats.as_mut() {
            Some(chats) => {
                chats.mark_all_read();
                self.notice = "Marked every chat as read.".into();
            }
            None => self.notice = "Chats isn't connected yet.".into(),
        }
    }

    /// Alt+Shift+↓/↑: the next (previous) agent needing the owner, by the
    /// kit's `waiting::next` over every agent here, whatever the tree shows:
    /// a question, an approval or a usage limit, then unread replies, never a
    /// muted one's.
    pub(super) fn step_waiting(&mut self, forward: bool) {
        use vendetta_kit::waiting::{Waiting, next};
        let unread = self
            .chats
            .as_ref()
            .map(ChatView::unread_by_chat)
            .unwrap_or_default();
        let shown = waiting_state;
        let waiting = |id: String, agent: &vendetta_protocol::agent::Agent| {
            let key =
                self.teams.key(agent).map(str::to_owned).unwrap_or_else(|| {
                    live_key(agent.provider.as_str(), agent.pid, &agent.session_id)
                });
            Waiting {
                id,
                state: shown(agent),
                unread: self.chat_unread(&unread, &key),
                muted: self.teams.muted.contains(&key),
            }
        };
        let mut list: Vec<Waiting> = self
            .panes
            .iter()
            .enumerate()
            .filter(|(_, pane)| !pane.dead)
            .filter_map(|(i, pane)| Some(waiting(format!("p{i}"), pane.agents.first()?)))
            .collect();
        list.extend(
            self.unplaced
                .iter()
                .enumerate()
                .map(|(i, agent)| waiting(format!("u{i}"), agent)),
        );
        let current = self.rows.get(self.selected).and_then(|row| {
            row.pane
                .map(|i| format!("p{i}"))
                .or_else(|| row.agents.first().map(|i| format!("u{i}")))
        });
        let Some(found) = next(&list, current.as_deref(), forward).map(str::to_owned) else {
            self.notice = "Nothing else needs you.".into();
            return;
        };
        let (kind, index) = found.split_at(1);
        let index: usize = index.parse().expect("an index");
        self.focus = Focus::Tree;
        if kind == "p" {
            self.reveal(index);
            return;
        }
        let project = self.unplaced_project(&self.unplaced[index]);
        self.expanded.insert(project, true);
        self.rebuild();
        if let Some(row) = self.rows.iter().position(|row| row.agents.contains(&index)) {
            self.selected = row;
            self.keep_visible();
        }
    }

    /// A plugin's page on the Overview, opening it over Chats if it is not.
    pub(super) fn open_plugin_page(&mut self, plugin: &str, page: &str, terminals: &Terminals) {
        let screen = self.overview.get_or_insert_with(|| {
            crate::pages_ui::Screen::new(terminals.clone(), false, self.wake.clone())
        });
        screen.open_plugin_page(plugin, page);
    }

    /// Selects in the switcher the agent outside this host's terminals whose
    /// chat is `chat`, with its screen in the preview: false when there is
    /// none, or no screen to read.
    pub(super) fn show_worker_screen(&mut self, chat: &ChatName) -> bool {
        let Some(index) = self.unplaced.iter().position(|agent| {
            self.sandbox(agent.pid)
                .is_some_and(|sandbox| !sandbox.paneless)
                && self.is_chat_of(chat, agent)
        }) else {
            return false;
        };
        let project = self.unplaced_project(&self.unplaced[index]);
        self.expanded.insert(project, true);
        self.rebuild();
        let Some(row) = self
            .rows
            .iter()
            .position(|row| row.hostless() == Some(index))
        else {
            return false;
        };
        self.focus = Focus::Tree;
        self.selected = row;
        self.keep_visible();
        self.chat_panel = false;
        self.chats_shown = false;
        true
    }

    /// Selects the agent of `chat`, where the switcher lists it: its pane,
    /// else its row outside every terminal.
    fn select_chat_agent(&mut self, chat: Option<&ChatName>) {
        let Some(chat) = chat else {
            return;
        };
        if let Some(target) = self.chat_pane(chat)
            && let Some(index) = self.panes.iter().position(|pane| pane.location() == target)
            && self.reveal(index)
        {
            self.focus = Focus::Tree;
            return;
        }
        let Some(index) = self
            .unplaced
            .iter()
            .position(|agent| self.is_chat_of(chat, agent))
        else {
            return;
        };
        let project = self.unplaced_project(&self.unplaced[index]);
        self.expanded.insert(project, true);
        self.rebuild();
        if let Some(row) = self
            .rows
            .iter()
            .position(|row| row.hostless() == Some(index))
        {
            self.focus = Focus::Tree;
            self.selected = row;
            self.keep_visible();
        }
    }

    /// Tells Chats this worker's id, once the worker says it.
    pub(super) fn name_chats_worker(&mut self) {
        if let (Some(chats), Some(id)) = (self.chats.as_mut(), &self.teams.own_worker_id) {
            chats.set_own_worker(id);
        }
    }

    /// Drops the ended rows of chats deleted in Chats or on another device,
    /// before `ended_chats` is read again.
    pub(super) fn forget_deleted_chats(&mut self) {
        let Some(gone) = self.chats.as_mut().map(ChatView::take_deleted) else {
            return;
        };
        if gone.is_empty() {
            return;
        }
        let own = self.chats_own_worker();
        let keys: Vec<String> = self
            .teams
            .ended
            .iter()
            .filter(|chat| {
                let names = KeyNames::of(&chat.conversation_key, own);
                gone.iter().any(|gone| names.is(gone))
                    // Another chat of it may stay, as the app made two one.
                    && self
                        .chats
                        .as_ref()
                        .is_none_or(|chats| chats.conversation_topic(&chat.conversation_key).is_none())
            })
            .map(|chat| chat.conversation_key.clone())
            .collect();
        if !keys.is_empty() {
            self.deleted_chats.extend(keys);
            self.rows_stale = true;
            self.settle_rows();
        }
    }

    fn chats_own_worker(&self) -> Option<&str> {
        self.chats.as_ref().and_then(ChatView::own_worker)
    }

    /// Takes one event while the Chats view shows; `Some` leaves the loop.
    pub(super) fn chat_event(
        &mut self,
        event: Event,
        terminals: &Terminals,
        launch_terminal: &Option<String>,
    ) -> Result<Option<Flow>> {
        let Some(chats) = self.chats.as_mut() else {
            self.chats_shown = false;
            return Ok(None);
        };
        let key = match event {
            Event::Paste(text) => {
                chats.paste(&text);
                return Ok(None);
            }
            Event::Mouse(mouse) => {
                chats.mouse(mouse);
                return Ok(None);
            }
            Event::Key(key) if key.kind != KeyEventKind::Release => key,
            _ => return Ok(None),
        };
        self.error.clear();
        self.notice.clear();
        self.warning.clear();
        // The chooser's own keys, but for a plain key typed into the box.
        let chord = key.modifiers.intersects(
            crossterm::event::KeyModifiers::CONTROL | crossterm::event::KeyModifiers::ALT,
        );
        if chord || !chats.typing() {
            match self.config.keys.action(key) {
                // Back to the switcher at the open chat's agent.
                Some(Action::Chats) => {
                    let chat = chats.open_name();
                    chats.close_picker();
                    self.chats_shown = false;
                    self.select_chat_agent(chat.as_ref());
                    return Ok(None);
                }
                // Text in the box goes first, as a shell clears its line.
                Some(Action::Abort) if chats.clear_box() => return Ok(None),
                Some(Action::Abort) => return Ok(Some(Flow::Exit(None))),
                _ => {}
            }
        }
        let outcome = chats.key(key);
        self.chat_outcome(outcome, terminals, launch_terminal)
    }

    /// Acts on what the Chats view, or the preview's chat, handed back.
    pub(super) fn chat_outcome(
        &mut self,
        outcome: Outcome,
        terminals: &Terminals,
        launch_terminal: &Option<String>,
    ) -> Result<Option<Flow>> {
        self.say_local(&outcome);
        match outcome {
            Outcome::Stay => {}
            Outcome::Connect(host) => {
                let chosen = crate::chat::hosts::Chosen::from(&host);
                chosen.remember();
                self.config.host = Some(chosen.clone());
                self.notice.clear();
                // The last one holds what it could not send for when it is chosen again.
                if let Some(mut last) = self.chats.take()
                    && let Some(id) = last.leave()
                {
                    self.notice = last.waiting_words().unwrap_or_default();
                    self.chats_left.insert(id, last);
                }
                if let Some(mut back) = self
                    .chats_left
                    .remove(&(!host.here).then(|| host.id.clone()))
                {
                    back.come_back(chosen);
                    back.set_graphics(self.graphics);
                    self.chats = Some(back);
                }
                self.show_chats();
                if let Some(chats) = self.chats.as_mut() {
                    chats.heading_to(host);
                }
            }
            Outcome::ToChats(key) => {
                self.show_chats();
                return self.chat_event(Event::Key(key), terminals, launch_terminal);
            }
            Outcome::Terminal { chat, worker } => {
                match self.chat_pane(&chat) {
                    Some(target) => return Ok(Some(Flow::Exit(Some(target)))),
                    // A sandbox's, a shared one's, or another worker's: its
                    // screen, read-only, in the switcher's preview.
                    None if self.show_worker_screen(&chat) => {}
                    None => {
                        self.error = match worker {
                            Some(worker) => format!("This agent runs on {}", clean(&worker)),
                            None => "Its agent shows in no terminal here.".into(),
                        }
                    }
                }
            }
            Outcome::NewSharedAgent { project, by } => {
                let title = vendetta_app_wire::project_title(&project, Some(&by));
                match self.teams.shared_project(&title) {
                    Some(shared) => {
                        keys::new_shared_agent(self, shared, None);
                        self.launch_opens_chat();
                    }
                    None => self.error = self.teams.unlisted(&project, Some(&by)),
                }
            }
            Outcome::NewAgent { project, cwd } => {
                self.chat_place = Some((project, cwd));
                let started = keys::new_agent(self, launch_terminal, None);
                self.chat_place = None;
                started?;
                self.launch_opens_chat();
                let groups = self.chats.as_ref().is_some_and(ChatView::has_groups);
                if let Some(dialog) = &mut self.launch_dialog {
                    dialog.offers_group = groups;
                }
            }
            Outcome::Hide { chat } => {
                self.chats_shown = false;
                self.select_chat_agent(chat.as_ref());
            }
            Outcome::Switcher => {
                self.chats_shown = false;
                self.mode = Mode::Switcher(Default::default());
            }
            Outcome::History => {
                self.chats_shown = false;
                if self.config.history.enabled {
                    self.focus = Focus::History;
                }
            }
            Outcome::TeamChoices { chat, name } => self.chat_team_choices(&chat, name, terminals),
            Outcome::Page { plugin, page } => self.open_plugin_page(&plugin, &page, terminals),
            Outcome::Overview => {
                self.overview = Some(crate::pages_ui::Screen::new(
                    terminals.clone(),
                    false,
                    self.wake.clone(),
                ));
            }
            Outcome::Tasks => self.open_tasks(terminals.socket(), false),
            Outcome::Calendar => self.open_tasks(terminals.socket(), true),
            Outcome::Schedules => self.open_schedules(terminals.socket()),
        }
        Ok(None)
    }

    /// Says that what a key opens is this computer's while Chats shows another.
    fn say_local(&mut self, outcome: &Outcome) {
        let what = match outcome {
            Outcome::NewAgent { .. } | Outcome::NewSharedAgent { .. } => "New agent starts",
            Outcome::Overview | Outcome::Page { .. } => "This page is",
            Outcome::Tasks | Outcome::Calendar => "These tasks are",
            Outcome::Schedules => "These schedules are",
            Outcome::TeamChoices { .. } => "These choices are",
            _ => return,
        };
        if let Some(place) = (self.chats.as_ref()).and_then(ChatView::on_another_computer) {
            self.notice = format!("{what} from this computer; Chats is on {place}.");
        }
    }

    /// The chat of what the open launch dialog starts opens once it is listed.
    fn launch_opens_chat(&mut self) {
        if let Some(dialog) = &mut self.launch_dialog {
            dialog.opens_chat = true;
        }
    }

    /// A launch from the Chats view reached its pane: its chat opens once
    /// the app lists it.
    pub(super) fn launched_chat(&mut self, pane: usize) {
        let Some(key) = self.panes[pane]
            .agents
            .first()
            .map(|agent| live_key(agent.provider.as_str(), agent.pid, &agent.session_id))
        else {
            return;
        };
        if let Some(chats) = self.chats.as_mut() {
            chats.open_conversation(&key);
        }
    }

    /// A headless launch from the Chats view reached its agent: its chat opens
    /// once the app lists it.
    pub(super) fn launched_unplaced_chat(&mut self, index: usize) {
        let Some(agent) = self.unplaced.get(index) else {
            return;
        };
        let key = live_key(agent.provider.as_str(), agent.pid, &agent.session_id);
        if let Some(chats) = self.chats.as_mut() {
            chats.open_conversation(&key);
        }
    }

    /// Draws the Chats view in place of the agents.
    pub(super) fn draw_chats(&mut self, frame: &mut Frame) {
        let area = frame.area();
        let compact = self.config.compact.active(area.width, area.height);
        let status = if !self.error.is_empty() {
            Some((self.error.clone(), true))
        } else if !self.notice.is_empty() {
            Some((self.notice.clone(), false))
        } else {
            None
        };
        let Some(chats) = self.chats.as_mut() else {
            return;
        };
        chats.draw(
            frame,
            area,
            &self.icons,
            compact,
            status.as_ref().map(|(text, warn)| (text.as_str(), *warn)),
        );
    }
}

/// What the kit's waiting order and the grouped views take an agent to be.
pub(super) fn waiting_state(
    agent: &vendetta_protocol::agent::Agent,
) -> vendetta_kit::models::AgentState {
    use vendetta_kit::models::AgentState;
    match agent.state {
        State::Running => AgentState::Running,
        State::Input
            if !vendetta_protocol::history::asks(agent.question_pending, &agent.detail) =>
        {
            AgentState::Idle
        }
        State::Input => AgentState::Question,
        State::Approval => AgentState::Approval,
        State::Limited => AgentState::Limited,
        State::Idle => AgentState::Idle,
        State::Unknown => AgentState::Unknown,
    }
}
