//! Chooser actions, confirmations, lifecycle polling, and deletion planning.

use super::super::*;
use super::workers::mark_agents;

impl App {
    /// Asks to stop the tagged rows' agents, or else the selection's.
    pub(in crate::ui) fn stop_mode(&mut self) {
        if self.stopping.is_some() {
            self.error = "Agents are still stopping.".into();
            return;
        }
        let mut targets = self.live_targets(!self.tags.is_empty());
        // One a Stop has not ended is force stopped, once the kit offers it;
        // until then it is left stopping.
        let now = chrono::Utc::now().timestamp_millis();
        let mut waiting = Vec::new();
        for target in &mut targets {
            target.stopping_ms = self
                .teams
                .live
                .get(&(target.provider.clone(), target.pid))
                .and_then(|key| self.teams.stopping.get(key))
                .copied();
            if let Some(at) = target.stopping_ms
                && vendetta_kit::stop::stop_control(Some(at), now)
                    .action
                    .is_none()
            {
                waiting.push(if target.title.is_empty() {
                    target.provider.clone()
                } else {
                    clean(&target.title)
                });
            }
        }
        targets.retain(|target| {
            target.stopping_ms.is_none_or(|at| {
                vendetta_kit::stop::stop_control(Some(at), now)
                    .action
                    .is_some()
            })
        });
        if targets.is_empty() {
            self.error = if waiting.is_empty() {
                "No running agent is selected.".into()
            } else {
                format!(
                    "Still stopping: {}. Force stop is offered {} s after the Stop.",
                    waiting.join(", "),
                    vendetta_kit::stop::FORCE_STOP_AFTER_MS / 1000
                )
            };
            return;
        }
        self.help_scroll = 0;
        self.mode = Mode::Stop(targets);
    }

    /// The live agents an action on the tagged rows, or else the selection,
    /// reaches, each pinned by its process start.
    fn live_targets(&self, tagged: bool) -> Vec<StopTarget> {
        let mut targets: Vec<StopTarget> = Vec::new();
        let sandboxes = self.teams.sandboxes.clone();
        let mut add = |agent: &vendetta_protocol::agent::Agent, project: &str| {
            if targets.iter().any(|t| t.pid == agent.pid) {
                return;
            }
            let process_key = sandboxes
                .get(&agent.pid)
                .map(|sandbox| sandbox.process_key.clone());
            let start = match &process_key {
                Some(_) => String::new(),
                None => vendetta_ui_common::process::process_start(agent.pid),
            };
            if start.is_empty() && process_key.is_none() {
                return;
            }
            targets.push(StopTarget {
                provider: agent.provider.to_string(),
                pid: agent.pid,
                start,
                process_key,
                title: agent.title.clone(),
                project: project.to_owned(),
                state: agent.state,
                stopping_ms: None,
            });
        };
        if self.focus == Focus::History && !tagged {
            if let Some(entry) = self.selected_history().filter(|entry| !entry.exited) {
                let found = self
                    .panes
                    .iter()
                    .flat_map(|pane| pane.agents.iter())
                    .chain(self.unplaced.iter())
                    .find(|agent| agent.pid == entry.pid);
                if let Some(agent) = found {
                    add(agent, &entry.project);
                }
            }
        } else {
            for (index, row) in self.rows.iter().enumerate() {
                let chosen = if tagged {
                    self.tags.contains(&row.key)
                } else {
                    index == self.selected
                };
                if !chosen || row.archive.is_some() {
                    continue;
                }
                for &member in &row.members {
                    let pane = &self.panes[member];
                    for agent in &pane.agents {
                        add(agent, self.pane_project(pane));
                    }
                }
                for &index in &row.agents {
                    let agent = &self.unplaced[index];
                    add(agent, &self.unplaced_project(agent));
                }
            }
        }
        targets
    }

