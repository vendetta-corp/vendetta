//! A group chat's own parts in the terminal: what a message's `.` offers on its asks, the dialog
//! of who is in the group (Alt+., Agents), and the one that makes a group (New agent's Type). What
//! each says and offers is the kit's (`vendetta_kit::group`).
use super::actions::{Act, Entry};
use super::cards::{CardHit, Choice};
use super::model::Model;
use super::{ChatView, Dialog, now_ms};
use crate::dialog::{self, BLUE, FG, MUTED, RED, SURFACE, YELLOW};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::style::Style;
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Paragraph, Wrap};
use serde_json::json;
use std::collections::HashMap;
use vendetta_app_wire::TopicGroup;
use vendetta_kit::group::{self, AskLine, GroupView, Invites, Joins};
use vendetta_kit::models::{Message, Topic};

/// A dialog's width where the screen has it.
const WIDTH: u16 = 76;

impl Model {
    /// The group the chat `topic` is, as it stands now; none for any other chat.
    pub(crate) fn group_view(&self, topic: &str) -> Option<GroupView> {
        let group = self.topic(topic)?.group_chat.as_ref()?;
        Some(group::view(group, now_ms()))
    }

    /// What each member that asks the owner something asks, by its own chat, oldest first: what
    /// can be answered from here.
    pub(super) fn member_cards(&self, asks: &[AskLine]) -> HashMap<String, Vec<Message>> {
        let state = &self.chat.state;
        let own = |topic: &String| {
            let chat = self
                .topic(topic)
                .filter(|chat| self.unreachable(chat).is_none())?;
            let topics = [(topic.clone(), chat.clone())].into();
            let messages = [(topic.clone(), state.messages.get(topic)?.clone())].into();
            let mut cards = vendetta_kit::command::open_cards(&topics, &messages, &[]);
            cards.sort_by_key(|card| card.ts);
            let shown = cards
                .iter()
                .filter_map(|card| self.chat.shown(Some(topic), &card.message));
            Some((topic.clone(), shown.collect()))
        };
        asks.iter()
            .filter_map(|ask| own(ask.card.as_ref()?))
            .collect()
    }

    /// Whether the chat on screen is a group in which one of `changed` asks the owner something.
    pub(super) fn shows_card_of(&self, changed: &dyn Fn(&str) -> bool) -> bool {
        let open = self.open.as_deref().and_then(|open| self.topic(open));
        open.and_then(|open| open.group_chat.as_ref())
            .is_some_and(|group| {
                let mut asking = (group.members.iter())
                    .filter(|it| matches!(it.waits_for.as_deref(), Some("question" | "approval")));
                asking.any(|it| it.topic.as_deref().is_some_and(changed))
            })
    }

    /// One change of a group, asked once: what it does shows in the group, and only a refusal is told.
    fn change_group(&mut self, topic: &str, action: &str, mut args: serde_json::Value) {
        args["topic"] = json!(topic);
        if !self.asked_agent(topic, action, &args) {
            self.agent_action(topic, action, args, Default::default());
        }
    }

    /// Asks whom the owner can add to a group; `invites` is empty until the answer.
    fn ask_invites(&mut self, topic: &str) {
        self.invites = None;
        self.read_invites(topic);
    }

    fn name_of(&self, topic: &str) -> String {
        match self.topic(topic) {
            Some(chat) if chat.master => "Master".to_owned(),
            Some(chat) => chat.title.clone(),
            None => String::new(),
        }
    }
}

impl ChatView {
    /// The open chat, when it is a group; none while All chats is read.
    pub(super) fn open_group(&self) -> Option<(&Topic, &TopicGroup)> {
        let topic = self.open().filter(|_| !self.model.log.shown)?;
        Some((topic, topic.group_chat.as_ref()?))
    }

    /// The member's ask whose card, or place for one, `id` names in the open group.
    fn carded(&self, id: &str) -> Option<AskLine> {
        let (topic, _) = self.open_group()?;
        let mut asks = self.model.group_view(&topic.id)?.asks.into_iter();
        asks.find(|ask| {
            let own = ask.card.as_deref();
            own == Some(id) || own.is_some_and(|own| self.model.chat.find(Some(own), id).is_some())
        })
    }

