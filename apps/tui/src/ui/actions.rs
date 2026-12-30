//! Opening targets, overview integration, schedule/task launchers, and sandbox/history actions.
use super::{
    App, ENDED_ROW, Focus, Mark, Mode, PAST_SCHEDULES, Row, clean, live_unplaced, open_project,
    planned, restore, resume_shared, sandbox_deletion,
};
use crate::keys::Action;
use crate::project_file_ui::FileShown as _;
use crate::terminal::{TerminalRef, Terminals};
use vendetta_protocol::State;
use vendetta_protocol::deletion::Kind;

impl App {
    pub(super) fn open_selected(&mut self, terminals: &Terminals) -> Option<TerminalRef> {
        // A project opens into its agents; one with none opens its session.
        if self.opens_agents() {
            self.enter_agents();
            return None;
        }
        if let Some(refusal) = self.share_refusal(Action::Confirm) {
            self.error = refusal;
            return None;
        }
        // An ended chat the history no longer holds: its chat, where a
        // message resumes one that can still continue.
        if self.focus == Focus::Tree
            && self
                .rows
                .get(self.selected)
                .is_some_and(|row| row.key.starts_with(ENDED_ROW))
        {
            self.open_agent_chat();
            return None;
        }
        // A sandbox project has no session here to open until an agent
        // starts in its sandbox: Enter starts one.
        if self.opens_new_agent() {
            self.new_agent_wanted = true;
            return None;
        }
        // A collaborator resumes a shared conversation in its sharer's sandbox.
        if let Some(entry) = self.selected_entry().filter(|entry| entry.exited)
            && let Some(shared) = self.sandbox(entry.pid).and_then(|m| m.shared.clone())
        {
            if let Err(error) = resume_shared(terminals.socket(), entry) {
                self.error = crate::sandboxes_ui::refusal(&format!("{error:#}")).to_owned();
                return None;
            }
            self.notice = format!(
                "Resumed in {}'s sandbox; it is listed here once it starts.",
                clean(&shared.by)
            );
            return None;
        }
        let hostless = match self.focus {
            Focus::Tree => self
                .rows
                .get(self.selected)
                .and_then(Row::hostless)
                .map(|index| self.unplaced[index].pid),
            Focus::History => self
                .selected_history()
                .filter(|entry| live_unplaced(entry))
                .map(|entry| entry.pid),
        };
        if let Some(worker) = hostless
            .and_then(|pid| self.sandbox(pid))
            .and_then(|sandbox| sandbox.worker.clone())
        {
            self.error = format!("This agent runs on {}", clean(&worker));
            return None;
        }
        if let Some(sandbox) = hostless.and_then(|pid| self.sandbox(pid)) {
            // The worker selects it inside its sandbox; tmux shows the attach pane.
            match crate::sandboxes_ui::focus(terminals.socket(), &self.server, &sandbox.process_key)
            {
                Ok(target) => return Some(target),
                Err(error) => self.error = format!("{error:#}"),
            }
            return None;
        }
        if let Some(pid) = hostless {
            if self.selected_hostless().is_some_and(|agent| agent.headless) {
                self.open_chat_panel();
                return None;
            }
            match crate::ui::focus_window(pid) {
                Ok(()) => self.close = true,
                Err(error) => {
                    self.error = format!("This agent runs outside tmux. {error:#}");
                }
            }
            return None;
        }
        if self.focus == Focus::Tree
            && let Some(place) = self.rows.get(self.selected).and_then(|row| {
                row.key
                    .strip_prefix(crate::project_file_ui::FILE_ROW_PREFIX)
            })
        {
            self.help_scroll = 0;
            self.mode = Mode::FileInfo(place.to_owned());
            return None;
        }
        if self.focus == Focus::Tree
            && let Some(row) = self
                .rows
                .get(self.selected)
                .filter(|row| row.key.ends_with(PAST_SCHEDULES))
        {
            let key = row.key.clone();
            let expanded = self.is_expanded(&key);
            self.expanded.insert(key, !expanded);
            self.rebuild();
            return None;
        }
        if self.focus == Focus::Tree
            && self.rows.get(self.selected).is_some_and(|row| {
                row.key.starts_with("cron:")
                    || (row.kind == Kind::Session
                        && row.pane.is_none()
                        && !self
                            .history
                            .iter()
                            .any(|entry| entry.exited && entry.project == row.label)
                        && self
                            .schedules
                            .iter()
                            .any(|r| r.schedule.tmux_session == row.label))
            })
        {
            self.open_schedules(terminals.socket());
            return None;
        }
        // A declared agent not running yet starts through its file.
        if self.focus == Focus::Tree && self.start_declared(terminals.socket()) {
            return None;
        }
        let result = if let Some(entry) = self.selected_entry().filter(|entry| entry.exited) {
            restore(terminals.socket(), &self.server, entry)
        } else if self.focus == Focus::Tree
            && let Some(row) = self
                .rows
                .get(self.selected)
                .filter(|row| row.kind == Kind::Session)
        {
            if let Some(target) = row.target(&self.panes) {
                return Some(target);
            }
            let Some(entry) = self
                .history
                .iter()
                .find(|entry| entry.project == row.label)
                .cloned()
                .or_else(|| {
                    let pane = self.panes.get(row.pane?)?;
                    Some(vendetta_protocol::history::Entry {
                        project: row.label.clone(),
                        cwd: pane.cwd.clone(),
                        boot: vendetta_ui_common::process::boot_id().to_owned(),
                        server: self.server.clone(),
                        managed: false,
                        pane: String::new(),
                        tmux_session: String::new(),
                        provider: String::new(),
                        pid: 0,
                        process_start: String::new(),
                        session_id: String::new(),
                        session_file: String::new(),
                        session_profile_id: None,
                        exited: true,
                        state: State::Unknown,
                        activity: None,
                        detail: String::new(),
                        updated_ms: 0,
                        title: String::new(),
                        tab: String::new(),
                        background: Vec::new(),
                        turn: None,
                    })
                })
            else {
                // One only the apps' ended chats hold has no folder known.
                self.error = format!(
                    "{} has no session or folder here; open a row beneath it.",
                    clean(&row.label)
                );
                return None;
            };
            open_project(terminals.socket(), entry).map(crate::launch_ui::LaunchedTarget::Pane)
        } else {
            return self.selected_target();
        };
        match result {
            Ok(crate::launch_ui::LaunchedTarget::Pane(target)) => Some(target),
            Ok(crate::launch_ui::LaunchedTarget::Process(key)) => {
                self.launched_target = Some(crate::launch_ui::LaunchedTarget::Process(key));
                self.changed();
                self.reveal_launched();
                None
            }
            Err(error) => {
                self.error = error.to_string();
                None
            }
        }
    }

