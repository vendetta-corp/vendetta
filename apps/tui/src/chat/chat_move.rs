//! Moving a chat to another of the owner's linked computers: computer picker,
//! idle stop confirmation, 20 s `copy_lacks` retry, Move anyway, and project picker.
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::style::Style;
use ratatui::text::Line;
use vendetta_kit::chat_move::{self, COPY_LACKS_POLL_MS, Decision, Target};
use vendetta_kit::models::{AgentState, Topic};

/// A chat currently moving to another computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MovingChat {
    pub to: String,
    pub from: Option<String>,
    pub trouble: Option<String>,
    pub next_poll_ms: i64,
}

/// An outcome delivered from the model back to an open `MoveDialog`.
#[derive(Clone, Debug)]
pub(crate) enum MoveReply {
    /// Stopping the idle agent finished; `Ok(())` proceeds to move, `Err(msg)` fails.
    Stopped(Result<(), String>),
    /// `agents move` answered.
    Moved {
        topic: String,
        ok: bool,
        reason: Option<String>,
        message: String,
    },
    /// `agents projects` answered for the `project_unknown` picker.
    Projects(Vec<(String, String)>),
}

/// The step the move dialog is on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Pick {
        targets: Vec<Target>,
        at: usize,
    },
    ConfirmStop {
        target: Target,
    },
    Working {
        target: Target,
        label: String,
        knowing: Option<String>,
        project: Option<String>,
        stopped_just_now: bool,
        started_ms: i64,
        retry_at_ms: Option<i64>,
    },
    ConfirmCopy {
        target: Target,
        knowing: String,
        message: String,
        project: Option<String>,
    },
    PickProject {
        target: Target,
        message: String,
        knowing: Option<String>,
        projects: Vec<(String, String)>,
        at: usize,
    },
    Failed {
        message: String,
    },
}

