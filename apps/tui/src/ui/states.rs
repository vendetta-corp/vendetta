//! The By state view: the agents grouped by what they need from the owner.
//! Beside it, peeking at an agent's question or approval and answering it in
//! place, and approving the tagged agents together.

use super::chats::waiting_state;
use super::*;
use crate::approvals::{self, Request};
use crate::chat::ChatView;
use crate::dialog::SURFACE;
use crossterm::event::KeyEvent;
use vendetta_app_wire::{ChatList, ListBand, ListRow, ListSection, TopicGit};
use vendetta_kit::approval::ApprovalCard;
use vendetta_kit::list_state::{self, Kind as Section, StateChat};
use vendetta_kit::models::AgentState;
use vendetta_protocol::Answer;
use vendetta_protocol::relayed::Approval;
use vendetta_protocol::rpc::agents::ListAgents;
use vendetta_protocol::rpc::conversation::{
    AnswerAgentApproval, AnswerAgentQuestion, ReadAgentApproval, ReadAgentQuestion,
};

/// The groups of the By state view, in the order they list: the Master, then
/// the kit's sections (`vendetta_kit::list_state`), whose order, wording and
/// placement the kit decides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Group {
    Master,
    Kit(Section),
}

impl Group {
    fn title(self) -> &'static str {
        match self {
            Group::Master => "Master",
            Group::Kit(kind) => kind.title(),
        }
    }

    /// Shown folded, with its count, until opened.
    fn folds(self) -> bool {
        matches!(self, Group::Kit(Section::Snoozed | Section::Settled))
    }
}

const NEEDS_YOU: Group = Group::Kit(Section::NeedsYou);

/// One agent in the By state view.
#[derive(Clone)]
pub(super) struct Entry {
    /// `p{pane}` or `u{unplaced}`, as the waiting order names agents.
    pub(super) id: String,
    pub(super) group: Group,
    title: String,
    project: String,
    shown: Shown,
    detail: String,
    since_ms: i64,
    /// Its lines added and removed, and its pull request, when the chat knows them.
    git: Option<TopicGit>,
    /// Its chat's topic ID, once Chats knows it.
    topic: Option<String>,
    /// A folded group's one row, which opens or closes it; no agent.
    pub(super) header: bool,
}

/// The By state view's own state.
#[derive(Default)]
pub(super) struct StateView {
    /// The selected entry's id.
    pub(super) selected: String,
    scroll: usize,
    /// The folded groups the owner opened.
    open: Vec<Group>,
}

/// A live agent, by what the worker lists it with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Who {
    provider: String,
    pid: u32,
    session_id: String,
    /// A sandbox's, another worker's or a shared agent's: the worker lists it by this, with no PID.
    process_key: Option<String>,
    title: String,
}

/// What a peeked agent can be answered with.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Answers {
    Question {
        question: String,
        item: String,
        options: Vec<String>,
    },
    Approval {
        approval: String,
    },
    /// More than a single pick: its terminal or chat answers it.
    Elsewhere,
}

/// An agent's open question or approval, read in place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Peek {
    who: Who,
    handle: String,
    lines: Vec<String>,
    /// An approval's call, drawn beneath them.
    call: Option<ApprovalCard>,
    answers: Answers,
    /// All of it has been on screen: until then an approval takes no answer.
    read: bool,
}

/// An approval the owner is asked to allow with others.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Pending {
    who: Who,
    handle: String,
    approval: String,
    /// All it asks, in one line.
    line: String,
}

/// The tagged agents' approvals, allowed together.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Approving {
    pending: Vec<Pending>,
    /// The agents whose approval no line says all of: each is opened to answer it.
    left: Vec<String>,
    /// The agents with one only their terminal answers.
    terminal: Vec<String>,
    /// Every line has been on screen.
    read: bool,
}

/// A row's right column: `+A −D` or `#PR` (with two spaces after it only while
/// a wait follows), then the wait. No known time is no wait, never one since the epoch.
pub(super) fn right_column(since_ms: i64, git: Option<&TopicGit>, now: i64) -> (String, String) {
    let column = vendetta_kit::chat_row::right(Some(since_ms), now, git);
    let waited = column.waited.unwrap_or_default();
    let git = match column.git {
        Some(git) if !waited.is_empty() => format!("{git}  "),
        Some(git) => git,
        None => String::new(),
    };
    (git, waited)
}