    /// The tree's close for an ended conversation the overview names: its
    /// deletion from the history, confirmed as there. Nothing else acts on
    /// an ended conversation.
    pub(super) fn overview_ended(
        &mut self,
        action: Action,
        found: Option<vendetta_protocol::history::Entry>,
        socket: &std::path::Path,
    ) {
        if action != Action::Close {
            self.error = format!(
                "That conversation has ended; {} restores it.",
                self.config.keys.label(Action::Confirm)
            );
            return;
        }
        let Some(found) = found else {
            self.error = "That conversation is no longer in the history.".into();
            return;
        };
        if let Some(shared) = self.sandbox(found.pid).and_then(|m| m.shared.as_ref()) {
            self.error = format!(
                "{} stops and deletes their own agents; you can leave the share in the apps.",
                clean(&shared.by)
            );
            return;
        }
        if self.on_another_worker(found.pid) {
            return self.delete_elsewhere_mode(vec![self.entry_agent(&found)]);
        }
        if self.sandbox(found.pid).is_some() {
            return self.delete_sandbox_conversation(&found, socket);
        }
        match planned(
            &self.server,
            Vec::new(),
            &self.panes,
            vec![found],
            Vec::new(),
        ) {
            Ok(deletion) => {
                self.help_scroll = 0;
                self.mode = Mode::Kill {
                    deletion,
                    sandbox_plan: None,
                    elsewhere: Vec::new(),
                };
            }
            Err(error) => self.error = error.to_string(),
        }
    }

