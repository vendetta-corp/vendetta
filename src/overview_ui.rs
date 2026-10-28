//! The overview dashboard in the chooser: the worker's `overview`, reread
//! when agents, history, or tasks change, with each entry opening where it
//! lives. The app and web client render the same snapshot.
use crate::{
    codex::State,
    dialog::{self, BLUE, FG, GREEN, MUTED, RED, SURFACE, YELLOW},
    icons::{Icon, IconSet},
    keys::{Action, Keys},
};
use chrono::{DateTime, Datelike, Local, Utc};
use crossterm::event::KeyEvent;
use muxscope_protocol::Provider;
use ratatui::{
    prelude::*,
    widgets::{Block, BorderType, Borders, Paragraph},
};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

/// What an entry opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Entry {
    /// A live agent, by its pane when it has one, or an ended conversation.
    Agent {
        pid: u32,
        provider: String,
        pane: String,
        exited: bool,
    },
    Schedule(String),
    Task(String),
    Project(String),
}

pub(crate) enum Outcome {
    Stay,
    Close,
    Open(Entry),
}

pub(crate) struct Screen {
    results: mpsc::Receiver<Result<Value, String>>,
    stop: Arc<AtomicBool>,
    overview: Option<Value>,
    error: Option<String>,
    selected: usize,
    /// Opened on its own, as by Alt+w: leaving it closes the chooser.
    pub(crate) standalone: bool,
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

/// The sections in the order they are drawn and selected: agents on the left,
/// what is planned and the projects on the right.
const LEFT: [&str; 4] = ["attention", "running", "ready", "ended"];

impl Screen {
    pub(crate) fn new(socket: &Path, standalone: bool) -> Self {
        let (sender, results) = mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let (socket, stopping) = (socket.to_owned(), stop.clone());
        let _ = std::thread::Builder::new()
            .name("overview".into())
            .spawn(move || watch(&socket, &sender, &stopping));
        Self {
            results,
            stop,
            overview: None,
            error: None,
            selected: 0,
            standalone,
        }
    }

    pub(crate) fn poll(&mut self) {
        while let Ok(result) = self.results.try_recv() {
            match result {
                Ok(overview) => {
                    // Keep the same entry selected as the lists change.
                    let current = self.entries().get(self.selected).cloned();
                    self.overview = Some(overview);
                    self.error = None;
                    let entries = self.entries();
                    self.selected = current
                        .and_then(|entry| entries.iter().position(|other| *other == entry))
                        .unwrap_or(self.selected)
                        .min(entries.len().saturating_sub(1));
                }
                Err(error) => self.error = Some(error),
            }
        }
    }

    /// Every selectable entry, in drawing order.
    fn entries(&self) -> Vec<Entry> {
        let Some(overview) = &self.overview else {
            return Vec::new();
        };
        let mut entries = Vec::new();
        for key in LEFT {
            for agent in list(&overview[key]) {
                entries.push(Entry::Agent {
                    pid: agent["pid"].as_u64().unwrap_or_default() as u32,
                    provider: text(&agent["provider"]).to_owned(),
                    pane: text(&agent["pane"]).to_owned(),
                    exited: key == "ended",
                });
            }
        }
        let schedules = &overview["schedules"];
        for schedule in list(&schedules["next"])
            .iter()
            .chain(list(&schedules["problems"]))
        {
            entries.push(Entry::Schedule(text(&schedule["id"]).to_owned()));
        }
        for task in list(&overview["tasks"]["items"]) {
            entries.push(Entry::Task(text(&task["id"]).to_owned()));
        }
        for project in list(&overview["projects"]) {
            entries.push(Entry::Project(text(&project["name"]).to_owned()));
        }
        entries
    }