    /// A member's card shown in the open group.
    pub(super) fn member_card(&self, id: &str) -> Option<Message> {
        let own = self.carded(id)?.card?;
        self.model.chat.shown(Some(&own), id)
    }

    /// The newest message of the open group with an ask something can be done about: what `.` is
    /// for while none is selected.
    pub(super) fn asking_message(&self) -> Option<Message> {
        let (topic, _) = self.open_group()?;
        let asks = self.model.group_view(&topic.id)?.asks;
        let acts = |m: &&Message| {
            let n = m.in_group.as_ref().map(|it| it.n);
            (asks.iter()).any(|ask| Some(ask.row) == n && (ask.action.is_some() || ask.cancels))
        };
        self.held().iter().rev().find(acts).cloned()
    }

    /// What can be done in the open group about what `id` names, first in its menu.
    pub(super) fn group_entries(&self, id: &str, message: Option<&Message>) -> Vec<Entry> {
        let Some((topic, group)) = self.open_group() else {
            return Vec::new();
        };
        let open = |name: &str, own: &str| Entry {
            label: format!("Open {name}'s own chat"),
            act: Act::OpenChat(own.to_owned()),
        };
        if let Some(ask) = self.carded(id) {
            let own = ask.card.as_deref().unwrap_or_default();
            return vec![open(&ask.name, own)];
        }
        let Some(message) = message else {
            return Vec::new();
        };
        let asks = self.model.group_view(&topic.id).unwrap_or_default().asks;
        let n = message.in_group.as_ref().map(|it| it.n);
        let mut out = Vec::new();
        for ask in asks.iter().filter(|ask| Some(ask.row) == n) {
            let (row, no) = (ask.row, ask.member);
            if let Some(title) = &ask.title {
                out.push(Entry {
                    label: format!("{title} · {}", ask.name),
                    act: Act::AskAgain { row, no },
                });
            }
            if ask.cancels {
                out.push(Entry {
                    label: format!("Cancel · {}", ask.name),
                    act: Act::CancelAsk { row, no },
                });
            }
        }
        if let Some(writer) = group::writer(group, message)
            && let Some(own) = writer.topic.filter(|own| self.model.topic(own).is_some())
        {
            out.push(open(&writer.name, &own));
        }
        out
    }

    /// Asks a member again, lets it answer, or takes back what it was asked.
    pub(super) fn change_ask(&mut self, action: &str, row: u64, no: u32) {
        if let Some(topic) = self.model.open.clone() {
            self.model
                .change_group(&topic, action, json!({"row": row, "no": no}));
        }
    }

    /// A choice of a member's card that is answered in words is answered in its own chat, where
    /// the reply goes to it: that opens, at the card.
    pub(super) fn answers_elsewhere(&mut self, card: &CardHit, choice: &Choice) {
        let own = card
            .topic
            .clone()
            .filter(|_| choice.role.as_deref() == Some("reply"));
        if let Some(own) = own.filter(|own| self.model.open.as_ref() != Some(own))
            && self.open_group().is_some()
        {
            self.open_chat(&own);
        }
    }

    /// The dialog that makes a group of agents.
    pub(crate) fn new_group(&mut self) {
        self.dialog = Some(Dialog::NewGroup(NewGroup::default()));
    }

    /// Whether this server has group chats.
    pub(crate) fn has_groups(&self) -> bool {
        self.model.chat.state.features.groups
    }

    /// The answers to what makes a group: it opens, or the dialog says why not.
    pub(super) fn take_made_groups(&mut self) {
        for made in std::mem::take(&mut self.model.made_groups) {
            match (made, &mut self.dialog) {
                (Ok(topic), Some(Dialog::NewGroup(_))) => {
                    self.dialog = None;
                    self.model.toast = None;
                    self.model.wanted_topic = Some((topic, std::time::Instant::now()));
                    self.write_sought = true;
                    self.open_sought();
                }
                (Err(why), Some(Dialog::NewGroup(dialog))) => dialog.error = Some(why),
                (Err(why), _) => self.model.toast = Some((why, true)),
                (Ok(_), _) => {}
            }
        }
    }
}

/// Agents to pick from, narrowed by what is typed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Picker {
    query: String,
    at: usize,
}