    /// Asks to delete an exited sandbox conversation as the worker plans it:
    /// its entry in the sandbox, with the topics and chats bound to it here.
    pub(super) fn delete_sandbox_conversation(
        &mut self,
        entry: &vendetta_protocol::history::Entry,
        socket: &std::path::Path,
    ) {
        let Some(sandbox) = self.sandbox(entry.pid) else {
            return;
        };
        let planned = crate::sandboxes_ui::plan_deletion(socket, &sandbox.process_key)
            .and_then(|planned| sandbox_deletion(&planned, entry));
        match planned {
            Ok((deletion, plan)) => {
                self.help_scroll = 0;
                self.mode = Mode::Kill {
                    deletion,
                    sandbox_plan: Some(plan),
                    elsewhere: Vec::new(),
                };
            }
            Err(error) => self.error = format!("{error:#}"),
        }
    }

    /// The tree's stop, close, rename, or schedule for the overview's
    /// selected agent, selected in the tree and confirmed over the overview;
    /// an ended conversation's close deletes it from the history, as there.
    pub(super) fn overview_action(
        &mut self,
        action: Action,
        entry: crate::pages_ui::Entry,
        socket: &std::path::Path,
    ) {
        let crate::pages_ui::Entry::Agent {
            pid,
            provider,
            pane,
            exited,
        } = entry
        else {
            return;
        };
        if exited {
            let found = self
                .history
                .iter()
                .find(|entry| entry.pid == pid && entry.provider == provider && entry.exited)
                .cloned();
            return self.overview_ended(action, found, socket);
        }
        let placed = self.panes.iter().position(|candidate| {
            candidate.id == pane && candidate.agents.iter().any(|agent| agent.pid == pid)
        });
        let selected = match placed {
            Some(index) => self.reveal(index),
            None => match self
                .unplaced
                .iter()
                .position(|found| found.pid == pid)
                .and_then(|index| self.rows.iter().position(|row| row.agents.contains(&index)))
            {
                Some(row) => {
                    self.selected = row;
                    self.keep_visible();
                    true
                }
                None => false,
            },
        };
        if !selected {
            self.error = "That agent is gone or hidden by the chooser's filters.".into();
            return;
        }
        self.focus = Focus::Tree;
        if let Some(refusal) = self.share_refusal(action) {
            self.error = refusal;
            return;
        }
        match action {
            Action::Close
                if placed.is_none()
                    && self
                        .rows
                        .get(self.selected)
                        .is_some_and(|row| self.row_elsewhere(row)) =>
            {
                let agents = self
                    .rows
                    .get(self.selected)
                    .map(|row| self.elsewhere_agents(row))
                    .unwrap_or_default();
                self.delete_elsewhere_mode(agents);
            }
            Action::Close if placed.is_none() => {
                self.error = if self.selected_hostless().is_some_and(|agent| agent.headless) {
                    format!(
                        "It runs headless, with no terminal to close; {} stops it.",
                        self.config.keys.label(Action::Stop)
                    )
                } else {
                    format!(
                        "It runs outside tmux, with no terminal here to close; {} stops it.",
                        self.config.keys.label(Action::Stop)
                    )
                };
            }
            Action::Close => self.kill_mode(false),
            Action::Stop => {
                // Only this agent, whatever rows are tagged.
                let tags = std::mem::take(&mut self.tags);
                self.stop_mode();
                self.tags = tags;
            }
            Action::Schedule => self.open_schedules(socket),
            // Only this agent, whatever rows are tagged.
            Action::Pin => self.toggle_pin(socket),
            Action::Restart => {
                let tags = std::mem::take(&mut self.tags);
                self.restart_mode();
                self.tags = tags;
            }
            Action::SwitchHeadless => {
                let tags = std::mem::take(&mut self.tags);
                self.switch_headless_mode();
                self.tags = tags;
            }
            Action::Mute => self.toggle_mark(Mark::Mute, socket, false),
            Action::Keep => self.toggle_mark(Mark::Keep, socket, false),
            // The agent's own name, which every app shows.
            Action::Rename => match self.name_subject() {
                Some((key, input)) => self.mode = Mode::Name { key, input },
                None => {
                    self.error =
                        "Its pane shows more than one agent; rename it from the tree.".into()
                }
            },
            _ => {}
        }
    }