    pub(crate) fn key(&mut self, key: KeyEvent, keys: &Keys) -> Outcome {
        let count = self.entries().len();
        match keys.action(key) {
            Some(Action::Down) if count > 0 => self.selected = (self.selected + 1) % count,
            Some(Action::Up) if count > 0 => self.selected = (self.selected + count - 1) % count,
            Some(Action::First) => self.selected = 0,
            Some(Action::Last) => self.selected = count.saturating_sub(1),
            Some(Action::PageDown) => {
                self.selected = (self.selected + 10).min(count.saturating_sub(1))
            }
            Some(Action::PageUp) => self.selected = self.selected.saturating_sub(10),
            Some(Action::Confirm) => {
                if let Some(entry) = self.entries().get(self.selected) {
                    return Outcome::Open(entry.clone());
                }
            }
            Some(Action::Cancel | Action::Quit | Action::Overview) => return Outcome::Close,
            _ => {}
        }
        Outcome::Stay
    }

    pub(crate) fn draw(&self, frame: &mut Frame, keys: &Keys, icons: &IconSet) {
        let area = frame.area();
        let inner = dialog::modal(frame, "Overview", area.width, area.height);
        let regions = Layout::vertical([
            Constraint::Length(2),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(inner);
        let close = if self.standalone { "close" } else { "back" };
        frame.render_widget(
            Paragraph::new(dialog::action_hints(
                keys,
                &[
                    (Action::Confirm, "open"),
                    (Action::Down, "move"),
                    (Action::Cancel, close),
                ],
            )),
            regions[2],
        );
        let Some(overview) = &self.overview else {
            let (text, tone) = match &self.error {
                Some(error) => (
                    format!("The overview is unavailable: {error}"),
                    dialog::Tone::Bad,
                ),
                None => ("Reading the overview…".to_owned(), dialog::Tone::Info),
            };
            frame.render_widget(dialog::status(&text, tone), regions[1]);
            return;
        };
        let now = Utc::now();
        frame.render_widget(Paragraph::new(summary(overview, icons, now)), regions[0]);
        let body = regions[1];
        let columns = if body.width >= 110 {
            Layout::horizontal([Constraint::Percentage(55), Constraint::Percentage(45)])
                .spacing(1)
                .split(body)
                .to_vec()
        } else {
            vec![body]
        };
        let mut selectable = 0;
        let width = |rect: Rect| usize::from(rect.width.saturating_sub(4));
        let (mut left, mut left_selected) = (Vec::new(), None);
        agent_sections(
            overview,
            icons,
            width(columns[0]),
            now,
            self.selected,
            &mut selectable,
            &mut left,
            &mut left_selected,
        );
        let (mut right, mut right_selected) = (Vec::new(), None);
        let right_width = width(*columns.last().unwrap());
        plan_sections(
            overview,
            icons,
            right_width,
            now,
            self.selected,
            &mut selectable,
            &mut right,
            &mut right_selected,
        );
        if columns.len() == 1 {
            left.push(Line::default());
            let offset = left.len();
            left.extend(right);
            left_selected = left_selected.or(right_selected.map(|line| line + offset));
            column(frame, columns[0], left, left_selected);
        } else {
            column(frame, columns[0], left, left_selected);
            column(frame, columns[1], right, right_selected);
        }
        if let Some(error) = &self.error {
            let line = Rect {
                height: 1,
                ..regions[2]
            };
            frame.render_widget(
                dialog::status(&format!("Not current: {error}"), dialog::Tone::Bad),
                line,
            );
        }
    }
}

/// Rereads the overview at once, then on each change event, at most once a
/// second, and every 15 seconds for the clock-driven parts.
fn watch(socket: &Path, sender: &mpsc::SyncSender<Result<Value, String>>, stop: &AtomicBool) {
    use muxscope_protocol::Topic;
    let mut watcher: Option<crate::server::Server> = None;
    while !stop.load(Ordering::Acquire) {
        let started = Instant::now();
        let result = (|| {
            if watcher.as_ref().is_none_or(crate::server::Server::closed) {
                watcher = Some(crate::server::watch(
                    socket,
                    &[Topic::Agents, Topic::History, Topic::Tasks, Topic::Resync],
                )?);
            }
            watcher.as_ref().map_or_else(
                || anyhow::bail!("No worker connection"),
                |w| w.call("overview", json!({})),
            )
        })()
        .map_err(|error| format!("{error:#}"));
        let failed = result.is_err();
        if failed {
            watcher = None;
        }
        if sender.send(result).is_err() {
            return;
        }
        let deadline = started + Duration::from_secs(if failed { 2 } else { 15 });
        let mut changed = false;
        while !stop.load(Ordering::Acquire) && Instant::now() < deadline {
            let Some(connection) = watcher.as_ref() else {
                std::thread::sleep(Duration::from_millis(250));
                continue;
            };
            match connection.next_event(Duration::from_millis(250)) {
                Ok(Some(_)) => changed = true,
                Ok(None) => {}
                Err(_) => {
                    watcher = None;
                    break;
                }
            }
            if changed && started.elapsed() >= Duration::from_secs(1) {
                break;
            }
        }
    }
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn state(name: &str) -> Option<State> {
    Some(match name {
        "running" => State::Running,
        "question" => State::Input,
        "approval" => State::Approval,
        "idle" => State::Idle,
        "unknown" => State::Unknown,
        _ => return None,
    })
}

fn color(state: Option<State>) -> Color {
    match state {
        Some(State::Running) => GREEN,
        Some(State::Input) => YELLOW,
        Some(State::Approval) => RED,
        Some(State::Idle) => BLUE,
        _ => MUTED,
    }
}

/// How long ago, briefly.
fn ago(ms: i64, now: DateTime<Utc>) -> String {
    // An agent without a recorded change has no age to show.
    if ms <= 0 {
        return String::new();
    }
    let seconds = (now.timestamp_millis() - ms).max(0) / 1000;
    match seconds {
        0..60 => "now".into(),
        60..3600 => format!("{}m", seconds / 60),
        3600..86400 => format!("{}h", seconds / 3600),
        _ => format!("{}d", seconds / 86400),
    }
}

/// A local time: the hour today, else its day too, and how soon.
fn when(ms: i64, now: DateTime<Utc>) -> String {
    let Some(at) = DateTime::from_timestamp_millis(ms) else {
        return String::new();
    };
    let local = at.with_timezone(&Local);
    let today = now.with_timezone(&Local).date_naive();
    // A weekday names a day only within the coming week.
    let day = match (local.date_naive() - today).num_days() {
        0 => String::new(),
        1 => "tomorrow ".into(),
        2..=6 => local.format("%a ").to_string(),
        _ if local.year() == today.year() => local.format("%a %-d %b ").to_string(),
        _ => local.format("%-d %b %Y ").to_string(),
    };
    let minutes = (ms - now.timestamp_millis()).max(0) / 60_000;
    let soon = match minutes {
        0 => " (now)".into(),
        1..60 => format!(" (in {minutes}m)"),
        60..1440 => format!(" (in {}h)", minutes / 60),
        _ => String::new(),
    };
    format!("{day}{}{soon}", local.format("%H:%M"))
}

fn summary(overview: &Value, icons: &IconSet, now: DateTime<Utc>) -> Vec<Line<'static>> {
    let count = |key: &str| list(&overview[key]).len();
    let mut spans = Vec::new();
    for (key, state, label) in [
        ("attention", State::Input, "need you"),
        ("running", State::Running, "running"),
        ("ready", State::Idle, "ready"),
    ] {
        let style = if count(key) > 0 {
            Style::default().fg(color(Some(state))).bold()
        } else {
            Style::default().fg(MUTED)
        };
        spans.push(Span::styled(
            format!("{} {} {label}", icons.state(state), count(key)),
            style,
        ));
        spans.push(Span::raw("   "));
    }
    let schedules = &overview["schedules"];
    if let Some(next) = list(&schedules["next"]).first() {
        spans.push(Span::styled(
            format!(
                "next run {}",
                when(next["next_ms"].as_i64().unwrap_or_default(), now)
            ),
            Style::default().fg(FG),
        ));
        spans.push(Span::raw("   "));
    }
    let tasks = list(&overview["tasks"]["items"]);
    if overview["tasks"]["available"] == true {
        let late = tasks.iter().filter(|task| task["overdue"] == true).count();
        let style = if late > 0 {
            Style::default().fg(RED).bold()
        } else {
            Style::default().fg(FG)
        };
        spans.push(Span::styled(
            format!(
                "{} {} today{}",
                icons.get(Icon::Task),
                tasks.len(),
                if late > 0 {
                    format!(", {late} overdue")
                } else {
                    String::new()
                }
            ),
            style,
        ));
    }
    vec![Line::from(spans)]
}

/// A row's project, at most a third of it so the title keeps its room.
fn side(text: &str, width: usize) -> String {
    dialog::head(text, (width / 3).max(6))
}

fn heading(title: &str, count: Option<usize>) -> Line<'static> {
    let mut spans = vec![Span::styled(
        title.to_owned(),
        Style::default().fg(FG).bold(),
    )];
    if let Some(count) = count.filter(|count| *count > 0) {
        spans.push(Span::styled(
            format!(" {count}"),
            Style::default().fg(MUTED),
        ));
    }
    Line::from(spans)
}

fn empty(text: &str) -> Line<'static> {
    Line::styled(format!("  {text}"), Style::default().fg(MUTED))
}

/// One entry: an icon, the text, and a right-aligned detail in `width` columns.
fn entry(
    icon: Span<'static>,
    title: &str,
    detail: Vec<Span<'static>>,
    width: usize,
) -> Line<'static> {
    let detail_width: usize = detail.iter().map(|span| dialog::width(&span.content)).sum();
    let room = width.saturating_sub(dialog::width(&icon.content) + detail_width + 2);
    let title = dialog::head(&crate::dialog::one_line(title), room);
    let gap =
        width.saturating_sub(dialog::width(&icon.content) + dialog::width(&title) + detail_width);
    let mut spans = vec![
        icon,
        Span::styled(title, Style::default().fg(FG)),
        Span::raw(" ".repeat(gap)),
    ];
    spans.extend(detail);
    Line::from(spans)
}