/// `line` padded with spaces to `width`, so a fill spans the row.
fn pad_line(mut line: Line<'static>, width: usize) -> Line<'static> {
    let used: usize = line
        .spans
        .iter()
        .map(|span| crate::dialog::width(&span.content))
        .sum();
    line.spans
        .push(Span::raw(" ".repeat(width.saturating_sub(used))));
    line
}

impl App {
    /// Every live agent, grouped and ordered by the kit's sections (Needs you,
    /// Review, Working, Snoozed, Settled), the Master first. A folded group
    /// shows as one row, its agents only while it is open.
    pub(super) fn state_entries(&self) -> Vec<Entry> {
        let unread = self
            .chats
            .as_ref()
            .map(ChatView::unread_by_chat)
            .unwrap_or_default();
        let lifecycle = self
            .chats
            .as_ref()
            .map(ChatView::lifecycle_by_chat)
            .unwrap_or_default();
        let now = chrono::Utc::now().timestamp_millis();
        // What the kit groups by, kept beside each entry by its id.
        let mut chats: Vec<StateChat> = Vec::new();
        let mut entry = |id: String, agent: &Agent, project: String, master: bool| {
            let key =
                self.teams.key(agent).map(str::to_owned).unwrap_or_else(|| {
                    live_key(agent.provider.as_str(), agent.pid, &agent.session_id)
                });
            let state = waiting_state(agent);
            let muted = self.teams.muted.contains(&key);
            let unread = if muted {
                0
            } else {
                self.chat_unread(&unread, &key)
            };
            let kept = self.of_chat(&lifecycle, &key).cloned();
            chats.push(StateChat {
                topic: id.clone(),
                state: Some(state),
                // Agents alone are listed here.
                group_chat: false,
                unread: unread > 0,
                since_ms: Some(agent.updated_ms),
                snoozed_until_ms: kept.as_ref().and_then(|k| k.snoozed_until_ms),
                // The Master takes neither.
                settled: !master && kept.as_ref().is_some_and(|k| k.settled),
                group: None,
                muted,
            });
            let title = if agent.title.is_empty() {
                crate::harnesses::name(agent.provider.as_str())
            } else {
                agent.title.clone()
            };
            Entry {
                id,
                group: if master { Group::Master } else { NEEDS_YOU },
                title: title.split_whitespace().collect::<Vec<_>>().join(" "),
                project,
                shown: self.teams.shown(agent),
                detail: agent
                    .detail
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" "),
                since_ms: agent.updated_ms,
                git: kept.as_ref().and_then(|k| k.git),
                topic: kept.as_ref().map(|k| k.topic.clone()),
                header: false,
            }
        };
        let mut entries: Vec<Entry> = self
            .panes
            .iter()
            .enumerate()
            .filter(|(_, pane)| !pane.dead)
            .filter_map(|(i, pane)| {
                let agent = pane.agents.first()?;
                Some(entry(
                    format!("p{i}"),
                    agent,
                    self.pane_project(pane).to_owned(),
                    self.master_pane(pane),
                ))
            })
            .collect();
        entries.extend(self.unplaced.iter().enumerate().map(|(i, agent)| {
            entry(
                format!("u{i}"),
                agent,
                self.unplaced_project(agent),
                self.is_master(agent),
            )
        }));
        // The rest recent first, the kit keeps that order within a section.
        entries.sort_by_key(|entry| -entry.since_ms);
        let master: Vec<Entry> = entries
            .iter()
            .filter(|entry| entry.group == Group::Master)
            .cloned()
            .collect();
        let rows = entries
            .iter()
            .filter(|entry| entry.group != Group::Master)
            .map(|entry| ListRow {
                topic: entry.id.clone(),
                depth: 0,
                band: ListBand::Live,
                managed_by: None,
                elsewhere: false,
            })
            .collect();
        let list = ChatList {
            master: None,
            sections: vec![ListSection {
                id: "all".into(),
                title: String::new(),
                rows,
            }],
        };
        chats.retain(|chat| !master.iter().any(|m| m.id == chat.topic));
        let sections = list_state::by_state(&list, &chats, now).sections;
        let open = self
            .by_state
            .as_ref()
            .map(|view| view.open.clone())
            .unwrap_or_default();
        let mut out = master;
        for section in sections {
            let group = Group::Kit(section.kind);
            if group.folds() {
                out.push(Entry {
                    id: format!("g:{:?}", section.kind),
                    group,
                    title: section.title.clone(),
                    project: String::new(),
                    shown: Shown::Idle,
                    detail: section.count.to_string(),
                    since_ms: 0,
                    git: None,
                    topic: None,
                    header: true,
                });
                if !open.contains(&group) {
                    continue;
                }
            }
            for row in section.rows {
                if let Some(found) = entries.iter().find(|entry| entry.id == row.row.topic) {
                    let mut found = found.clone();
                    found.group = group;
                    out.push(found);
                }
            }
        }
        out
    }

    /// The live agent an entry id names.
    fn live_agent(&self, id: &str) -> Option<&Agent> {
        let (kind, index) = id.split_at(1);
        let index: usize = index.parse().ok()?;
        match kind {
            "p" => self.panes.get(index)?.agents.first(),
            _ => self.unplaced.get(index),
        }
    }

    /// The row an entry's agent has in the tree, which `t` tags.
    fn entry_row(&self, id: &str) -> Option<usize> {
        let (kind, index) = id.split_at(1);
        let index: usize = index.parse().ok()?;
        self.rows.iter().position(|row| {
            row.kind != Kind::Session
                && if kind == "p" {
                    row.pane == Some(index)
                } else {
                    row.agents.contains(&index)
                }
        })
    }

    pub(super) fn open_states(&mut self) {
        let selected = self
            .state_entries()
            .into_iter()
            .next()
            .map(|entry| entry.id)
            .unwrap_or_default();
        self.by_state = Some(StateView {
            selected,
            scroll: 0,
            open: Vec::new(),
        });
    }

    /// The By state view's keys: the list's own, then the actions it shares
    /// with the tree. `Some` ends the chooser or leaves for the native one.
    pub(super) fn states_key(&mut self, key: KeyEvent, terminals: &Terminals) -> Option<Flow> {
        if key.kind == KeyEventKind::Release {
            return None;
        }
        // A chat's actions open over the list, and their dialogs take the keys.
        if let Some(chats) = self.chats.as_mut()
            && (chats.overlay_open() || chats.opens_menu(key))
        {
            return self.states_menu(key);
        }
        if let Some(chats) = self.chats.as_mut() {
            chats.clear_toast();
        }
        let action = self.config.keys.action(key);
        self.error.clear();
        self.notice.clear();
        let entries = self.state_entries();
        let at = self
            .by_state
            .as_ref()
            .and_then(|view| entries.iter().position(|entry| entry.id == view.selected))
            .unwrap_or(0);
        let go = |app: &mut Self, to: usize| {
            if let (Some(view), Some(entry)) = (app.by_state.as_mut(), entries.get(to)) {
                view.selected = entry.id.clone();
            }
        };
        let last = entries.len().saturating_sub(1);
        match action {
            Some(Action::Down) => go(self, (at + 1).min(last)),
            Some(Action::Up) => go(self, at.saturating_sub(1)),
            Some(Action::PageDown) => go(self, (at + 10).min(last)),
            Some(Action::PageUp) => go(self, at.saturating_sub(10)),
            Some(Action::First) => go(self, 0),
            Some(Action::Last) => go(self, last),
            Some(Action::NextProject) => go(self, self.next_group(&entries, at, true)),
            Some(Action::PreviousProject) => go(self, self.next_group(&entries, at, false)),
            Some(Action::Cancel | Action::Quit | Action::ByState) => self.by_state = None,
            Some(Action::Help) => self.mode = Mode::Help,
            Some(Action::Tag) if entries.get(at).is_some_and(|entry| entry.header) => {}
            Some(Action::Tag) => {
                let mut row = entries.get(at).and_then(|entry| self.entry_row(&entry.id));
                // A collapsed branch opens to show the agent.
                if row.is_none()
                    && let Some(entry) = entries.get(at)
                    && self.select_entry(&entry.id.clone())
                {
                    row = self.entry_row(&entry.id);
                }
                match row {
                    Some(row) => {
                        let key = self.rows[row].key.clone();
                        if !self.tags.remove(&key) {
                            self.tags.insert(key);
                        }
                    }
                    None => {
                        self.error = "It is not in the tree; clear the filters to tag it.".into()
                    }
                }
            }
            Some(Action::ClearTags) => self.tags.clear(),
            Some(Action::Peek) | Some(Action::ToggleBranch) => match entries.get(at) {
                Some(entry) if entry.header => self.fold(entry.group),
                Some(entry) => self.peek_agent(&entry.id, terminals.socket()),
                None => {}
            },
            Some(Action::ApproveTagged) => self.approve_mode(terminals.socket()),
            Some(Action::Confirm) => {
                if let Some(entry) = entries.get(at) {
                    if entry.header {
                        self.fold(entry.group);
                        return None;
                    }
                    self.focus = Focus::Tree;
                    let id = entry.id.clone();
                    if !self.select_entry(&id) {
                        self.error =
                            "It is hidden by the tree's search or filters; clear them to open it."
                                .into();
                        return None;
                    }
                    if self.enter_opens_chat() {
                        self.open_chat_panel();
                    } else if let Some(target) = self.open_selected(terminals) {
                        return Some(Flow::Exit(Some(target)));
                    }
                }
            }
            Some(Action::Native) => return Some(Flow::Native),
            _ => {}
        }
        None
    }

    /// Alt+. on a row opens its chat's actions, as in Chats; the open menu or
    /// dialog takes every key until it closes.
    fn states_menu(&mut self, key: KeyEvent) -> Option<Flow> {
        let open = self.chats.as_ref().is_some_and(ChatView::overlay_open);
        if !open {
            let entries = self.state_entries();
            let at = self
                .by_state
                .as_ref()
                .and_then(|view| entries.iter().position(|entry| entry.id == view.selected))
                .unwrap_or(0);
            self.error.clear();
            self.notice.clear();
            let topic = entries
                .get(at)
                .filter(|e| !e.header)
                .and_then(|e| e.topic.clone());
            let opened = match (self.chats.as_mut(), topic) {
                (Some(chats), Some(topic)) => chats.open_menu_for(&topic),
                _ => false,
            };
            if !opened {
                self.notice =
                    "Its chat is not in Chats yet; it appears once Chats has connected.".into();
            }
            return None;
        }
        if let Some(chats) = self.chats.as_mut() {
            // What a pick asks of the screen (a terminal, a team) is for Chats.
            let _ = chats.key(key);
        }
        None
    }

    /// Opens a folded group, or folds it again.
    fn fold(&mut self, group: Group) {
        if let Some(view) = self.by_state.as_mut() {
            match view.open.iter().position(|open| *open == group) {
                Some(at) => {
                    view.open.remove(at);
                }
                None => view.open.push(group),
            }
        }
    }

    /// The index of the first entry of the next (previous) group.
    fn next_group(&self, entries: &[Entry], at: usize, forward: bool) -> usize {
        let Some(current) = entries.get(at) else {
            return 0;
        };
        let first = |group: Group| entries.iter().position(|entry| entry.group == group);
        let mut groups: Vec<Group> = Vec::new();
        for entry in entries {
            if !groups.contains(&entry.group) {
                groups.push(entry.group);
            }
        }
        let Some(position) = groups.iter().position(|group| *group == current.group) else {
            return at;
        };
        let to = if forward {
            (position + 1) % groups.len()
        } else {
            (position + groups.len() - 1) % groups.len()
        };
        first(groups[to]).unwrap_or(at)
    }

    /// Selects the tree row of the agent an entry id names.
    fn select_entry(&mut self, id: &str) -> bool {
        let (kind, index) = id.split_at(1);
        let Ok(index) = index.parse::<usize>() else {
            return false;
        };
        if kind == "p" {
            return self.reveal(index);
        }
        let Some(agent) = self.unplaced.get(index) else {
            return false;
        };
        let project = self.unplaced_project(agent);
        self.expanded.insert(project, true);
        self.rebuild();
        match self.rows.iter().position(|row| row.agents.contains(&index)) {
            Some(row) => {
                self.selected = row;
                self.keep_visible();
                true
            }
            None => false,
        }
    }

    pub(super) fn draw_states(&mut self, frame: &mut Frame) {
        let area = frame.area();
        let entries = self.state_entries();
        let at = self
            .by_state
            .as_ref()
            .and_then(|view| entries.iter().position(|entry| entry.id == view.selected))
            .unwrap_or(0);
        let [head, list, status, foot] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(area);
        let needs = entries
            .iter()
            .filter(|entry| entry.group == NEEDS_YOU)
            .count();
        let mut title = vec![Span::styled(" By state", Style::default().fg(FG))];
        title.push(Span::styled(
            if needs == 0 {
                "  nothing needs you".to_owned()
            } else {
                format!("  {needs} need you")
            },
            Style::default().fg(if needs == 0 { MUTED } else { YELLOW }),
        ));
        frame.render_widget(Paragraph::new(Line::from(title)), head);
        let now = chrono::Utc::now().timestamp_millis();
        let width = usize::from(list.width);
        let muted = Style::default().fg(MUTED);
        // Each entry takes two lines; a group's header leads its first.
        let mut lines: Vec<Line> = Vec::new();
        let mut span = (0, 0);
        let mut group = None;
        for (index, entry) in entries.iter().enumerate() {
            if entry.header {
                let open = self
                    .by_state
                    .as_ref()
                    .is_some_and(|view| view.open.contains(&entry.group));
                let selected = index == at;
                let line = Line::from(vec![
                    Span::styled(
                        format!(
                            "{} ",
                            self.icons.get(if open {
                                Icon::Expanded
                            } else {
                                Icon::Collapsed
                            })
                        ),
                        Style::default().fg(SECTION),
                    ),
                    Span::styled(entry.title.to_uppercase(), Style::default().fg(SECTION)),
                    Span::styled(format!(" {}", entry.detail), muted),
                ]);
                let line = pad_line(line, width);
                if selected {
                    span = (lines.len(), lines.len());
                }
                lines.push(if selected {
                    line.style(Style::default().bg(SURFACE))
                } else {
                    line
                });
                group = Some(entry.group);
                continue;
            }
            if group != Some(entry.group) {
                group = Some(entry.group);
                let count = entries
                    .iter()
                    .filter(|other| other.group == entry.group && !other.header)
                    .count();
                lines.push(Line::from(vec![
                    Span::styled(
                        entry.group.title().to_uppercase(),
                        Style::default().fg(SECTION),
                    ),
                    Span::styled(format!(" {count}"), muted),
                ]));
            }
            let selected = index == at;
            let tagged = self
                .entry_row(&entry.id)
                .is_some_and(|row| self.tags.contains(&self.rows[row].key));
            let mark = format!(
                "{}{} ",
                if tagged { "+" } else { " " },
                entry.shown.icon(&self.icons)
            );
            let (git, waited) = right_column(entry.since_ms, entry.git.as_ref(), now);
            let right = format!("{git}{waited}");
            let room = width
                .saturating_sub(crate::dialog::width(&mark) + crate::dialog::width(&right) + 3);
            let name = crate::dialog::head(&entry.title, room);
            let gap = room.saturating_sub(crate::dialog::width(&name));
            let first = Line::from(vec![
                Span::styled(mark, Style::default().fg(entry.shown.color())),
                Span::styled(name, Style::default().fg(FG)),
                Span::raw(" ".repeat(gap + 3)),
                Span::styled(git, Style::default().fg(FAINT)),
                Span::styled(waited, muted),
            ]);
            // The project in faint ink leads the second line, a separator only between two words.
            let project = crate::dialog::head(&entry.project, width.saturating_sub(6));
            let project = format!("    {project}");
            let rest = match (entry.project.is_empty(), entry.detail.is_empty()) {
                (false, false) => format!(" · {}", entry.detail),
                (true, false) => entry.detail.clone(),
                _ => String::new(),
            };
            let rest =
                crate::dialog::head(&rest, width.saturating_sub(crate::dialog::width(&project)));
            let pad =
                width.saturating_sub(crate::dialog::width(&project) + crate::dialog::width(&rest));
            let second = Line::from(vec![
                Span::styled(project, Style::default().fg(FAINT)),
                Span::styled(rest, muted),
                Span::raw(" ".repeat(pad)),
            ]);
            if selected {
                span = (lines.len(), lines.len() + 1);
            }
            lines.push(if selected {
                first.style(Style::default().bg(SURFACE))
            } else {
                first
            });
            lines.push(if selected {
                second.style(Style::default().bg(SURFACE))
            } else {
                second
            });
        }
        if entries.is_empty() {
            lines.push(Line::styled("  No agents are running.", muted));
        }
        let height = usize::from(list.height);
        let mut selected_rows = None;
        if let Some(view) = self.by_state.as_mut() {
            // A group's header stays with its first entry in view.
            let lead = if span.0 > 0 && lines[span.0 - 1].spans.len() == 2 {
                span.0 - 1
            } else {
                span.0
            };
            if lead < view.scroll {
                view.scroll = lead;
            } else if span.1 >= view.scroll + height {
                // The row's first line stays in view, even where it has no room for the second.
                view.scroll = (span.1 + 1).saturating_sub(height).min(span.0);
            }
            selected_rows = Some((
                list.y + span.0.saturating_sub(view.scroll) as u16,
                list.y + span.1.saturating_sub(view.scroll) as u16,
            ));
            lines = lines.split_off(view.scroll.min(lines.len()));
        }
        frame.render_widget(Paragraph::new(lines), list);
        let line = if !self.error.is_empty() {
            Line::styled(
                crate::sandboxes_ui::refusal(&self.error).to_owned(),
                Style::default().fg(RED),
            )
        } else if !self.notice.is_empty() {
            Line::styled(self.notice.clone(), muted)
        } else if let Some((text, warning)) = self.chats.as_ref().and_then(ChatView::toast_text) {
            Line::styled(text, Style::default().fg(if warning { RED } else { FG }))
        } else {
            Line::default()
        };
        frame.render_widget(Paragraph::new(line), status);
        let keys = &self.config.keys;
        let hints = crate::dialog::hints(&[
            (keys.label(Action::Down), "move"),
            (keys.label(Action::NextProject), "group"),
            (keys.label(Action::Confirm), "open"),
            (keys.label(Action::Peek), "peek/answer"),
            (
                self.chats
                    .as_ref()
                    .map(ChatView::actions_label)
                    .unwrap_or_default(),
                "actions",
            ),
            (keys.label(Action::Tag), "select"),
            (
                if self.tags.is_empty() {
                    String::new()
                } else {
                    keys.label(Action::ApproveTagged)
                },
                "approve selected",
            ),
            (keys.label(Action::ByState), "projects"),
            (keys.label(Action::Help), "help"),
        ]);
        frame.render_widget(Paragraph::new(hints), foot);
        if let Some(chats) = self.chats.as_mut() {
            chats.draw_overlays(frame, selected_rows);
        }
        self.draw_mode_overlay(frame);
        if matches!(self.mode, Mode::Help) {
            let legend = format!(
                "{} or {} returns.",
                keys_label(self, Action::Help),
                keys_label(self, Action::Cancel)
            );
            let help = self.help_text(frame.area(), &legend);
            self.overlay(frame, "Keys", help, 140);
        }
    }

    fn who(&self, agent: &Agent) -> Who {
        Who {
            provider: agent.provider.as_str().to_owned(),
            pid: agent.pid,
            session_id: agent.session_id.clone(),
            process_key: self
                .sandbox(agent.pid)
                .map(|sandbox| sandbox.process_key.clone()),
            title: if agent.title.is_empty() {
                crate::harnesses::name(agent.provider.as_str())
            } else {
                agent.title.split_whitespace().collect::<Vec<_>>().join(" ")
            },
        }
    }

    /// Opens the question or approval of the agent an entry names.
    fn peek_agent(&mut self, id: &str, socket: &std::path::Path) {
        let Some(agent) = self.live_agent(id).cloned() else {
            return;
        };
        self.peek(&agent, socket);
    }

    /// `K`: the selected row's agent, in the tree.
    pub(super) fn peek_selected(&mut self, socket: &std::path::Path) {
        if self.focus == Focus::History {
            self.error =
                "Peek works on the list's agents; press the history key to go back to them.".into();
            return;
        }
        let agents: Vec<Agent> = self
            .rows
            .get(self.selected)
            .map(|row| {
                row_agents(row, &self.panes, &self.unplaced)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        // A tab holding several agents peeks at the first that asks.
        let asking = agents
            .iter()
            .find(|agent| waiting_state(agent).needs_attention());
        match (asking, agents.as_slice()) {
            (Some(agent), _) | (None, [agent]) => self.peek(agent, socket),
            _ => self.error = "None of its agents asks anything.".into(),
        }
    }

    pub(super) fn peek(&mut self, agent: &Agent, socket: &std::path::Path) {
        let who = self.who(agent);
        let asks = match waiting_state(agent) {
            AgentState::Approval => true,
            AgentState::Question => false,
            _ => {
                self.notice = format!("{} asks nothing.", who.title);
                return;
            }
        };
        match read_peek(socket, who, asks) {
            Ok(peek) => self.mode = Mode::Peek(Box::new(peek)),
            Err(error) => self.error = error,
        }
    }

    /// The keys while a peek is open: a number answers; Esc closes.
    pub(super) fn peek_key(&mut self, key: KeyEvent, socket: &std::path::Path) {
        let Mode::Peek(peek) = &self.mode else {
            return;
        };
        let peek = peek.clone();
        let action = self.config.keys.action(key);
        if matches!(action, Some(Action::Cancel | Action::Peek | Action::Quit))
            || matches!(key.code, KeyCode::Char(' '))
        {
            self.mode = Mode::Normal;
            return;
        }
        let KeyCode::Char(digit @ '1'..='9') = key.code else {
            return;
        };
        if !crate::keys::plain(&key) {
            return;
        }
        let n = digit as usize - '1' as usize;
        let choices = match &peek.answers {
            Answers::Question { options, .. } => options.len().min(9),
            Answers::Approval { .. } if peek.read => 2,
            Answers::Approval { .. } | Answers::Elsewhere => 0,
        };
        if n >= choices {
            return;
        }
        match send_answer(socket, &peek, n) {
            Ok(done) => self.notice = done,
            Err(error) => self.error = error,
        }
        self.mode = Mode::Normal;
    }

    pub(super) fn draw_peek(&mut self, frame: &mut Frame) {
        let Mode::Peek(peek) = &self.mode else {
            return;
        };
        let mut peek = peek.clone();
        let width = usize::from(self.overlay_width(frame.area(), 90).saturating_sub(2));
        let mut lines = self.peek_lines(&peek, width);
        peek.read = self.overlay_fits(frame.area(), &lines, 90);
        if !peek.read && matches!(peek.answers, Answers::Approval { .. }) {
            peek.answers = Answers::Elsewhere;
            let note = "Not all of it fits here: open it to answer.";
            peek.lines.insert(0, note.into());
            lines = self.peek_lines(&peek, width);
        }
        let title = format!("{} · {}", peek.who.title, peek.who.provider);
        self.mode = Mode::Peek(peek);
        self.overlay(frame, &title, lines, 90);
    }

    fn peek_lines(&self, peek: &Peek, width: usize) -> Vec<Line<'static>> {
        let keys = &self.config.keys;
        let mut lines: Vec<Line> = peek
            .lines
            .iter()
            .map(|line| Line::raw(line.clone()))
            .collect();
        lines.extend(
            peek.call
                .iter()
                .flat_map(|call| approvals::rows(call, true, width)),
        );
        lines.push(Line::raw(""));
        match &peek.answers {
            Answers::Question { options, .. } => {
                for (i, option) in options.iter().take(9).enumerate() {
                    lines.push(Line::from(vec![
                        Span::styled(format!("{} ", i + 1), Style::default().fg(BLUE)),
                        Span::raw(option.clone()),
                    ]));
                }
            }
            Answers::Approval { .. } => {
                let plan = peek.call.as_ref().is_some_and(|call| call.plan.is_some());
                let (allow, deny) = match plan {
                    true => ("Approve", "Reject"),
                    false => ("Allow once", "Deny"),
                };
                for (key, answer) in [("1 ", allow), ("2 ", deny)] {
                    lines.push(Line::from(vec![
                        Span::styled(key, Style::default().fg(BLUE)),
                        Span::raw(answer),
                    ]));
                }
            }
            Answers::Elsewhere => lines.push(Line::styled(
                "Open it to answer.",
                Style::default().fg(MUTED),
            )),
        }
        lines.push(Line::raw(""));
        let legend = match &peek.answers {
            Answers::Question { options, .. } => {
                format!(
                    "1-{} answers · {} closes",
                    options.len().min(9),
                    keys.label(Action::Cancel)
                )
            }
            Answers::Approval { .. } => {
                format!("1-2 answer · {} closes", keys.label(Action::Cancel))
            }
            Answers::Elsewhere => format!("{} closes", keys.label(Action::Cancel)),
        };
        lines.push(Line::styled(legend, Style::default().fg(MUTED)));
        lines
    }

    /// Whether a tagged agent waits on an approval.
    pub(super) fn tagged_approvals(&self) -> bool {
        self.rows
            .iter()
            .filter(|row| self.tags.contains(&row.key))
            .any(|row| {
                row_agents(row, &self.panes, &self.unplaced)
                    .any(|agent| agent.state == State::Approval)
            })
    }

    /// `B`: allow the tagged agents' open approvals together, after asking.
    pub(super) fn approve_mode(&mut self, socket: &std::path::Path) {
        let mut seen = HashSet::new();
        let agents: Vec<Agent> = self
            .rows
            .iter()
            .filter(|row| self.tags.contains(&row.key))
            .flat_map(|row| row_agents(row, &self.panes, &self.unplaced).cloned())
            .filter(|agent| {
                agent.state == State::Approval && seen.insert((agent.provider.clone(), agent.pid))
            })
            .collect();
        if agents.is_empty() {
            self.error = "None of the selected agents waits on an approval; select them with the select key.".into();
            return;
        }
        let (mut pending, mut left, mut terminal) = (Vec::new(), Vec::new(), Vec::new());
        for agent in &agents {
            let who = self.who(agent);
            let title = who.title.clone();
            match read_pending(socket, who) {
                Ok(read) => {
                    pending.extend(read.said);
                    if read.unsaid {
                        left.push(title.clone());
                    }
                    if read.terminal {
                        terminal.push(title);
                    }
                }
                Err(error) => {
                    self.error = error;
                    return;
                }
            }
        }
        if pending.is_empty() {
            self.error = left_out(&left, &terminal).join(" ");
            return;
        }
        self.mode = Mode::Approve(Box::new(Approving {
            pending,
            left,
            terminal,
            read: false,
        }));
    }

    pub(super) fn approve_key(&mut self, key: KeyEvent, socket: &std::path::Path) {
        let Mode::Approve(approving) = &self.mode else {
            return;
        };
        let approving = approving.clone();
        match self.config.keys.action(key) {
            Some(Action::Cancel | Action::Quit) => self.mode = Mode::Normal,
            Some(Action::Confirm) if approving.read => {
                let mut allowed = 0;
                let mut refused = Vec::new();
                for item in &approving.pending {
                    match send_approval(socket, item, true) {
                        Ok(()) => allowed += 1,
                        Err(error) => refused.push(error),
                    }
                }
                self.tags.clear();
                self.mode = Mode::Normal;
                if refused.is_empty() {
                    self.notice = format!("Allowed {allowed} once.");
                } else {
                    self.error = format!("Allowed {allowed}; {}", refused.join(" "));
                }
            }
            _ => {}
        }
    }

    pub(super) fn draw_approve(&mut self, frame: &mut Frame) {
        let Mode::Approve(approving) = &self.mode else {
            return;
        };
        let mut approving = approving.clone();
        let mut lines = Vec::new();
        let muted = Style::default().fg(MUTED);
        for line in left_out(&approving.left, &approving.terminal) {
            lines.push(Line::styled(line, muted));
        }
        if !lines.is_empty() {
            lines.push(Line::raw(""));
        }
        for item in &approving.pending {
            lines.push(Line::styled(
                item.who.title.clone(),
                Style::default().fg(FG),
            ));
            lines.push(Line::styled(format!("  {}", item.line), muted));
        }
        lines.push(Line::raw(""));
        let keys = &self.config.keys;
        let (confirm, cancel) = (keys.label(Action::Confirm), keys.label(Action::Cancel));
        lines.push(Line::styled(
            format!("{confirm} allows each once · {cancel} cancels"),
            muted,
        ));
        approving.read = self.overlay_fits(frame.area(), &lines, 90);
        if !approving.read {
            lines.insert(
                0,
                Line::styled(
                    format!("Not all of them fit here: select fewer. {cancel} closes."),
                    Style::default().fg(FG),
                ),
            );
        }
        let title = if approving.pending.len() == 1 {
            "Allow 1 approval once".to_owned()
        } else {
            format!("Allow {} approvals once", approving.pending.len())
        };
        self.mode = Mode::Approve(approving);
        self.overlay(frame, &title, lines, 90);
    }
}

fn keys_label(app: &App, action: Action) -> String {
    app.config.keys.label(action)
}

/// The approvals `handle` has open, its subagents' too, oldest first.
fn open_approvals(socket: &std::path::Path, handle: &str) -> Result<Vec<Approval>, String> {
    let worker = crate::server::shared(socket).map_err(|error| format!("{error:#}"))?;
    let read = worker
        .request(&ReadAgentApproval { id: handle.into() })
        .map_err(|error| format!("{error:#}"))?;
    Ok(read.approvals)
}

/// Reads the open question (`asks` false) or approval of `who`: of several,
/// the oldest that can be answered here.
fn read_peek(socket: &std::path::Path, who: Who, asks: bool) -> Result<Peek, String> {
    let handle = App::handle_for(socket, &who)?;
    let worker = crate::server::shared(socket).map_err(|error| format!("{error:#}"))?;
    if asks {
        let open = open_approvals(socket, &handle)?;
        let here = open.iter().find(|open| !open.terminal);
        let Some(approval) = here.or(open.first()) else {
            return Ok(Peek {
                who,
                handle,
                lines: vec!["Its terminal holds the approval.".into()],
                call: None,
                answers: Answers::Elsewhere,
                read: false,
            });
        };
        let request = Request::of(approval);
        let mut lines = vec![match request.call.plan {
            Some(_) => "Approve its plan?".into(),
            None => format!("Approve {}?", request.call.tool),
        }];
        if let Some(more) = approvals::more_wait(open.iter().filter(|open| open.id != approval.id))
        {
            lines.push(more);
        }
        let answers = match &request.call.partial {
            _ if approval.terminal => Answers::Elsewhere,
            Some(partial) => {
                lines.push(partial.note.clone());
                Answers::Elsewhere
            }
            None => Answers::Approval {
                approval: request.id,
            },
        };
        return Ok(Peek {
            who,
            handle,
            lines,
            call: Some(request.call),
            answers,
            read: false,
        });
    }
    let read = worker
        .request(&ReadAgentQuestion { id: handle.clone() })
        .map_err(|error| format!("{error:#}"))?;
    let Some(question) = read.question else {
        return Ok(Peek {
            who,
            handle,
            lines: vec!["Its terminal holds the question.".into()],
            call: None,
            answers: Answers::Elsewhere,
            read: false,
        });
    };
    let lines: Vec<String> = question
        .questions
        .iter()
        .map(|item| item.question.clone())
        .collect();
    let answers = match question.questions.as_slice() {
        [item] if !item.multi && !item.options.is_empty() => Answers::Question {
            question: question.id.clone(),
            item: item.id.clone(),
            options: item
                .options
                .iter()
                .map(|option| option.label.clone())
                .collect(),
        },
        _ => Answers::Elsewhere,
    };
    Ok(Peek {
        who,
        handle,
        lines,
        call: None,
        answers,
        read: false,
    })
}

/// What to do about the approvals `B` can't allow, a line for each kind.
fn left_out(unsaid: &[String], terminal: &[String]) -> Vec<String> {
    let mut lines = Vec::new();
    if !unsaid.is_empty() {
        lines.push(format!(
            "Open {} to answer: one line can't say all of what is asked.",
            unsaid.join(", ")
        ));
    }
    lines.extend(
        terminal
            .iter()
            .map(|title| format!("Answer {title}'s in its terminal.")),
    );
    lines
}

/// An agent's open approvals as `B` takes them.
struct Read {
    /// To be allowed with others.
    said: Vec<Pending>,
    /// Another one is open that no line says all of.
    unsaid: bool,
    /// Another one is open that only its terminal answers.
    terminal: bool,
}

/// The approvals `who` waits on.
fn read_pending(socket: &std::path::Path, who: Who) -> Result<Read, String> {
    let handle = App::handle_for(socket, &who)?;
    let open = open_approvals(socket, &handle)?;
    if open.is_empty() {
        return Err(format!(
            "{} has no approval open that can be answered here.",
            who.title
        ));
    }
    let here: Vec<&Approval> = open.iter().filter(|open| !open.terminal).collect();
    let said: Vec<Pending> = here
        .iter()
        .copied()
        .map(Request::of)
        .filter_map(|request| {
            Some(Pending {
                who: who.clone(),
                handle: handle.clone(),
                approval: request.id,
                line: request.line?,
            })
        })
        .collect();
    Ok(Read {
        unsaid: said.len() < here.len(),
        terminal: here.len() < open.len(),
        said,
    })
}

/// Sends the `n`th answer of a peek, once; never again when unconfirmed.
fn send_answer(socket: &std::path::Path, peek: &Peek, n: usize) -> Result<String, String> {
    let unconfirmed = |error: anyhow::Error| {
        format!(
            "The worker did not confirm the answer, so it may have arrived; it was not sent again: {error:#}"
        )
    };
    let worker = crate::server::shared(socket).map_err(|error| format!("{error:#}"))?;
    match &peek.answers {
        Answers::Question {
            question,
            item,
            options,
        } => {
            let reply = worker
                .request(&AnswerAgentQuestion {
                    id: peek.handle.clone(),
                    question_id: question.clone(),
                    answers: vec![Answer {
                        id: item.clone(),
                        selected_options: vec![options[n].clone()],
                        custom_input: None,
                        note: None,
                    }],
                    cancel: false,
                })
                .map_err(unconfirmed)?;
            if reply.submitted {
                Ok(format!("Answered {}: {}.", peek.who.title, options[n]))
            } else {
                Err(format!(
                    "{} no longer asks that; nothing was sent.",
                    peek.who.title
                ))
            }
        }
        Answers::Approval { approval } => {
            let allow = n == 0;
            let item = Pending {
                who: peek.who.clone(),
                handle: peek.handle.clone(),
                approval: approval.clone(),
                line: String::new(),
            };
            send_approval(socket, &item, allow)?;
            let mut done = if allow {
                format!("Allowed once for {}.", peek.who.title)
            } else {
                format!("Denied for {}.", peek.who.title)
            };
            // Another is never shown under a key that may be pressed twice.
            let left = open_approvals(socket, &peek.handle).unwrap_or_default();
            let left = left.iter().filter(|open| open.id != *approval);
            if let Some(more) = approvals::more_wait(left) {
                done.push_str(&format!(" {more}"));
            }
            Ok(done)
        }
        Answers::Elsewhere => Err("Open it to answer.".into()),
    }
}

fn send_approval(socket: &std::path::Path, item: &Pending, allow: bool) -> Result<(), String> {
    let worker = crate::server::shared(socket).map_err(|error| format!("{error:#}"))?;
    let reply = worker
        .request(&AnswerAgentApproval {
            id: item.handle.clone(),
            approval_id: item.approval.clone(),
            allow,
            words: None,
            always: false,
        })
        .map_err(|error| {
            format!(
                "The worker did not confirm {}'s answer, so it may have arrived; it was not sent again: {error:#}",
                item.who.title
            )
        })?;
    if reply.answered {
        Ok(())
    } else {
        Err(format!(
            "{} no longer waits on that approval.",
            item.who.title
        ))
    }
}

impl App {
    fn handle_for(socket: &std::path::Path, who: &Who) -> Result<String, String> {
        let worker = crate::server::shared(socket).map_err(|error| format!("{error:#}"))?;
        worker
            .request(&ListAgents {})
            .map_err(|error| format!("{error:#}"))?
            .agents
            .into_iter()
            .find(|agent| match &who.process_key {
                Some(key) => &agent.process_key == key,
                None => {
                    agent.pid == who.pid
                        && agent.provider.as_str() == who.provider
                        && agent.sandbox.is_none()
                        && agent.worker.is_none()
                        && agent.shared.is_none()
                        && (agent.session_id.is_empty()
                            || who.session_id.is_empty()
                            || agent.session_id == who.session_id)
                }
            })
            .map(|agent| agent.id)
            .ok_or_else(|| format!("{} is gone.", who.title))
    }
}