    /// Selects an ended conversation's history row, where the confirm key
    /// restores it, as the tree restores any.
    pub(super) fn offer_restore(&mut self, row: Option<usize>) {
        match row {
            Some(row) => {
                self.focus = Focus::History;
                self.history_selected = row;
                self.keep_visible();
                // Named, since the history panel may be hidden.
                let label = self
                    .selected_history()
                    .map(|entry| self.history_label(entry, true))
                    .unwrap_or_default();
                self.notice = format!(
                    "{} restores {label}.",
                    self.config.keys.label(Action::Confirm)
                );
            }
            None => {
                self.error =
                    "That conversation is not visible in the activity history; clear the filters."
                        .into()
            }
        }
    }

    /// Opens what an overview entry names: an agent's pane, an ended
    /// conversation in the history, a schedule, or a task.
    pub(super) fn open_overview(
        &mut self,
        entry: crate::pages_ui::Entry,
        terminals: &Terminals,
    ) -> Option<TerminalRef> {
        use crate::pages_ui::Entry;
        match entry {
            Entry::Agent {
                pid,
                provider,
                pane,
                exited,
            } => {
                self.overview = None;
                if !exited
                    && let Some(index) = self.panes.iter().position(|candidate| {
                        candidate.id == pane && candidate.agents.iter().any(|a| a.pid == pid)
                    })
                {
                    self.focus = Focus::Tree;
                    if self.reveal(index) {
                        return self.open_selected(terminals);
                    }
                }
                // Asked for by name, an ended conversation shows while this
                // chooser is open, though exited ones are hidden.
                if exited && self.hide_exited {
                    self.hide_exited = false;
                    self.rebuild();
                }
                let row = self.history_rows.iter().position(|index| {
                    let entry = &self.history[*index];
                    entry.pid == pid && entry.provider == provider && entry.exited == exited
                });
                if !exited && let Some(row) = row {
                    self.focus = Focus::History;
                    self.history_selected = row;
                    self.keep_visible();
                    return self.open_selected(terminals);
                }
                self.offer_restore(row);
                None
            }
            Entry::Schedule(id) => {
                match self
                    .schedules
                    .iter()
                    .find(|record| record.schedule.id == id)
                {
                    Some(record) => {
                        self.schedule_manager = Some(crate::scheduling_ui::Manager::new(
                            record.schedule.clone(),
                            true,
                            terminals.socket(),
                        ));
                    }
                    None => self.error = format!("Schedule {id} no longer exists."),
                }
                None
            }
            Entry::Task(id) => {
                self.open_tasks(terminals.socket(), false);
                if let Some(screen) = &mut self.tasks_screen {
                    screen.select_task(&id);
                }
                None
            }
        }
    }

    /// Selects a project's session row, as a launch's place.
    pub(super) fn select_session(&mut self, name: &str) -> bool {
        match self
            .rows
            .iter()
            .position(|row| row.kind == Kind::Session && row.label == name)
        {
            Some(row) => {
                self.focus = Focus::Tree;
                self.selected = row;
                true
            }
            None => false,
        }
    }

    /// A project a plugin's page names: its row selected in the tree, and
    /// its `vendetta.toml`'s info when that waits on the owner.
    pub(super) fn open_project_named(&mut self, name: &str) {
        self.overview = None;
        self.focus = Focus::Tree;
        let project = self
            .rows
            .iter()
            .find(|row| row.kind == Kind::Session && row.label == name)
            .map(|row| row.key.clone());
        let Some(project) = project else {
            self.error = format!("{name} has no session here; clear the filters to see it.");
            return;
        };
        self.expanded.insert(project.clone(), true);
        self.rebuild();
        let waiting = self
            .teams
            .files
            .iter()
            .find(|file| {
                file.project == name && (file.state != "trusted" || !file.pending.is_empty())
            })
            .map(|file| file.place());
        let key = match &waiting {
            Some(place) => crate::project_file_ui::file_row_key(place),
            None => project,
        };
        if let Some(row) = self.rows.iter().position(|row| row.key == key) {
            self.selected = row;
            self.keep_visible();
        }
        if let Some(place) = waiting {
            self.help_scroll = 0;
            self.mode = Mode::FileInfo(place);
        }
    }

