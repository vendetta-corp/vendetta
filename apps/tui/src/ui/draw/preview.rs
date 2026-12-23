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
        let sandbox = selected
            .is_none()
            .then(|| self.selected_sandbox().cloned())
            .flatten();
        // It wraps where there is a host or a reason to show whole.
        let whole = sandbox.as_ref().is_none_or(|sandbox| sandbox.says_more());
        let header = match (self.selected_hostless(), &sandbox) {
            (Some(agent), Some(sandbox)) => {
                let title = agent.title.as_str();
                Some(self.sandbox_header(title, agent.provider.as_str(), agent.pid, sandbox))
            }
            _ => self.ended_header(),
        }
        .map(|words| {
            let header = Paragraph::new(words).style(Style::default().fg(BLUE));
            if whole {
                header.wrap(Wrap { trim: false })
            } else {
                header
            }
        });
        let height = header
            .as_ref()
            .map_or(2, |header| header.line_count(inner.width).clamp(2, 6));
        let pieces = Layout::vertical([
            Constraint::Length(if compact { 0 } else { height as u16 }),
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
                [agent] => self.place_of(agent.pid).map(|full| format!("{full} · ")),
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
        if let Some(header) = header {
            frame.render_widget(header, pieces[0]);
        } else if let (None, Some(found)) = (&selected, self.selected_hostless()) {
            let agent = &found;
            let place = self
                .place_of(agent.pid)
                .map(|full| format!("{full} · "))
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

    /// The same of an ended conversation whose sandbox does not run, where there
    /// is more to say of it, and that opening it starts a stopped one.
    pub(in crate::ui) fn ended_header(&self) -> Option<String> {
        let entry = self.selected_entry().filter(|entry| entry.exited)?;
        let sandbox = self
            .sandbox(entry.pid)
            .filter(|sandbox| sandbox.state != vendetta_protocol::SandboxState::Running)
            .filter(|sandbox| sandbox.says_more())?;
        let words = self.sandbox_header(&entry.title, &entry.provider, entry.pid, sandbox);
        Some(match sandbox.state {
            vendetta_protocol::SandboxState::Stopped => format!(
                "{words}\n{} starts it again",
                self.config.keys.label(Action::Confirm)
            ),
            _ => words,
        })
    }

    /// A sandbox agent's title, then where it runs in the words of its row and,
    /// while its sandbox does not, why.
    fn sandbox_header(
        &self,
        title: &str,
        provider: &str,
        pid: u32,
        sandbox: &crate::sandboxes_ui::SandboxAgent,
    ) -> String {
        let (host, name, on) = self.place_names(pid);
        // The sharer's Vendetta, not the sandbox, is what does not answer.
        let sharer = sandbox
            .shared
            .as_ref()
            .filter(|shared| shared.state == vendetta_protocol::SharedState::Unreachable);
        let state = match sharer {
            Some(_) => vendetta_protocol::SandboxState::Running,
            None => sandbox.state,
        };
        // Its state stands before the host it is on, else after a dot.
        let (state, word) = match on {
            Some(_) => (state, None),
            None => (
                vendetta_protocol::SandboxState::Running,
                vendetta_kit::place::sandbox_word(state),
            ),
        };
        let facts = vendetta_kit::place::Facts {
            host,
            sandbox: name,
            sandbox_state: state,
            sandbox_host: on,
            ..Default::default()
        };
        let place: Vec<String> = vendetta_kit::place::line(&facts)
            .into_iter()
            .map(|part| match part.kind {
                vendetta_kit::place::PartOf::Sandbox => format!("sandbox {}", part.text),
                _ => part.text,
            })
            .collect();
        let why = match sharer {
            Some(shared) => Some(format!("{}'s Vendetta is not reachable", shared.by)),
            None => sandbox
                .reason
                .clone()
                .filter(|_| sandbox.state != vendetta_protocol::SandboxState::Running),
        };
        clean(&format!(
            "{}{}\n{} {}{}",
            if title.is_empty() {
                crate::harnesses::name(provider)
            } else {
                title.to_owned()
            },
            share_line(sandbox, &self.icons),
            self.icons.get(Icon::Sandbox),
            if place.is_empty() {
                sandbox.place()
            } else {
                format!("on {}", place.join(" · "))
            },
            word.map(str::to_owned)
                .into_iter()
                .chain(why)
                .map(|said| format!(" · {said}"))
                .collect::<String>(),
        ))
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
