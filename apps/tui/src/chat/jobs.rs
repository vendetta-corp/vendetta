//! The open chat's background jobs (`B`), as the apps list them: what its agent runs now, and its
//! subagents. ↑ ↓ select, Enter opens one: its whole command and latest output, ↑ ↓ scroll, Esc back.
//! Read only while it shows; an answer for one closed meanwhile is dropped.
use super::model::{JobsAnswer, Model};
use crate::dialog::{FG, MUTED, heading};
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
use std::cell::Cell;
use vendetta_app_wire::Subagent;
use vendetta_kit::agent_jobs::{KitJob, KitJobRead, KitJobs, job_opened, job_read, jobs_view};
use vendetta_kit::models::Topic;
use vendetta_kit::words;

/// How long the list, and an open job, rest between two reads.
const LIST_MS: i64 = 5_000;
const JOB_MS: i64 = 2_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct JobsDialog {
    pub topic: String,
    list: Option<KitJobs>,
    selected: usize,
    open: Option<KitJobRead>,
    /// The open job's lines up from its end, as far as the last drawing had.
    up: Cell<usize>,
    /// When it reads again.
    due_ms: i64,
}

impl JobsDialog {
    pub(crate) fn new(topic: &str) -> JobsDialog {
        JobsDialog {
            topic: topic.to_owned(),
            list: None,
            selected: 0,
            open: None,
            up: Cell::new(0),
            due_ms: 0,
        }
    }

    /// Tests: its rest between two reads is over.
    #[cfg(test)]
    pub(crate) fn now_due(&mut self) {
        self.due_ms = 0;
    }

    fn job(&self) -> Option<&str> {
        self.open.as_ref().map(|open| open.job.id.as_str())
    }

    /// Reads what shows when it is time to, one read at once.
    pub(crate) fn keep(&self, model: &mut Model, now_ms: i64) {
        let ended = self.open.as_ref().is_some_and(|open| open.ended);
        if !ended && now_ms >= self.due_ms {
            model.read_jobs(&self.topic, self.job());
        }
    }

    /// Takes an answer to what still shows; any other is dropped.
    pub(crate) fn take(&mut self, answered: JobsAnswer, chat: Option<&Topic>, now_ms: i64) {
        if answered.topic != self.topic || answered.job.as_deref() != self.job() {
            return;
        }
        if let Some(open) = self.open.take() {
            self.open = Some(job_read(open, answered.answer));
            self.due_ms = now_ms + JOB_MS;
            return;
        }
        let harness = chat
            .and_then(|chat| chat.provider.as_deref())
            .map(crate::harnesses::name);
        let subagents = chat.is_some_and(|chat| !chat.subagents.is_empty());
        let list = jobs_view(
            self.list.take(),
            answered.answer,
            harness.as_deref(),
            subagents,
        );
        self.selected = crate::select::within(self.selected, list.jobs.len());
        self.list = Some(list);
        self.due_ms = now_ms + LIST_MS;
    }

