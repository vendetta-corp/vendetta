//! `forward`: a page's draft for an agent the owner picks from the live
//! ones, then finishes in the message prompt and sends.
use super::{Worker, list, text};
use crate::{
    dialog::{self, BLUE, FG, MUTED, SURFACE},
    keys::{Action, Keys},
    plugin_page,
};
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{prelude::*, widgets::Paragraph};
use serde_json::{Value, json};
use std::sync::mpsc;

/// A live agent to forward to, as `list_agents` names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Target {
    pub(super) process_key: String,
    pub(super) pid: u32,
    pub(super) title: String,
    pub(super) project: String,
    pub(super) state: String,
}

/// The picker: the live agents, most recently active first, narrowed by
/// what is typed.
pub(super) struct Forward {
    pub(super) draft: String,
    pub(super) agents: Option<Result<Vec<Target>, String>>,
    loading: Option<mpsc::Receiver<Result<Vec<Target>, String>>>,
    pub(super) query: String,
    pub(super) selected: usize,
}

/// What a key did in the picker.
pub(super) enum Picked {
    Stay,
    Cancel,
    Agent(Target),
}

/// The live agents a message can reach, most recently active first.
pub(super) fn targets(listed: &Value) -> Vec<Target> {
    let mut agents: Vec<(i64, Target)> = list(&listed["agents"])
        .iter()
        .filter(|agent| !text(&agent["process_key"]).is_empty())
        .map(|agent| {
            (
                agent["updated_ms"].as_i64().unwrap_or_default(),
                Target {
                    process_key: text(&agent["process_key"]).to_owned(),
                    pid: agent["pid"].as_u64().unwrap_or_default() as u32,
                    title: match text(&agent["title"]) {
                        "" => "Untitled agent".to_owned(),
                        title => title.to_owned(),
                    },
                    // Its record's name, which a project's worktrees share.
                    project: vendetta_app_wire::project_title(
                        match text(&agent["project_name"]) {
                            "" => text(&agent["project"]),
                            name => name,
                        },
                        agent["shared"]["by"].as_str(),
                    ),
                    state: if agent["team_working"] == true {
                        "team_working".to_owned()
                    } else {
                        text(&agent["state"]).to_owned()
                    },
                },
            )
        })
        .collect();
    agents.sort_by_key(|(updated, _)| std::cmp::Reverse(*updated));
    agents.into_iter().map(|(_, agent)| agent).collect()
}

impl Forward {
    pub(super) fn open(worker: &Worker, draft: String) -> Self {
        let worker = worker.clone();
        let receiver = crate::background(move || {
            worker
                .call("list_agents", json!({}))
                .map(|listed| targets(&listed))
        });
        Self {
            draft,
            agents: None,
            loading: Some(receiver),
            query: String::new(),
            selected: 0,
        }
    }

    pub(super) fn poll(&mut self) {
        if let Some(Ok(agents)) = self.loading.as_ref().map(mpsc::Receiver::try_recv) {
            self.agents = Some(agents);
            self.loading = None;
        }
    }

    /// The agents the query keeps.
    pub(super) fn shown(&self) -> Vec<&Target> {
        let query = vendetta_kit::fold::fold(&self.query);
        match &self.agents {
            Some(Ok(agents)) => agents
                .iter()
                .filter(|agent| {
                    query.is_empty()
                        || vendetta_kit::fold::fold(&agent.title).contains(&query)
                        || vendetta_kit::fold::fold(&agent.project).contains(&query)
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Typing narrows, arrows choose, Enter picks, Escape leaves.
    pub(super) fn key(&mut self, key: KeyEvent, action: Option<Action>) -> Picked {
        if let KeyCode::Char(character) = key.code
            && crate::keys::plain(&key)
        {
            self.query.push(character);
            self.selected = 0;
            return Picked::Stay;
        }
        let count = self.shown().len();
        match action {
            Some(Action::Cancel | Action::Abort) => return Picked::Cancel,
            Some(Action::Up) => self.selected = self.selected.saturating_sub(1),
            Some(Action::Down) => self.selected = crate::select::down(self.selected, count),
            Some(Action::Backspace) => {
                self.query.pop();
                self.selected = 0;
            }
            Some(Action::ClearInput) => {
                self.query.clear();
                self.selected = 0;
            }
            Some(Action::Confirm) => {
                if let Some(agent) = self.shown().get(self.selected) {
                    return Picked::Agent((*agent).clone());
                }
            }
            _ => {}
        }
        Picked::Stay
    }

    pub(super) fn draw(&self, frame: &mut Frame, keys: &Keys) {
        let screen = frame.area();
        let shown = self.shown();
        let rows = shown.len().clamp(1, 12) as u16;
        let width = dialog::width_for(screen.width, 64);
        let inner = dialog::modal(frame, "Send to agent", width, rows + 6);
        let room = usize::from(inner.width);
        let mut lines = vec![
            Line::from(vec![
                Span::styled("Search ", Style::default().fg(MUTED)),
                Span::styled(
                    dialog::tail(&self.query, room.saturating_sub(9)).to_owned(),
                    Style::default().fg(FG),
                ),
                Span::styled("█", Style::default().fg(BLUE)),
            ]),
            Line::default(),
        ];
        let empty = match &self.agents {
            None => Some("Reading the live agents…".to_owned()),
            Some(Err(error)) => Some(error.clone()),
            Some(Ok(agents)) if agents.is_empty() => Some("No agent is running.".to_owned()),
            Some(Ok(_)) if shown.is_empty() => Some("No agent matches.".to_owned()),
            Some(Ok(_)) => None,
        };
        if let Some(words) = empty {
            lines.push(Line::styled(words, Style::default().fg(MUTED)));
        }
        let first = self.selected.saturating_sub(usize::from(rows) - 1);
        for (index, agent) in shown.iter().enumerate().skip(first).take(usize::from(rows)) {
            let active = index == self.selected;
            let state = plugin_page::state(&agent.state);
            let project = if agent.project.is_empty() {
                String::new()
            } else {
                format!("  {}", agent.project)
            };
            let title_room = room.saturating_sub(dialog::width(&project) + 4);
            let line = Line::from(vec![
                Span::styled(if active { "▌" } else { " " }, Style::default().fg(BLUE)),
                Span::styled("● ", Style::default().fg(plugin_page::state_color(state))),
                Span::styled(
                    dialog::head(&dialog::one_line(&agent.title), title_room),
                    Style::default().fg(FG),
                ),
                Span::styled(project, Style::default().fg(MUTED)),
            ]);
            lines.push(if active {
                line.style(Style::default().bg(SURFACE))
            } else {
                line
            });
        }
        let hints = dialog::action_hints(
            keys,
            &[
                (Action::Confirm, "write the message"),
                (Action::Cancel, "cancel"),
            ],
        );
        let [list_area, hint_area] =
            Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(inner);
        frame.render_widget(Paragraph::new(lines), list_area);
        frame.render_widget(Paragraph::new(hints), hint_area);
    }
}
