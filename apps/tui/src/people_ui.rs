//! People: Everyone, your agents here, each person with their projects, and
//! the admin's own sandbox projects, each with its resolved Sharing list, from
//! the worker's `people_overview`. Actions (`actions.rs`) change them as the
//! apps' People and Sharing do.
use crate::{
    dialog::{self, BLUE, FG, GREEN, MUTED, RED, SURFACE, YELLOW},
    keys::{Action, Keys},
};
use crossterm::event::KeyEvent;
use ratatui::{
    prelude::*,
    widgets::{Paragraph, Wrap},
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};
use vendetta_app_wire::{
    AddressState, OverviewPerson, PeopleOverview, PersonStatus, SandboxProjectState, SharingItem,
    SharingSource, SharingState,
};
use vendetta_protocol::Topic;

mod actions;

/// What the background reader hands the screen.
#[derive(Debug)]
struct Loaded {
    overview: PeopleOverview,
    /// The admin's web address, for the footer.
    web: Option<String>,
    /// The MCP gateway is there: MCP servers are picked on its tools page.
    tools: bool,
    /// The Secrets page a plugin offers: its plugin and page.
    secrets: Option<(String, String)>,
}

/// What People takes from the plugins' contributions: whether the MCP
/// gateway is there, and the Secrets page.
fn contributed(listed: &Value) -> (bool, Option<(String, String)>) {
    let entries = listed["contributions"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let tools = entries
        .iter()
        .any(|c| c["plugin"] == "vendetta" && c["id"] == "mcp-gateway");
    let secrets = entries
        .iter()
        .find(|c| c["plugin"] == "vendetta" && c["id"] == "secrets")
        .and_then(|c| Some(("vendetta".to_owned(), c["on"]["page"].as_str()?.to_owned())));
    (tools, secrets)
}

/// One row of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Row {
    Heading(&'static str),
    Everyone,
    /// The admin's own agents here: their Claude login.
    Host,
    Person(usize),
    /// A person's own project, by the person's index and its name.
    PersonProject(usize, String),
    /// One of this person's own sandbox projects.
    Mine(String),
    /// On a person's worker: what the admin gives them.
    Admin,
    /// On a person's worker: one of their projects, with the admin's list for it.
    AdminProject(String),
}

impl Row {
    fn selectable(&self) -> bool {
        !matches!(self, Row::Heading(_))
    }
}

/// The rows the overview gives, in the order People shows them.
pub(crate) fn rows(overview: &PeopleOverview) -> Vec<Row> {
    let mut rows = Vec::new();
    if let Some(admin) = &overview.admin {
        rows.push(Row::Admin);
        let mut projects: Vec<&String> = admin.project_sharing.keys().collect();
        projects.sort();
        rows.extend(projects.into_iter().map(|p| Row::AdminProject(p.clone())));
    }
    if overview.everyone.is_some() {
        rows.push(Row::Everyone);
    }
    if overview.host.is_some() && overview.admin.is_none() {
        rows.push(Row::Host);
    }
    if !overview.people.is_empty() {
        rows.push(Row::Heading("People"));
    }
    for (index, person) in overview.people.iter().enumerate() {
        rows.push(Row::Person(index));
        if overview.admin.is_none() {
            rows.extend(
                person
                    .projects
                    .iter()
                    .filter(|project| project.owner == person.name)
                    .map(|project| Row::PersonProject(index, project.name.clone())),
            );
        }
    }
    let mine: Vec<&str> = overview
        .me
        .projects
        .iter()
        .filter(|project| project.sandbox)
        .map(|project| project.name.as_str())
        .collect();
    if overview.admin.is_none() && !mine.is_empty() {
        rows.push(Row::Heading("Your projects"));
        rows.extend(mine.into_iter().map(|name| Row::Mine(name.to_owned())));
    }
    rows
}

fn status_dot(person: &OverviewPerson) -> (&'static str, Color) {
    match person.status {
        PersonStatus::Online => ("●", GREEN),
        PersonStatus::Offline => ("○", MUTED),
        PersonStatus::SettingUp => ("◐", YELLOW),
        PersonStatus::Removing => ("◌", MUTED),
    }
}

/// What a person's row says under their name.
pub(crate) fn person_line(person: &OverviewPerson) -> String {
    if person
        .address
        .as_ref()
        .is_some_and(|address| address.state == AddressState::Fix)
    {
        return "Address not live yet".into();
    }
    match person.status {
        PersonStatus::SettingUp => match &person.setup {
            Some(setup) if setup.error.is_some() => "Setup failed".into(),
            _ => "Setting up".into(),
        },
        PersonStatus::Removing => "Being removed".into(),
        _ => person.line.clone().unwrap_or_default(),
    }
}

/// Where an item that is not set on this list comes from, as the apps say it.
pub(crate) fn from(item: &SharingItem, owner: Option<&str>) -> Option<String> {
    if item.here {
        return None;
    }
    Some(match item.sources.first() {
        Some(SharingSource::Everyone) => "From Everyone".into(),
        Some(SharingSource::Person) => format!("From {}", owner.unwrap_or("them")),
        Some(SharingSource::Project) | None => "From the project".into(),
    })
}

fn state_note(item: &SharingItem) -> Option<(String, Color)> {
    let note = match item.state {
        SharingState::Ok => None,
        SharingState::Own => Some(("their own wins".to_owned(), MUTED)),
        SharingState::Unavailable => Some(("unavailable".to_owned(), YELLOW)),
        SharingState::Gone => Some(("gone".to_owned(), RED)),
    };
    note.or_else(|| {
        (!item.restart.is_empty()).then(|| {
            (
                format!("Applies when {} restarts", item.restart.join(", ")),
                YELLOW,
            )
        })
    })
}

/// A Sharing list's lines: title, detail, and where it comes from.
fn sharing_lines(items: &[SharingItem], owner: Option<&str>) -> Vec<Line<'static>> {
    if items.is_empty() {
        return vec![Line::styled("Nothing shared", Style::default().fg(MUTED))];
    }
    let width = items
        .iter()
        .map(|item| dialog::width(&item.title))
        .max()
        .unwrap_or(0)
        .min(24);
    items
        .iter()
        .map(|item| {
            let source = from(item, owner);
            let dim = source.is_some();
            let mut spans = vec![
                Span::styled(
                    format!("{:<width$}  ", dialog::head(&item.title, width)),
                    Style::default().fg(if dim { MUTED } else { FG }),
                ),
                Span::styled(item.detail.clone(), Style::default().fg(MUTED)),
            ];
            if let Some(source) = source {
                spans.push(Span::styled(
                    format!("  · {source}"),
                    Style::default().fg(MUTED),
                ));
            }
            if let Some((note, color)) = state_note(item) {
                spans.push(Span::styled(
                    format!("  · {note}"),
                    Style::default().fg(color),
                ));
            }
            Line::from(spans)
        })
        .collect()
}