    /// Asks to restart the selected agent on the installed build of its harness.
    pub(in crate::ui) fn restart_mode(&mut self) {
        if self.restarting.is_some() {
            self.error = "An agent is still restarting.".into();
            return;
        }
        let mut targets = self.live_targets(false);
        let Some(target) = targets.pop().filter(|_| targets.is_empty()) else {
            self.error = if targets.is_empty() {
                "No running agent is selected.".into()
            } else {
                "Select one agent to restart.".into()
            };
            return;
        };
        self.mode = Mode::Restart {
            target,
            force: false,
        };
    }

    /// The trust key: trusting the selected project's file, approving what it
    /// added (or the selected declared agent alone), or stopping trusting it,
    /// once confirmed.
    pub(in crate::ui) fn project_file_mode(&mut self) {
        // What the dialog would list did not read back: decide nothing on it.
        if let Some(error) = &self.teams.files_error {
            self.error = error.clone();
            return;
        }
        let Some(row) = self.rows.get(self.selected) else {
            return;
        };
        let decided = if let Some((file, agent)) = self.placeholder(row) {
            let only = (agent.state == "awaiting_approval").then_some(("agent", agent.id.as_str()));
            if only.is_none() && file.state == "trusted" {
                Err(format!(
                    "{} is not waiting for approval; {} on its project decides about the file.",
                    agent.shown_name(),
                    self.config.keys.label(Action::Trust)
                ))
            } else {
                crate::project_file_ui::decide(file, only, &self.icons)
            }
        } else {
            let file = self
                .current_project()
                .and_then(|project| self.row_file(&self.rows[project]));
            match file {
                Some(file) => crate::project_file_ui::decide(file, None, &self.icons),
                None => Err("This project has no vendetta.toml.".into()),
            }
        };
        match decided {
            Ok(confirm) => {
                self.help_scroll = 0;
                self.mode = Mode::ProjectFile(confirm);
            }
            Err(error) => self.error = error,
        }
    }

    /// Starts the selected declared agent when it is paused or failed.
    pub(in crate::ui) fn start_declared(&mut self, socket: &std::path::Path) -> bool {
        let Some((file, agent)) = self
            .rows
            .get(self.selected)
            .and_then(|row| self.placeholder(row))
        else {
            return false;
        };
        if !crate::project_file_ui::startable(agent.state) {
            self.error = match agent.state {
                "awaiting_approval" => format!(
                    "{} waits for your approval: {} approves it.",
                    agent.shown_name(),
                    self.config.keys.label(Action::Trust)
                ),
                "untrusted" => format!(
                    "Its project's vendetta.toml waits for your trust: {} trusts it.",
                    self.config.keys.label(Action::Trust)
                ),
                _ => format!(
                    "{} is starting; the worker keeps it running.",
                    agent.shown_name()
                ),
            };
            return true;
        }
        let (folder, id) = (file.folder.clone(), agent.id.clone());
        match crate::server::shared(socket)
            .map_err(|error| format!("{error:#}"))
            .and_then(|server| crate::project_file_ui::start(&server, &folder, &id))
        {
            Ok(notice) => self.notice = notice,
            Err(error) => self.error = error,
        }
        true
    }

    /// Asks to make the selected agent the manager of the tagged agents.
    pub(in crate::ui) fn absorb_mode(&mut self) {
        if self.team_change.is_some() {
            self.error = "A team change is still under way.".into();
            return;
        }
        let keys = &self.config.keys;
        let members = self.tagged_team_agents();
        if members.is_empty() {
            self.error = format!(
                "Tag the agents to manage with {}, then select their manager and press {}.",
                keys.label(Action::Tag),
                keys.label(Action::Absorb)
            );
            return;
        }
        let manager = match self.selected_team_agents().as_slice() {
            [manager] => manager.clone(),
            [] => {
                self.error = "Select the agent that should manage the tagged ones.".into();
                return;
            }
            _ => {
                self.error = "The selection shows several agents; select the one that should manage the tagged ones.".into();
                return;
            }
        };
        let refusal = if manager.master {
            Some("The Master leads every agent already; it does not manage a team.".into())
        } else if let Some(above) = members
            .iter()
            .find(|member| self.teams.under(&manager.key, &member.key))
        {
            Some(format!(
                "{} leads {}'s team, so it cannot join it; untag it.",
                above.name, manager.name
            ))
        } else if members.iter().any(|member| member.key == manager.key) {
            Some(format!(
                "{} is tagged; untag it, or select another agent to manage the tagged ones.",
                manager.name
            ))
        } else {
            self.team_refusal(&members)
        };
        if let Some(refusal) = refusal {
            self.error = refusal;
            return;
        }
        self.help_scroll = 0;
        self.mode = Mode::Absorb { manager, members };
    }

