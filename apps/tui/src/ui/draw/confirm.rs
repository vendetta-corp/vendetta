//! Drawing confirmation overlays for teams, project files, restarts, stops, and deletions.

use super::*;

impl App {
    /// The confirmation of a team change: who joins or leaves which team.
    pub(in crate::ui) fn draw_team(&mut self, frame: &mut Frame) {
        let muted = Style::default().fg(MUTED);
        let plural = |n: usize| if n == 1 { "" } else { "s" };
        let (title, agents, note, color, confirm) = match &self.mode {
            Mode::Absorb { manager, members } => (
                format!(
                    "Make {} the manager of {} tagged agent{}?",
                    crate::dialog::head(&manager.name, 32),
                    members.len(),
                    plural(members.len())
                ),
                members.clone(),
                format!(
                    "{} Agents in other teams stay in them too; every agent keeps running.",
                    if manager.manager {
                        format!("{} gets a prompt naming who joined.", manager.name)
                    } else {
                        format!(
                            "{} becomes a manager and gets its brief: the manager instructions and its team.",
                            manager.name
                        )
                    }
                ),
                BLUE,
                "make manager",
            ),
            Mode::Release(agents) => {
                // A manager in a team leaves it and keeps its own.
                let dissolving = agents
                    .iter()
                    .filter(|agent| agent.manager && agent.managers.is_empty())
                    .count();
                let leaving = agents.len() - dissolving;
                (
                    match (leaving, dissolving) {
                        (n, 0) => format!(
                            "Release {n} agent{} from every team?",
                            plural(n)
                        ),
                        (0, n) => format!("Dissolve {n} team{}?", plural(n)),
                        (a, b) => format!(
                            "Release {a} agent{} and dissolve {b} team{}?",
                            plural(a),
                            plural(b)
                        ),
                    },
                    agents.clone(),
                    "Every agent keeps running. A manager that keeps its team gets a prompt naming who left; a dissolved team's members go on without a manager.".to_owned(),
                    crate::dialog::PEACH,
                    "release",
                )
            }
            Mode::DeleteElsewhere(agents) => (
                match agents.as_slice() {
                    [agent] => format!("Delete {}?", crate::dialog::head(&agent.name, 40)),
                    _ => format!("Delete {} agents?", agents.len()),
                },
                agents.clone(),
                match agents.as_slice() {
                    [agent] if agent.exited => "It ran on another worker, which deletes its conversation, chats, and topics there and here. Its files stay.",
                    [_] => "It runs on another worker, which stops it if idle and deletes its conversation, chats, and topics there and here. Its files stay.",
                    _ => "They run on other workers, which stop each one if idle and delete its conversation, chats, and topics there and here. Their files stay.",
                }
                .to_owned(),
                crate::dialog::RED,
                "delete",
            ),
            _ => return,
        };
        let manager = match &self.mode {
            Mode::Absorb { manager, .. } => Some(manager.key.clone()),
            _ => None,
        };
        let mut lines = Vec::new();
        for agent in &agents {
            let (glyph, provider_color) = self.icons.badge(&agent.provider);
            let mut spans = vec![Span::styled(
                format!("{glyph} "),
                Style::default().fg(provider_color),
            )];
            spans.extend(team_lead(&self.teams, &agent.key));
            spans.push(Span::styled(agent.name.clone(), Style::default().fg(FG)));
            spans.extend(team_trail(&self.teams, &agent.key));
            lines.push(Line::from(spans));
            let teams: Vec<String> = agent
                .managers
                .iter()
                .map(|other| format!("{}'s", self.teams.name(other)))
                .collect();
            let teams = teams.join(", ");
            let place = match &manager {
                _ if agent.managers.is_empty() && agent.manager => {
                    let count = self.teams.members(&agent.key);
                    format!(
                        "stops managing; its {count} member{} go on without it",
                        plural(count)
                    )
                }
                Some(manager) if agent.managers.contains(manager) => "already its member".into(),
                Some(_) if !agent.managers.is_empty() => format!("stays in {teams} team too"),
                None if agent.manager && !agent.managers.is_empty() => {
                    format!("leaves {teams} team and keeps its own")
                }
                None if !agent.managers.is_empty() => format!("leaves {teams} team"),
                _ => String::new(),
            };
            lines.push(Line::styled(
                if place.is_empty() {
                    format!("  {}", agent.project)
                } else {
                    format!("  {} · {place}", agent.project)
                },
                muted,
            ));
        }
        lines.push(Line::raw(""));
        lines.push(Line::styled(note, muted));
        self.draw_confirm(frame, &title, lines, 84, color, confirm);
    }

