//! Drawing the chooser's projects, tree, and agents lists.

use super::*;

impl App {
    /// The tree, the projects, or the selected project's agents, in `rect`.
    pub(in crate::ui) fn draw_list(
        &mut self,
        frame: &mut Frame,
        rect: Rect,
        panel: Panel,
        compact: bool,
    ) {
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
        let mut block = crate::dialog::quiet_panel(active, compact).title(title);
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
            .map(|chats| chats.unread_by_chat())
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
                || row.key.starts_with(ENDED_ROW)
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
                Style::default().bg(SURFACE).fg(FG)
            } else if context == Some(index) {
                Style::default().bg(RAISED).fg(FG)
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
                if self.row_pinned(row) {
                    spans.push(Span::styled(
                        format!(" {}", self.icons.get(Icon::Pinned)),
                        PINNED,
                    ));
                }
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
                // Several workers' files of one project name say whose each is.
                let on = match self.files_named(&file.project).nth(1) {
                    Some(_) => file.on(),
                    None => String::new(),
                };
                let mut spans = vec![Span::styled(
                    format!("{} vendetta.toml{on}  ", self.icons.get(Icon::Declared)),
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
            if let Some(chat) = self.ended_chat(row) {
                let (provider, _) = self.icons.badge(&chat.provider);
                let pinned = if self.row_pinned(row) {
                    format!(" {}", self.icons.get(Icon::Pinned))
                } else {
                    String::new()
                };
                let badges = format!("{provider}{pinned} ");
                let tail = match &chat.worker {
                    Some(worker) => format!(" (exited) · {}", clean(worker)),
                    None => " (exited)".into(),
                };
                let label = clean(label);
                let mut spans = vec![Span::raw(fit(&badges, available))];
                spans.extend(self.tagged(
                    ("", &label, &tail),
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
            if let Some(archive) = row.archive {
                let (provider, _) = self.icons.badge(&self.history[archive].provider);
                let pinned = if self.row_pinned(row) {
                    format!(" {}", self.icons.get(Icon::Pinned))
                } else {
                    String::new()
                };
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
                let badges = format!("{provider}{pinned}{muted}{kept}{declared} ");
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
                if self.row_pinned(row) {
                    badges.spans.push(Span::styled(
                        format!("{} ", self.icons.get(Icon::Pinned)),
                        PINNED,
                    ));
                }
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
                    if self.filtered() {
                        "No matches"
                    } else {
                        "No agents"
                    }
                    .into()
                } else if !self.filtered() {
                    let start = self.config.keys.label(Action::NewAgent);
                    if self.agent_filter == View::All {
                        format!(" No agents yet. {start} starts one.")
                    } else {
                        // The view leaves out what has no agent.
                        format!(
                            " No agents in this view. {start} starts one; {} shows every project.",
                            self.config.keys.label(Action::Cancel)
                        )
                    }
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
}