/// What a key press in `MoveDialog` asks `ChatView` to do.
pub(crate) enum Action {
    Stay,
    Close,
    StopThenMove {
        topic: String,
    },
    Move {
        topic: String,
        to: String,
        from: Option<String>,
        knowing: Option<String>,
        project: Option<String>,
        stopped_just_now: bool,
        started_ms: i64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MoveDialog {
    pub topic: String,
    pub from: Option<String>,
    pub skip_stop: bool,
    pub step: Step,
}

impl MoveDialog {
    pub(crate) fn new(topic: &Topic, model: &super::model::Model) -> Self {
        let targets = chat_move::targets(
            &model.workers,
            topic.worker.as_ref().map(|w| w.id.as_str()),
            model.self_worker.as_deref(),
        );
        let from = chat_move::current_computer(
            &model.workers,
            topic.worker.as_ref().map(|w| w.id.as_str()),
            topic.worker.as_ref().map(|w| w.name.as_str()),
            model.self_worker.as_deref(),
        );
        let host_away = model.unreachable(topic).is_some();
        Self {
            topic: topic.id.clone(),
            from,
            skip_stop: topic.state == AgentState::Exited || host_away,
            step: Step::Pick { targets, at: 0 },
        }
    }

    pub(crate) fn key(&mut self, key: KeyEvent, now_ms: i64) -> Action {
        if key.code == KeyCode::Esc {
            return Action::Close;
        }
        match &mut self.step {
            Step::Pick { targets, at } => {
                let last = targets.len().saturating_sub(1);
                let picked = match key.code {
                    KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                        *at = (*at + 1).min(last);
                        None
                    }
                    KeyCode::Up | KeyCode::Char('k') | KeyCode::BackTab => {
                        *at = at.saturating_sub(1);
                        None
                    }
                    KeyCode::Enter => targets.get(*at).cloned(),
                    KeyCode::Char(c) => c
                        .to_digit(10)
                        .map(|d| d as usize)
                        .filter(|d| (1..=targets.len().min(9)).contains(d))
                        .and_then(|d| targets.get(d - 1).cloned()),
                    _ => None,
                };
                if let Some(target) = picked {
                    if self.skip_stop {
                        let to = target.name.clone();
                        self.step = Step::Working {
                            label: format!("Moving to {to}…"),
                            target,
                            knowing: None,
                            project: None,
                            stopped_just_now: false,
                            started_ms: now_ms,
                            retry_at_ms: None,
                        };
                        return Action::Move {
                            topic: self.topic.clone(),
                            to,
                            from: self.from.clone(),
                            knowing: None,
                            project: None,
                            stopped_just_now: false,
                            started_ms: now_ms,
                        };
                    }
                    self.step = Step::ConfirmStop { target };
                }
                Action::Stay
            }
            Step::ConfirmStop { target } => {
                if matches!(key.code, KeyCode::Enter | KeyCode::Char('y' | 'Y')) {
                    let target = target.clone();
                    self.step = Step::Working {
                        target,
                        label: "Stopping agent…".into(),
                        knowing: None,
                        project: None,
                        stopped_just_now: true,
                        started_ms: now_ms,
                        retry_at_ms: None,
                    };
                    return Action::StopThenMove {
                        topic: self.topic.clone(),
                    };
                }
                Action::Stay
            }
            Step::ConfirmCopy {
                target,
                knowing,
                project,
                ..
            } => {
                if matches!(key.code, KeyCode::Enter | KeyCode::Char('y' | 'Y')) {
                    let target = target.clone();
                    let to = target.name.clone();
                    let knowing = Some(knowing.clone());
                    let project = project.clone();
                    self.step = Step::Working {
                        label: format!("Moving to {to}…"),
                        target,
                        knowing: knowing.clone(),
                        project: project.clone(),
                        stopped_just_now: false,
                        started_ms: now_ms,
                        retry_at_ms: None,
                    };
                    return Action::Move {
                        topic: self.topic.clone(),
                        to,
                        from: self.from.clone(),
                        knowing,
                        project,
                        stopped_just_now: false,
                        started_ms: now_ms,
                    };
                }
                Action::Stay
            }
            Step::PickProject {
                target,
                knowing,
                projects,
                at,
                ..
            } => {
                let last = projects.len().saturating_sub(1);
                let picked = match key.code {
                    KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => {
                        *at = (*at + 1).min(last);
                        None
                    }
                    KeyCode::Up | KeyCode::Char('k') | KeyCode::BackTab => {
                        *at = at.saturating_sub(1);
                        None
                    }
                    KeyCode::Enter => projects.get(*at).map(|(id, _)| id.clone()),
                    KeyCode::Char(c) => c
                        .to_digit(10)
                        .map(|d| d as usize)
                        .filter(|d| (1..=projects.len().min(9)).contains(d))
                        .and_then(|d| projects.get(d - 1).map(|(id, _)| id.clone())),
                    _ => None,
                };
                if let Some(project_id) = picked {
                    let target = target.clone();
                    let to = target.name.clone();
                    let knowing = knowing.clone();
                    self.step = Step::Working {
                        label: format!("Moving to {to}…"),
                        target,
                        knowing: knowing.clone(),
                        project: Some(project_id.clone()),
                        stopped_just_now: false,
                        started_ms: now_ms,
                        retry_at_ms: None,
                    };
                    return Action::Move {
                        topic: self.topic.clone(),
                        to,
                        from: self.from.clone(),
                        knowing,
                        project: Some(project_id),
                        stopped_just_now: false,
                        started_ms: now_ms,
                    };
                }
                Action::Stay
            }
            Step::Failed { .. } if key.code == KeyCode::Enter => Action::Close,
            Step::Working { .. } | Step::Failed { .. } => Action::Stay,
        }
    }

    /// Handles a reply from `Model`; returns `(close_dialog, need_projects, follow_up)`.
    pub(crate) fn on_reply(
        &mut self,
        reply: MoveReply,
        now_ms: i64,
    ) -> (bool, bool, Option<Action>) {
        match reply {
            MoveReply::Stopped(Ok(())) => {
                if let Step::Working {
                    target,
                    label,
                    started_ms,
                    ..
                } = &mut self.step
                {
                    let to = target.name.clone();
                    *label = format!("Moving to {to}…");
                    *started_ms = now_ms;
                    return (
                        false,
                        false,
                        Some(Action::Move {
                            topic: self.topic.clone(),
                            to,
                            from: self.from.clone(),
                            knowing: None,
                            project: None,
                            stopped_just_now: true,
                            started_ms: now_ms,
                        }),
                    );
                }
                (false, false, None)
            }
            MoveReply::Stopped(Err(message)) => {
                self.step = Step::Failed { message };
                (false, false, None)
            }
            MoveReply::Moved {
                topic,
                ok,
                reason,
                message,
            } if topic == self.topic => {
                if ok {
                    return (true, false, None);
                }
                let Step::Working {
                    target,
                    knowing,
                    project,
                    stopped_just_now,
                    started_ms,
                    retry_at_ms,
                    ..
                } = &mut self.step
                else {
                    return (false, false, None);
                };
                let elapsed = now_ms.saturating_sub(*started_ms).min(u32::MAX as i64) as u32;
                match chat_move::decide(reason.as_deref(), &message, *stopped_just_now, elapsed) {
                    Decision::Retry => {
                        *retry_at_ms = Some(now_ms + COPY_LACKS_POLL_MS as i64);
                        (false, false, None)
                    }
                    Decision::ConfirmCopy { knowing, message } => {
                        self.step = Step::ConfirmCopy {
                            target: target.clone(),
                            knowing,
                            message,
                            project: project.clone(),
                        };
                        (false, false, None)
                    }
                    Decision::PickProject { message } => {
                        self.step = Step::PickProject {
                            target: target.clone(),
                            message,
                            knowing: knowing.clone(),
                            projects: Vec::new(),
                            at: 0,
                        };
                        (false, true, None)
                    }
                    Decision::Failed { message } => {
                        self.step = Step::Failed { message };
                        (false, false, None)
                    }
                }
            }
            MoveReply::Moved { .. } => (false, false, None),
            MoveReply::Projects(list) => {
                if let Step::PickProject { projects, .. } = &mut self.step {
                    *projects = list;
                }
                (false, false, None)
            }
        }
    }

    /// If a `copy_lacks` retry is due, clears its timer and returns the move action.
    pub(crate) fn due_retry(&mut self, now_ms: i64) -> Option<Action> {
        let Step::Working {
            target,
            knowing,
            project,
            stopped_just_now,
            started_ms,
            retry_at_ms,
            ..
        } = &mut self.step
        else {
            return None;
        };
        if retry_at_ms.is_some_and(|at| now_ms >= at) {
            *retry_at_ms = None;
            return Some(Action::Move {
                topic: self.topic.clone(),
                to: target.name.clone(),
                from: self.from.clone(),
                knowing: knowing.clone(),
                project: project.clone(),
                stopped_just_now: *stopped_just_now,
                started_ms: *started_ms,
            });
        }
        None
    }

    pub(crate) fn body(&self) -> Vec<Line<'static>> {
        use crate::dialog::{BLUE, FG, MUTED};
        let mut lines = Vec::new();
        match &self.step {
            Step::Pick { targets, at } => {
                for (i, target) in targets.iter().enumerate() {
                    let style = if i == *at {
                        Style::default().fg(BLUE).bold()
                    } else {
                        Style::default().fg(FG)
                    };
                    lines.push(Line::styled(format!("{}  {}", i + 1, target.name), style));
                }
                lines.push(Line::default());
                lines.push(Line::styled(
                    "↑↓ or 1-9 · Enter move · Esc cancel",
                    Style::default().fg(MUTED),
                ));
            }
            Step::ConfirmStop { target } => {
                lines.push(Line::styled(
                    chat_move::stop_sentence(&target.name),
                    Style::default().fg(FG),
                ));
                lines.push(Line::default());
                lines.push(Line::styled(
                    "y/Enter Yes · Esc Cancel",
                    Style::default().fg(MUTED),
                ));
            }
            Step::Working { label, .. } => {
                lines.push(Line::styled(label.clone(), Style::default().fg(FG)));
            }
            Step::ConfirmCopy { message, .. } => {
                lines.push(Line::styled(message.clone(), Style::default().fg(FG)));
                lines.push(Line::default());
                lines.push(Line::styled(
                    "y/Enter Move anyway · Esc Cancel",
                    Style::default().fg(MUTED),
                ));
            }
            Step::PickProject {
                message,
                projects,
                at,
                ..
            } => {
                lines.push(Line::styled(message.clone(), Style::default().fg(FG)));
                lines.push(Line::default());
                if projects.is_empty() {
                    lines.push(Line::styled(
                        "Loading projects…",
                        Style::default().fg(MUTED),
                    ));
                } else {
                    for (i, (_, name)) in projects.iter().enumerate() {
                        let style = if i == *at {
                            Style::default().fg(BLUE).bold()
                        } else {
                            Style::default().fg(FG)
                        };
                        lines.push(Line::styled(format!("{}  {name}", i + 1), style));
                    }
                    lines.push(Line::default());
                    lines.push(Line::styled(
                        "↑↓ or 1-9 · Enter pick · Esc cancel",
                        Style::default().fg(MUTED),
                    ));
                }
            }
            Step::Failed { message } => {
                lines.push(Line::styled(message.clone(), Style::default().fg(FG)));
                lines.push(Line::default());
                lines.push(Line::styled("Enter/Esc Close", Style::default().fg(MUTED)));
            }
        }
        lines
    }
}