    /// The confirmation of a decision about a project file: what it starts
    /// and schedules, or what stopping trusting it does.
    pub(in crate::ui) fn draw_project_file(&mut self, frame: &mut Frame) {
        let Mode::ProjectFile(confirm) = &self.mode else {
            return;
        };
        let (title, confirm_label, color) = match confirm.decision {
            crate::project_file_ui::Decision::Trust => (confirm.title.clone(), "trust", BLUE),
            crate::project_file_ui::Decision::Approve(_) => {
                (confirm.title.clone(), "approve", BLUE)
            }
            crate::project_file_ui::Decision::Untrust => {
                (confirm.title.clone(), "stop trusting", crate::dialog::PEACH)
            }
        };
        let mut lines = confirm.lines.clone();
        lines.push(Line::raw(""));
        lines.push(Line::styled(
            confirm.note.clone(),
            Style::default().fg(MUTED),
        ));
        self.draw_confirm(frame, &title, lines, 96, color, confirm_label);
    }

    /// A project file's info: what it declares and where it stands, with
    /// what the trust key decides about it.
    pub(in crate::ui) fn draw_file_info(&mut self, frame: &mut Frame) {
        let Mode::FileInfo(place) = &self.mode else {
            return;
        };
        let keys = &self.config.keys;
        let trust = keys.label(Action::Trust);
        let file = self.file_at(place);
        let actions = file.and_then(file_actions);
        let (title, lines) = match file {
            Some(file) => (
                format!("{}'s vendetta.toml", file.project),
                crate::project_file_ui::info(file, &self.icons, &trust, actions),
            ),
            None => (
                "vendetta.toml".to_owned(),
                vec![Line::raw(format!(
                    "The worker no longer lists {}/vendetta.toml.",
                    place.trim_end_matches('/')
                ))],
            ),
        };
        let area = frame.area();
        let width = self.overlay_width(area, 100);
        let paragraph = Paragraph::new(lines).wrap(Wrap { trim: false });
        let count = paragraph.line_count(width.saturating_sub(4)) as u16;
        let inner = crate::dialog::modal(
            frame,
            &title,
            width,
            count.saturating_add(4).min(area.height),
        );
        let areas = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).split(inner);
        self.help_max_scroll = count.saturating_sub(areas[0].height);
        self.help_scroll = self.help_scroll.min(self.help_max_scroll);
        frame.render_widget(paragraph.scroll((self.help_scroll, 0)), areas[0]);
        let mut hints = Vec::new();
        if let Some(actions) = actions {
            hints.push((trust, actions));
        }
        hints.push((keys.label(Action::Cancel), "close"));
        if self.help_max_scroll > 0 {
            hints.push((keys.pair(Action::Up, Action::Down), "scroll"));
        }
        frame.render_widget(Paragraph::new(crate::dialog::hints(&hints)), areas[1]);
    }

    /// The restart confirmation: the agent, its build, and what a restart
    /// does; forcing once the worker said it is busy.
    pub(in crate::ui) fn draw_restart(
        &mut self,
        frame: &mut Frame,
        target: &StopTarget,
        force: bool,
        headless: Option<bool>,
    ) {
        let muted = Style::default().fg(MUTED);
        let (glyph, color) = self.icons.badge(&target.provider);
        let key = self
            .teams
            .live
            .get(&(target.provider.clone(), target.pid))
            .cloned()
            .unwrap_or_default();
        let mut spans = vec![Span::styled(
            format!("{glyph} "),
            Style::default().fg(color),
        )];
        spans.extend(team_lead(&self.teams, &key));
        spans.push(Span::styled(target_name(target), Style::default().fg(FG)));
        spans.extend(team_trail(&self.teams, &key));
        let mut about = vec![
            target.project.clone(),
            self.teams
                .shown_of(Some(&key), target.state)
                .label()
                .to_lowercase(),
            process_label(target.pid, target.process_key.as_deref()),
        ];
        if let Some(update) = self.update_label(&key, &target.provider) {
            about.push(update);
        }
        let body = match (headless, force) {
            (Some(h), true) => vendetta_kit::restart::force_switch_prompt(h),
            (Some(h), false) => vendetta_kit::restart::switch_prompt(h),
            (None, true) => vendetta_kit::restart::FORCE_RESTART_PROMPT,
            (None, false) => {
                "Its process stops and its conversation resumes on the installed build of its harness, with its chats and team."
            }
        };
        let lines = vec![
            Line::from(spans),
            Line::styled(format!("  {}", about.join(" · ")), muted),
            Line::raw(""),
            Line::styled(body, muted),
        ];
        let title = match (headless, force) {
            (Some(true), _) => "Go on headless?",
            (Some(false), _) => "Go on in a terminal?",
            (None, true) => "Force restart?",
            (None, false) => "Restart this agent?",
        };
        let verb = match (headless, force) {
            (Some(true), _) => "go on headless",
            (Some(false), _) => "go on in a terminal",
            (None, true) => "force restart",
            (None, false) => "restart",
        };
        self.draw_confirm(
            frame,
            title,
            lines,
            84,
            if force {
                crate::dialog::RED
            } else {
                crate::dialog::PEACH
            },
            verb,
        );
    }

    pub(in crate::ui) fn draw_stop(&mut self, frame: &mut Frame, targets: &[StopTarget]) {
        let muted = Style::default().fg(MUTED);
        let mut lines = Vec::new();
        for target in targets {
            let (glyph, color) = self.icons.badge(&target.provider);
            let key = self
                .teams
                .live
                .get(&(target.provider.clone(), target.pid))
                .cloned()
                .unwrap_or_default();
            let mut spans = vec![Span::styled(
                format!("{glyph} "),
                Style::default().fg(color),
            )];
            spans.extend(team_lead(&self.teams, &key));
            spans.push(Span::styled(
                if target.title.is_empty() {
                    crate::harnesses::name(&target.provider)
                } else {
                    clean(&target.title)
                },
                Style::default().fg(FG),
            ));
            spans.extend(team_trail(&self.teams, &key));
            lines.push(Line::from(spans));
            lines.push(Line::styled(
                format!(
                    "  {} · {} · {}",
                    target.project,
                    self.teams
                        .shown_of(Some(&key), target.state)
                        .label()
                        .to_lowercase(),
                    process_label(target.pid, target.process_key.as_deref())
                ) + if target.stopping_ms.is_some() {
                    " · did not stop: force stop"
                } else {
                    ""
                },
                muted,
            ));
        }
        lines.push(Line::raw(""));
        let force = targets.iter().all(|target| target.stopping_ms.is_some());
        lines.push(Line::styled(
            if force {
                "They did not exit when stopped. Force stop ends each process now; what it was doing is lost. Its conversation stays and can be restored from history."
            } else {
                "Each agent process exits; its conversation and Telegram topic stay and can be restored from history. Agents with an open question or approval are left running."
            },
            muted,
        ));
        let verb = if force { "Force stop" } else { "Stop" };
        let title = if targets.len() == 1 {
            format!("{verb} this agent?")
        } else {
            format!("{verb} {} agents?", targets.len())
        };
        self.draw_confirm(
            frame,
            &title,
            lines,
            84,
            if force {
                crate::dialog::RED
            } else {
                crate::dialog::PEACH
            },
            if force { "force stop" } else { "stop" },
        );
    }

    /// The confirmation of `deletion`, and that `elsewhere` agents of other
    /// workers are asked about next.
    pub(in crate::ui) fn draw_deletion(
        &mut self,
        frame: &mut Frame,
        deletion: &Deletion,
        elsewhere: usize,
    ) {
        let width = self.overlay_width(frame.area(), 84);
        let mut lines = deletion_lines(
            deletion,
            &self.icons,
            &self.panes,
            &self.teams,
            usize::from(width.saturating_sub(4)),
        );
        // The worker pauses a declared agent the owner closes or deletes.
        let declared = deletion
            .entries
            .iter()
            .filter(|(entry, _)| self.teams.declared.contains_key(&self.conversation(entry)))
            .count();
        if declared > 0 {
            lines.push(Line::raw(""));
            lines.push(Line::styled(
                format!(
                    "{} {declared} declared in a project's vendetta.toml: {} until you start {} again; a deleted conversation starts fresh.",
                    self.icons.get(Icon::Paused),
                    if declared == 1 { "it pauses" } else { "they pause" },
                    if declared == 1 { "it" } else { "them" },
                ),
                Style::default().fg(YELLOW),
            ));
        }
        if elsewhere > 0 {
            lines.push(Line::raw(""));
            lines.push(Line::styled(
                match elsewhere {
                    1 => "Then asks about the agent on another worker.".to_owned(),
                    n => format!("Then asks about the {n} agents on other workers."),
                },
                Style::default().fg(MUTED),
            ));
        }
        let confirm = if deletion.entries.is_empty() {
            "close"
        } else {
            "delete"
        };
        self.draw_confirm(frame, &deletion_title(deletion), lines, 84, RED, confirm);
    }

    /// A confirmation that scrolls: `lines` under `title` in `color`, at
    /// most `max_width` wide, then the confirm and cancel keys, and the
    /// scroll keys when it does not fit.
    fn draw_confirm(
        &mut self,
        frame: &mut Frame,
        title: &str,
        lines: Vec<Line<'_>>,
        max_width: u16,
        color: Color,
        confirm: &str,
    ) {
        let area = frame.area();
        let width = self.overlay_width(area, max_width);
        let paragraph = Paragraph::new(lines).wrap(Wrap { trim: false });
        let count = paragraph.line_count(width.saturating_sub(4)) as u16;
        let inner = crate::dialog::modal_colored(
            frame,
            title,
            width,
            count.saturating_add(5).min(area.height),
            color,
        );
        let areas = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(inner);
        self.help_max_scroll = count.saturating_sub(areas[1].height);
        self.help_scroll = self.help_scroll.min(self.help_max_scroll);
        frame.render_widget(paragraph.scroll((self.help_scroll, 0)), areas[1]);
        let keys = &self.config.keys;
        let mut hints = vec![
            (keys.label(Action::Confirm), confirm),
            (keys.label(Action::Cancel), "cancel"),
        ];
        if self.help_max_scroll > 0 {
            hints.push((keys.pair(Action::PageUp, Action::PageDown), "scroll"));
        }
        frame.render_widget(Paragraph::new(crate::dialog::hints(&hints)), areas[2]);
    }
}