    /// Opens the selected project header's editor, for its record.
    pub(in crate::ui) fn project_editor(&mut self) {
        let record = self
            .rows
            .get(self.selected)
            .filter(|row| {
                self.focus == Focus::Tree && row.kind == Kind::Session && row.key != MASTER_GROUP
            })
            .and_then(|row| {
                self.teams
                    .projects
                    .iter()
                    .find(|listed| listed.record.name == row.label)
            });
        match record {
            Some(record) => {
                self.project_dialog = Some(crate::project_ui::Dialog::new(record.clone()));
            }
            None => {
                self.error = "Select a project's header to edit its name, colour, and default place; a session in no repository has none.".into();
            }
        }
    }

    /// Opens the selected manager's "Team model & effort".
    pub(in crate::ui) fn team_choice_dialog(&mut self, terminals: &Terminals) {
        match self.team_choice_manager() {
            Ok(manager) => {
                self.team_dialog = Some(
                    crate::launch_ui::TeamDialog::new(manager.key, manager.name, manager.project)
                        .load(terminals),
                );
            }
            Err(error) => self.error = error,
        }
    }

    pub(in crate::ui) fn toggle_mark(
        &mut self,
        mark: Mark,
        socket: &std::path::Path,
        tagged: bool,
    ) {
        let words = mark.words();
        if self.marking(mark).is_some() {
            self.error = words.busy.into();
            return;
        }
        match self.mark_targets(mark, tagged) {
            Ok((keys, on)) => {
                self.notice = if on {
                    words.progress.0
                } else {
                    words.progress.1
                }
                .into();
                *self.marking(mark) = Some(mark_agents(socket, mark, keys, on));
            }
            Err(error) => self.error = error,
        }
    }

    pub(in crate::ui) fn release_mode(&mut self) {
        if self.team_change.is_some() {
            self.error = "A team change is still under way.".into();
            return;
        }
        let chosen = if self.tags.is_empty() {
            self.selected_team_agents()
        } else {
            self.tagged_team_agents()
        };
        let agents: Vec<_> = chosen
            .into_iter()
            .filter(|agent| agent.manager || !agent.managers.is_empty())
            .collect();
        if agents.is_empty() {
            self.error = if self.tags.is_empty() {
                "The selection is in no team."
            } else {
                "No tagged agent is in a team."
            }
            .into();
            return;
        }
        self.help_scroll = 0;
        self.mode = Mode::Release(agents);
    }

    /// The trust key on a project file's info: the same decision as on its
    /// row, confirmed the same way.
    pub(in crate::ui) fn decide_file(&mut self, folder: &str) {
        if let Some(error) = &self.teams.files_error {
            self.error = error.clone();
            return;
        }
        let Some(file) = self.teams.files.iter().find(|file| file.folder == folder) else {
            self.error = "The worker no longer lists that project file.".into();
            self.mode = Mode::Normal;
            return;
        };
        match crate::project_file_ui::decide(file, None, &self.icons) {
            Ok(confirm) => {
                self.help_scroll = 0;
                self.mode = Mode::ProjectFile(confirm);
            }
            Err(error) => self.error = error,
        }
    }

