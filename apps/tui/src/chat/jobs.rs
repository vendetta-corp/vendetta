//! The open chat's background jobs (`B`), as the apps list them: what its agent runs now, and its
//! subagents. ↑ ↓ select, Enter opens one: its whole command and latest output, ↑ ↓ scroll, Esc back.
//! An open job follows its output while its end shows; scrolled up, the text read stays in place.
//! Read only while it shows; an answer for one closed meanwhile is dropped.
use super::model::{JobsAnswer, Model};
use crate::dialog::{FG, MUTED, heading};
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
use std::cell::RefCell;
use unicode_width::UnicodeWidthChar;
use vendetta_app_wire::Subagent;
use vendetta_kit::agent_jobs::{KitJob, KitJobRead, KitJobs, job_opened, job_read, jobs_view};
use vendetta_kit::models::Topic;
use vendetta_kit::words;

/// How long the list, and an open job, rest between two reads.
const LIST_MS: i64 = 5_000;
const JOB_MS: i64 = 2_000;

/// A place in an open job's text, whatever its width: a part of it, and the byte in that.
type Place = (Part, usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    CommandHead,
    Command,
    OutputHead,
    Output,
}

/// What the last drawing of an open job showed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Drawn {
    /// Where each row starts.
    rows: Vec<Place>,
    /// The row on top, and the one on top at the end.
    from: usize,
    last: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct JobsDialog {
    pub topic: String,
    list: Option<KitJobs>,
    selected: usize,
    open: Option<KitJobRead>,
    /// The open job's text on top; none at its end, which it then follows.
    top: Option<Place>,
    drawn: RefCell<Drawn>,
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
            top: None,
            drawn: RefCell::default(),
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
            let had = open.output.clone().unwrap_or_default();
            let read = job_read(open, answered.answer);
            if let Some((Part::Output, at)) = &mut self.top {
                let gone = gone_before(&had, read.output.as_deref().unwrap_or_default());
                *at = at.saturating_sub(gone);
            }
            self.open = Some(read);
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
            match key.code {
                KeyCode::Esc | KeyCode::Char('q' | 'B') | KeyCode::Backspace => {
                    self.open = None;
                    self.due_ms = 0;
                }
                KeyCode::Up | KeyCode::Char('k') => self.scroll(-1),
                KeyCode::Down | KeyCode::Char('j') => self.scroll(1),
                KeyCode::PageUp => self.scroll(-10),
                KeyCode::PageDown => self.scroll(10),
                KeyCode::Home => self.scroll(isize::MIN),
                KeyCode::End => self.scroll(isize::MAX),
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
                    self.top = None;
                    self.due_ms = 0;
                }
            }
            _ => {}
        }
        true
    }

    fn scroll(&mut self, rows: isize) {
        let drawn = self.drawn.get_mut();
        drawn.from = drawn.from.saturating_add_signed(rows).min(drawn.last);
        self.top = (drawn.from < drawn.last).then(|| drawn.rows[drawn.from]);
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

    /// The job's facts and keys stay; its command and output scroll.
    fn draw_job(&self, frame: &mut Frame, open: &KitJobRead, now_ms: i64) {
        let muted = Style::default().fg(MUTED);
        let ink = Style::default().fg(FG);
        let area = frame.area();
        let width = 100u16.min(area.width);
        let columns = usize::from(width.saturating_sub(4).max(1));
        let mut body: Vec<Line<'static>> = Vec::new();
        let mut places: Vec<Place> = Vec::new();
        let mut put = |part: Part, lines: Vec<(usize, Line<'static>)>| {
            for (at, line) in lines {
                places.push((part, at));
                body.push(line);
            }
        };
        let text = |text: &str| {
            let rows = rows(text, columns).into_iter();
            rows.map(|(at, row)| (at, Line::styled(row, ink))).collect()
        };
        if let Some(command) = &open.command {
            put(Part::CommandHead, vec![(0, heading("Command"))]);
            put(Part::Command, text(command));
        }
        // What stands between the two, its last line right above the output.
        let mut between = Vec::new();
        if open.command_cut {
            between.push(Line::styled("The rest is not shown", muted));
        }
        if let Some(output) = &open.output {
            if open.command.is_some() {
                between.push(Line::default());
            }
            between.push(heading("Output"));
            if open.output_cut {
                between.push(Line::styled("Earlier output is not shown", muted));
            }
            put(Part::OutputHead, between.into_iter().enumerate().collect());
            put(Part::Output, text(output));
        } else {
            put(Part::OutputHead, between.into_iter().enumerate().collect());
        }
        let nothing = body.is_empty().then(|| "Loading…".to_owned());
        let note = open.note.clone().or(nothing);

        let body_height = body.len();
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
        let last = body_height.saturating_sub(usize::from(middle.height));
        let from = self.top.map_or(last, |top| {
            // The row that has it, as another width breaks the text elsewhere.
            let after = places.partition_point(|place| *place <= top);
            after.saturating_sub(1).min(last)
        });
        let shown = body.into_iter().skip(from).take(middle.height.into());
        frame.render_widget(Paragraph::new(shown.collect::<Vec<_>>()), middle);
        self.drawn.replace(Drawn {
            rows: places,
            from,
            last,
        });
        frame.render_widget(Line::styled(note.unwrap_or_default(), muted), noted);
        let hint = if last > 0 {
            "↑↓ scroll · Esc back"
        } else {
            "Esc back"
        };
        frame.render_widget(Line::styled(hint, muted), keys);
    }
}

/// How many bytes of `had` no longer stand before `now`, the same output read later: it grew at its
/// end and may have lost its start. The last line may have been written over since.
fn gone_before(had: &str, now: &str) -> usize {
    let whole = had.rfind('\n').map_or("", |end| &had[..=end]);
    [whole, had]
        .into_iter()
        .find_map(|text| {
            (0..text.len())
                .filter(|at| text.is_char_boundary(*at))
                .find(|at| now.starts_with(&text[*at..]))
        })
        .unwrap_or(had.len())
}

/// `text` as rows of at most `width` columns, broken anywhere as a terminal does, and the byte each
/// starts at.
fn rows(text: &str, width: usize) -> Vec<(usize, String)> {
    let mut rows = Vec::new();
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        let (mut from, mut row, mut used) = (start, String::new(), 0);
        for (at, c) in line.trim_end_matches('\n').char_indices() {
            let c = plain(c.encode_utf8(&mut [0; 4]));
            let wide = c.chars().map(|c| c.width().unwrap_or(0)).sum::<usize>();
            if used + wide > width && used > 0 {
                rows.push((from, std::mem::take(&mut row)));
                (from, used) = (start + at, 0);
            }
            used += wide;
            row.push_str(&c);
        }
        rows.push((from, row));
        start += line.len();
    }
    rows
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