    /// Opens the schedules: the first schedule's, else a new one for the
    /// selection.
    pub(super) fn open_schedule_list(&mut self, socket: &std::path::Path) {
        match self.schedules.first() {
            Some(record) => {
                self.schedule_manager = Some(crate::scheduling_ui::Manager::new(
                    record.schedule.clone(),
                    true,
                    socket,
                ))
            }
            None => self.open_schedules(socket),
        }
    }

    pub(super) fn open_schedules(&mut self, socket: &std::path::Path) {
        if let Some(record) = self
            .rows
            .get(self.selected)
            .filter(|_| self.focus == Focus::Tree)
            .and_then(|row| row.key.strip_prefix("cron:"))
            .and_then(|id| self.schedules.iter().find(|r| r.schedule.id == id))
        {
            self.schedule_manager = Some(crate::scheduling_ui::Manager::new(
                record.schedule.clone(),
                true,
                socket,
            ));
            return;
        }
        let mut seed = vendetta_schedule::Schedule {
            master: false,
            guard: None,
            source: None,
            plugin: None,
            headless: None,
            placement: None,
            id: String::new(),
            cron: Some("0 9 * * *".into()),
            at: None,
            timezone: vendetta_schedule::local_zone(),
            enabled: true,
            provider: crate::launch_options::default_provider().to_string(),
            session_id: None,
            session_file: None,
            reuse: false,
            cwd: String::new(),
            tmux_session: String::new(),
            prompt: String::new(),
        };
        if let Some(entry) = self.selected_entry() {
            seed.provider.clone_from(&entry.provider);
            seed.session_id = Some(entry.session_id.clone());
            seed.session_file =
                (!entry.session_file.is_empty()).then(|| entry.session_file.clone());
            seed.cwd.clone_from(&entry.cwd);
            seed.tmux_session.clone_from(&entry.project);
        } else if let Some(row) = self.rows.get(self.selected) {
            if row.kind == Kind::Session {
                seed.tmux_session.clone_from(&row.label);
            }
            if let Some(pane) = self.selected_pane() {
                seed.cwd.clone_from(&pane.cwd);
                seed.tmux_session = pane.project().to_owned();
                // A representative pane is not an exact agent selection.
                let agents: Vec<_> = row
                    .members
                    .iter()
                    .flat_map(|i| &self.panes[*i].agents)
                    .collect();
                if let [agent] = agents.as_slice() {
                    seed.provider = agent.provider.to_string();
                    seed.session_id = Some(agent.session_id.clone());
                    if let Some(source) = row.members.iter().map(|i| &self.panes[*i]).find(|p| {
                        p.agents
                            .iter()
                            .any(|a| a.pid == agent.pid && a.provider == agent.provider)
                    }) {
                        seed.cwd.clone_from(&source.cwd);
                    }
                    seed.session_file = self
                        .history
                        .iter()
                        .find(|entry| {
                            agent.provider == entry.provider
                                && entry.pid == agent.pid
                                && row
                                    .members
                                    .iter()
                                    .any(|i| entry.matches_pane(&self.panes[*i]))
                                && entry.session_id == agent.session_id
                                && !entry.session_file.is_empty()
                        })
                        .map(|entry| entry.session_file.clone());
                } else if !agents.is_empty() {
                    // Require a deliberate exact ID or explicit switch to new mode.
                    seed.session_id = Some(String::new());
                }
            }
        }
        self.schedule_manager = Some(crate::scheduling_ui::Manager::new(seed, false, socket));
    }

    pub(super) fn open_tasks(&mut self, socket: &std::path::Path, calendar: bool) {
        if matches!(self.hub, crate::tasks_ui::Hub::Off) {
            self.error = "Tasks need a plugin that serves them, such as personal-hub, and the chooser on the worker's tmux server.".into();
            return;
        }
        let mut screen = crate::tasks_ui::Screen::new(socket, self.hub_refresh.clone());
        if calendar {
            screen = screen.calendar();
        }
        let project = self
            .selected_pane()
            .map(|pane| pane.project().to_owned())
            .or_else(|| {
                self.rows
                    .get(self.selected)
                    .filter(|row| self.focus == Focus::Tree && row.kind == Kind::Session)
                    .map(|row| row.label.clone())
            });
        if let Some(project) = project {
            screen.select_project(&self.hub, &project);
        }
        self.tasks_screen = Some(screen);
    }
}