    /// What deleting a row deletes. The Master's header stands for the
    /// Master's panes, and Chats for its chats' while the Master runs there:
    /// one never takes the other.
    fn deletion_scopes(&self, row: &Row) -> Vec<SelectionScope> {
        let pane_scope = |pane: &Pane| SelectionScope::Pane {
            server: pane.server.clone(),
            session: pane.session.clone(),
            pane: pane.id.clone(),
        };
        match row.kind {
            Kind::Session if row.key == MASTER_GROUP => row
                .members
                .iter()
                .map(|&i| pane_scope(&self.panes[i]))
                .collect(),
            Kind::Session
                if row.label == vendetta_protocol::CHATS
                    && self.panes.iter().any(|pane| self.master_pane(pane)) =>
            {
                self.panes
                    .iter()
                    .filter(|pane| {
                        pane.project() == vendetta_protocol::CHATS && !self.master_pane(pane)
                    })
                    .map(pane_scope)
                    .collect()
            }
            Kind::Session => vec![SelectionScope::Project(row.label.clone())],
            Kind::Window => row
                .pane
                .and_then(|index| self.panes.get(index))
                .map(|pane| SelectionScope::Window {
                    project: pane.project().to_owned(),
                    server: pane.server.clone(),
                    session: pane.session.clone(),
                    window: pane.window.clone(),
                })
                .into_iter()
                .collect(),
            Kind::Pane => row
                .pane
                .and_then(|index| self.panes.get(index))
                .map(pane_scope)
                .into_iter()
                .collect(),
        }
    }

    /// Selects the agent just launched once its pane is listed.
    pub(in crate::ui) fn reveal_launched(&mut self) {
        if let Some(target) = self.launched_target.clone()
            && let Some(index) = self.panes.iter().position(|pane| pane.location() == target)
        {
            self.reveal(index);
            self.launched_chat(index);
            self.launched_target = None;
        }
    }