impl Picker {
    fn rows(&self, model: &Model, group: Option<&TopicGroup>, picked: &[&str]) -> Vec<Joins> {
        let harnesses = crate::launch_options::harnesses();
        let topics = model.chat.state.topics.values();
        let mut rows = group::joins(topics, group, picked, &harnesses);
        let query = self.query.trim().to_lowercase();
        rows.retain(|row| {
            let says = format!(
                "{}\n{}",
                model.name_of(&row.topic),
                project(model, &row.topic)
            );
            says.to_lowercase().contains(&query)
        });
        rows
    }

    /// Moves in `count` rows, or narrows them.
    fn key(&mut self, key: KeyEvent, count: usize) {
        match key.code {
            KeyCode::Down => self.at = crate::select::down(self.at, count),
            KeyCode::Up => self.at = self.at.saturating_sub(1),
            _ => {
                if typed(&mut self.query, key) {
                    self.at = 0;
                }
            }
        }
    }

    /// `rows` as far as `height` shows them, the highlighted one among them. `lead` and `end` say
    /// more of a picked one.
    fn lines(
        &self,
        model: &Model,
        rows: &[Joins],
        lead: &dyn Fn(&str) -> &'static str,
        end: &dyn Fn(&str) -> Option<String>,
        (width, height): (usize, usize),
    ) -> Vec<Line<'static>> {
        if rows.is_empty() {
            let words = match self.query.trim() {
                "" => "There is no agent to add.",
                _ => "No agent matches.",
            };
            return vec![Line::styled(words, Style::default().fg(MUTED))];
        }
        let at = crate::select::within(self.at, rows.len());
        let first = (at + 1).saturating_sub(height.max(1));
        let shown = rows.iter().enumerate().skip(first).take(height.max(1));
        let line = |(index, row): (usize, &Joins)| {
            let on = index == at;
            let says = (end(&row.topic).or_else(|| row.why.clone()))
                .unwrap_or_else(|| project(model, &row.topic));
            let name = format!("{}{}", lead(&row.topic), model.name_of(&row.topic));
            named_line(&name, &says, row.why.is_none(), on, width)
        };
        shown.map(line).collect()
    }
}

impl Picker {
    /// The people for the group `topic`, narrowed; none until the answer is here, or why not.
    fn people(&self, model: &Model, topic: &str) -> Result<Vec<Invites>, String> {
        let people = match &model.invites {
            Some(answer) => answer.as_deref().map_err(String::clone)?,
            None => return Err("Reading who there is…".to_owned()),
        };
        let group = model.topic(topic).and_then(|it| it.group_chat.as_ref());
        let mut rows = group.map_or_else(Vec::new, |group| group::invites(group, people));
        let query = self.query.trim().to_lowercase();
        rows.retain(|row| row.name.to_lowercase().contains(&query));
        Ok(rows)
    }

    fn people_lines(
        &self,
        model: &Model,
        topic: &str,
        (width, height): (usize, usize),
    ) -> Vec<Line<'static>> {
        let muted = |words: String| vec![Line::styled(words, Style::default().fg(MUTED))];
        let rows = match self.people(model, topic) {
            Ok(rows) if rows.is_empty() && self.query.trim().is_empty() => {
                return muted(group::NO_PEOPLE.to_owned());
            }
            Ok(rows) if rows.is_empty() => return muted("Nobody matches.".to_owned()),
            Ok(rows) => rows,
            Err(why) => return muted(why),
        };
        let at = crate::select::within(self.at, rows.len());
        let first = (at + 1).saturating_sub(height.max(1));
        let shown = rows.iter().enumerate().skip(first).take(height.max(1));
        let line = |(index, row): (usize, &Invites)| {
            let says = row.why.as_deref().unwrap_or_default();
            named_line(&row.name, says, row.why.is_none(), index == at, width)
        };
        shown.map(line).collect()
    }
}

/// The project a chat is in, by its title.
fn project(model: &Model, topic: &str) -> String {
    let group = model.topic(topic).and_then(|chat| chat.group.as_ref());
    let group = group.and_then(|id| model.chat.state.groups.get(id));
    group.map(|group| group.title()).unwrap_or_default()
}

