//! Moving a chat to another of the owner's linked computers: computer picker,
//! confirmation of what stays behind (with "Move now" mid-turn), Move anyway, and project picker.
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::style::Style;
use ratatui::text::Line;
use vendetta_kit::chat_move::{self, Decision, Target};
use vendetta_kit::models::{AgentState, Topic};

pub(crate) const UNCERTAIN_HINT: &str = "It may have happened; check the chat before trying again.";

/// A chat currently waiting to move or moving to another computer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MovingChat {
    pub to: String,
    pub from: Option<String>,
    pub state: Option<String>,
    pub waiting: Option<String>,
    pub trouble: Option<String>,
    pub next_poll_ms: i64,
}

/// An outcome delivered from the model back to an open `MoveDialog`.
#[derive(Clone, Debug)]
pub(crate) enum MoveReply {
    /// `agents move` answered.
    Moved {
        topic: String,
        attempt: u64,
        ok: bool,
        uncertain: bool,
        reason: Option<String>,
        message: String,
    },
    /// `agents projects` answered for the `project_unknown` picker.
    Projects {
        topic: String,
        attempt: u64,
        result: Result<Vec<(String, String)>, String>,
    },
}

/// The step the move dialog is on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Pick {
        targets: Vec<Target>,
        at: usize,
    },
    Confirm {
        target: Target,
    },
    Moving {
        target: Target,
        attempt: u64,
        knowing: Option<String>,
        project: Option<String>,
        stop: Option<String>,
    },
    ConfirmCopy {
        target: Target,
        knowing: String,
        message: String,
        project: Option<String>,
        stop: Option<String>,
    },
    PickProject {
        target: Target,
        attempt: u64,
        message: String,
        knowing: Option<String>,
        stop: Option<String>,
        projects: Vec<(String, String)>,
        at: usize,
    },
    Failed {
        message: String,
    },
}

/// What a key press or reply in `MoveDialog` asks `ChatView` to do.
pub(crate) enum Action {
    Stay,
    Close,
    Move {
        topic: String,
        attempt: u64,
        to: String,
        from: Option<String>,
        knowing: Option<String>,
        project: Option<String>,
        stop: Option<String>,
    },
    CheckStatus {
        topic: String,
        from: Option<String>,
    },
}

