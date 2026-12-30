//! Drawing the chooser: the tree, projects, history, preview, and overlays.

mod confirm;
mod history;
mod list;
mod overlays;
mod preview;

use super::*;
use crate::dialog::{BG, KEPT, RAISED, SURFACE};

/// The pin mark's colour.
const PINNED: Color = PEACH;
const EPHEMERAL: Color = YELLOW;

impl App {
    pub(super) fn draw(&mut self, frame: &mut Frame) {
        self.draw_frame(frame);
        if let Some(chats) = self.chats.as_mut() {
            chats.sync_live_text();
        }
    }

    fn draw_frame(&mut self, frame: &mut Frame) {
        let area = frame.area();
        self.screen = area.as_size();
        if let Some(chats) = self.chats.as_mut() {
            chats.off_screen();
        }
        frame.render_widget(Block::default().style(Style::default().bg(BG).fg(FG)), area);
        if let Some(screen) = self.full_screen() {
            screen.draw(frame, &self.context());
            return;
        }
        if self.by_state.is_some() && self.overview.is_none() && !self.chats_shown {
            self.draw_states(frame);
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
            Span::styled(" VENDETTA ", Style::default().fg(BLUE)),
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
        // These agents are this computer's, whatever Chats shows.
        if let Some(place) = self
            .chats
            .as_ref()
            .and_then(crate::chat::ChatView::on_another_computer)
        {
            header.push(Span::styled(format!(" Chats on {place}"), BLUE));
        }
        frame.render_widget(Paragraph::new(Line::from(header)), layout[0]);
        let problem = self
            .worker_error
            .clone()
            .or_else(|| {
                self.worker_outdated.then(|| {
                    format!(
                        "Restart the worker: it runs the old build ({})",
                        vendetta_protocol_rt::programs::RESTART_WORKER
                    )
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
            Sort::Steady => "steady",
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
                (
                    if self.tagged_approvals() {
                        keys.label(Action::ApproveTagged)
                    } else {
                        String::new()
                    },
                    "allow tagged approvals",
                ),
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
                // Help stays within the footer's first line at any width.
                (Action::Help, "help"),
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
                (Action::ByState, "by state"),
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
        // What the preview's chat asks shows over the whole screen, as in Chats.
        if self.chat_panel_shown()
            && let Some(chats) = &self.chats
        {
            chats.draw_open_dialog(frame);
        }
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
                let at = legend.rfind("\n\n").unwrap_or(legend.len());
                legend.insert_str(
                    at,
                    &format!(
                        "\n{} pinned: listed first in its project, or its project first, on every device",
                        icon(Icon::Pinned)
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
            Mode::Peek(_) => self.draw_peek(frame),
            Mode::Approve(_) => self.draw_approve(frame),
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
}