/// A row of a dialog: a name, and beside it what is said of it. The name gives way first.
fn named_line(name: &str, says: &str, free: bool, on: bool, width: usize) -> Line<'static> {
    let room = width.saturating_sub(1);
    let least = dialog::width(says).min(room / 2);
    let name = dialog::head(
        name,
        room.saturating_sub(if least > 0 { least + 2 } else { 0 }),
    );
    let left = room.saturating_sub(dialog::width(&name) + 2);
    let line = Line::from(vec![
        Span::styled(if on { "▌" } else { " " }, Style::default().fg(BLUE)),
        Span::styled(name, Style::default().fg(if free { FG } else { MUTED })),
        Span::styled(
            format!("  {}", dialog::head(says, left)),
            Style::default().fg(MUTED),
        ),
    ]);
    match on {
        true => line.style(Style::default().bg(SURFACE)),
        false => line,
    }
}

/// Types `key` into `text`; false when it types nothing.
fn typed(text: &mut String, key: KeyEvent) -> bool {
    match key.code {
        KeyCode::Backspace => drop(text.pop()),
        KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => text.clear(),
        KeyCode::Char(c) if crate::keys::plain(&key) => text.push(c),
        _ => return false,
    }
    true
}

/// Draws a dialog's words and, at its foot, its keys: as tall as both.
fn draw_lines(frame: &mut Frame, title: &str, lines: Vec<Line<'static>>, keys: &str, danger: bool) {
    let screen = frame.area();
    let width = dialog::width_for(screen.width, WIDTH);
    let words = Paragraph::new(Text::from(lines)).wrap(Wrap { trim: false });
    let keys = Paragraph::new(Line::styled(keys.to_owned(), Style::default().fg(MUTED)))
        .wrap(Wrap { trim: true });
    let inner = usize::from(width.saturating_sub(2)) as u16;
    let foot = keys.line_count(inner) as u16;
    let height = words.line_count(inner) as u16 + 1 + foot;
    let color = if danger { RED } else { dialog::SECONDARY };
    let area = dialog::modal_colored(frame, title, width, height + 2, color);
    let [words_at, _, keys_at] = ratatui::layout::Layout::vertical([
        ratatui::layout::Constraint::Min(1),
        ratatui::layout::Constraint::Length(1),
        ratatui::layout::Constraint::Length(foot),
    ])
    .areas(area);
    frame.render_widget(words, words_at);
    frame.render_widget(keys, keys_at);
}

/// The rows a dialog of [`draw_lines`] has for a list beside `others` lines of its own.
fn list_room(frame: &Frame, others: usize) -> (usize, usize) {
    let screen = frame.area();
    let width = usize::from(dialog::width_for(screen.width, WIDTH)).saturating_sub(4);
    // Its frame, the line over the keys, and three of keys.
    let height = usize::from(screen.height).saturating_sub(others + 6);
    (width, height.clamp(1, 12))
}

/// Who is in a group: what each agent is at, and stopping it; for the owner adding, naming and
/// taking out agents and people.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Agents {
    topic: String,
    at: usize,
    step: Step,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Step {
    List,
    Add(Picker),
    AddPerson(Picker),
    /// What the picked person gets to read is chosen, and what adding them means is said.
    Invite {
        person: String,
        name: String,
        all: bool,
    },
    Rename {
        no: u32,
        was: String,
        name: String,
    },
    Remove {
        who: Who,
    },
}

/// Someone of the list: its agents, then its people.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Who {
    no: u32,
    name: String,
    is_person: bool,
}

/// The one at the place `at` of the list.
fn who(view: &GroupView, at: usize) -> Option<Who> {
    let agents = view.members.iter().map(|it| (it.no, &it.name, false));
    let people = view.people.iter().map(|it| (it.no, &it.name, true));
    let (no, name, is_person) = agents.chain(people).nth(at)?;
    let name = name.clone();
    Some(Who {
        no,
        name,
        is_person,
    })
}

/// What a key asks of the view.
pub(super) enum Asked {
    Stay,
    Close,
    Open(String),
}

impl Agents {
    pub(super) fn new(topic: &str) -> Self {
        Self {
            topic: topic.to_owned(),
            at: 0,
            step: Step::List,
        }
    }

