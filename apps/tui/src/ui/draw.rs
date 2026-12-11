//! Drawing the chooser: the tree, projects, history, preview, and overlays.

use super::*;

impl App {
    pub(super) fn draw_history(&mut self, frame: &mut Frame, area: Rect, compact: bool) {
        let active = self.focus == Focus::History && self.interaction.is_none();
        let block = Block::default()
            .borders(if compact { Borders::TOP } else { Borders::ALL })
            .border_style(Style::default().fg(if active { BLUE } else { Color::Rgb(69, 71, 90) }))
            .title(if compact {
                " History ".to_owned()
            } else {
                format!(
                    " Activity history  {}/{} · {} switch ",
                    self.history_selected + usize::from(!self.history_rows.is_empty()),
                    self.history_rows.len(),
                    self.config.keys.label(Action::FocusHistory)
                )
            });
        self.history_area = block.inner(area);
        self.history_height = self.history_area.height as usize;
        self.keep_visible();
        frame.render_widget(block, area);
        let hints = self.jump_hints();
        let now = chrono::Utc::now().timestamp_millis();
        // Each row's marks: sandbox, shares, muted, kept, ephemeral. They fill one column as wide as
        // the most any shown row has, so ages and titles line up.
        let marks = |entry: &vendetta_protocol::history::Entry| {
            let conversation = self.conversation(entry);
            let mut marks = Vec::new();
            if let Some(sandbox) = self.sandbox(entry.pid) {
                marks.push(Span::styled(
                    format!("{} ", self.icons.get(Icon::Sandbox)),
                    SANDBOX,
                ));
                marks.extend(share_spans([sandbox], &self.icons));
            }
            if self.teams.muted.contains(&conversation) {
                marks.push(Span::styled(
                    format!("{} ", self.icons.get(Icon::Muted)),
                    MUTED,
                ));
            }
            if self.entry_in(entry, &self.teams.kept) {
                marks.push(Span::styled(
                    format!("{} ", self.icons.get(Icon::Kept)),
                    KEPT,
                ));
            }
            if self.entry_in(entry, &self.teams.ephemeral) {
                marks.push(Span::styled(
                    format!("{} ", self.icons.get(Icon::Ephemeral)),
                    EPHEMERAL,
                ));
            }
            if let Some(mark) = self.teams.declared.get(&conversation) {
                marks.push(Span::styled(
                    self.declared_badges(&mark.state, mark.reason.as_deref()),
                    MUTED,
                ));
            }
            marks
        };
        let muted_line = self.history_muted_line();
        if let Some(line) = muted_line {
            let rule = self.history_area.width.saturating_sub(9) as usize;
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled(" Muted ", Style::default().fg(MUTED).bold()),
                    Span::styled(
                        "─".repeat(rule),
                        Style::default().fg(Color::Rgb(69, 71, 90)),
                    ),
                ])),
                Rect::new(
                    self.history_area.x,
                    self.history_area.y + line as u16,
                    self.history_area.width,
                    1,
                ),
            );
        }
        let shown: Vec<usize> = self
            .history_rows
            .iter()
            .skip(self.history_offset)
            .take(self.history_height - usize::from(muted_line.is_some()))
            .copied()
            .collect();
        let marks_width = shown
            .iter()
            .map(|index| Line::from(marks(&self.history[*index])).width())
            .max()
            .unwrap_or(0);
        let unread = self
            .chats
            .as_ref()
            .map(|chats| chats.unread_by_conversation())
            .unwrap_or_default();
        for (visible, index) in shown.iter().enumerate() {
            let row = self.history_offset + visible;
            let entry = &self.history[*index];
            let selected = active && row == self.history_selected;
            let style = if selected {
                Style::default().bg(Color::Rgb(49, 50, 68)).fg(FG).bold()
            } else {
                Style::default().fg(FG)
            };
            let line = visible + usize::from(muted_line.is_some_and(|line| visible >= line));
            let rect = Rect::new(
                self.history_area.x,
                self.history_area.y + line as u16,
                self.history_area.width,
                1,
            );
            let seconds = (now - entry.updated_ms).max(0) / 1000;
            let age = if entry.updated_ms <= 0 {
                String::new()
            } else if seconds < 60 {
                format!("{seconds}s")
            } else if seconds < 3600 {
                format!("{}m", seconds / 60)
            } else if seconds < 86400 {
                format!("{}h", seconds / 3600)
            } else {
                format!("{}d", seconds / 86400)
            };
            let detail = if entry.activity() == vendetta_protocol::history::Activity::Approval {
                entry
                    .detail
                    .strip_prefix("Permission: ")
                    .filter(|s| !s.is_empty())
                    .map(|tool| format!(" · {tool}"))
                    .unwrap_or_default()
            } else {
                String::new()
            };
            let marker = if selected {
                self.icons.get(Icon::Selected)
            } else {
                " "
            };
            let hint = if active {
                hints.label(row)
            } else {
                String::new()
            };
            let prefix = if compact {
                format!("{marker}{hint:>2} ")
            } else {
                format!("{marker} {hint:>2} ")
            };
            let sandbox = self.sandbox(entry.pid);
            let down = sandbox.filter(|_| !entry.exited).and_then(sandbox_state);
            let mut spans = vec![
                Span::styled(prefix, BLUE),
                match down {
                    Some(icon) => Span::styled(format!("{} ", self.icons.get(icon)), MUTED),
                    None => {
                        let key = self.conversation(entry);
                        let shown = self
                            .teams
                            .shown_of((!entry.exited).then_some(key.as_str()), entry.state);
                        Span::styled(format!("{} ", shown.icon(&self.icons)), shown.color())
                    }
                },
            ];
            let entry_marks = marks(entry);
            let pad = marks_width.saturating_sub(Line::from(entry_marks.clone()).width());
            spans.extend(entry_marks);
            spans.push(Span::raw(" ".repeat(pad)));
            let (place, name, mut tail) = self.history_parts(entry, compact);
            if let Some(deletes) = self.deletes_in(entry) {
                tail.push_str(&format!(" · {deletes}"));
            }
            if let Some(stale) = self.stale_for(entry) {
                tail.push_str(&format!(" · {stale}"));
            }
            if let Some(stopping) = self.stopping_for(entry) {
                tail.push_str(&format!(" · {stopping}"));
            }
            if let Some(update) = self.update_for(entry) {
                tail.push_str(&format!(" · {update}"));
            }
            if !compact {
                spans.push(Span::styled(format!("{age:>3} "), MUTED));
                tail.push_str(&detail);
            }
            // History lists every agent on its own, never beneath its manager.
            let conversation = self.conversation(entry);
            let unread = Some(self.chat_unread(&unread, &conversation))
                .filter(|count| *count > 0 && !entry.exited)
                .map(|count| {
                    Span::styled(
                        format!("  {count}"),
                        Style::default()
                            .fg(crate::dialog::MAUVE)
                            .add_modifier(ratatui::style::Modifier::BOLD),
                    )
                });
            let room = rect.width.saturating_sub(
                (Line::from(spans.clone()).width() + unread.as_ref().map_or(0, Span::width)) as u16,
            );
            let member = self.teams.member_tag(&conversation);
            spans.extend(self.tagged(
                (&clean(&place), &clean(&name), &clean(&tail)),
                self.teams.managers.contains(&conversation),
                member.as_deref(),
                usize::from(room),
                if down.is_some() {
                    Style::default().fg(MUTED)
                } else {
                    Style::default()
                },
            ));
            spans.extend(unread);
            frame.render_widget(Paragraph::new(Line::from(spans)).style(style), rect);
        }
        if self.history_rows.is_empty() && !self.reading {
            frame.render_widget(
                Paragraph::new(if compact {
                    "No activity"
                } else {
                    " No tracked activity matches. New agent activity appears here."
                })
                .style(Style::default().fg(MUTED))
                .wrap(Wrap { trim: true }),
                self.history_area,
            );
        }
    }

    /// The confirmation of a team change: who joins or leaves which team.
    pub(super) fn draw_team(&mut self, frame: &mut Frame) {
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
                "It runs on another worker, which stops it if idle and deletes its conversation, chats, and topics there and here. Its files stay.".to_owned(),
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
            spans.push(Span::styled(
                agent.name.clone(),
                Style::default().fg(FG).bold(),
            ));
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
    pub(super) fn draw_project_file(&mut self, frame: &mut Frame) {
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
    pub(super) fn draw_file_info(&mut self, frame: &mut Frame) {
        let Mode::FileInfo(folder) = &self.mode else {
            return;
        };
        let keys = &self.config.keys;
        let trust = keys.label(Action::Trust);
        let file = self.teams.files.iter().find(|file| &file.folder == folder);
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
                    folder.trim_end_matches('/')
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
    pub(super) fn draw_restart(&mut self, frame: &mut Frame, target: &StopTarget, force: bool) {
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
        spans.push(Span::styled(
            target_name(target),
            Style::default().fg(FG).bold(),
        ));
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
        let lines = vec![
            Line::from(spans),
            Line::styled(format!("  {}", about.join(" · ")), muted),
            Line::raw(""),
            Line::styled(
                if force {
                    vendetta_kit::restart::FORCE_RESTART_PROMPT
                } else {
                    "Its process stops and its conversation resumes on the installed build of its harness, with its chats and team."
                },
                muted,
            ),
        ];
        let title = if force {
            "Force restart?"
        } else {
            "Restart this agent?"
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
            if force { "force restart" } else { "restart" },
        );
    }

    pub(super) fn draw_stop(&mut self, frame: &mut Frame, targets: &[StopTarget]) {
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
                Style::default().fg(FG).bold(),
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

    pub(super) fn draw(&mut self, frame: &mut Frame) {
        let area = frame.area();
        frame.render_widget(Block::default().style(Style::default().bg(BG).fg(FG)), area);
        if let Some(screen) = self.full_screen() {
            screen.draw(frame, &self.context());
            return;
        }
        // Beneath the schedules and tasks it opens, which return to it.
        // Selected from the frame after its first, which says what it drew.
        if let Some(screen) = self.overview.as_mut() {
            screen.settle();
        }
        if self.chats_shown && self.overview.is_none() {
            self.draw_chats(frame);
            // New agent, started from the chats, shows over them.
            if let Some(dialog) = self.dialog() {
                dialog.draw(frame, &self.context());
            }
            return;
        }
        if let Some(screen) = &self.overview {
            let status = if !self.error.is_empty() {
                Some((crate::sandboxes_ui::refusal(&self.error), true))
            } else if !self.notice.is_empty() {
                Some((self.notice.as_str(), false))
            } else {
                None
            };
            screen.draw(frame, &self.config.keys, &self.icons, status);
            // Its agents' close and stop confirm over it, and a rename asks
            // for the name there.
            self.draw_mode_overlay(frame);
            // A launch it opened, such as New agent, shows over it.
            if let Some(dialog) = self.dialog() {
                dialog.draw(frame, &self.context());
            }
            return;
        }
        let compact = self.config.compact.active(area.width, area.height);
        let (min_width, min_height) = if compact { (20, 6) } else { (35, 8) };
        if area.width < min_width || area.height < min_height {
            self.tree_area = Rect::default();
            self.projects_area = Rect::default();
            self.history_area = Rect::default();
            self.preview_area = Rect::default();
            frame.render_widget(
                Paragraph::new(format!(
                    "Vendetta · enlarge terminal to at least {min_width} × {min_height}"
                ))
                .wrap(Wrap { trim: true }),
                area,
            );
            // Open dialogs stay usable on terminals too small for the tree.
            if let Some(dialog) = self.dialog() {
                dialog.draw(frame, &self.context());
            }
            return;
        }
        let layout = Layout::vertical([
            Constraint::Length(if compact { 0 } else { 2 }),
            Constraint::Length(if compact {
                u16::from(matches!(self.mode, Mode::Search) || !self.query.is_empty())
            } else {
                1
            }),
            Constraint::Min(1),
            Constraint::Length(if compact {
                u16::from(
                    !self.error.is_empty()
                        || self.worker_error.is_some()
                        || self.worker_outdated
                        || self.config.layout.error.is_some(),
                )
            } else {
                2
            }),
        ])
        .split(area);
        let mut unique = HashSet::new();
        // Agents outside tmux count too, as the overview counts them.
        let agents: Vec<_> = self
            .panes
            .iter()
            .flat_map(|p| &p.agents)
            .chain(self.unplaced.iter())
            .filter(|a| unique.insert(a.pid))
            .collect();
        let total_sessions = self
            .panes
            .iter()
            .map(|p| self.pane_project(p))
            .collect::<HashSet<_>>()
            .len();
        let waiting = agents
            .iter()
            .filter(|a| matches!(a.state, State::Input | State::Approval))
            .count();
        let running = agents.iter().filter(|a| a.state == State::Running).count();
        let mut header = vec![
            Span::styled(" VENDETTA ", Style::default().fg(BLUE).bold()),
            Span::raw(format!(
                " {total_sessions} sessions   {} panes   ",
                self.panes.len()
            )),
            Span::styled(
                format!("{} {running}  ", self.icons.get(Icon::Running)),
                GREEN,
            ),
            Span::styled(
                format!("{} {waiting}  ", self.icons.get(Icon::Input)),
                YELLOW,
            ),
        ];
        // A counter for each provider with agents, in the worker's order.
        for provider in providers_of(agents.iter().map(|agent| agent.provider.as_str())) {
            let count = agents
                .iter()
                .filter(|agent| agent.provider.as_str() == provider)
                .count();
            header.push(provider_span(&provider, &self.icons, &self.large_icons));
            header.push(Span::styled(format!("{count}  "), MUTED));
        }
        frame.render_widget(Paragraph::new(Line::from(header)), layout[0]);
        let problem = self
            .worker_error
            .clone()
            .or_else(|| {
                self.worker_outdated.then(|| {
                    "Restart the worker: it runs the old build \
                     (systemctl --user restart vendetta-notify)"
                        .to_owned()
                })
            })
            .or_else(|| {
                self.config
                    .layout
                    .error
                    .as_ref()
                    .map(|error| format!("{error}; using the default layout"))
            });
        if let Some(error) = problem.as_deref()
            && layout[0].height > 1
        {
            frame.render_widget(
                Paragraph::new(format!(" {}", clean(error))).style(Style::default().fg(RED)),
                Rect::new(layout[0].x, layout[0].y + 1, layout[0].width, 1),
            );
        }
        let mode = if self.attention_only {
            "NEEDS YOU"
        } else {
            &self
                .agent_filter
                .provider()
                .map(|provider| self.icons.badge(provider).0)
                .unwrap_or_else(|| self.agent_filter.label().to_owned())
        };
        let sort = match self.config.sort {
            Sort::Name => "name",
            Sort::Activity => "activity",
            Sort::Status => "status",
        };
        let search = if matches!(self.mode, Mode::Search) {
            format!(" /{}█", self.query)
        } else if self.query.is_empty() {
            format!(" {} search", self.config.keys.label(Action::Search))
        } else {
            format!(" /{}", self.query)
        };
        let search_line = if compact {
            search
        } else {
            format!(
                " {mode}  ·  {sort}{}{}  ·{search}",
                if self.reverse { " ↓" } else { "" },
                if self.hide_exited {
                    "  ·  exited hidden"
                } else {
                    ""
                }
            )
        };
        let search_scroll = if compact && matches!(self.mode, Mode::Search) {
            Span::raw(&search_line)
                .width()
                .saturating_sub(layout[1].width as usize) as u16
        } else {
            0
        };
        frame.render_widget(
            Paragraph::new(search_line)
                .scroll((0, search_scroll))
                .style(Style::default().fg(MUTED)),
            layout[1],
        );
        let body = layout[2];
        let preview_visible = self.preview_visible(area.width, area.height);
        let history_shown = self.history_shown();
        let list = self.list_panel();
        let focus = if self.interaction.is_some() {
            Panel::Preview
        } else if self.focus == Focus::History && history_shown {
            Panel::History
        } else {
            list
        };
        let placed = if compact && self.interaction.is_some() {
            // Typing takes the whole screen.
            vec![(Panel::Preview, body)]
        } else if compact {
            // One list with history in its lower half. The projects view's
            // list is the projects, or the selected project's agents.
            if history_shown && body.height >= 6 {
                let history = (body.height / 2).clamp(3, body.height - 3);
                let halves = Layout::vertical([
                    Constraint::Length(body.height - history),
                    Constraint::Length(history),
                ])
                .split(body);
                vec![(list, halves[0]), (Panel::History, halves[1])]
            } else if focus == Panel::History {
                vec![(Panel::History, body)]
            } else {
                vec![(list, body)]
            }
        } else {
            self.config.layout.place(
                body,
                |panel| match panel {
                    Panel::History => history_shown,
                    Panel::Preview => preview_visible,
                    _ => true,
                },
                focus,
            )
        };
        self.tree_area = Rect::default();
        self.projects_area = Rect::default();
        self.history_area = Rect::default();
        self.preview_area = Rect::default();
        // The lists first: history and the preview follow their selection.
        for (panel, rect) in &placed {
            if matches!(panel, Panel::Tree | Panel::Projects | Panel::Agents) {
                self.draw_list(frame, *rect, *panel, compact);
            }
        }
        for (panel, rect) in placed {
            match panel {
                Panel::History => self.draw_history(frame, rect, compact),
                Panel::Preview => self.draw_preview(frame, rect, compact),
                _ => {}
            }
        }
        let hint_action = if self.config.confirm_jumps {
            "select"
        } else {
            "open"
        };
        let hint_result = if self.config.confirm_jumps {
            "Selects the row; confirm opens"
        } else {
            "Opens the row immediately"
        };
        let first_hint = self.config.keys.hint(0, self.jump_hints().count.max(2));
        let next_hint = self.config.keys.hint(1, self.jump_hints().count.max(2));
        let hint_origin = if self.config.relative_jumps {
            format!("{first_hint} is the selection; {next_hint} is the next visible row")
        } else {
            format!("{first_hint} is the first visible row")
        };
        // Compact mode has no header, where the worker's problem shows.
        let worker_error = problem.as_deref().filter(|_| compact);
        let footer = if !self.error.is_empty() {
            // A sandbox's refusal shows its sentence, not its reason code.
            crate::sandboxes_ui::refusal(&self.error).to_owned()
        } else if let Some(error) = worker_error {
            clean(error)
        } else if !self.warning.is_empty() {
            self.warning.clone()
        } else if !self.notice.is_empty() {
            self.notice.clone()
        } else if self.interaction.is_some() {
            format!(
                "Typing in terminal · {} returns to navigation",
                self.preview_return_keys()
            )
        } else if self.chat_typing {
            // The preview's message box has the keys: its own, as Chats' box.
            format!(
                "Writing to {} · Enter send · Alt+Enter new line · Ctrl+Enter queue · {} or Esc leave",
                self.chats
                    .as_ref()
                    .and_then(|chats| chats.open())
                    .map_or("its chat".to_owned(), |topic| clean(&topic.title)),
                self.preview_return_keys()
            )
        } else if matches!(self.mode, Mode::Search) {
            // Letters type into the search, so only other keys act.
            let keys = &self.config.keys;
            crate::dialog::hint_text([
                (keys.typing_label(Action::Confirm), "keep filter"),
                (keys.typing_label(Action::Cancel), "clear"),
                (keys.typing_label(Action::Down), "move"),
                (keys.typing_label(Action::NextProject), "project"),
                (keys.typing_label(Action::ClearInput), "clear text"),
            ])
        } else if !self.tags.is_empty() {
            let keys = &self.config.keys;
            // Tagged agents can get a manager: a new one, or the selected agent.
            let agents = !self.tagged_team_agents().is_empty();
            let team = |action: Action| {
                if agents {
                    keys.label(action)
                } else {
                    String::new()
                }
            };
            crate::dialog::hint_text([
                (self.tags.len().to_string(), "tagged"),
                (keys.label(Action::Tag), "tag/untag"),
                (team(Action::NewAgent), "new manager"),
                (team(Action::Absorb), "selected manages them"),
                (team(Action::Release), "release"),
                (keys.label(Action::CloseTagged), "close tagged"),
                (keys.label(Action::Stop), "stop tagged"),
                (team(Action::Mute), "mute/unmute tagged"),
                (team(Action::Keep), "keep/unkeep tagged"),
                (keys.label(Action::ClearTags), "clear tags"),
                (keys.label(Action::Help), "help"),
            ])
        } else if self.selected_entry().is_some_and(|entry| entry.exited) {
            let keys = &self.config.keys;
            crate::dialog::hint_text([
                (keys.label(Action::NewSession), "new session"),
                (keys.label(Action::Confirm), "restore"),
                (keys.label(Action::Close), "delete history"),
                (keys.label(Action::Keep), self.keep_hint()),
                (keys.label(Action::Schedule), "schedule"),
                (keys.label(Action::FocusHistory), self.focus_hint()),
                (keys.label(Action::Help), "help"),
            ])
        } else {
            let hints = [
                (Action::NewSession, "new session"),
                (Action::NewAgent, "new agent"),
                (Action::Schedule, "schedule"),
                (Action::Tasks, "tasks"),
                (Action::Calendar, "calendar"),
                (Action::Overview, "overview"),
                (Action::Chats, "chats"),
                (Action::FocusHistory, self.focus_hint()),
                (Action::Down, "move"),
                // In the projects view, the way to the other list.
                (
                    Action::Confirm,
                    if self.opens_agents() {
                        "agents"
                    } else if self
                        .rows
                        .get(self.selected)
                        .and_then(|row| self.placeholder(row))
                        .is_some_and(|(_, agent)| crate::project_file_ui::startable(agent.state))
                    {
                        "start"
                    } else if self
                        .rows
                        .get(self.selected)
                        .and_then(|row| self.file_of_row(row))
                        .is_some()
                    {
                        "info"
                    } else {
                        "open"
                    },
                ),
                (Action::Trust, self.trust_hint().unwrap_or_default()),
                (Action::Collapse, "projects"),
                (
                    Action::OtherPlace,
                    self.other_place().map_or("", |(_, word)| word),
                ),
                (Action::NextProject, "project"),
                (
                    Action::PreviewEnter,
                    if self.chat_panel_shown() {
                        "write"
                    } else {
                        "type"
                    },
                ),
                (
                    Action::PreviewChat,
                    if self.chat_panel_shown() {
                        "terminal"
                    } else {
                        "chat"
                    },
                ),
                (Action::Jump, "jump"),
                (Action::Search, "search"),
                (Action::Attention, "waiting"),
                (Action::Tag, "select"),
                (Action::Release, "release from team"),
                (Action::TeamChoice, "team model & effort"),
                (Action::Mute, self.mute_hint()),
                (Action::Keep, self.keep_hint()),
                (Action::Stop, "stop"),
                (Action::Restart, "restart: update available"),
                (Action::Help, "help"),
                (Action::Quit, "close"),
            ]
            .into_iter()
            .filter(|(action, _)| {
                (!matches!(action, Action::Tasks | Action::Calendar)
                    || !matches!(self.hub, crate::tasks_ui::Hub::Off))
                    && (*action != Action::Collapse
                        || (self.focus == Focus::Tree && self.list_panel() == Panel::Agents))
                    && (!matches!(action, Action::Mute | Action::Keep)
                        || !self.selected_team_agents().is_empty())
                    // Release only while the selection is in a team.
                    && (*action != Action::Release
                        || self
                            .selected_team_agents()
                            .iter()
                            .any(|agent| agent.manager || !agent.managers.is_empty()))
                    && (*action != Action::Trust || self.trust_hint().is_some())
                    // Restart is hinted where an update waits.
                    && (*action != Action::Restart || self.selected_update().is_some())
                    && (*action != Action::OtherPlace || self.other_place().is_some())
                    // The team's model and effort only on a manager.
                    && (*action != Action::TeamChoice
                        || self.selected_team_agents().iter().any(|agent| agent.manager))
            })
            .map(|(action, label)| (self.config.keys.label(action), label));
            crate::dialog::hint_text(hints)
        };
        frame.render_widget(
            Paragraph::new(footer)
                .style(
                    Style::default().fg(if !self.error.is_empty() || worker_error.is_some() {
                        RED
                    } else if !self.warning.is_empty() {
                        YELLOW
                    } else if !self.notice.is_empty() {
                        GREEN
                    } else {
                        MUTED
                    }),
                )
                .wrap(Wrap { trim: true }),
            layout[3],
        );
        match &self.mode {
            Mode::Help => {
                // Each harness the worker lists, two to a line.
                let providers: String = crate::harnesses::ids()
                    .chunks(2)
                    .map(|pair| {
                        let named: Vec<String> = pair
                            .iter()
                            .map(|id| {
                                format!("{} {}", self.icons.badge(id).0, crate::harnesses::name(id))
                            })
                            .collect();
                        format!("{}\n", named.join("    "))
                    })
                    .collect();
                let legend = format!("Displayed hints {hint_action} a row; {} opens it.\n{hint_origin}.\nPreview terminal input inspects agents without leaving the project.\nOpening an agent switches to its exact tmux target; return with tmux switch-client -l.\nMouse: click selects; wheel scrolls the list or preview.\n\n{} green: running   {} yellow: waiting   {} red: approval\n{} blue: idle       {} gray: unknown\n{providers}[Manager] manages a team, listed beneath it\n↳ name: its manager, where not beneath it\n{} muted: only its own alerts and timers reach you\n{} kept: auto-delete never deletes it\n{} ephemeral: deleted once idle\n\n{} or {} returns.", self.config.keys.label(Action::Confirm),
                self.icons.get(Icon::Running), self.icons.get(Icon::Input), self.icons.get(Icon::Approval), self.icons.get(Icon::Idle), self.icons.get(Icon::Unknown), self.icons.get(Icon::Muted), self.icons.get(Icon::Kept), self.icons.get(Icon::Ephemeral), self.config.keys.label(Action::Help), self.config.keys.label(Action::Cancel));
                let icon = |icon| self.icons.get(icon);
                let mut legend = legend;
                let at = legend.rfind("\n\n").unwrap_or(legend.len());
                legend.insert_str(
                    at,
                    &format!(
                        "\n{} declared in a project's vendetta.toml: {} paused  {} stopped while idle  {} failed  {} start uncertain\n  {} no longer managed  {} awaiting approval  {} waiting to start\nOn a project: {} file waiting for trust  {} invalid  {} missing",
                        icon(Icon::Declared), icon(Icon::Paused), icon(Icon::IdleStopped), icon(Icon::Failed), icon(Icon::Uncertain),
                        icon(Icon::Superseded), icon(Icon::Awaiting), icon(Icon::Clock),
                        icon(Icon::Untrusted), icon(Icon::Invalid), icon(Icon::Missing),
                    ),
                );
                let help = self.help_text(frame.area(), &legend);
                self.overlay(frame, "Keys", help, 140);
            }
            Mode::Jump { input, .. } => self.overlay(frame, "Jump", format!("Type the hint beside a visible row: {input}█\n{hint_origin}\n{hint_result} · {} opens · {} cancels", self.config.keys.label(Action::Confirm), self.config.keys.label(Action::Cancel)), 78),
            Mode::Rename(input) => {
                let title = self.rename_subject().map_or_else(|| "Rename".to_owned(), |(subject, _)| format!("Rename {subject}"));
                self.overlay(frame, &title, format!("{input}█\n{} saves · {} clears · {} cancels", self.config.keys.label(Action::Confirm), self.config.keys.label(Action::ClearInput), self.config.keys.label(Action::Cancel)), 78)
            }
            Mode::Name { .. } | Mode::Kill { .. } | Mode::Stop(_) | Mode::Restart { .. } => {
                self.draw_mode_overlay(frame)
            }
            Mode::Switcher(switcher) => {
                let switcher = switcher.clone();
                self.draw_switcher(frame, &switcher);
            }
            Mode::Absorb { .. } | Mode::Release(_) | Mode::DeleteElsewhere(_) => {
                self.draw_team(frame)
            }
            Mode::ProjectFile(_) => self.draw_project_file(frame),
            Mode::FileInfo(_) => self.draw_file_info(frame),
            _ => {}
        }
        // Small dialogs float over the chooser they were opened from.
        if let Some(dialog) = self.dialog() {
            dialog.draw(frame, &self.context());
        }
    }

    /// The tree, the projects, or the selected project's agents, in `rect`.
    pub(super) fn draw_list(&mut self, frame: &mut Frame, rect: Rect, panel: Panel, compact: bool) {
        let active =
            self.focus == Focus::Tree && self.interaction.is_none() && self.list_panel() == panel;
        let project = self.current_project();
        // While its agents have the selection, their project stays marked.
        let context = project.filter(|_| panel == Panel::Projects && !active);
        let list = self.list_rows(panel);
        let name = project.map_or("Agents", |project| self.rows[project].label.as_str());
        let title = if compact {
            let filter = if self.attention_only {
                format!(" {}", self.icons.get(Icon::Input))
            } else {
                match &self.agent_filter {
                    View::All => String::new(),
                    View::Agents => " · agents".into(),
                    View::Provider(provider) => format!(" {}", self.icons.badge(provider).0),
                }
            };
            let name = match panel {
                Panel::Tree => "Sessions",
                Panel::Projects => "Projects",
                _ => name,
            };
            format!(" {}{filter} ", clean(name))
        } else {
            let marked = if panel == Panel::Projects {
                project
            } else {
                Some(self.selected)
            };
            let position = list
                .iter()
                .position(|i| Some(*i) == marked)
                .map_or(0, |position| position + 1);
            let name = match panel {
                Panel::Tree => "Projects / tabs / panes".to_owned(),
                Panel::Projects => "Projects".to_owned(),
                _ => format!("{} · tabs / panes", clean(name)),
            };
            format!(" {name}  {position}/{} ", list.len())
        };
        let mut block = Block::default()
            .borders(if compact { Borders::TOP } else { Borders::ALL })
            .border_style(Style::default().fg(if active { BLUE } else { Color::Rgb(69, 71, 90) }))
            .title(title);
        if compact {
            let keys = &self.config.keys;
            let help = keys.label(Action::Help);
            let focus = if self.history_shown() {
                keys.label(Action::FocusHistory)
            } else {
                String::new()
            };
            // The projects view's one list says how to reach the other.
            let other = match panel {
                Panel::Projects => format!("{} ", keys.first_label(Action::Confirm)),
                Panel::Agents => format!("{} ", keys.first_label(Action::Collapse)),
                _ => String::new(),
            };
            let shortcuts = if self.selected_entry().is_some_and(|entry| entry.exited) {
                format!(
                    " {} restore {} delete {help} ",
                    keys.label(Action::Confirm),
                    keys.label(Action::Close),
                )
            } else {
                format!(" {other}{focus} {help} ")
            };
            // Don't let lengthy user bindings displace the list title on a phone.
            if Span::raw(&shortcuts).width() + 20 <= rect.width as usize {
                block = block.title_top(Line::from(shortcuts).right_aligned());
            }
        }
        let area = block.inner(rect);
        if panel == Panel::Projects {
            self.projects_area = area;
            self.projects_height = area.height as usize;
        } else {
            self.tree_area = area;
            self.height = area.height as usize;
        }
        self.keep_visible();
        frame.render_widget(block, rect);
        let offset = if panel == Panel::Projects {
            self.projects_offset
        } else {
            self.offset
        };
        let jump_hints = self.jump_hints();
        // Each row one level beneath its parent: a manager's members beneath it.
        let mut depths: HashMap<&str, usize> = HashMap::new();
        for row in &self.rows {
            let depth = row
                .parent
                .as_deref()
                .and_then(|parent| depths.get(parent))
                .map_or(
                    match row.kind {
                        Kind::Session => 0,
                        Kind::Window => 1,
                        Kind::Pane => 2,
                    },
                    |depth| depth + 1,
                );
            depths.insert(&row.key, depth);
        }
        // The agents list starts a level down, beneath its project.
        let base = usize::from(panel == Panel::Agents);
        // Each project's agents by state, beside its name.
        let counts: HashMap<usize, [usize; STATES.len() + 1]> = if panel == Panel::Projects {
            list.iter()
                .map(|&index| (index, self.project_counts(index)))
                .collect()
        } else {
            HashMap::new()
        };
        // Unread replies in each agent's chat, once Chats has its link.
        let unread = self
            .chats
            .as_ref()
            .map(|chats| chats.unread_by_conversation())
            .unwrap_or_default();
        let count_icons: Vec<(&str, Color)> = STATES
            .iter()
            .map(|state| (state.icon(&self.icons), state.color()))
            .chain([(self.icons.get(Icon::Exited), MUTED)])
            .collect();
        for (visible, &index) in list
            .iter()
            .skip(offset)
            .take(usize::from(area.height))
            .enumerate()
        {
            let row = &self.rows[index];
            let selected = active && self.selected == index;
            let p = row.pane.and_then(|index| self.panes.get(index));
            let state = states(row, &self.panes, &self.unplaced).min_by_key(|s| s.priority());
            let indent = " ".repeat(
                depths[row.key.as_str()].saturating_sub(base) * if compact { 1 } else { 2 },
            );
            let arrow = if panel == Panel::Projects {
                ""
            } else if row.kind == Kind::Pane
                || row.archive.is_some()
                || row.hostless().is_some()
                || row.key.starts_with("cron:")
                || row.key.starts_with(crate::project_file_ui::ROW_PREFIX)
            {
                self.icons.get(Icon::Pane)
            } else if self.is_expanded(&row.key) {
                self.icons.get(Icon::Expanded)
            } else {
                self.icons.get(Icon::Collapsed)
            };
            let tag = if self.tags.contains(&row.key) {
                self.icons.get(Icon::Tagged)
            } else {
                " "
            };
            let hint = if active {
                jump_hints.label(offset + visible)
            } else {
                String::new()
            };
            // The projects list has no fold to show.
            let arrow = if arrow.is_empty() {
                String::new()
            } else {
                format!("{arrow} ")
            };
            let marker = if selected {
                self.icons.get(Icon::Selected)
            } else {
                " "
            };
            let prefix = if compact {
                format!(
                    "{marker}{hint:>2} {}{indent}{arrow}",
                    if self.tags.contains(&row.key) {
                        tag
                    } else {
                        ""
                    }
                )
            } else {
                format!("{marker} {hint:>2} {tag} {indent}{arrow}")
            };
            let available = area.width.saturating_sub(prefix.chars().count() as u16);
            // Open personal tasks filed under this project.
            let tasks = self
                .hub
                .list()
                .filter(|_| row.kind == Kind::Session)
                .map(|list| list.open_in(&row.label))
                .filter(|count| *count > 0)
                .map(|count| {
                    Span::styled(
                        format!("{} {count}  ", self.icons.get(Icon::Task)),
                        Style::default().fg(MUTED),
                    )
                });
            let label_width = if compact {
                available
            } else {
                (available / 2).min(48)
            };
            // A folder keeps its end, the project's own name, when cut.
            let room = usize::from(available.saturating_sub(label_width))
                .saturating_sub(tasks.as_ref().map_or(0, |span| span.width()));
            // A sandbox project: its badge, and its state when it is not
            // running, before its folder when a pane of it is open here.
            let container = self.row_container(row).map(|project| {
                let mut spans = vec![Span::styled(self.icons.get(Icon::Sandbox), SANDBOX)];
                spans.extend(
                    project
                        .state_label()
                        .map(|state| Span::raw(format!(" {state}"))),
                );
                spans
            });
            let room = room.saturating_sub(
                container
                    .as_ref()
                    .map_or(0, |spans| Line::from(spans.clone()).width() + 2),
            );
            let mut suffix: Line = match (p, row.kind, row.agents.first()) {
                (Some(p), _, _) if !p.dead => {
                    clean(&crate::dialog::short_path(&p.cwd, room)).into()
                }
                (None, Kind::Window, Some(&index)) => {
                    clean(&crate::dialog::short_path(&self.unplaced[index].cwd, room)).into()
                }
                _ if container.is_some() => Line::default(),
                _ => "exited".into(),
            };
            if let Some(mut spans) = container {
                if suffix.width() > 0 {
                    spans.push(Span::raw("  "));
                }
                spans.append(&mut suffix.spans);
                suffix.spans = spans;
            }
            if let Some(tasks) = tasks.clone() {
                suffix.spans.insert(0, tasks);
            }
            let label = if compact && row.kind == Kind::Window && p.is_some_and(|p| p.window_active)
            {
                row.label
                    .strip_suffix(&format!(" {}", self.icons.get(Icon::Active)))
                    .unwrap_or(&row.label)
            } else {
                &row.label
            };
            let rect = Rect::new(area.x, area.y + visible as u16, area.width, 1);
            let style = if selected {
                Style::default().bg(Color::Rgb(49, 50, 68)).fg(FG).bold()
            } else if context == Some(index) {
                Style::default().bg(Color::Rgb(40, 41, 58)).fg(FG)
            } else {
                Style::default().fg(FG)
            };
            frame.render_widget(Block::default().style(style), rect);
            frame.render_widget(
                Paragraph::new(prefix).style(style.fg(if selected { BLUE } else { MUTED })),
                rect,
            );
            if let Some(counts) = counts.get(&index) {
                // The name, then each state it has: the count, then the
                // state's icon, as the HUD colors it.
                let mut cells = Vec::new();
                for (count, (icon, color)) in counts.iter().zip(&count_icons) {
                    if *count > 0 {
                        cells.push(Span::raw("  "));
                        cells.push(Span::styled(format!("{count} "), FG));
                        cells.push(Span::styled(*icon, *color));
                    }
                }
                let label = clean(label);
                // The name keeps some room; the counts give up their end first.
                let counts_width = Line::from(cells.clone()).width() as u16;
                let name_width = (Span::raw(&label).width() as u16).min(
                    available
                        .saturating_sub(counts_width)
                        .max(available.min(10)),
                );
                let live = counts[..STATES.len()].iter().any(|count| *count > 0);
                let mut spans = vec![Span::styled(
                    fit(&label, name_width),
                    if live || p.is_some() { BLUE } else { MUTED },
                )];
                // The project runs its agents in a sandbox.
                if self.row_has_sandbox(row) {
                    spans.push(Span::styled(
                        format!(" {}", self.icons.get(Icon::Sandbox)),
                        SANDBOX,
                    ));
                    // A sandbox project that is not running says so.
                    if let Some(state) = self.row_container(row).and_then(|p| p.state_label()) {
                        spans.push(Span::styled(format!(" {state}"), MUTED));
                    }
                    // This person's own, with how many people see some of it.
                    let given = share_spans(
                        self.row_sandboxes(row)
                            .filter(|sandbox| sandbox.shared.is_none()),
                        &self.icons,
                    );
                    if !given.is_empty() {
                        spans.push(Span::raw(" "));
                        spans.extend(given.into_iter().map(|span| {
                            Span::styled(span.content.trim_end().to_owned(), span.style)
                        }));
                    }
                }
                spans.extend(self.file_span(row));
                spans.append(&mut cells);
                if let Some(tasks) = tasks {
                    spans.push(Span::raw("  "));
                    spans.push(tasks);
                }
                frame.render_widget(
                    Paragraph::new(Line::from(spans)).style(style),
                    Rect::new(rect.x + rect.width - available, rect.y, available, 1),
                );
                continue;
            }
            if let Some(file) = self.file_of_row(row) {
                let mut spans = vec![Span::styled(
                    format!("{} vendetta.toml  ", self.icons.get(Icon::Declared)),
                    FG,
                )];
                let color = match file.icon() {
                    Some(icon) => {
                        let color = if matches!(icon, Icon::Invalid) {
                            RED
                        } else {
                            YELLOW
                        };
                        spans.push(Span::styled(format!("{} ", self.icons.get(icon)), color));
                        color
                    }
                    None => MUTED,
                };
                spans.push(Span::styled(file.summary(), color));
                frame.render_widget(
                    Paragraph::new(Line::from(spans)).style(style),
                    Rect::new(rect.x + (rect.width - available), rect.y, available, 1),
                );
                continue;
            }
            if row.key.starts_with("cron:") || row.key.ends_with(PAST_SCHEDULES) {
                frame.render_widget(
                    Paragraph::new(fit(&clean(label), available)).style(style.fg(
                        if row.key.ends_with(PAST_SCHEDULES) {
                            MUTED
                        } else {
                            YELLOW
                        },
                    )),
                    Rect::new(rect.x + (rect.width - available), rect.y, available, 1),
                );
                continue;
            }
            if let Some((_, agent)) = self.placeholder(row) {
                let (glyph, provider_color) = self.icons.badge(&agent.provider);
                let mut badges = self.declared_badges(agent.state, agent.reason.as_deref());
                if agent.manages {
                    badges.push_str(self.icons.get(Icon::Manager));
                    badges.push(' ');
                }
                let spans = vec![
                    Span::styled(format!("{glyph} "), Style::default().fg(provider_color)),
                    Span::styled(badges, Style::default().fg(MUTED)),
                    Span::styled(clean(label), Style::default().fg(MUTED)),
                ];
                frame.render_widget(
                    Paragraph::new(Line::from(spans)).style(style),
                    Rect::new(rect.x + (rect.width - available), rect.y, available, 1),
                );
                continue;
            }
            if let Some(archive) = row.archive {
                let (provider, _) = self.icons.badge(&self.history[archive].provider);
                let muted = if self.row_in(row, &self.teams.muted) {
                    format!(" {}", self.icons.get(Icon::Muted))
                } else {
                    String::new()
                };
                let kept = if self.row_in(row, &self.teams.kept) {
                    format!(" {}", self.icons.get(Icon::Kept))
                } else if self.row_in(row, &self.teams.ephemeral) {
                    format!(" {}", self.icons.get(Icon::Ephemeral))
                } else {
                    String::new()
                };
                let deletes = self
                    .deletes_in(&self.history[archive])
                    .map(|deletes| format!(" · {deletes}"))
                    .unwrap_or_default();
                let label = clean(label);
                let (place, name, _) = self.label_parts(row, &label);
                let declared = self
                    .row_declared(row)
                    .map(|mark| {
                        format!(
                            " {}",
                            self.declared_badges(&mark.state, mark.reason.as_deref())
                                .trim_end()
                        )
                    })
                    .unwrap_or_default();
                let badges = format!("{provider}{muted}{kept}{declared} ");
                let mut spans = vec![Span::raw(fit(&badges, available))];
                spans.extend(self.tagged(
                    (place, name, &format!(" (exited){deletes}")),
                    self.manages(row),
                    self.row_member_tag(row).as_deref(),
                    usize::from(available).saturating_sub(team::width(&badges)),
                    Style::default().fg(MUTED),
                ));
                frame.render_widget(
                    Paragraph::new(Line::from(spans)).style(style.fg(MUTED)),
                    Rect::new(rect.x + (rect.width - available), rect.y, available, 1),
                );
                continue;
            }
            if state.is_some() {
                let down = row
                    .hostless()
                    .and_then(|index| self.sandbox(self.unplaced[index].pid))
                    .and_then(sandbox_state)
                    .is_some();
                let color = match row.kind {
                    Kind::Session => BLUE,
                    _ if down => MUTED,
                    _ => FG,
                };
                let label = clean(label);
                let no_icons = LargeIcons::new();
                let mut badges = summary(
                    row,
                    &self.panes,
                    &self.unplaced,
                    &self.teams,
                    &self.icons,
                    if compact {
                        &no_icons
                    } else {
                        &self.large_icons
                    },
                );
                if self.row_in(row, &self.teams.muted) {
                    badges.spans.push(Span::styled(
                        format!("{} ", self.icons.get(Icon::Muted)),
                        MUTED,
                    ));
                }
                if self.row_in(row, &self.teams.kept) {
                    badges.spans.push(Span::styled(
                        format!("{} ", self.icons.get(Icon::Kept)),
                        KEPT,
                    ));
                }
                if self.row_in(row, &self.teams.ephemeral) {
                    badges.spans.push(Span::styled(
                        format!("{} ", self.icons.get(Icon::Ephemeral)),
                        EPHEMERAL,
                    ));
                }
                if let Some(mark) = self.row_declared(row) {
                    badges.spans.push(Span::styled(
                        self.declared_badges(&mark.state, mark.reason.as_deref()),
                        MUTED,
                    ));
                }
                // A folded team: how many it hides, and what they need.
                if row.kind != Kind::Session
                    && let Some(fold) = self
                        .row_team(index)
                        .and_then(|manager| self.team_folds.get(&manager).copied())
                {
                    badges.spans.push(Span::styled(
                        format!("{}{} ", self.icons.get(Icon::Collapsed), fold.members),
                        Style::default().fg(MANAGER),
                    ));
                    if let Some(needs) = fold.needs {
                        let shown = Shown::of(needs, false);
                        badges.spans.push(Span::styled(
                            format!("{} ", shown.icon(&self.icons)),
                            shown.color(),
                        ));
                    }
                }
                // A project's file mark sits right after its name, never
                // among the agents' icons.
                let file = self.file_span(row);
                let file_width = file.as_ref().map_or(0, |span| span.width() as u16);
                if compact && row.kind == Kind::Session {
                    let badge_width = (badges.width() as u16).min(available / 2);
                    let name_width = available.saturating_sub(badge_width + 1);
                    let x = rect.x + rect.width - available;
                    frame.render_widget(
                        Paragraph::new(Line::from(
                            [Span::styled(
                                fit(&label, name_width.saturating_sub(file_width)),
                                color,
                            )]
                            .into_iter()
                            .chain(file)
                            .collect::<Vec<_>>(),
                        ))
                        .style(style),
                        Rect::new(x, rect.y, name_width, 1),
                    );
                    frame.render_widget(
                        Paragraph::new(badges).style(style),
                        Rect::new(x + available - badge_width, rect.y, badge_width, 1),
                    );
                    continue;
                }
                let room = available.saturating_sub(badges.width() as u16);
                let mut badges = badges.spans;
                let spans = if row.kind == Kind::Session {
                    let mut spans = vec![Span::styled(label, color)];
                    spans.extend(file);
                    spans.push(Span::raw("  "));
                    spans.append(&mut badges);
                    spans.extend(tasks.map(|tasks| tasks.style(Style::default().fg(MUTED))));
                    spans
                } else {
                    // Reserve the start of every agent row for provider and state.
                    // Long titles can truncate; the badges and team tags must
                    // stay visible.
                    let badges_width = Line::from(badges.clone()).width();
                    let title = |cells: usize| {
                        self.tagged(
                            self.label_parts(row, &label),
                            self.manages(row),
                            self.row_member_tag(row).as_deref(),
                            cells,
                            Style::default().fg(color),
                        )
                    };
                    // One agent's place, folder, and branch, in the folder
                    // column where the title leaves room: the title keeps up
                    // to that column, the folder gives way first (#381).
                    let place = self.row_place(row).map(|(short, _)| format!("{short} · "));
                    let detail =
                        self.row_folder_branch(row)
                            .map_or_else(String::new, |(cwd, branch)| {
                                let natural = Line::from(title(usize::from(room))).width();
                                let keep = natural
                                    .min(usize::from(label_width).saturating_sub(badges_width));
                                let lead = place.as_deref().unwrap_or_default();
                                let folder = crate::dialog::folder_branch(
                                    &cwd,
                                    &branch,
                                    usize::from(room)
                                        .saturating_sub(keep + 2 + crate::dialog::width(lead)),
                                );
                                if folder.is_empty() {
                                    lead.trim_end_matches(" · ").to_owned()
                                } else {
                                    format!("{lead}{folder}")
                                }
                            });
                    let detail = clean(&detail);
                    let detail_width = crate::dialog::width(&detail);
                    let unread = self
                        .row_chat_key(row)
                        .map(|key| self.chat_unread(&unread, &key))
                        .filter(|count| *count > 0)
                        .map(|count| {
                            Span::styled(
                                format!("  {count}"),
                                Style::default()
                                    .fg(crate::dialog::MAUVE)
                                    .add_modifier(ratatui::style::Modifier::BOLD),
                            )
                        });
                    let unread_width = unread.as_ref().map_or(0, Span::width);
                    let title_room = if detail.is_empty() {
                        usize::from(room)
                    } else {
                        usize::from(room).saturating_sub(detail_width + 2)
                    }
                    .saturating_sub(unread_width);
                    badges.extend(title(title_room));
                    badges.extend(unread);
                    if !detail.is_empty() {
                        let used = Line::from(badges.clone()).width();
                        let start = (used + 2)
                            .max(usize::from(label_width))
                            .min(usize::from(available).saturating_sub(detail_width));
                        badges.push(Span::raw(" ".repeat(start.saturating_sub(used))));
                        badges.push(Span::styled(detail, MUTED));
                    }
                    badges
                };
                frame.render_widget(
                    Paragraph::new(Line::from(spans)).style(style),
                    Rect::new(rect.x + (rect.width - available), rect.y, available, 1),
                );
                continue;
            }
            let label_rect = Rect::new(rect.x + (rect.width - available), rect.y, label_width, 1);
            let file = self.file_span(row);
            let file_width = file.as_ref().map_or(0, |span| span.width() as u16);
            frame.render_widget(
                Paragraph::new(Line::from(
                    [Span::raw(fit(
                        &clean(label),
                        label_width.saturating_sub(file_width),
                    ))]
                    .into_iter()
                    .chain(file)
                    .collect::<Vec<_>>(),
                ))
                .style(style.fg(if p.is_none() {
                    MUTED
                } else if row.kind == Kind::Session {
                    BLUE
                } else {
                    FG
                })),
                label_rect,
            );
            let remaining = Rect::new(
                label_rect.right(),
                rect.y,
                available.saturating_sub(label_width),
                1,
            );
            frame.render_widget(Paragraph::new(suffix).style(style.fg(MUTED)), remaining);
        }
        if list.is_empty() && !self.reading {
            frame.render_widget(
                Paragraph::new(if panel == Panel::Agents && !self.rows.is_empty() {
                    // Members listed beneath a manager in another project.
                    let elsewhere = project.is_some_and(|project| {
                        let row = &self.rows[project];
                        row_agents(row, &self.panes, &self.unplaced)
                            .next()
                            .is_some()
                    });
                    let searched = matches!(self.search_scope, Some(SearchScope::Agents(_)))
                        && !self.query.trim().is_empty();
                    if searched {
                        if compact {
                            "No matches"
                        } else {
                            " Nothing in this project matches."
                        }
                        .into()
                    } else if compact {
                        if elsewhere {
                            "With their manager"
                        } else {
                            "No agents"
                        }
                        .into()
                    } else if elsewhere {
                        " Its agents are listed beneath their manager's.".into()
                    } else {
                        format!(
                            " No agents in this project. {} starts one.",
                            self.config.keys.label(Action::NewAgent)
                        )
                    }
                } else if compact {
                    "No matches".into()
                } else if self.hidden_matches && self.attention_only {
                    // Esc would also clear the search that found them.
                    format!(
                        " Nothing waiting matches. {} shows every agent.",
                        self.config.keys.label(Action::Attention)
                    )
                } else if self.hidden_matches {
                    format!(
                        " Only other views match. {} cycles views; All lists every session.",
                        self.config.keys.label(Action::CycleView)
                    )
                } else {
                    format!(
                        " No matching sessions or panes. Press {} to clear filters.",
                        self.config.keys.label(Action::Cancel)
                    )
                })
                .style(Style::default().fg(MUTED)),
                area,
            );
        }
    }

    /// The selected pane's terminal, live, in `rect`.
    pub(super) fn draw_preview(&mut self, frame: &mut Frame, rect: Rect, compact: bool) {
        if self.chat_panel_shown() {
            self.draw_chat_panel(frame, rect);
            return;
        }
        // A project file that needs the owner, or a declared agent not running
        // yet, shows why in place of a terminal.
        if self.interaction.is_none()
            && let Some(lines) = self.selection_detail()
        {
            let block = Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Rgb(69, 71, 90)))
                .title(" Project file ");
            let inner = block.inner(rect);
            frame.render_widget(block, rect);
            self.preview_area = inner;
            frame.render_widget(
                Paragraph::new(lines)
                    .wrap(Wrap { trim: false })
                    .style(Style::default().fg(FG)),
                inner,
            );
            return;
        }
        let selected = self.selected_pane().cloned();
        // A screen only its worker reads: shown, never typed into.
        let remote = self.worker_screen().is_some();
        let title = selected
            .as_ref()
            .map(|p| {
                if self.interaction.is_some() {
                    format!(
                        " Terminal · {} · {} return ",
                        p.id,
                        self.preview_return_keys()
                    )
                } else {
                    format!(" Preview · {} ", p.id)
                }
            })
            .unwrap_or_else(|| {
                if remote {
                    format!(
                        " Screen · read-only · {} chat ",
                        self.config.keys.label(Action::PreviewChat)
                    )
                } else {
                    " Preview ".into()
                }
            });
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(if self.interaction.is_some() {
                GREEN
            } else {
                Color::Rgb(69, 71, 90)
            }))
            .title(title);
        let inner = block.inner(rect);
        frame.render_widget(block, rect);
        let pieces = Layout::vertical([
            Constraint::Length(if compact { 0 } else { 2 }),
            Constraint::Min(1),
        ])
        .split(inner);
        if let Some(p) = &selected {
            let title = titles(p.agents.iter());
            // One agent's pane carries its team's tags; the preview shows it alone.
            let key = match p.agents.as_slice() {
                [agent] => self.teams.key(agent).unwrap_or_default().to_owned(),
                _ => String::new(),
            };
            let name = clean(if title.is_empty() { &p.title } else { &title });
            // One agent on an older build: the update a restart brings.
            let update = match p.agents.as_slice() {
                [agent] => self
                    .update_label(&key, agent.provider.as_str())
                    .map(|update| format!(" · {update}"))
                    .unwrap_or_default(),
                _ => String::new(),
            };
            let spans = self.tagged(
                ("", &name, &update),
                self.teams.managers.contains(&key),
                self.teams.member_tag(&key).as_deref(),
                usize::from(pieces[0].width),
                Style::default().fg(BLUE),
            );
            // One agent's pane: its folder and branch.
            let branch = match p.agents.as_slice() {
                [agent] => self.teams.agent_branch(agent),
                _ => "",
            };
            // Where it runs, in full, leads (#381).
            let place = match p.agents.as_slice() {
                [agent] => self
                    .place_of(agent.pid)
                    .map(|(_, full)| format!("{full} · ")),
                _ => self
                    .teams
                    .own_worker
                    .as_ref()
                    .map(|name| format!("{name} · ")),
            }
            .unwrap_or_default();
            let width = usize::from(pieces[0].width).saturating_sub(crate::dialog::width(&place));
            frame.render_widget(
                Paragraph::new(vec![
                    Line::from(spans),
                    Line::raw(clean(&format!(
                        "{place}{}",
                        if branch.is_empty() {
                            crate::dialog::short_path(&p.cwd, width)
                        } else {
                            crate::dialog::folder_branch(&p.cwd, branch, width)
                        }
                    ))),
                ])
                .style(Style::default().fg(BLUE)),
                pieces[0],
            );
        }
        self.preview_area = pieces[1];
        let sandbox = selected
            .is_none()
            .then(|| self.selected_sandbox().cloned())
            .flatten();
        if let (None, Some(found), Some(sandbox)) = (&selected, self.selected_hostless(), &sandbox)
        {
            let agent = &found;
            let state = match sandbox.state {
                // The sharer's Vendetta, not the sandbox, is what does not answer.
                _ if sandbox.shared.as_ref().is_some_and(|shared| {
                    shared.state == vendetta_protocol::SharedState::Unreachable
                }) =>
                {
                    format!(
                        " · {}'s Vendetta is not reachable",
                        sandbox
                            .shared
                            .as_ref()
                            .map_or("", |shared| shared.by.as_str())
                    )
                }
                vendetta_protocol::SandboxState::Running => String::new(),
                vendetta_protocol::SandboxState::Stopped => " · stopped".into(),
                vendetta_protocol::SandboxState::Unreachable => " · unreachable".into(),
                vendetta_protocol::SandboxState::Unavailable => " · unavailable".into(),
                vendetta_protocol::SandboxState::Updating => " · updating".into(),
            };
            frame.render_widget(
                Paragraph::new(clean(&format!(
                    "{}{}\n{} {}{state}",
                    if agent.title.is_empty() {
                        crate::harnesses::name(agent.provider.as_str())
                    } else {
                        agent.title.clone()
                    },
                    share_line(sandbox, &self.icons),
                    self.icons.get(Icon::Sandbox),
                    self.place_of(agent.pid)
                        .map_or_else(|| sandbox.place(), |(_, full)| format!("on {full}")),
                )))
                .style(Style::default().fg(BLUE)),
                pieces[0],
            );
        } else if let (None, Some(found)) = (&selected, self.selected_hostless()) {
            let agent = &found;
            let place = self
                .place_of(agent.pid)
                .map(|(_, full)| format!("{full} · "))
                .unwrap_or_default();
            frame.render_widget(
                Paragraph::new(clean(&format!(
                    "{}\n{place}{}",
                    if agent.title.is_empty() {
                        crate::harnesses::name(agent.provider.as_str())
                    } else {
                        agent.title.clone()
                    },
                    crate::dialog::short_path(
                        &agent.cwd,
                        usize::from(pieces[0].width).saturating_sub(crate::dialog::width(&place))
                    )
                )))
                .style(Style::default().fg(BLUE)),
                pieces[0],
            );
            frame.render_widget(
                Paragraph::new(clean(&format!(
                    "Runs outside tmux · {} · pid {}\n{} {}\n\n{} switches to its terminal window on Hyprland.",
                    agent.provider,
                    agent.pid,
                    self.teams.shown(agent).label(),
                    agent.detail,
                    self.config.keys.label(Action::Confirm)
                )))
                .wrap(ratatui::widgets::Wrap { trim: false })
                .style(Style::default().fg(MUTED)),
                pieces[1],
            );
        }
        if selected.is_some() || sandbox.is_some() {
            if let Some(preview) = &self.preview {
                let viewport = preview.viewport(&mut self.preview_scroll, pieces[1]);
                frame.render_widget(
                    tui_term::widget::PseudoTerminal::new(&viewport).style(crate::preview::style()),
                    pieces[1],
                );
                let (height, width) = preview.size();
                let position = format!(
                    " {width}×{height} · {},{} {} ",
                    self.preview_scroll.col + 1,
                    self.preview_scroll.row + 1,
                    if self.preview_scroll.follow {
                        self.icons.get(Icon::Follow)
                    } else {
                        self.icons.get(Icon::Pan)
                    }
                );
                frame.render_widget(
                    Paragraph::new(position).style(Style::default().fg(MUTED)),
                    Rect::new(
                        rect.x + 1,
                        rect.bottom().saturating_sub(1),
                        rect.width.saturating_sub(2),
                        1,
                    ),
                );
            } else {
                frame.render_widget(
                    Paragraph::new(clean(crate::sandboxes_ui::refusal(&self.preview_error)))
                        .style(Style::default().fg(MUTED)),
                    pieces[1],
                );
            }
        }
    }

    pub(super) fn draw_deletion(&mut self, frame: &mut Frame, deletion: &Deletion) {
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

    /// The confirmations and name prompt that show over both the tree and
    /// the overview: closing, stopping, and naming.
    fn draw_mode_overlay(&mut self, frame: &mut Frame) {
        match &self.mode {
            Mode::Kill { deletion, .. } => {
                let deletion = deletion.clone();
                self.draw_deletion(frame, &deletion);
            }
            Mode::Stop(targets) => {
                let targets = targets.clone();
                self.draw_stop(frame, &targets);
            }
            Mode::Restart { target, force } => {
                let (target, force) = (target.clone(), *force);
                self.draw_restart(frame, &target, force);
            }
            Mode::Name { .. } => self.draw_name(frame),
            _ => {}
        }
    }

    pub(super) fn overlay_width(&self, area: Rect, max_width: u16) -> u16 {
        if self.config.compact.active(area.width, area.height) {
            area.width.min(max_width)
        } else {
            area.width.saturating_sub(4).min(max_width)
        }
    }

    /// Shortcuts grouped by purpose, in two columns when there is room, then the legend.
    pub(super) fn help_text(&self, area: Rect, legend: &str) -> Text<'static> {
        let inner = usize::from(self.overlay_width(area, 140).saturating_sub(4));
        let sections = self.config.keys.sections();
        let key_width = sections
            .iter()
            .flat_map(|(_, rows)| rows.iter().map(|(key, _)| Span::raw(key.as_str()).width()))
            .max()
            .unwrap_or(0)
            .min(16);
        let two = inner >= 90;
        let column = if two { (inner - 3) / 2 } else { inner };
        let aligned = column >= key_width + 14;
        let render = |(title, rows): &(&str, Vec<(String, &str)>)| {
            let mut lines = vec![Line::styled(
                title.to_uppercase(),
                Style::default().fg(Color::Rgb(203, 166, 247)).bold(),
            )];
            for (key, description) in rows {
                if !aligned {
                    lines.push(Line::from(vec![
                        Span::styled(key.clone(), Style::default().fg(BLUE).bold()),
                        Span::styled(format!("  {description}"), Style::default().fg(FG)),
                    ]));
                    continue;
                }
                // Wrap descriptions inside their column, under the description.
                let room = column - key_width - 2;
                let mut chunks = vec![String::new()];
                for word in description.split(' ') {
                    let last = chunks.last_mut().unwrap();
                    if !last.is_empty() && Span::raw(last.as_str()).width() + 1 + word.len() > room
                    {
                        chunks.push(word.to_owned());
                    } else {
                        if !last.is_empty() {
                            last.push(' ');
                        }
                        last.push_str(word);
                    }
                }
                for (index, chunk) in chunks.into_iter().enumerate() {
                    let key = if index == 0 { key.as_str() } else { "" };
                    let pad = key_width.saturating_sub(Span::raw(key).width());
                    lines.push(Line::from(vec![
                        Span::styled(
                            format!("{key}{}", " ".repeat(pad)),
                            Style::default().fg(BLUE).bold(),
                        ),
                        Span::styled(format!("  {chunk}"), Style::default().fg(FG)),
                    ]));
                }
            }
            lines.push(Line::raw(""));
            lines
        };
        let mut lines: Vec<Line<'static>> = Vec::new();
        if two {
            let left: Vec<_> = [0, 1, 5]
                .iter()
                .filter_map(|i| sections.get(*i))
                .flat_map(render)
                .collect();
            let right: Vec<_> = [2, 3, 4]
                .iter()
                .filter_map(|i| sections.get(*i))
                .flat_map(render)
                .collect();
            for index in 0..left.len().max(right.len()) {
                let mut spans = left.get(index).cloned().unwrap_or_default().spans;
                let used: usize = spans.iter().map(Span::width).sum();
                spans.push(Span::raw(" ".repeat(column.saturating_sub(used) + 3)));
                spans.extend(right.get(index).cloned().unwrap_or_default().spans);
                lines.push(Line::from(spans));
            }
        } else {
            lines.extend(sections.iter().flat_map(render));
        }
        lines.extend(
            legend
                .lines()
                .map(|line| Line::styled(line.to_owned(), Style::default().fg(MUTED))),
        );
        Text::from(lines)
    }

    /// The agent's new name being typed, over the tree or the overview.
    /// The jump dialog: what is typed, the entries it ranks, and its keys.
    pub(super) fn draw_switcher(
        &mut self,
        frame: &mut Frame,
        switcher: &super::switcher::Switcher,
    ) {
        use crate::dialog::{BLUE, FG, MUTED as DIM, SURFACE};
        let shown = self.switcher_shown(&switcher.query);
        let area = frame.area();
        let compact = self.config.compact.active(area.width, area.height);
        let width = crate::dialog::width_for(area.width, 90);
        let list = (shown.len().max(1) as u16).min(
            area.height
                .saturating_sub(if compact { 4 } else { 10 })
                .max(1),
        );
        let inner = crate::dialog::modal(frame, "Jump to an agent or project", width, list + 4);
        let columns = usize::from(inner.width);
        let input = format!("{}█", switcher.query);
        let prompt = if switcher.query.is_empty() {
            Line::from(vec![
                Span::styled("█", Style::default().fg(FG)),
                Span::styled(" Agent or project", Style::default().fg(DIM)),
            ])
        } else {
            Line::styled(
                crate::dialog::tail(&input, columns).to_owned(),
                Style::default().fg(FG),
            )
        };
        frame.render_widget(
            Paragraph::new(prompt),
            Rect::new(inner.x, inner.y, inner.width, 1),
        );
        let rows = Rect::new(
            inner.x,
            inner.y + 1,
            inner.width,
            inner.height.saturating_sub(2),
        );
        let visible = usize::from(rows.height);
        let first = switcher.active.saturating_sub(visible.saturating_sub(1));
        let mut lines = Vec::new();
        if shown.is_empty() {
            lines.push(Line::styled(
                if switcher.query.is_empty() {
                    "Nothing to jump to yet."
                } else {
                    "Nothing matches."
                },
                Style::default().fg(DIM),
            ));
        }
        for (index, entry) in shown.iter().enumerate().skip(first).take(visible) {
            let (glyph, color) = match entry.shown {
                Some(shown) => (shown.icon(&self.icons), shown.color()),
                None if entry.exited => (self.icons.get(Icon::Exited), DIM),
                None => (self.icons.get(Icon::Collapsed), BLUE),
            };
            let place = if matches!(entry.goal, super::switcher::Goal::Project(_)) {
                "project".to_owned()
            } else if entry.exited {
                format!("{} · exited", entry.project)
            } else {
                entry.project.clone()
            };
            let room = columns.saturating_sub(crate::dialog::width(glyph) + 2);
            let place = crate::dialog::head(&clean(&place), room / 3);
            let title_room = room.saturating_sub(crate::dialog::width(&place) + 1);
            let title = crate::dialog::head(&clean(&entry.title), title_room);
            let gap =
                room.saturating_sub(crate::dialog::width(&title) + crate::dialog::width(&place));
            let line = Line::from(vec![
                Span::styled(format!("{glyph} "), Style::default().fg(color)),
                Span::styled(
                    title,
                    Style::default().fg(if entry.exited { DIM } else { FG }),
                ),
                Span::raw(" ".repeat(gap + 1)),
                Span::styled(place, Style::default().fg(DIM)),
            ]);
            lines.push(if index == switcher.active {
                line.style(Style::default().bg(SURFACE))
            } else {
                line
            });
        }
        frame.render_widget(Paragraph::new(lines), rows);
        let keys = &self.config.keys;
        let hint = crate::dialog::hints(&[
            (
                format!(
                    "{}/{}",
                    keys.first_label(Action::Up),
                    keys.first_label(Action::Down)
                ),
                "choose",
            ),
            (keys.label(Action::Confirm), "open"),
            (keys.label(Action::Cancel), "close"),
        ]);
        frame.render_widget(
            Paragraph::new(hint),
            Rect::new(
                inner.x,
                inner.y + inner.height.saturating_sub(1),
                inner.width,
                1,
            ),
        );
    }

    pub(super) fn draw_name(&mut self, frame: &mut Frame) {
        let Mode::Name { input, .. } = &self.mode else {
            return;
        };
        let text = format!(
            "{input}█\nEvery app shows this name; saved empty, the agent's own title returns.\n{} saves · {} clears · {} cancels",
            self.config.keys.label(Action::Confirm),
            self.config.keys.label(Action::ClearInput),
            self.config.keys.label(Action::Cancel)
        );
        self.overlay(frame, "Rename agent", text, 78);
    }

    pub(super) fn overlay<'a>(
        &mut self,
        frame: &mut Frame,
        title: &str,
        content: impl Into<Text<'a>>,
        max_width: u16,
    ) {
        let area = frame.area();
        let compact = self.config.compact.active(area.width, area.height);
        let w = self.overlay_width(area, max_width);
        let paragraph = Paragraph::new(content).wrap(Wrap { trim: false });
        let lines = paragraph
            .line_count(w.saturating_sub(4))
            .min(u16::MAX as usize) as u16;
        let h = lines
            .saturating_add(2)
            .min(area.height.saturating_sub(if compact { 0 } else { 2 }));
        if matches!(self.mode, Mode::Help) {
            self.help_max_scroll = lines.saturating_sub(h.saturating_sub(2));
            self.help_scroll = self.help_scroll.min(self.help_max_scroll);
        }
        let rect = Rect::new(
            area.x + (area.width - w) / 2,
            area.y + (area.height - h) / 2,
            w,
            h,
        );
        // Help longer than the screen says how far it has been read.
        let position = (matches!(self.mode, Mode::Help) && self.help_max_scroll > 0).then(|| {
            let shown = (self.help_scroll + h.saturating_sub(2)).min(lines);
            let more = if self.help_scroll < self.help_max_scroll {
                format!("{} more · ", self.config.keys.label(Action::Down))
            } else {
                String::new()
            };
            Line::styled(
                format!(" {more}{shown}/{lines} "),
                Style::default().fg(MUTED),
            )
            .right_aligned()
        });
        frame.render_widget(Clear, rect);
        let mut block = Block::bordered()
            .border_type(ratatui::widgets::BorderType::Rounded)
            .padding(ratatui::widgets::Padding::horizontal(1))
            .title(Line::styled(
                format!(" {title} "),
                Style::default().fg(BLUE).bold(),
            ))
            .border_style(Style::default().fg(BLUE));
        if let Some(position) = position {
            block = block.title_bottom(position);
        }
        frame.render_widget(
            paragraph
                .scroll((
                    if matches!(self.mode, Mode::Help) {
                        self.help_scroll
                    } else {
                        0
                    },
                    0,
                ))
                .block(block)
                .style(Style::default().fg(FG).bg(BG))
                .wrap(Wrap { trim: false }),
            rect,
        );
    }
}

const BG: Color = Color::Rgb(24, 24, 37);

const KEPT: Color = Color::Rgb(116, 199, 236);
const EPHEMERAL: Color = Color::Rgb(249, 226, 175);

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
            Style::default().fg(FG).bold(),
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

/// What a sandbox agent's preview header says of its shares, after its
/// title: who shares it; or who this person shares it with.
fn share_line(sandbox: &crate::sandboxes_ui::SandboxAgent, icons: &IconSet) -> String {
    if let Some(shared) = &sandbox.shared {
        return format!("  {} shared by {}", icons.get(Icon::Received), shared.by);
    }
    if sandbox.shares.is_empty() {
        return String::new();
    }
    format!(
        "  {} shared with {}",
        icons.get(Icon::Given),
        sandbox.shares.join(", ")
    )
}