/// Lines and the first line of the selected entry, if it is in this column.
#[allow(clippy::too_many_arguments)]
fn agent_sections(
    overview: &Value,
    icons: &IconSet,
    width: usize,
    now: DateTime<Utc>,
    selected: usize,
    index: &mut usize,
    lines: &mut Vec<Line<'static>>,
    at: &mut Option<usize>,
) {
    for (key, title, nothing) in [
        ("attention", "Needs you", "Nothing needs you"),
        ("running", "Working", "No agent is working"),
        ("ready", "Ready", "No agent is waiting for a prompt"),
        ("ended", "Ended today", "No conversation ended today"),
    ] {
        let agents = list(&overview[key]);
        if !lines.is_empty() {
            lines.push(Line::default());
        }
        lines.push(heading(title, Some(agents.len())));
        if agents.is_empty() {
            lines.push(empty(nothing));
        }
        for agent in agents {
            if *index == selected {
                *at = Some(lines.len());
            }
            *index += 1;
            let state = state(text(&agent["state"]));
            let icon = match state {
                Some(state) => icons.state(state),
                None => "·",
            };
            let provider = Provider::parse(text(&agent["provider"]));
            let (badge, badge_color) = icons.provider(provider);
            let detail = vec![
                Span::styled(
                    format!("{} ", side(text(&agent["project"]), width)),
                    Style::default().fg(MUTED),
                ),
                Span::styled(format!("{badge} "), badge_color),
                Span::styled(
                    format!(
                        "{:>3}",
                        ago(agent["updated_ms"].as_i64().unwrap_or_default(), now)
                    ),
                    Style::default().fg(MUTED),
                ),
            ];
            let title = match text(&agent["title"]) {
                "" => dialog::provider_name(provider.unwrap_or(Provider::Codex)),
                title => title,
            };
            lines.push(entry(
                Span::styled(format!("{icon} "), color(state)),
                title,
                detail,
                width,
            ));
            let note = text(&agent["detail"]);
            if matches!(key, "attention" | "running") && !note.is_empty() && note != title {
                lines.push(Line::styled(
                    format!(
                        "  {}",
                        dialog::head(&dialog::one_line(note), width.saturating_sub(2))
                    ),
                    Style::default().fg(MUTED),
                ));
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn plan_sections(
    overview: &Value,
    icons: &IconSet,
    width: usize,
    now: DateTime<Utc>,
    selected: usize,
    index: &mut usize,
    lines: &mut Vec<Line<'static>>,
    at: &mut Option<usize>,
) {
    let mut mark = |lines: &Vec<Line<'static>>, index: &mut usize| {
        if *index == selected {
            *at = Some(lines.len());
        }
        *index += 1;
    };
    let schedules = &overview["schedules"];
    let next = list(&schedules["next"]);
    let problems = list(&schedules["problems"]);
    lines.push(heading("Coming up", None));
    if schedules["available"] != true {
        lines.push(empty("Schedules are unavailable"));
    } else if schedules["worker_running"] != true {
        lines.push(Line::styled(
            "  The schedule worker is stopped",
            Style::default().fg(YELLOW),
        ));
    }
    if schedules["available"] == true && next.is_empty() {
        lines.push(empty("Nothing scheduled"));
    }
    for schedule in next {
        mark(lines, index);
        let provider = Provider::parse(text(&schedule["provider"]));
        let (badge, badge_color) = icons.provider(provider);
        lines.push(entry(
            Span::styled(
                format!(
                    "{} ",
                    when(schedule["next_ms"].as_i64().unwrap_or_default(), now)
                ),
                Style::default().fg(BLUE),
            ),
            text(&schedule["prompt"]),
            vec![
                Span::styled(
                    format!(" {} ", side(text(&schedule["project"]), width)),
                    Style::default().fg(MUTED),
                ),
                Span::styled(badge.to_owned(), badge_color),
            ],
            width,
        ));
    }
    for problem in problems {
        mark(lines, index);
        let (label, tone) = match text(&problem["status"]) {
            "recovery" => ("needs recovery", RED),
            "uncertain" => ("uncertain", YELLOW),
            _ => ("failed", RED),
        };
        lines.push(entry(
            Span::styled(format!("{} {label} ", icons.get(Icon::Approval)), tone),
            &format!("{}: {}", text(&problem["id"]), text(&problem["prompt"])),
            vec![Span::styled(
                format!(" {}", side(text(&problem["project"]), width)),
                Style::default().fg(MUTED),
            )],
            width,
        ));
    }
    let tasks = &overview["tasks"];
    lines.push(Line::default());
    lines.push(heading("Today", Some(list(&tasks["items"]).len())));
    if tasks["available"] != true {
        lines.push(empty(match text(&tasks["message"]) {
            "" => "Personal tasks are off",
            _ => "Personal tasks are unavailable",
        }));
    } else if list(&tasks["items"]).is_empty() {
        lines.push(empty("Nothing due today"));
    }
    for task in list(&tasks["items"]) {
        mark(lines, index);
        let due = task["due_ms"].as_i64();
        let label = if task["overdue"] == true {
            Span::styled("overdue", Style::default().fg(RED).bold())
        } else if task["all_day"] == true || due.is_none() {
            Span::styled("today", Style::default().fg(MUTED))
        } else {
            let at = due
                .and_then(DateTime::from_timestamp_millis)
                .map(|at| at.with_timezone(&Local).format("%H:%M").to_string())
                .unwrap_or_default();
            Span::styled(at, Style::default().fg(MUTED))
        };
        let mut detail = Vec::new();
        if let Some(project) = task["project"].as_str() {
            detail.push(Span::styled(
                format!("{} ", side(project, width)),
                Style::default().fg(MUTED),
            ));
        }
        detail.push(label);
        lines.push(entry(
            Span::styled(
                format!("{} ", icons.get(Icon::Task)),
                Style::default().fg(MUTED),
            ),
            text(&task["title"]),
            detail,
            width,
        ));
    }
    let projects = list(&overview["projects"]);
    lines.push(Line::default());
    lines.push(heading("Projects", Some(projects.len())));
    if projects.is_empty() {
        lines.push(empty("No agents are running"));
    }
    for project in projects {
        mark(lines, index);
        let mut counts = Vec::new();
        for (key, state) in [
            ("attention", State::Input),
            ("running", State::Running),
            ("ready", State::Idle),
        ] {
            let count = project[key].as_u64().unwrap_or_default();
            if count > 0 {
                counts.push(Span::styled(
                    format!(" {} {count}", icons.state(state)),
                    color(Some(state)),
                ));
            }
        }
        lines.push(entry(
            Span::raw("  "),
            text(&project["name"]),
            counts,
            width,
        ));
    }
}

/// A bordered column, scrolled to keep the selected entry in view.
fn column(frame: &mut Frame, area: Rect, mut lines: Vec<Line<'static>>, selected: Option<usize>) {
    if let Some(line) = selected.and_then(|line| lines.get_mut(line)) {
        *line = std::mem::take(line).style(Style::default().bg(SURFACE));
    }
    let visible = usize::from(area.height.saturating_sub(2));
    let scroll = selected.map_or(0, |line| (line + 2).saturating_sub(visible));
    frame.render_widget(
        Paragraph::new(lines).scroll((scroll as u16, 0)).block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(SURFACE))
                .padding(ratatui::widgets::Padding::horizontal(1)),
        ),
        area,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn overview() -> Value {
        json!({
            "as_of_ms": 0,
            "attention": [{"pid":3,"provider":"codex","pane":"%3","state":"question","title":"Ask","project":"a","updated_ms":0,"detail":""}],
            "running": [{"pid":4,"provider":"claude","pane":"%4","state":"running","title":"Work","project":"a","updated_ms":0,"detail":"Editing"}],
            "ready": [],
            "ended": [{"pid":5,"provider":"omp","pane":"","state":"exited","title":"Old","project":"b","updated_ms":0,"detail":""}],
            "projects": [{"name":"a","attention":1,"running":1,"ready":0}],
            "schedules": {"available":true,"worker_running":true,"next":[{"id":"daily","provider":"codex","project":"a","prompt":"Report","next_ms":0}],"problems":[]},
            "tasks": {"available":true,"items":[{"id":"t1","title":"Pay","overdue":true}]},
        })
    }

    #[test]
    fn entries_follow_the_drawn_order_and_keep_their_place_across_updates() {
        let (sender, results) = mpsc::sync_channel(2);
        let mut screen = Screen {
            results,
            stop: Arc::new(AtomicBool::new(false)),
            overview: None,
            error: None,
            selected: 0,
            standalone: true,
        };
        sender.send(Ok(overview())).unwrap();
        screen.poll();
        let entries = screen.entries();
        assert_eq!(entries.len(), 6);
        assert_eq!(
            entries[2],
            Entry::Agent {
                pid: 5,
                provider: "omp".into(),
                pane: String::new(),
                exited: true
            }
        );
        assert_eq!(entries[3], Entry::Schedule("daily".into()));
        assert_eq!(entries[4], Entry::Task("t1".into()));
        assert_eq!(entries[5], Entry::Project("a".into()));
        screen.selected = 3;
        // A new agent needing the owner moves the schedule down, not the selection.
        let mut next = overview();
        next["attention"].as_array_mut().unwrap().push(
            json!({"pid":6,"provider":"codex","pane":"%6","state":"approval","title":"Approve","project":"a","updated_ms":0}),
        );
        sender.send(Ok(next)).unwrap();
        screen.poll();
        assert_eq!(
            screen.entries()[screen.selected],
            Entry::Schedule("daily".into())
        );
        let keys = Keys::default();
        let enter = KeyEvent::from(crossterm::event::KeyCode::Enter);
        assert!(
            matches!(screen.key(enter, &keys), Outcome::Open(Entry::Schedule(id)) if id == "daily")
        );
        let escape = KeyEvent::from(crossterm::event::KeyCode::Esc);
        assert!(matches!(screen.key(escape, &keys), Outcome::Close));
    }

    #[test]
    fn times_read_briefly() {
        let now = DateTime::from_timestamp_millis(1_000_000_000_000).unwrap();
        assert_eq!(ago(1_000_000_000_000 - 30_000, now), "now");
        assert_eq!(ago(0, now), "");
        assert_eq!(ago(1_000_000_000_000 - 5 * 60_000, now), "5m");
        assert_eq!(ago(1_000_000_000_000 - 3 * 3_600_000, now), "3h");
        assert!(when(1_000_000_000_000 + 12 * 60_000, now).ends_with("(in 12m)"));
        // Beyond a week a weekday alone is ambiguous: the date shows.
        let far = DateTime::parse_from_rfc3339("2099-01-04T09:00:00Z").unwrap();
        assert!(when(far.timestamp_millis(), now).contains("2099"));
    }
}
