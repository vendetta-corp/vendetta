//! The Chats view in the chooser: the switch between it and the agents,
//! its keys, and what it hands back to the chooser's own screens: New agent,
//! the overview, tasks, schedules, People, and an agent's terminal pane.
use super::*;
use crate::chat::{ChatView, Outcome};

impl App {
    /// Shows the Chats view, starting its link the first time.
    pub(super) fn show_chats(&mut self) {
        if self.chats.is_none() {
            self.chats = Some(self.new_chats());
        }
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

    /// Unread replies in the chat of the agent `key` names, from
    /// `ChatView::unread_by_conversation`.
    pub(super) fn chat_unread(&self, unread: &HashMap<String, usize>, key: &str) -> usize {
        let own = self.chats.as_ref().and_then(ChatView::own_worker);
        crate::chat::conversation_hashes(key, own)
            .iter()
            .find_map(|hash| unread.get(hash).copied())
            .unwrap_or(0)
    }

    /// `o` on an agent: its chat in the Chats view.
    pub(super) fn open_agent_chat(&mut self) {
        let Some(key) = self.selected_conversation().filter(|key| !key.is_empty()) else {
            self.error = "Select an agent to open its chat.".into();
            return;
        };
        self.show_chats();
        let chats = self.chats.as_mut().expect("shown");
        if !chats.open_conversation(&key) {
            self.notice = "Its chat opens as soon as the app lists it.".into();
        }
    }

    /// The pane of the agent whose conversation a chat names by `hashes`.
    pub(super) fn chat_pane(&self, hashes: &[String]) -> Option<TerminalRef> {
        self.panes
            .iter()
            .find(|pane| {
                pane.agents.iter().any(|agent| {
                    crate::chat::conversation_hashes(
                        &live_key(agent.provider.as_str(), agent.pid, &agent.session_id),
                        self.chats_own_worker(),
                    )
                    .iter()
                    .any(|hash| hashes.contains(hash))
                })
            })
            .map(Pane::location)
    }

    /// The team model and effort dialog for the manager a chat names by
    /// `hashes`, over the screen showing, by its conversation as the worker
    /// lists it: wherever it runs, in a pane or not.
    pub(super) fn chat_team_choices(
        &mut self,
        hashes: &[String],
        name: String,
        terminals: &Terminals,
    ) {
        let own = self.chats_own_worker().map(str::to_owned);
        let found = self.teams.managers.iter().find(|key| {
            crate::chat::conversation_hashes(key, own.as_deref())
                .iter()
                .any(|hash| hashes.contains(hash))
        });
        // Its project's workflows decide what Default shows.
        let named = |agent: &vendetta_protocol::agent::Agent| {
            crate::chat::conversation_hashes(
                &live_key(agent.provider.as_str(), agent.pid, &agent.session_id),
                own.as_deref(),
            )
            .iter()
            .any(|hash| hashes.contains(hash))
        };
        let project = self
            .panes
            .iter()
            .find(|pane| pane.agents.iter().any(named))
            .map(|pane| pane.project().to_owned())
            .or_else(|| {
                let agent = self.unplaced.iter().find(|agent| named(agent))?;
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

    /// The Settings page, on a new Overview, even before the plugins are read.
    pub(super) fn open_settings(&mut self, terminals: &Terminals) {
        let mut screen = crate::pages_ui::Screen::new(terminals.clone(), false, self.wake.clone());
        screen.open_settings();
        self.overview = Some(screen);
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
    /// a question or approval, then unread replies, never a muted one's.
    pub(super) fn step_waiting(&mut self, forward: bool) {
        use vendetta_kit::models::AgentState;
        use vendetta_kit::waiting::{Waiting, next};
        let unread = self
            .chats
            .as_ref()
            .map(ChatView::unread_by_conversation)
            .unwrap_or_default();
        let shown = |agent: &vendetta_protocol::agent::Agent| match agent.state {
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
        };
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
    /// chat `hashes` names, with its screen in the preview: false when there
    /// is none, or no screen to read.
    pub(super) fn show_worker_screen(&mut self, hashes: &[String]) -> bool {
        let own = self.chats_own_worker().map(str::to_owned);
        let Some(index) = self.unplaced.iter().position(|agent| {
            self.sandbox(agent.pid).is_some_and(|sandbox| {
                !sandbox.paneless
                    && crate::chat::conversation_hashes(&sandbox.conversation_key, own.as_deref())
                        .iter()
                        .any(|hash| hashes.contains(hash))
            })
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

    /// Selects the agent of the chat `hashes` names, where the switcher
    /// lists it: its pane, else its row outside every terminal.
    fn select_chat_agent(&mut self, hashes: &[String]) {
        if hashes.is_empty() {
            return;
        }
        let own = self.chats_own_worker().map(str::to_owned);
        let names = |key: &str| {
            crate::chat::conversation_hashes(key, own.as_deref())
                .iter()
                .any(|hash| hashes.contains(hash))
        };
        if let Some(target) = self.chat_pane(hashes)
            && let Some(index) = self.panes.iter().position(|pane| pane.location() == target)
            && self.reveal(index)
        {
            self.focus = Focus::Tree;
            return;
        }
        let Some(index) = self.unplaced.iter().position(|agent| {
            names(&live_key(
                agent.provider.as_str(),
                agent.pid,
                &agent.session_id,
            )) || self
                .sandbox(agent.pid)
                .is_some_and(|sandbox| names(&sandbox.conversation_key))
        }) else {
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
                    let chat = chats.open_hashes();
                    self.chats_shown = false;
                    self.select_chat_agent(&chat);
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
        match outcome {
            Outcome::Stay => {}
            Outcome::ToChats(key) => {
                self.show_chats();
                return self.chat_event(Event::Key(key), terminals, launch_terminal);
            }
            Outcome::Terminal {
                conversation,
                fleet_key,
                worker,
            } => {
                let hashes: Vec<String> = conversation.into_iter().chain(fleet_key).collect();
                match self.chat_pane(&hashes) {
                    Some(target) => return Ok(Some(Flow::Exit(Some(target)))),
                    // A sandbox's, a shared one's, or another worker's: its
                    // screen, read-only, in the switcher's preview.
                    None if self.show_worker_screen(&hashes) => {}
                    None => {
                        self.error = match worker {
                            Some(worker) => format!("This agent runs on {}", clean(&worker)),
                            None => "Its agent shows in no terminal here.".into(),
                        }
                    }
                }
            }
            Outcome::NewAgent { project, cwd } => {
                self.chat_place = Some((project, cwd));
                let started = keys::new_agent(self, launch_terminal, None);
                self.chat_place = None;
                started?;
                self.chats_launch = self.launch_dialog.is_some();
            }
            Outcome::Hide { chat } => {
                self.chats_shown = false;
                self.select_chat_agent(&chat);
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
            Outcome::TeamChoices {
                conversation,
                fleet_key,
                name,
            } => {
                let hashes: Vec<String> = conversation.into_iter().chain(fleet_key).collect();
                self.chat_team_choices(&hashes, name, terminals);
            }
            Outcome::Page { plugin, page } => self.open_plugin_page(&plugin, &page, terminals),
            Outcome::Overview => {
                self.overview = Some(crate::pages_ui::Screen::new(
                    terminals.clone(),
                    false,
                    self.wake.clone(),
                ));
            }
            Outcome::Settings => self.open_settings(terminals),
            Outcome::Tasks => self.open_tasks(terminals.socket(), false),
            Outcome::Calendar => self.open_tasks(terminals.socket(), true),
            Outcome::Schedules => self.open_schedules(terminals.socket()),
            Outcome::People => {
                self.people_screen = Some(crate::people_ui::Screen::new(terminals.socket()))
            }
        }
        Ok(None)
    }

    /// A launch from the Chats view reached its pane: its chat opens once
    /// the app lists it.
    pub(super) fn launched_chat(&mut self, pane: usize) {
        if !std::mem::take(&mut self.chats_launch) {
            return;
        }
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