    pub(super) fn paste(&mut self, text: &str) {
        match &mut self.step {
            Step::Add(picker) | Step::AddPerson(picker) => picker.query.push_str(text),
            Step::Rename { name, .. } => name.push_str(text),
            Step::List | Step::Invite { .. } | Step::Remove { .. } => {}
        }
    }

    pub(super) fn key(&mut self, key: KeyEvent, model: &mut Model) -> Asked {
        let Some(view) = model.group_view(&self.topic) else {
            return Asked::Close;
        };
        if key.code == KeyCode::Esc {
            if self.step == Step::List {
                return Asked::Close;
            }
            self.step = Step::List;
            return Asked::Stay;
        }
        let topic = self.topic.clone();
        match &mut self.step {
            Step::List => return self.list_key(key, &view, model),
            Step::Add(picker) => {
                let group = model
                    .topic(&topic)
                    .and_then(|chat| chat.group_chat.as_ref());
                let rows = picker.rows(model, group, &[]);
                if key.code != KeyCode::Enter {
                    picker.key(key, rows.len());
                    return Asked::Stay;
                }
                match rows.get(crate::select::within(picker.at, rows.len())) {
                    Some(row) if row.why.is_none() => {
                        model.change_group(&topic, "group_add", json!({"agent": row.topic}));
                        self.step = Step::List;
                    }
                    _ => {}
                }
            }
            Step::AddPerson(picker) => {
                let rows = picker.people(model, &topic).unwrap_or_default();
                if key.code != KeyCode::Enter {
                    picker.key(key, rows.len());
                    return Asked::Stay;
                }
                let row = rows.get(crate::select::within(picker.at, rows.len()));
                if let Some(Invites { person, name, .. }) =
                    row.filter(|row| row.why.is_none()).cloned()
                {
                    let all = false;
                    self.step = Step::Invite { person, name, all };
                }
            }
            Step::Invite { person, all, .. } => match key.code {
                KeyCode::Enter => {
                    let args = json!({"person": person, "all": all});
                    model.change_group(&topic, "group_add_person", args);
                    self.step = Step::List;
                }
                KeyCode::Tab | KeyCode::Up | KeyCode::Down | KeyCode::Char(' ') => *all = !*all,
                _ => {}
            },
            Step::Rename { no, name, .. } => {
                if key.code != KeyCode::Enter {
                    typed(name, key);
                } else if !name.trim().is_empty() {
                    let args = json!({"no": no, "name": name.trim()});
                    model.change_group(&topic, "group_rename_member", args);
                    self.step = Step::List;
                }
            }
            Step::Remove { who } => {
                if matches!(key.code, KeyCode::Enter | KeyCode::Char('y')) {
                    model.change_group(&topic, "group_remove", json!({"no": who.no}));
                    self.step = Step::List;
                }
            }
        }
        Asked::Stay
    }