fn deletion_title(deletion: &Deletion) -> String {
    let count =
        |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    // Terminals close; only conversations are deleted.
    let mut parts = Vec::new();
    if !deletion.targets.is_empty() {
        parts.push(format!(
            "Close {}",
            count(deletion.targets.len(), "terminal", "terminals")
        ));
    }
    if !deletion.entries.is_empty() {
        parts.push(format!(
            "{} {}",
            if parts.is_empty() { "Delete" } else { "delete" },
            count(deletion.entries.len(), "conversation", "conversations")
        ));
    }
    format!("{}?", parts.join(" and "))
}

/// Everything the deletion affects: each terminal, conversation, process,
/// topic, and chat, then what is kept.
/// What a confirmed deletion closes and deletes, in lines `columns` wide.
fn deletion_lines(
    deletion: &Deletion,
    icons: &IconSet,
    panes: &[Pane],
    teams: &Teams,
    columns: usize,
) -> Vec<Line<'static>> {
    let muted = Style::default().fg(MUTED);
    let mut lines = Vec::new();
    if !deletion.targets.is_empty() {
        lines.push(crate::dialog::heading("Closes"));
        for (kind, target) in &deletion.targets {
            // Name terminals as the tree does; exact IDs stay for the rare miss.
            let members: Vec<&Pane> = panes
                .iter()
                .filter(|pane| {
                    pane.server == target.server
                        && match kind {
                            Kind::Session => pane.session == target.target,
                            Kind::Window => {
                                format!("{}:{}", pane.session, pane.window) == target.target
                            }
                            Kind::Pane => pane.location().target == target.target,
                        }
                })
                .collect();
            let (name, detail) = match (kind, members.first()) {
                (Kind::Session, Some(pane)) => (
                    format!("session {}", pane.session_name),
                    format!(
                        "{} pane{}",
                        members.len(),
                        if members.len() == 1 { "" } else { "s" }
                    ),
                ),
                (Kind::Window, Some(pane)) => (
                    format!(
                        "tab {}:{} {}",
                        pane.session_name, pane.window_index, pane.window_name
                    ),
                    format!(
                        "{} pane{}",
                        members.len(),
                        if members.len() == 1 { "" } else { "s" }
                    ),
                ),
                (Kind::Pane, Some(pane)) => {
                    let name = format!(
                        "pane {}:{}.{}",
                        pane.session_name, pane.window_index, pane.index
                    );
                    // The folder keeps its end on the terminal's own line.
                    let used = crate::dialog::width(&name) + crate::dialog::width(&pane.command);
                    let room = columns.saturating_sub(used + 9);
                    let folder = crate::dialog::short_path(&pane.cwd, room);
                    (name, format!("{} · {folder}", pane.command))
                }
                (_, None) => (target.target.clone(), String::new()),
            };
            lines.push(Line::from(vec![
                Span::styled("  ✕ ", Style::default().fg(RED)),
                Span::styled(clean(&name), Style::default().fg(FG)),
                Span::styled(format!("  {}", clean(&detail)), muted),
            ]));
        }
        lines.push(Line::raw(""));
    }
    if !deletion.entries.is_empty() {
        lines.push(crate::dialog::heading("Deletes"));
    }
    for (entry, topics) in &deletion.entries {
        let (glyph, color) = icons.badge(&entry.provider);
        // Named as the tree names it while it runs; its record can lag.
        let live = panes
            .iter()
            .flat_map(|pane| pane.agents.iter())
            .find(|agent| agent.pid == entry.pid && !agent.title.is_empty());
        let title = clean(&live.map_or_else(|| entry.title.clone(), |agent| agent.title.clone()));
        let conversation = entry.conversation();
        let mut spans = vec![Span::styled(
            format!("  {glyph} "),
            Style::default().fg(color),
        )];
        spans.extend(team_lead(teams, &conversation));
        spans.push(Span::styled(
            // Untitled, as history names it: by its tab, else its provider.
            match (title.is_empty(), entry.tab.is_empty()) {
                (false, _) => title,
                (true, false) => clean(&entry.tab),
                (true, true) => entry.provider.clone(),
            },
            Style::default().fg(FG),
        ));
        spans.extend(team_trail(teams, &conversation));
        lines.push(Line::from(spans));
        lines.push(Line::styled(
            format!(
                "    {} · {} · {}",
                entry.provider,
                if entry.session_id.is_empty() {
                    "process only"
                } else {
                    &entry.session_id
                },
                process_label(entry.pid, None)
            ),
            muted,
        ));
        if topics.is_empty() {
            lines.push(Line::styled("    no topic or chat", muted));
        }
        for topic in topics {
            let kind = topic_kind(deletion, topic);
            // Telegram topics keep their exact IDs; channels and chats show their names.
            let (name, place) = match deletion.place(topic) {
                Some(place) if place.platform != "telegram" && !place.name.is_empty() => {
                    (clean(&place.name), String::new())
                }
                _ => (
                    topic
                        .destination
                        .thread
                        .clone()
                        .unwrap_or_else(|| "(none)".into()),
                    format!(" in chat {}", topic.destination.channel),
                ),
            };
            lines.push(Line::from(vec![
                Span::styled(format!("    {kind} {name}"), Style::default().fg(YELLOW)),
                Span::styled(place, muted),
                Span::styled(" with all its messages", Style::default().fg(YELLOW)),
            ]));
        }
        lines.push(Line::raw(""));
    }
    let mut kept = Vec::new();
    if !deletion.targets.is_empty() {
        kept.push("Processes in these terminals stop.");
    }
    if !deletion.entries.is_empty() {
        kept.push("Conversation files stay on disk.");
    }
    if deletion
        .entries
        .iter()
        .any(|(_, topics)| !topics.is_empty())
    {
        kept.push("Topic and chat cleanup finishes once the plugin serving them runs.");
    }
    lines.push(Line::styled(kept.join(" "), muted));
    lines
}