    /// Handles a key: false once the dialog closes.
    pub(crate) fn key(&mut self, key: KeyEvent) -> bool {
        if self.open.is_some() {
            let up = self.up.get();
            match key.code {
                KeyCode::Esc | KeyCode::Char('q' | 'B') | KeyCode::Backspace => {
                    self.open = None;
                    self.due_ms = 0;
                }
                KeyCode::Up | KeyCode::Char('k') => self.up.set(up + 1),
                KeyCode::Down | KeyCode::Char('j') => self.up.set(up.saturating_sub(1)),
                KeyCode::PageUp => self.up.set(up + 10),
                KeyCode::PageDown => self.up.set(up.saturating_sub(10)),
                KeyCode::Home => self.up.set(usize::MAX),
                KeyCode::End => self.up.set(0),
                _ => {}
            }
            return true;
        }
        let jobs = self.list.as_ref().map_or(&[][..], |list| &list.jobs);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q' | 'B') => return false,
            KeyCode::Up | KeyCode::Char('k') => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => {
                self.selected = crate::select::down(self.selected, jobs.len())
            }
            KeyCode::Enter => {
                if let Some(job) = jobs.get(self.selected).filter(|job| job.opens) {
                    self.open = Some(job_opened(job.clone()));
                    self.up.set(0);
                    self.due_ms = 0;
                }
            }
            _ => {}
        }
        true
    }

    pub(crate) fn draw(&self, frame: &mut Frame, chat: Option<&Topic>, now_ms: i64) {
        match &self.open {
            Some(open) => self.draw_job(frame, open, now_ms),
            None => self.draw_list(frame, chat, now_ms),
        }
    }

    fn draw_list(&self, frame: &mut Frame, chat: Option<&Topic>, now_ms: i64) {
        let muted = Style::default().fg(MUTED);
        let subagents = chat.map_or(&[][..], |chat| &chat.subagents);
        let jobs = self.list.as_ref().map_or(&[][..], |list| &list.jobs);
        let mut lines: Vec<Line<'static>> = Vec::new();
        // Its subagents alone need no word that nothing else runs.
        if subagents.is_empty() || !jobs.is_empty() || chat.is_some_and(|c| c.running_jobs > 0) {
            for (at, job) in jobs.iter().enumerate() {
                let on = at == self.selected;
                let style = Style::default().fg(FG);
                lines.push(Line::from(vec![
                    Span::styled(if on { "› " } else { "  " }, muted),
                    Span::styled(plain(&job.title), if on { style.bold() } else { style }),
                    Span::styled(after(job, now_ms), muted),
                ]));
            }
            let note = match &self.list {
                Some(list) => list.note.clone(),
                None => Some("Loading…".to_owned()),
            };
            lines.extend(note.map(|note| Line::styled(note, muted)));
        }
        if !subagents.is_empty() {
            if !lines.is_empty() {
                lines.push(Line::default());
            }
            lines.push(heading("Subagents"));
            for subagent in subagents {
                lines.extend(subagent_lines(subagent, now_ms));
            }
        }
        lines.push(Line::default());
        lines.push(Line::styled(
            if jobs.iter().any(|job| job.opens) {
                "↑↓ select · Enter open · Esc close"
            } else {
                "Esc close"
            },
            muted,
        ));
        let words = Paragraph::new(lines).wrap(Wrap { trim: false });
        let width = 76u16.min(frame.area().width);
        let height = words.line_count(width.saturating_sub(4).max(1)) as u16 + 2;
        let height = height.min(frame.area().height);
        let inner = crate::dialog::modal(frame, "Background jobs", width, height);
        frame.render_widget(words, inner);
    }

    /// The job's facts and keys stay; its command and output scroll, from the end.
    fn draw_job(&self, frame: &mut Frame, open: &KitJobRead, now_ms: i64) {
        let muted = Style::default().fg(MUTED);
        let ink = Style::default().fg(FG);
        let mut body: Vec<Line<'static>> = Vec::new();
        let mut section = |label: &str, text: &str, before: Option<&str>, after: Option<&str>| {
            if !body.is_empty() {
                body.push(Line::default());
            }
            body.push(heading(label));
            body.extend(before.map(|said| Line::styled(said.to_owned(), muted)));
            body.extend(text.lines().map(|line| Line::styled(plain(line), ink)));
            body.extend(after.map(|said| Line::styled(said.to_owned(), muted)));
        };
        if let Some(command) = &open.command {
            let cut = open.command_cut.then_some("The rest is not shown");
            section("Command", command, None, cut);
        }
        if let Some(output) = &open.output {
            let cut = open.output_cut.then_some("Earlier output is not shown");
            section("Output", output, cut, None);
        }
        let nothing = body.is_empty().then(|| "Loading…".to_owned());
        let note = open.note.clone().or(nothing);

        let area = frame.area();
        let width = 100u16.min(area.width);
        let body = Paragraph::new(body).wrap(Wrap { trim: false });
        let body_height = body.line_count(width.saturating_sub(4).max(1));
        let facts = u16::from(open.job.kind.is_some() || open.job.started_ms.is_some());
        let said = u16::from(note.is_some());
        // The border, the facts, the note, and a blank line before the keys.
        let around = 2 + facts + said + 2;
        let height = (body_height.min(usize::from(u16::MAX - around)) as u16 + around)
            .min(area.height.saturating_sub(2).max(1));
        let inner = crate::dialog::modal(frame, &plain(&open.job.title), width, height);
        let [top, middle, noted, _, keys] = Layout::vertical([
            Constraint::Length(facts),
            Constraint::Min(0),
            Constraint::Length(said),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(inner);
        let shown = KitJob {
            started_ms: open.job.started_ms.filter(|_| !open.ended),
            ..open.job.clone()
        };
        let facts = after(&shown, now_ms);
        let facts = facts.trim_start_matches([' ', '·']).to_owned();
        frame.render_widget(Line::styled(facts, muted), top);
        let past = body_height.saturating_sub(usize::from(middle.height));
        self.up.set(self.up.get().min(past));
        let from = (past - self.up.get()).min(usize::from(u16::MAX)) as u16;
        frame.render_widget(body.scroll((from, 0)), middle);
        frame.render_widget(Line::styled(note.unwrap_or_default(), muted), noted);
        let hint = if past > 0 {
            "↑↓ scroll · Esc back"
        } else {
            "Esc back"
        };
        frame.render_widget(Line::styled(hint, muted), keys);
    }
}

/// What a job is and since when it runs, after its title.
fn after(job: &KitJob, now_ms: i64) -> String {
    let time = job.started_ms.map(|ms| words::elapsed(now_ms - ms));
    (job.kind.iter().chain(&time))
        .map(|said| format!(" · {said}"))
        .collect()
}

/// A subagent's task and time, then what it is doing.
fn subagent_lines(subagent: &Subagent, now_ms: i64) -> impl Iterator<Item = Line<'static>> {
    let muted = Style::default().fg(MUTED);
    let time = (subagent.started_ms)
        .map(|ms| format!(" · {}", words::elapsed(now_ms - ms)))
        .unwrap_or_default();
    let task = Line::from(vec![
        Span::raw("  "),
        Span::styled(plain(&subagent.description), Style::default().fg(FG)),
        Span::styled(time, muted),
    ]);
    let tool = subagent.tools.last().map(|call| match &call.detail {
        Some(detail) => format!("{}({detail})", call.name),
        None => call.name.clone(),
    });
    let doing = subagent.activity.clone().or(tool);
    let doing = doing.map(|doing| Line::styled(format!("    {}", plain(&doing)), muted));
    std::iter::once(task).chain(doing)
}

/// One line of another program's text, tabs as spaces.
fn plain(text: &str) -> String {
    text.replace('\t', "    ")
        .replace(|c: char| c.is_control(), " ")
}