fn sandbox_project_state(state: SandboxProjectState) -> String {
    serde_json::to_value(state)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
        .replace('_', " ")
}

/// What the detail pane shows for a row.
pub(crate) fn detail(overview: &PeopleOverview, row: &Row) -> (String, Vec<Line<'static>>) {
    let mut lines = Vec::new();
    let sharing = |lines: &mut Vec<Line<'static>>, items: &[SharingItem], owner: Option<&str>| {
        lines.push(Line::default());
        lines.push(dialog::heading("Sharing"));
        lines.extend(sharing_lines(items, owner));
    };
    match row {
        Row::Heading(_) => (String::new(), lines),
        Row::Everyone => {
            let everyone = overview.everyone.as_ref();
            lines.push(Line::styled(
                "Every person, those added later too, and every sandbox project, yours included.",
                Style::default().fg(MUTED),
            ));
            sharing(
                &mut lines,
                everyone.map(|e| e.sharing.as_slice()).unwrap_or(&[]),
                None,
            );
            ("Everyone".into(), lines)
        }
        Row::Host => {
            lines.push(Line::styled(
                "Your own agents on this worker: where their Claude login comes from.",
                Style::default().fg(MUTED),
            ));
            sharing(
                &mut lines,
                overview
                    .host
                    .as_ref()
                    .map(|h| h.sharing.as_slice())
                    .unwrap_or(&[]),
                None,
            );
            ("Your agents here".into(), lines)
        }
        Row::Person(index) => {
            let person = &overview.people[*index];
            let label = 9;
            let status = match person.status {
                PersonStatus::Online => "Online",
                PersonStatus::Offline => "Offline",
                PersonStatus::SettingUp => "Setting up",
                PersonStatus::Removing => "Being removed",
            };
            lines.push(dialog::fact("Status", label, Line::raw(status)));
            if let Some(setup) = &person.setup {
                let step = setup.step.clone().unwrap_or_default();
                lines.push(dialog::fact("Step", label, Line::raw(step)));
                if let Some(error) = &setup.error {
                    lines.push(dialog::fact(
                        "Error",
                        label,
                        Line::styled(error.clone(), Style::default().fg(RED)),
                    ));
                }
            }
            if let Some(address) = &person.address {
                let value = match address.state {
                    AddressState::Fix => Line::from(vec![
                        Span::raw(address.url.clone()),
                        Span::styled("  · not live yet", Style::default().fg(YELLOW)),
                    ]),
                    AddressState::Offline => Line::from(vec![
                        Span::raw(address.url.clone()),
                        Span::styled("  · offline", Style::default().fg(MUTED)),
                    ]),
                    AddressState::Live => Line::raw(address.url.clone()),
                };
                lines.push(dialog::fact("Address", label, value));
            }
            if let Some(fix) = &person.fix {
                lines.push(Line::default());
                lines.push(Line::styled(fix.title.clone(), Style::default().fg(YELLOW)));
                for step in &fix.steps {
                    let mut spans = vec![Span::raw(format!("· {}", step.label))];
                    if let Some(detail) = &step.detail {
                        spans.push(Span::styled(
                            format!(": {detail}"),
                            Style::default().fg(MUTED),
                        ));
                    }
                    lines.push(Line::from(spans));
                    if let Some(url) = &step.url {
                        lines.push(Line::styled(format!("  {url}"), Style::default().fg(BLUE)));
                    }
                }
                if let Some(note) = &fix.note {
                    lines.push(Line::styled(note.clone(), Style::default().fg(MUTED)));
                }
                lines.push(Line::default());
            }
            if let Some(account) = &person.account {
                lines.push(dialog::fact("Account", label, Line::raw(account.clone())));
            }
            if let Some(master) = person.master {
                lines.push(dialog::fact(
                    "Master",
                    label,
                    Line::raw(if master { "Their own" } else { "None" }),
                ));
            }
            if person.outdated == Some(true) {
                lines.push(dialog::fact(
                    "Build",
                    label,
                    Line::styled("Older than yours: Update", Style::default().fg(YELLOW)),
                ));
            }
            let theirs: Vec<String> = person
                .projects
                .iter()
                .filter(|project| project.owner == person.name)
                .map(|project| {
                    let shared = if project.shared_with_me == Some(true) {
                        ", shared with you"
                    } else {
                        ""
                    };
                    format!(
                        "{} ({}{shared})",
                        project.name,
                        sandbox_project_state(project.state)
                    )
                })
                .collect();
            if !theirs.is_empty() {
                lines.push(dialog::fact(
                    "Projects",
                    label,
                    Line::raw(theirs.join(" · ")),
                ));
            }
            let given: Vec<&str> = person
                .projects
                .iter()
                .filter(|project| project.owner == "me")
                .map(|project| project.name.as_str())
                .collect();
            if !given.is_empty() {
                lines.push(dialog::fact(
                    "You share",
                    label,
                    Line::raw(given.join(" · ")),
                ));
            }
            if let Some(items) = &person.sharing {
                sharing(&mut lines, items, Some(&person.display_name));
            }
            (person.display_name.clone(), lines)
        }
        Row::PersonProject(index, name) => {
            let person = &overview.people[*index];
            if let Some(project) = person.projects.iter().find(|p| &p.name == name) {
                let mut state = sandbox_project_state(project.state);
                if project.shared_with_me == Some(true) {
                    state.push_str(" · shared with you");
                }
                lines.push(Line::styled(state, Style::default().fg(MUTED)));
            }
            let items = person
                .project_sharing
                .as_ref()
                .and_then(|lists| lists.get(name))
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            sharing(&mut lines, items, Some(&person.display_name));
            (format!("{} · {name}", person.display_name), lines)
        }
        Row::Mine(name) => {
            if let Some(project) = overview.me.projects.iter().find(|p| &p.name == name) {
                let mut state = project.state.map(sandbox_project_state).unwrap_or_default();
                if !project.shared_with.is_empty() {
                    let with: Vec<&str> = project
                        .shared_with
                        .iter()
                        .map(|w| w.display_name.as_str())
                        .collect();
                    state.push_str(&format!(" · shared with {}", with.join(", ")));
                }
                lines.push(Line::styled(state, Style::default().fg(MUTED)));
            }
            let items = overview
                .projects
                .get(name)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            sharing(&mut lines, items, None);
            (name.clone(), lines)
        }
        Row::Admin => {
            let admin = overview.admin.as_ref();
            let name = admin.map(|a| a.display_name.clone()).unwrap_or_default();
            lines.push(Line::styled(
                format!("What {name} gives you, on every project of yours."),
                Style::default().fg(MUTED),
            ));
            sharing(
                &mut lines,
                admin.map(|a| a.sharing.as_slice()).unwrap_or(&[]),
                Some(&name),
            );
            (format!("From {name}"), lines)
        }
        Row::AdminProject(project) => {
            let admin = overview.admin.as_ref();
            let name = admin.map(|a| a.display_name.clone()).unwrap_or_default();
            let items = admin
                .and_then(|a| a.project_sharing.get(project))
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            sharing(&mut lines, items, Some(&name));
            (format!("{project} · from {name}"), lines)
        }
    }
}