/// Whether a chat currently has a turn to wait for (not when its own computer is away).
pub(crate) fn in_turn(topic: &Topic, away: bool) -> bool {
    !away
        && matches!(
            topic.state,
            AgentState::Running
                | AgentState::Question
                | AgentState::Approval
                | AgentState::Starting
        )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MoveDialog {
    pub topic: String,
    pub from: Option<String>,
    pub attempt: u64,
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
        Self {
            topic: topic.id.clone(),
            from,
            attempt: 0,
            step: Step::Pick { targets, at: 0 },
        }
    }

    fn next_attempt(&mut self) -> u64 {
        self.attempt += 1;
        self.attempt
    }

    pub(crate) fn key(&mut self, key: KeyEvent, in_turn: bool, _now_ms: i64) -> Action {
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
                    self.step = Step::Confirm { target };
                }
                Action::Stay
            }
            Step::Confirm { target } => {
                if matches!(key.code, KeyCode::Char('n' | 'N')) {
                    return Action::Close;
                }
                let stop = match key.code {
                    KeyCode::Enter | KeyCode::Char('y' | 'Y') => Some(None),
                    KeyCode::Char('m' | 'M') if in_turn => Some(Some("now".to_owned())),
                    _ => None,
                };
                if let Some(stop) = stop {
                    let target = target.clone();
                    let to = target.name.clone();
                    let attempt = self.next_attempt();
                    self.step = Step::Moving {
                        target,
                        attempt,
                        knowing: None,
                        project: None,
                        stop: stop.clone(),
                    };
                    return Action::Move {
                        topic: self.topic.clone(),
                        attempt,
                        to,
                        from: self.from.clone(),
                        knowing: None,
                        project: None,
                        stop,
                    };
                }
                Action::Stay
            }
            Step::ConfirmCopy {
                target,
                knowing,
                project,
                stop,
                ..
            } => {
                if matches!(key.code, KeyCode::Char('n' | 'N')) {
                    return Action::Close;
                }
                if matches!(key.code, KeyCode::Enter | KeyCode::Char('y' | 'Y')) {
                    let target = target.clone();
                    let to = target.name.clone();
                    let knowing = Some(knowing.clone());
                    let project = project.clone();
                    let stop = stop.clone();
                    let attempt = self.next_attempt();
                    self.step = Step::Moving {
                        target,
                        attempt,
                        knowing: knowing.clone(),
                        project: project.clone(),
                        stop: stop.clone(),
                    };
                    return Action::Move {
                        topic: self.topic.clone(),
                        attempt,
                        to,
                        from: self.from.clone(),
                        knowing,
                        project,
                        stop,
                    };
                }
                Action::Stay
            }
            Step::PickProject {
                target,
                knowing,
                stop,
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
                    let stop = stop.clone();
                    let attempt = self.next_attempt();
                    self.step = Step::Moving {
                        target,
                        attempt,
                        knowing: knowing.clone(),
                        project: Some(project_id.clone()),
                        stop: stop.clone(),
                    };
                    return Action::Move {
                        topic: self.topic.clone(),
                        attempt,
                        to,
                        from: self.from.clone(),
                        knowing,
                        project: Some(project_id),
                        stop,
                    };
                }
                Action::Stay
            }
            Step::Failed { .. } if key.code == KeyCode::Enter => Action::Close,
            Step::Moving { .. } | Step::Failed { .. } => Action::Stay,
        }
    }

    /// Handles a reply from `Model`; returns `(close_dialog, need_projects_attempt, follow_up)`.
    pub(crate) fn on_reply(
        &mut self,
        reply: MoveReply,
        _now_ms: i64,
    ) -> (bool, Option<u64>, Option<Action>) {
        match reply {
            MoveReply::Moved {
                topic,
                attempt,
                ok,
                uncertain,
                reason,
                message,
            } if topic == self.topic => {
                let Step::Moving {
                    target,
                    attempt: expected,
                    knowing,
                    project,
                    stop,
                } = &mut self.step
                else {
                    return (false, None, None);
                };
                if attempt != *expected {
                    return (false, None, None);
                }
                if ok {
                    return (true, None, None);
                }
                if uncertain {
                    self.step = Step::Failed {
                        message: format!("{message} {UNCERTAIN_HINT}"),
                    };
                    return (
                        false,
                        None,
                        Some(Action::CheckStatus {
                            topic: self.topic.clone(),
                            from: self.from.clone(),
                        }),
                    );
                }
                match chat_move::decide(reason.as_deref(), &message) {
                    Decision::ConfirmCopy { knowing, message } => {
                        self.step = Step::ConfirmCopy {
                            target: target.clone(),
                            knowing,
                            message,
                            project: project.clone(),
                            stop: stop.clone(),
                        };
                        (false, None, None)
                    }
                    Decision::PickProject { message } => {
                        let target = target.clone();
                        let knowing = knowing.clone();
                        let stop = stop.clone();
                        let proj_attempt = self.next_attempt();
                        self.step = Step::PickProject {
                            target,
                            attempt: proj_attempt,
                            message,
                            knowing,
                            stop,
                            projects: Vec::new(),
                            at: 0,
                        };
                        (false, Some(proj_attempt), None)
                    }
                    Decision::Failed { message } => {
                        self.step = Step::Failed { message };
                        (false, None, None)
                    }
                }
            }
            MoveReply::Projects {
                topic,
                attempt,
                result,
            } if topic == self.topic => {
                let Step::PickProject {
                    attempt: expected,
                    projects,
                    ..
                } = &mut self.step
                else {
                    return (false, None, None);
                };
                if attempt != *expected {
                    return (false, None, None);
                }
                match result {
                    Ok(list) if list.is_empty() => {
                        self.step = Step::Failed {
                            message: "No projects available.".into(),
                        };
                    }
                    Ok(list) => {
                        *projects = list;
                    }
                    Err(message) => {
                        self.step = Step::Failed { message };
                    }
                }
                (false, None, None)
            }
            _ => (false, None, None),
        }
    }

    pub(crate) fn body(&self, in_turn: bool) -> Vec<Line<'static>> {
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
            Step::Confirm { target } => {
                lines.push(Line::styled(
                    chat_move::confirm_sentence(&target.name, in_turn),
                    Style::default().fg(FG),
                ));
                lines.push(Line::default());
                let hint = if in_turn {
                    "y/Enter Move when this turn ends · m Move now · n/Esc Cancel"
                } else {
                    "y/Enter Move · n/Esc Cancel"
                };
                lines.push(Line::styled(hint, Style::default().fg(MUTED)));
            }
            Step::Moving { target, .. } => {
                lines.push(Line::styled(
                    format!("Moving to {}…", target.name),
                    Style::default().fg(FG),
                ));
            }
            Step::ConfirmCopy { message, .. } => {
                lines.push(Line::styled(message.clone(), Style::default().fg(FG)));
                lines.push(Line::default());
                lines.push(Line::styled(
                    "y/Enter Move anyway · n/Esc Cancel",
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