    /// Takes a change the worker made at this chooser's asking: a listing
    /// asked for before now may not have it.
    pub(in crate::ui) fn changed(&mut self) {
        self.changed_at = Some(Instant::now());
        self.reread
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Whether a listing asked for at `asked` (`None`: the saved snapshot's)
    /// may predate the last change taken, which it would undo.
    pub(in crate::ui) fn stale_read(&self, asked: Option<Instant>) -> bool {
        self.changed_at
            .is_some_and(|changed| asked.is_none_or(|asked| asked < changed))
    }

    /// Takes a mute's or keep's outcome, showing it before the worker's
    /// listing does.
    pub(in crate::ui) fn poll_marks(&mut self) {
        for mark in [Mark::Mute, Mark::Keep] {
            let Some(outcome) = self.marking(mark).as_ref().and_then(|r| r.try_recv().ok()) else {
                continue;
            };
            match outcome {
                Ok((agents, on)) => {
                    self.notice = mark.done(agents.len(), on);
                    let set = mark.set_mut(&mut self.teams);
                    for key in agents {
                        if on {
                            set.insert(key);
                        } else {
                            set.remove(&key);
                        }
                    }
                    self.changed();
                }
                Err(error) => self.error = error,
            }
            *self.marking(mark) = None;
        }
    }

    pub(in crate::ui) fn poll_team_change(&mut self) {
        let Some(changing) = &self.team_change else {
            return;
        };
        let outcome = match changing.try_recv() {
            Ok(outcome) => outcome,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err(
                "The team change's outcome is unknown; check the tree before trying again.".into(),
            ),
        };
        match outcome {
            Ok((notice, None)) => {
                self.notice = notice;
                self.changed();
            }
            Ok((notice, Some(warning))) => {
                self.warning = format!("{notice} {warning}");
                self.changed();
            }
            Err(error) => self.error = error,
        }
        self.team_change = None;
    }

    /// Does `work`, a message, an answer or a launch, which may wait for a
    /// sandbox's link: on a thread and a connection of its own.
    pub(in crate::ui) fn wait_for(
        &mut self,
        notice: &str,
        work: impl FnOnce() -> Told + Send + 'static,
    ) {
        let (sender, receiver) = mpsc::channel();
        let wake = self.wake.clone();
        std::thread::spawn(move || {
            let _ = sender.send(work());
            if let Some(wake) = wake {
                let _ = wake.try_send(());
            }
        });
        self.waiting.push(receiver);
        self.notice = notice.into();
    }

    /// Takes what came of the work under way: where a resume went, to go
    /// there, unless the owner has opened something else since.
    pub(in crate::ui) fn poll_waiting(&mut self) -> Option<TerminalRef> {
        let mut told = Vec::new();
        self.waiting.retain(|waiting| match waiting.try_recv() {
            Err(mpsc::TryRecvError::Empty) => true,
            outcome => {
                told.push(outcome.unwrap_or_else(|_| {
                    Told::Failed("Its outcome is unknown; check before trying again.".into())
                }));
                false
            }
        });
        for told in told {
            self.notice.clear();
            match told {
                Told::Said(notice) => self.notice = notice,
                Told::Failed(error) => self.error = error,
                Told::Go(target) => {
                    let elsewhere = !matches!(self.mode, Mode::Normal)
                        || self.overview.is_some()
                        || self.chats_shown
                        || self.chat_typing
                        || self.interaction.is_some()
                        || self.keyed_screen().is_some();
                    if !elsewhere {
                        return Some(target);
                    }
                    self.notice = "It resumed; it is in the list.".into();
                }
            }
        }
        None
    }

    /// Resumes an exited conversation and goes to it. One another person
    /// shares resumes in their sandbox, through the worker, which forwards it
    /// to theirs: nothing here shows it until it is listed.
    pub(in crate::ui) fn resume(
        &mut self,
        socket: &std::path::Path,
        entry: &vendetta_protocol::history::Entry,
    ) {
        if !self.waiting.is_empty() {
            self.error = "An answer or a resume is still under way.".into();
            return;
        }
        let by = self
            .sandbox(entry.pid)
            .and_then(|sandbox| sandbox.shared.as_ref())
            .map(|shared| clean(&shared.by));
        let (socket, entry) = (socket.to_path_buf(), entry.clone());
        let server = self.server.clone();
        self.wait_for("Resuming…", move || {
            let resumed = lifecycle::restore(&socket, &entry);
            let Some(by) = by else {
                let target = resumed.and_then(|receipt| {
                    lifecycle::restored(&receipt, |key| {
                        crate::sandboxes_ui::focus(&socket, &server, key)
                    })
                });
                return match target {
                    Ok(target) => Told::Go(target),
                    Err(error) => Told::Failed(error.to_string()),
                };
            };
            match resumed {
                Ok(_) => Told::Said(format!(
                    "Resumed in {by}'s sandbox; it is listed here once it starts."
                )),
                Err(error) => {
                    Told::Failed(crate::sandboxes_ui::refusal(&format!("{error:#}")).to_owned())
                }
            }
        });
    }

    /// Takes a confirmed deletion's outcome, once it is there.
    pub(in crate::ui) fn poll_deletion(&mut self) {
        let Some((_, reply)) = &self.deleting else {
            return;
        };
        let outcome = match reply.try_recv() {
            Ok(outcome) => outcome,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err(anyhow::anyhow!(
                "The deletion's outcome is unknown; check before trying again."
            )),
        };
        let Some((deletion, _)) = self.deleting.take() else {
            return;
        };
        match outcome {
            Ok(continues) => {
                for (entry, _) in &deletion.entries {
                    self.remove_history(entry);
                }
                self.notice = deletion_done(&deletion);
                if let Some(why) = continues {
                    self.notice += &format!(". {why}");
                }
            }
            Err(error) => {
                self.notice.clear();
                self.error = format!("{error:#}");
            }
        }
    }

    /// Confirms deleting another worker's agents: that worker stops each, if
    /// idle, and deletes its conversation; its chats here go with it.
    pub(in crate::ui) fn delete_elsewhere_mode(&mut self, agents: Vec<TeamAgent>) {
        if self.team_change.is_some() {
            self.error = "A team change is still under way.".into();
            return;
        }
        if agents.is_empty() {
            self.error = "That agent is no longer listed.".into();
            return;
        }
        self.help_scroll = 0;
        self.mode = Mode::DeleteElsewhere(agents);
    }

    pub(in crate::ui) fn kill_mode(&mut self, tagged: bool) {
        if let Some(row) = self.rows.get(self.selected).filter(|_| !tagged)
            && self.row_elsewhere(row)
        {
            let agents = self.elsewhere_agents(row);
            return self.delete_elsewhere_mode(agents);
        }
        if tagged
            && self
                .rows
                .iter()
                .any(|row| self.tags.contains(&row.key) && self.row_elsewhere(row))
        {
            self.error = "Another worker's agents are deleted one at a time; untag them.".into();
            return;
        }
        if !tagged
            && let Some((file, agent)) = self
                .rows
                .get(self.selected)
                .and_then(|row| self.placeholder(row))
        {
            self.error = format!(
                "{} is not running; take it out of {}/vendetta.toml, or stop trusting the file, to stop it running.",
                agent.shown_name(),
                file.folder.trim_end_matches('/')
            );
            return;
        }
        let chosen: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(i, r)| {
                if tagged {
                    self.tags.contains(&r.key)
                } else {
                    *i == self.selected
                }
            })
            .map(|(_, r)| r)
            .collect();
        let scopes: Vec<_> = chosen
            .iter()
            .filter(|row| row.archive.is_none())
            .flat_map(|row| self.deletion_scopes(row))
            .collect();
        // Confirmation retains logical scopes, while mutations remain exact.
        let targets = self
            .panes
            .iter()
            .filter(|pane| scopes.iter().any(|scope| scope.contains(pane)))
            .map(|pane| (Kind::Pane, pane.location()))
            .collect::<Vec<_>>();
        // The worker's live entries, as it will check them before deleting.
        let mut entries =
            self.history
                .iter()
                .filter(|entry| {
                    !entry.exited
                        && self.panes.iter().any(|pane| {
                            Deletion::contains(&targets, pane) && entry.matches_pane(pane)
                        })
                })
                .cloned()
                .collect::<Vec<_>>();
        for row in &chosen {
            if let Some(entry) = row.archive.and_then(|index| self.history.get(index))
                && !entries
                    .iter()
                    .any(|other| other.agent_key() == entry.agent_key())
            {
                entries.push(entry.clone());
            }
        }
        for entry in &self.history {
            let Some((session, index)) = self.archive_place(entry) else {
                continue;
            };
            let selected = chosen.iter().any(|row| match row.kind {
                Kind::Session => row.key == session,
                Kind::Window => row.pane.is_some_and(|pane| {
                    !entry.managed
                        && self.panes[pane].managed_project.is_none()
                        && self.pane_group(&self.panes[pane]) == session
                        && self.panes[pane].window_index == index
                }),
                Kind::Pane => false,
            });
            if selected
                && !entries
                    .iter()
                    .any(|other| other.agent_key() == entry.agent_key())
            {
                entries.push(entry.clone());
            }
        }
        // The worker never closes the chooser's own terminal; say so before
        // asking, not after.
        if self
            .panes
            .iter()
            .any(|pane| Deletion::contains(&targets, pane) && chooser_ancestor(pane.pid))
        {
            self.error =
                "That includes the chooser's own terminal; close it from another one.".into();
            return;
        }
        if !targets.is_empty() || !entries.is_empty() {
            match planned(&self.server, targets, &self.panes, entries, scopes) {
                Ok(deletion) => {
                    if let Err(error) =
                        vendetta_protocol_rt::deletion::validate_members(&deletion, &self.panes)
                    {
                        self.error = error.to_string();
                        return;
                    }
                    self.help_scroll = 0;
                    self.mode = Mode::Kill {
                        deletion,
                        sandbox_plan: None,
                    };
                }
                Err(error) => self.error = error.to_string(),
            }
        } else if chosen.iter().any(|row| {
            row.hostless()
                .is_some_and(|index| self.sandbox(self.unplaced[index].pid).is_some())
        }) {
            self.error = format!(
                "A sandbox's agents have no terminal here to close; {} stops them.",
                self.config.keys.label(Action::Stop)
            );
        } else if chosen.iter().any(|row| row.hostless().is_some()) {
            self.error = format!(
                "Agents outside tmux have no terminal here to close; {} stops them.",
                self.config.keys.label(Action::Stop)
            );
        }
    }
}