/// Reads the overview, then again on each change, until the screen closes.
fn reader(socket: PathBuf, sender: mpsc::Sender<Result<Loaded, String>>, stop: Arc<AtomicBool>) {
    let topics = [
        Topic::People,
        Topic::Shares,
        Topic::Sharing,
        Topic::Jobs,
        Topic::Sandboxes,
    ];
    while !stop.load(Ordering::Relaxed) {
        let watched = crate::server::watch(&socket, &topics);
        let read = || -> Result<Loaded, String> {
            let server = crate::server::dedicated(&socket).map_err(|e| format!("{e:#}"))?;
            let value = server
                .call("people_overview", json!({}))
                .map_err(|e| format!("{e:#}"))?;
            let overview = serde_json::from_value(value).map_err(|e| format!("{e:#}"))?;
            let web = server
                .call("app_address", json!({}))
                .ok()
                .and_then(|address| address["url"].as_str().map(str::to_owned));
            let (tools, secrets) = server
                .call("ui_contributions", json!({}))
                .map(|listed| contributed(&listed))
                .unwrap_or_default();
            Ok(Loaded {
                overview,
                web,
                tools,
                secrets,
            })
        };
        if sender.send(read()).is_err() {
            return;
        }
        let Ok(watched) = watched else {
            std::thread::sleep(Duration::from_secs(2));
            continue;
        };
        // Reread on a change; a lost connection reconnects.
        loop {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            match watched.next_event(Duration::from_millis(500)) {
                Ok(Some(_)) => break,
                Ok(None) => {}
                Err(_) => {
                    std::thread::sleep(Duration::from_secs(1));
                    break;
                }
            }
        }
    }
}