    fn list_key(&mut self, key: KeyEvent, view: &GroupView, model: &mut Model) -> Asked {
        let count = view.members.len() + view.people.len();
        self.at = crate::select::within(self.at, count);
        let member = view.members.get(self.at);
        let on = who(view, self.at).filter(|_| view.changes);
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => {
                self.at = crate::select::down(self.at, count);
            }
            KeyCode::Up | KeyCode::Char('k') => self.at = self.at.saturating_sub(1),
            KeyCode::Enter => {
                let own = member.and_then(|member| member.topic.clone());
                if let Some(own) = own.filter(|own| model.topic(own).is_some()) {
                    return Asked::Open(own);
                }
            }
            KeyCode::Char('x') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                if view.stops && !model.interrupting(&self.topic) {
                    model.interrupt(&self.topic);
                }
            }
            KeyCode::Char('a') if view.changes && view.full.is_none() => {
                self.step = Step::Add(Picker::default());
            }
            KeyCode::Char('p') if view.changes && view.full_of_people.is_none() => {
                model.ask_invites(&self.topic);
                self.step = Step::AddPerson(Picker::default());
            }
            KeyCode::Char('s') => {
                if let Some(member) = member.filter(|member| member.stops) {
                    model.change_group(&self.topic, "interrupt", json!({"no": member.no}));
                }
            }
            KeyCode::F(2) => {
                if let Some(Who { no, name, .. }) = on {
                    let was = name.clone();
                    self.step = Step::Rename { no, was, name };
                }
            }
            KeyCode::Delete => {
                if let Some(who) = on {
                    self.step = Step::Remove { who };
                }
            }
            _ => {}
        }
        Asked::Stay
    }

    pub(super) fn draw(&self, frame: &mut Frame, model: &Model) {
        let Some(view) = model.group_view(&self.topic) else {
            return;
        };
        let plain = |text: String| Line::styled(text, Style::default().fg(FG));
        match &self.step {
            Step::List => self.draw_list(frame, model, &view),
            Step::Add(picker) => {
                let group = model
                    .topic(&self.topic)
                    .and_then(|it| it.group_chat.as_ref());
                let rows = picker.rows(model, group, &[]);
                let room = list_room(frame, 4);
                let mut lines = vec![
                    Line::styled(group::ADDING, Style::default().fg(MUTED)),
                    plain(format!("Find: {}▏", picker.query)),
                    Line::default(),
                ];
                lines.extend(picker.lines(model, &rows, &|_| "", &|_| None, room));
                let keys = "↑↓ move · type to find · Enter add · Esc back";
                draw_lines(frame, "Add agent", lines, keys, false);
            }
            Step::AddPerson(picker) => {
                let mut lines = vec![plain(format!("Find: {}▏", picker.query)), Line::default()];
                lines.extend(picker.people_lines(model, &self.topic, list_room(frame, 2)));
                let keys = "↑↓ move · type to find · Enter choose · Esc back";
                draw_lines(frame, "Add person", lines, keys, false);
            }
            Step::Invite { name, all, .. } => {
                let choice = |is_all: bool, words: &str| {
                    let mark = if is_all == *all { "◉" } else { "○" };
                    plain(format!("{mark} {words}"))
                };
                let mut lines = vec![
                    choice(false, group::FROM_NOW),
                    choice(true, group::ALL),
                    Line::default(),
                ];
                let topic = model.topic(&self.topic);
                if let Some(of) = topic.and_then(|it| it.group_chat.as_ref()) {
                    lines.push(plain(group::adding_person(of, name, *all)));
                }
                let keys = "↑↓ what they read · Enter add · Esc back";
                draw_lines(frame, &format!("Add {name}"), lines, keys, false);
            }
            Step::Rename { was, name, .. } => {
                let lines = vec![
                    plain(format!("{name}▏")),
                    Line::default(),
                    Line::styled("Only this group calls it so.", Style::default().fg(MUTED)),
                ];
                draw_lines(
                    frame,
                    &format!("Rename {was}"),
                    lines,
                    "Enter save · Esc back",
                    false,
                );
            }
            Step::Remove { who } => {
                let says = match who.is_person {
                    true => "They can no longer read this group. What they wrote stays here.",
                    false => "What it wrote stays here, and it keeps its own chat.",
                };
                let title = format!("Remove {}?", who.name);
                let keys = "Enter or y remove · Esc back";
                draw_lines(frame, &title, vec![plain(says.to_owned())], keys, true);
            }
        }
    }

    fn draw_list(&self, frame: &mut Frame, model: &Model, view: &GroupView) {
        let (width, height) = list_room(frame, 6);
        let at = crate::select::within(self.at, view.members.len() + view.people.len());
        let mut lines: Vec<Line> = Vec::new();
        if let Some(note) = &view.note {
            lines.push(Line::styled(note.clone(), Style::default().fg(YELLOW)));
            lines.push(Line::default());
        }
        if view.members.is_empty() {
            let none = "No agent is in this group.";
            lines.push(Line::styled(none, Style::default().fg(MUTED)));
        }
        // Another's agents have no chat here to say anything of.
        let is_guest = (model
            .topic(&self.topic)
            .and_then(|it| it.group_chat.as_ref()))
        .is_some_and(|group| group.you != vendetta_app_wire::GROUP_OWNER);
        let agents = view.members.iter().map(|member| {
            let own = (member.topic.as_deref()).filter(|own| model.topic(own).is_some());
            // What it is at for the group, else which chat goes by another name here.
            let says = match own.map(|own| model.name_of(own)) {
                _ if !member.words.is_empty() => member.words.clone(),
                None if is_guest => String::new(),
                None => "Its chat is gone".to_owned(),
                Some(title) if title != member.name => title,
                Some(_) => String::new(),
            };
            (&member.name, says, own.is_some() || is_guest)
        });
        let people = view.people.iter().map(|person| {
            let says = match person.words.as_str() {
                "" => "Person",
                words => words,
            };
            (&person.name, says.to_owned(), true)
        });
        let first = (at + 1).saturating_sub(height);
        let rows = agents.chain(people).enumerate().skip(first).take(height);
        lines.extend(
            rows.map(|(index, (name, says, free))| {
                named_line(name, &says, free, index == at, width)
            }),
        );
        let full = [&view.full, &view.full_of_people];
        for full in full.into_iter().flatten().filter(|_| view.changes) {
            lines.push(Line::default());
            lines.push(Line::styled(format!("{full}."), Style::default().fg(MUTED)));
        }
        if let Some((toast, warning)) = &model.toast {
            let color = if *warning { RED } else { FG };
            lines.push(Line::default());
            lines.push(Line::styled(toast.clone(), Style::default().fg(color)));
        }
        let member = view.members.get(at);
        let mut keys = Vec::new();
        if member.is_some_and(|member| member.topic.is_some()) {
            keys.push("Enter open its chat");
        }
        if member.is_some_and(|member| member.stops) {
            keys.push("s stop it");
        }
        if view.stops {
            keys.push("Ctrl+X stop all");
        }
        if view.changes && view.full.is_none() {
            keys.push("a add agent");
        }
        if view.changes && view.full_of_people.is_none() {
            keys.push("p add person");
        }
        if view.changes && who(view, at).is_some() {
            keys.extend(["F2 rename", "Del remove"]);
        }
        keys.push("Esc close");
        draw_lines(frame, group::AGENTS, lines, &keys.join(" · "), false);
    }
}

