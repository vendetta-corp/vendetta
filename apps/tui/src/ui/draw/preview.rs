//! Drawing the chooser's terminal and hostless agent preview.

use super::*;

impl App {
    /// The selected pane's terminal, live, in `rect`.
    pub(in crate::ui) fn draw_preview(&mut self, frame: &mut Frame, rect: Rect, compact: bool) {
        if self.chat_panel_shown() {
            self.draw_chat_panel(frame, rect);
            return;
        }
        // A project file that needs the owner, or a declared agent not running
        // yet, shows why in place of a terminal.
        if self.interaction.is_none()
            && let Some(lines) = self.selection_detail()
        {
            let block = crate::dialog::quiet(false).title(" Project file ");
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
        let block = crate::dialog::quiet_panel(self.interaction.is_some(), compact).title(title);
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
            let body = if agent.headless {
                format!(
                    "Headless · {} · pid {}\n{} {}",
                    agent.provider,
                    agent.pid,
                    self.teams.shown(agent).label(),
                    agent.detail,
                )
            } else {
                format!(
                    "Runs outside tmux · {} · pid {}\n{} {}\n\n{} switches to its terminal window on Hyprland.",
                    agent.provider,
                    agent.pid,
                    self.teams.shown(agent).label(),
                    agent.detail,
                    self.config.keys.label(Action::Confirm)
                )
            };
            frame.render_widget(
                Paragraph::new(clean(&body))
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