pub(crate) struct Screen {
    loaded: Option<Loaded>,
    error: Option<String>,
    receiver: Option<mpsc::Receiver<Result<Loaded, String>>>,
    stop: Arc<AtomicBool>,
    selected: usize,
    scroll: u16,
    /// `?`: the keys, over the screen.
    help: bool,
    acting: actions::Acting,
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Screen {
    pub(crate) fn new(socket: &Path) -> Self {
        let (sender, receiver) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let socket = socket.to_owned();
        let socket_path = socket.clone();
        let stopping = stop.clone();
        std::thread::spawn(move || reader(socket, sender, stopping));
        Self {
            loaded: None,
            error: None,
            receiver: Some(receiver),
            stop,
            selected: 0,
            scroll: 0,
            help: false,
            acting: actions::Acting::new(Some(socket_path)),
        }
    }

    #[cfg(test)]
    fn with(overview: PeopleOverview, web: Option<&str>) -> Self {
        let mut screen = Self {
            loaded: None,
            error: None,
            receiver: None,
            stop: Arc::new(AtomicBool::new(false)),
            selected: 0,
            scroll: 0,
            help: false,
            acting: actions::Acting::new(None),
        };
        screen.take(Loaded {
            overview,
            web: web.map(str::to_owned),
            tools: false,
            secrets: None,
        });
        screen
    }

    fn rows(&self) -> Vec<Row> {
        self.loaded
            .as_ref()
            .map(|loaded| rows(&loaded.overview))
            .unwrap_or_default()
    }

    fn take(&mut self, loaded: Loaded) {
        let before = self.rows().get(self.selected).cloned();
        self.acting.tools = loaded.tools;
        self.acting.secrets = loaded.secrets.clone();
        self.acting.follow(&loaded.overview);
        self.loaded = Some(loaded);
        self.error = None;
        let rows = self.rows();
        self.selected = before
            .and_then(|row| rows.iter().position(|r| *r == row))
            .or_else(|| rows.iter().position(Row::selectable))
            .unwrap_or(0);
    }

    fn step(&mut self, by: isize) {
        let rows = self.rows();
        let mut index = self.selected as isize;
        loop {
            index += by;
            if index < 0 || index as usize >= rows.len() {
                return;
            }
            if rows[index as usize].selectable() {
                self.selected = index as usize;
                self.scroll = 0;
                return;
            }
        }
    }

    fn draw_list(&self, frame: &mut Frame, area: Rect, overview: &PeopleOverview) {
        let rows = rows(overview);
        let width = area.width as usize;
        let lines: Vec<Line> = rows
            .iter()
            .enumerate()
            .map(|(index, row)| {
                let selected = index == self.selected;
                let marker = if selected { "› " } else { "  " };
                let base = if selected {
                    Style::default().bg(SURFACE)
                } else {
                    Style::default()
                };
                let (spans, subtitle): (Vec<Span>, Option<String>) = match row {
                    Row::Heading(text) => {
                        return Line::from(vec![
                            Span::raw("  "),
                            dialog::heading(text).spans[0].clone(),
                        ]);
                    }
                    Row::Everyone => (
                        vec![Span::styled("Everyone", Style::default().fg(FG).bold())],
                        overview.everyone.as_ref().map(|e| e.line.clone()),
                    ),
                    Row::Host => (
                        vec![Span::styled(
                            "Your agents here",
                            Style::default().fg(FG).bold(),
                        )],
                        None,
                    ),
                    Row::Person(index) => {
                        let person = &overview.people[*index];
                        let (dot, color) = status_dot(person);
                        (
                            vec![
                                Span::styled(format!("{dot} "), Style::default().fg(color)),
                                Span::styled(
                                    person.display_name.clone(),
                                    Style::default().fg(FG).bold(),
                                ),
                            ],
                            Some(person_line(person)),
                        )
                    }
                    Row::PersonProject(_, name) | Row::Mine(name) | Row::AdminProject(name) => {
                        (vec![Span::raw(format!("    {name}"))], None)
                    }
                    Row::Admin => {
                        let name = overview
                            .admin
                            .as_ref()
                            .map(|a| a.display_name.clone())
                            .unwrap_or_default();
                        (
                            vec![Span::styled(
                                format!("From {name}"),
                                Style::default().fg(FG).bold(),
                            )],
                            None,
                        )
                    }
                };
                let mut line = vec![Span::raw(marker)];
                line.extend(spans);
                if let Some(subtitle) = subtitle.filter(|s| !s.is_empty()) {
                    let used: usize = line.iter().map(|s| dialog::width(&s.content)).sum();
                    let room = width.saturating_sub(used + 2);
                    line.push(Span::styled(
                        format!("  {}", dialog::head(&subtitle, room)),
                        Style::default().fg(MUTED),
                    ));
                }
                Line::from(line).style(base)
            })
            .collect();
        let height = area.height as usize;
        let top = self.selected.saturating_sub(height.saturating_sub(1));
        frame.render_widget(
            Paragraph::new(lines.into_iter().skip(top).collect::<Vec<_>>()),
            area,
        );
    }

    fn draw_screen(&self, frame: &mut Frame, keys: &Keys) {
        let area = frame.area();
        let inner = dialog::modal(frame, "People", area.width, area.height);
        let regions = Layout::vertical([
            Constraint::Min(1),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .split(inner);
        let footer = |frame: &mut Frame, web: Option<&str>| {
            let (text, tone) = match (&self.acting.notice, web) {
                (Some((text, true)), _) => (text.clone(), dialog::Tone::Bad),
                (Some((text, false)), _) => (text.clone(), dialog::Tone::Good),
                (None, _) if self.acting.busy() => ("Working…".into(), dialog::Tone::Info),
                (None, Some(url)) => (format!("Also in the app: {url}"), dialog::Tone::Info),
                (None, None) => (String::new(), dialog::Tone::Info),
            };
            frame.render_widget(dialog::status(&text, tone), regions[1]);
            frame.render_widget(
                Paragraph::new(dialog::action_hints(
                    keys,
                    &[
                        (Action::Down, "move"),
                        (Action::Actions, "actions"),
                        (Action::Help, "keys"),
                        (Action::Cancel, "close"),
                    ],
                )),
                regions[2],
            );
        };
        let Some(loaded) = &self.loaded else {
            let (text, tone) = match &self.error {
                Some(error) => (
                    format!("People are unavailable: {error}"),
                    dialog::Tone::Bad,
                ),
                None => ("Reading people…".into(), dialog::Tone::Info),
            };
            frame.render_widget(dialog::status(&text, tone), regions[0]);
            footer(frame, None);
            return;
        };
        let overview = &loaded.overview;
        let wide = regions[0].width >= 90;
        let panes = if wide {
            Layout::horizontal([Constraint::Percentage(40), Constraint::Percentage(60)])
                .spacing(2)
                .split(regions[0])
        } else {
            Layout::vertical([Constraint::Percentage(45), Constraint::Percentage(55)])
                .spacing(1)
                .split(regions[0])
        };
        if rows(overview).is_empty() {
            frame.render_widget(
                dialog::status("No people yet. Add one in the app.", dialog::Tone::Info),
                panes[0],
            );
        } else {
            self.draw_list(frame, panes[0], overview);
        }
        if let Some(row) = rows(overview).get(self.selected) {
            let (title, mut lines) = detail(overview, row);
            lines.insert(0, Line::styled(title, Style::default().fg(BLUE).bold()));
            frame.render_widget(
                Paragraph::new(lines)
                    .wrap(Wrap { trim: false })
                    .scroll((self.scroll, 0)),
                panes[1],
            );
        }
        if let Some(error) = &self.error {
            frame.render_widget(
                dialog::status(&format!("Not current: {error}"), dialog::Tone::Warn),
                regions[1],
            );
            frame.render_widget(
                Paragraph::new(dialog::action_hints(keys, &[(Action::Cancel, "close")])),
                regions[2],
            );
        } else {
            footer(frame, loaded.web.as_deref());
        }
    }
}

impl crate::ui::Screen for Screen {
    fn poll(&mut self) {
        let Some(receiver) = &self.receiver else {
            return;
        };
        let mut latest = None;
        while let Ok(read) = receiver.try_recv() {
            latest = Some(read);
        }
        match latest {
            Some(Ok(loaded)) => self.take(loaded),
            Some(Err(error)) => self.error = Some(error),
            None => {}
        }
        self.acting.poll();
    }

    fn busy(&self) -> bool {
        self.acting.busy()
    }

    fn key(
        &mut self,
        key: KeyEvent,
        context: &crate::ui::ScreenContext,
        _hosts: &crate::terminal::Terminals,
    ) -> crate::ui::Keyed {
        let action = context.keys.action(key);
        if self.acting.open() {
            let row = self.rows().get(self.selected).cloned();
            let overview = self.loaded.as_ref().map(|l| &l.overview);
            self.acting.key(key, context.keys, overview, row.as_ref());
            if let Some((plugin, page)) = self.acting.page.take() {
                return crate::ui::Keyed::Page { plugin, page };
            }
            return crate::ui::Keyed::Stay;
        }
        if !self.help && context.keys.page_action(key) == Some(Action::Actions) {
            self.acting.notice = None;
            if let (Some(loaded), Some(row)) =
                (&self.loaded, self.rows().get(self.selected).cloned())
            {
                self.acting.open_menu(&loaded.overview, &row);
            }
            return crate::ui::Keyed::Stay;
        }
        if self.help {
            if matches!(action, Some(Action::Help | Action::Cancel | Action::Quit)) {
                self.help = false;
            }
            return crate::ui::Keyed::Stay;
        }
        match action {
            Some(Action::Abort) => crate::ui::Keyed::Quit,
            Some(Action::Cancel | Action::Quit | Action::People) => crate::ui::Keyed::Close,
            Some(Action::Help) => {
                self.help = true;
                crate::ui::Keyed::Stay
            }
            Some(Action::Down) => {
                self.step(1);
                crate::ui::Keyed::Stay
            }
            Some(Action::Up) => {
                self.step(-1);
                crate::ui::Keyed::Stay
            }
            Some(Action::First) => {
                if let Some(first) = self.rows().iter().position(Row::selectable) {
                    self.selected = first;
                    self.scroll = 0;
                }
                crate::ui::Keyed::Stay
            }
            Some(Action::Last) => {
                let rows = self.rows();
                if let Some(last) = rows.iter().rposition(Row::selectable) {
                    self.selected = last;
                    self.scroll = 0;
                }
                crate::ui::Keyed::Stay
            }
            Some(Action::PageDown | Action::PreviewDown) => {
                self.scroll = self.scroll.saturating_add(5);
                crate::ui::Keyed::Stay
            }
            Some(Action::PageUp | Action::PreviewUp) => {
                self.scroll = self.scroll.saturating_sub(5);
                crate::ui::Keyed::Stay
            }
            _ => crate::ui::Keyed::Stay,
        }
    }

    fn paste(&mut self, _text: &str) {}

    fn draw(&self, frame: &mut Frame, context: &crate::ui::ScreenContext) {
        self.draw_screen(frame, context.keys);
        self.acting.draw(frame, context.keys);
        if self.help {
            let keys = context.keys;
            let rows = [
                (keys.pair(Action::Up, Action::Down), "Move"),
                (keys.pair(Action::First, Action::Last), "First / last"),
                (
                    keys.label(Action::Actions),
                    "The selected row's actions: add, connect, rename, remove, share, sharing",
                ),
                (
                    keys.pair(Action::PageUp, Action::PageDown),
                    "Scroll the details",
                ),
                (keys.label(Action::Help), "Keys / return"),
                (keys.label(Action::Cancel), "Close"),
            ]
            .map(|(key, does)| (key, does.to_owned()));
            dialog::keys_overlay(frame, "People keys", &rows, "");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyCode;
    use vendetta_app_wire::SharingKind;

    fn fixture() -> serde_json::Value {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/kit/people_overview.json"
        );
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn people_reads_again_on_each_change_the_worker_sends() {
        let folder = crate::test_support::tempdir().unwrap();
        let socket = folder.path().join("tmux");
        let worker = crate::server::fake::Worker::serve(&socket);
        worker.reply("people_overview", fixture()["overview"].clone());
        let (sender, receiver) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let reading = {
            let stop = stop.clone();
            std::thread::spawn(move || reader(socket, sender, stop))
        };
        let wait = || receiver.recv_timeout(Duration::from_secs(10)).unwrap();
        if let Err(error) = wait() {
            panic!("{error}");
        }
        // Subscribed before the first read: a change since then is read.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while worker.calls_of("people_overview").len() < 2 {
            assert!(std::time::Instant::now() < deadline, "no reread");
            worker.emit(Topic::People, vendetta_protocol::Event::People);
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(wait().is_ok());
        // A change it does not watch reads nothing.
        std::thread::sleep(Duration::from_millis(600));
        while receiver.try_recv().is_ok() {}
        let before = worker.calls_of("people_overview").len();
        worker.emit(Topic::Tasks, vendetta_protocol::Event::Tasks);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(worker.calls_of("people_overview").len(), before);
        stop.store(true, Ordering::Relaxed);
        reading.join().unwrap();
    }

    #[test]
    fn a_opens_the_selected_rows_actions_and_esc_closes_them() {
        use crate::ui::Screen as _;
        let mut screen = Screen::with(overview(), None);
        let keys = Keys::default();
        let hub = crate::tasks_ui::Hub::default();
        let context = crate::ui::ScreenContext {
            keys: &keys,
            hub: &hub,
            schedules: &[],
            runs: &[],
            scheduler_running: false,
        };
        let terminals = crate::terminal::tests::terminals("/unused".into());
        let key = |code| KeyEvent::new(code, crossterm::event::KeyModifiers::empty());
        screen.selected = screen
            .rows()
            .iter()
            .position(|r| *r == Row::Person(0))
            .unwrap();
        screen.key(key(KeyCode::Char('a')), &context, &terminals);
        assert!(screen.acting.open());
        let text =
            crate::test_support::rows(120, 40, |frame| screen.draw(frame, &context)).concat();
        assert!(
            text.contains("Connect a device") && text.contains("Remove Ana"),
            "{text}"
        );
        // Esc closes the menu, not the screen.
        assert!(matches!(
            screen.key(key(KeyCode::Esc), &context, &terminals),
            crate::ui::Keyed::Stay
        ));
        assert!(!screen.acting.open());
    }

    #[test]
    fn question_mark_lists_the_keys_and_esc_closes_them_first() {
        use crate::ui::Screen as _;
        let mut screen = Screen::with(overview(), None);
        let keys = Keys::default();
        let hub = crate::tasks_ui::Hub::default();
        let context = crate::ui::ScreenContext {
            keys: &keys,
            hub: &hub,
            schedules: &[],
            runs: &[],
            scheduler_running: false,
        };
        let terminals = crate::terminal::tests::terminals("/unused".into());
        let key = |code| KeyEvent::new(code, crossterm::event::KeyModifiers::empty());
        let drawn = |screen: &Screen| {
            crate::test_support::screen(120, 40, |frame| screen.draw(frame, &context))
        };
        assert!(drawn(&screen).contains("?\u{a0}keys"));
        assert_eq!(
            screen.key(key(KeyCode::Char('?')), &context, &terminals),
            crate::ui::Keyed::Stay
        );
        assert!(drawn(&screen).contains("People keys"));
        assert_eq!(
            screen.key(key(KeyCode::Esc), &context, &terminals),
            crate::ui::Keyed::Stay
        );
        assert!(!drawn(&screen).contains("People keys"));
        assert_eq!(
            screen.key(key(KeyCode::Esc), &context, &terminals),
            crate::ui::Keyed::Close
        );
    }

    fn overview() -> PeopleOverview {
        serde_json::from_value(fixture()["overview"].clone()).unwrap()
    }

    fn person_view() -> PeopleOverview {
        serde_json::from_value(fixture()["person_view"].clone()).unwrap()
    }

    fn rendered(screen: &Screen, width: u16, height: u16) -> String {
        crate::test_support::screen(width, height, |frame| {
            screen.draw_screen(frame, &Keys::default())
        })
    }

    #[test]
    fn rows_list_everyone_then_people_with_their_projects_then_mine() {
        let overview = overview();
        let rows = rows(&overview);
        assert_eq!(rows[0], Row::Everyone);
        assert_eq!(rows[1], Row::Host);
        assert_eq!(rows[2], Row::Heading("People"));
        assert_eq!(rows[3], Row::Person(0));
        // Ana's own projects only, never one of mine shared with her.
        assert_eq!(rows[4], Row::PersonProject(0, "pinebox".into()));
        assert_eq!(rows[5], Row::PersonProject(0, "groceries".into()));
        assert!(!rows.contains(&Row::PersonProject(0, "vendetta".into())));
        let mine = rows
            .iter()
            .position(|r| *r == Row::Heading("Your projects"))
            .unwrap();
        assert!(matches!(&rows[mine + 1], Row::Mine(_)));
        // Host projects are no sharing target.
        assert!(!rows.contains(&Row::Mine("dotfiles".into())), "{rows:?}");
    }

    #[test]
    fn a_person_needing_a_fix_or_setting_up_says_so_in_one_line() {
        let overview = overview();
        let by = |name: &str| overview.people.iter().find(|p| p.name == name).unwrap();
        assert_eq!(person_line(by("ana")), by("ana").line.clone().unwrap());
        assert_eq!(person_line(by("boris")), "Address not live yet");
        assert_eq!(person_line(by("dana")), "Setting up");
    }

    #[test]
    fn items_from_a_wider_list_name_where_they_come_from() {
        let overview = overview();
        let ana = &overview.people[0];
        let sharing = ana.sharing.as_ref().unwrap();
        let everyone = sharing
            .iter()
            .find(|item| item.sources.first() == Some(&SharingSource::Everyone) && !item.here)
            .expect("an item from Everyone on Ana's list");
        assert_eq!(
            from(everyone, Some("Ana")).as_deref(),
            Some("From Everyone")
        );
        let own = sharing.iter().find(|item| item.here).unwrap();
        assert_eq!(from(own, Some("Ana")), None);
        let pinebox = &ana.project_sharing.as_ref().unwrap()["pinebox"];
        let claude = pinebox
            .iter()
            .find(|item| item.kind == SharingKind::Claude)
            .unwrap();
        assert_eq!(from(claude, Some("Ana")).as_deref(), Some("From Ana"));
    }

    #[test]
    fn the_screen_shows_the_list_the_selection_and_where_to_change_it() {
        let mut screen = Screen::with(overview(), Some("https://vendetta.example.ts.net/"));
        let text = rendered(&screen, 140, 40);
        assert!(text.contains("Everyone"), "{text}");
        assert!(text.contains("● Ana"), "{text}");
        assert!(text.contains("Address not live yet"), "{text}");
        assert!(
            text.contains("Also in the app: https://vendetta.example.ts.net/"),
            "{text}"
        );
        // Down from Everyone: your agents here, then past the heading to
        // Ana, whose list shows.
        screen.step(1);
        assert_eq!(screen.rows()[screen.selected], Row::Host);
        assert!(rendered(&screen, 140, 40).contains("Claude login"));
        screen.step(1);
        assert_eq!(screen.rows()[screen.selected], Row::Person(0));
        let text = rendered(&screen, 140, 40);
        assert!(
            text.contains("https://vendetta-ana.example.ts.net/"),
            "{text}"
        );
        // Claude's line says whose login it is.
        assert!(text.contains("Your login, from this worker"), "{text}");
        assert!(text.contains("From Everyone"), "{text}");
        // Boris's address needs fixing: the steps as a list, never numbered.
        let boris = screen
            .rows()
            .iter()
            .position(|row| matches!(row, Row::Person(i) if screen.loaded.as_ref().unwrap().overview.people[*i].name == "boris"))
            .unwrap();
        screen.selected = boris;
        let text = rendered(&screen, 140, 40);
        assert!(text.contains("· Define the service in Tailscale"), "{text}");
        assert!(!text.contains("1."), "{text}");
        // Narrow: the list above the detail, still whole.
        let text = rendered(&screen, 60, 40);
        assert!(text.contains("Boris"), "{text}");
    }

    #[test]
    fn a_person_sees_what_the_admin_gives_them_read_only() {
        let overview = person_view();
        let rows = rows(&overview);
        assert_eq!(rows[0], Row::Admin);
        assert!(
            rows.contains(&Row::AdminProject("pinebox".into())),
            "{rows:?}"
        );
        let (title, lines) = detail(&overview, &Row::Admin);
        assert_eq!(title, "From Georgi");
        let text: String = lines
            .iter()
            .flat_map(|line| line.spans.iter().map(|s| s.content.to_string()))
            .collect();
        assert!(
            text.contains("Claude") && text.contains("From Georgi"),
            "{text}"
        );
    }

    #[test]
    fn a_later_read_keeps_the_selected_row() {
        let mut screen = Screen::with(overview(), None);
        screen.step(1);
        screen.step(1);
        let selected = screen.rows()[screen.selected].clone();
        screen.take(Loaded {
            overview: overview(),
            web: None,
            tools: false,
            secrets: None,
        });
        assert_eq!(screen.rows()[screen.selected], selected);
    }
}