/// Where the keys of [`NewGroup`] go.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Field {
    #[default]
    Agents,
    Title,
    /// What the group calls the picked agent at this place.
    Name(usize),
}

/// Makes a group: the agents picked for it, in order, what the group calls each, and its name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct NewGroup {
    title: String,
    /// Each picked chat, and the name typed for it.
    picked: Vec<(String, Option<String>)>,
    picker: Picker,
    field: Field,
    error: Option<String>,
}

impl NewGroup {
    fn topics(&self) -> Vec<&str> {
        self.picked
            .iter()
            .map(|(topic, _)| topic.as_str())
            .collect()
    }

    fn name(&self, at: usize, model: &Model) -> String {
        let (topic, name) = &self.picked[at];
        let name = name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty());
        name.map_or_else(|| model.name_of(topic), str::to_owned)
    }

    /// Its agents' names, which name it until the owner does.
    fn suggested(&self, model: &Model) -> String {
        let names = (0..self.picked.len()).map(|at| self.name(at, model));
        let names: Vec<String> = names.collect();
        group::title_of(&names.iter().map(String::as_str).collect::<Vec<_>>())
    }

    pub(super) fn paste(&mut self, text: &str) {
        match self.field {
            Field::Agents => self.picker.query.push_str(text),
            Field::Title => self.title.push_str(text),
            Field::Name(at) => self.picked[at].1.get_or_insert_default().push_str(text),
        }
    }

    /// A key; false once it closes.
    pub(super) fn key(&mut self, key: KeyEvent, model: &mut Model) -> bool {
        if key.code == KeyCode::Esc {
            let naming = matches!(self.field, Field::Name(_));
            self.field = Field::Agents;
            return naming;
        }
        if model.makes_group() {
            return true;
        }
        self.error = None;
        if let Field::Name(at) = self.field {
            if key.code == KeyCode::Enter {
                self.field = Field::Agents;
            } else {
                typed(self.picked[at].1.get_or_insert_default(), key);
            }
            return true;
        }
        match key.code {
            KeyCode::Enter => self.make(model),
            KeyCode::Tab | KeyCode::BackTab => {
                self.field = match self.field {
                    Field::Agents => Field::Title,
                    _ => Field::Agents,
                };
            }
            _ if self.field == Field::Title => {
                typed(&mut self.title, key);
            }
            _ => self.pick_key(key, model),
        }
        true
    }

    fn pick_key(&mut self, key: KeyEvent, model: &Model) {
        let rows = self.picker.rows(model, None, &self.topics());
        let row = rows.get(crate::select::within(self.picker.at, rows.len()));
        let place = row.and_then(|row| self.picked.iter().position(|(it, _)| *it == row.topic));
        match (key.code, place, row) {
            (KeyCode::Char(' '), Some(at), _) => drop(self.picked.remove(at)),
            (KeyCode::Char(' '), None, Some(row)) => {
                if row.why.is_none() {
                    self.picked.push((row.topic.clone(), None));
                }
            }
            (KeyCode::F(2), Some(at), _) => {
                self.picked[at].1 = Some(self.name(at, model));
                self.field = Field::Name(at);
            }
            (KeyCode::F(2), None, _) => {
                self.error = Some("Space picks it first.".into());
            }
            _ => self.picker.key(key, rows.len()),
        }
    }

    fn make(&mut self, model: &mut Model) {
        if self.picked.is_empty() {
            self.error = Some("Pick its agents with Space first.".into());
            return;
        }
        // One that can't join any more, such as a chat deleted meanwhile.
        let every = Picker::default().rows(model, None, &self.topics());
        let gone = (self.picked.iter()).find(|(it, _)| !every.iter().any(|row| row.topic == *it));
        if let Some((topic, _)) = gone.cloned() {
            self.picked.retain(|(it, _)| *it != topic);
            self.error = Some("The chat of an agent you picked is gone.".into());
            return;
        }
        let title = match self.title.trim() {
            "" => self.suggested(model),
            title => title.to_owned(),
        };
        let agents: Vec<_> = (self.picked.iter().enumerate())
            .map(|(at, (topic, _))| json!({"topic": topic, "name": self.name(at, model)}))
            .collect();
        let content = json!([title, agents]).to_string();
        let id = match model.group_ids.get(&content) {
            Some(id) => id.clone(),
            None => match vendetta_protocol_rt::random_id() {
                Ok(id) => id,
                Err(error) => {
                    self.error = Some(format!("Couldn't make the group: {error}"));
                    return;
                }
            },
        };
        model.group_ids.insert(content, id.clone());
        model.make_group(&id, &title, agents);
    }

    pub(super) fn draw(&self, frame: &mut Frame, model: &Model) {
        let rows = self.picker.rows(model, None, &self.topics());
        let others = 7 + usize::from(self.error.is_some()) * 2;
        let (width, height) = list_room(frame, others);
        let suggested = self.suggested(model);
        let hint = match suggested.as_str() {
            "" => "Named after its agents",
            names => names,
        };
        let fields = [
            dialog::Field::text("Name", &self.title).hint(hint),
            dialog::Field::text("Find", &self.picker.query),
        ];
        let focused = match self.field {
            Field::Title => Some(0),
            Field::Agents => Some(1),
            Field::Name(_) => None,
        };
        let mut lines = dialog::fields(&fields, focused, true, width as u16);
        lines.push(Line::default());
        lines.push(Line::styled(group::ADDING, Style::default().fg(MUTED)));
        lines.push(Line::default());
        let place = |topic: &str| self.picked.iter().position(|(it, _)| it == topic);
        let lead = |topic: &str| {
            if place(topic).is_some() {
                "[x] "
            } else {
                "[ ] "
            }
        };
        let end = |topic: &str| {
            let at = place(topic)?;
            let name = self.picked[at].1.as_ref()?;
            let typing = self.field == Field::Name(at);
            Some(format!("here: {name}{}", if typing { "▏" } else { "" }))
        };
        lines.extend(
            self.picker
                .lines(model, &rows, &lead, &end, (width, height)),
        );
        if let Some(error) = &self.error {
            lines.push(Line::default());
            lines.push(Line::styled(error.clone(), Style::default().fg(RED)));
        }
        let keys = match self.field {
            _ if model.makes_group() => "Making it…",
            Field::Name(_) => "Type what the group calls it · Enter keep · Esc back",
            Field::Title => "Tab its agents · Enter make it · Esc cancel",
            Field::Agents => {
                "↑↓ move · type to find · Space pick · F2 its name here · Tab the group's name · Enter make it · Esc cancel"
            }
        };
        draw_lines(frame, "New group", lines, keys, false);
    }
}

#[cfg(test)]
mod tests;
