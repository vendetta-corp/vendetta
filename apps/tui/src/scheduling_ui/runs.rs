//! The selected schedule's past runs: this worker's from its snapshot, and
//! every worker's as `schedule_history` has them, read off the input thread.

use super::format::{run_label, when};
use crate::dialog::{self, MUTED};
use chrono::DateTime;
use ratatui::prelude::*;
use std::{path::Path, sync::mpsc};
use vendetta_protocol::rpc::schedules::{ScheduleHistory, ScheduleRuns};
use vendetta_schedule::{Record, Run};

/// The most runs shown.
const SHOWN: usize = 5;

#[derive(Default)]
pub(super) struct Runs {
    /// The selected schedule, and when its last run was recorded, once seen.
    id: Option<String>,
    ran: Option<Option<i64>>,
    /// Its runs are to be read, again if they were.
    due: bool,
    /// One read at a time: moving through the list asks for no more.
    reading: Option<(String, mpsc::Receiver<Result<ScheduleRuns, String>>)>,
    read: Option<(String, Result<ScheduleRuns, String>)>,
}

impl Runs {
    /// Of schedule `id`, whose record is still to be seen.
    pub(super) fn of(id: &str) -> Self {
        Self {
            id: Some(id.to_owned()),
            due: true,
            ..Self::default()
        }
    }

    /// `record` is selected: its runs are read, and again once it ran since.
    pub(super) fn want(&mut self, record: &Record) {
        let ran = record.last_outcome.as_ref().map(|outcome| outcome.at_ms);
        if self.id.as_ref() != Some(&record.schedule.id) {
            self.id = Some(record.schedule.id.clone());
            self.due = true;
        } else if self.ran.is_some_and(|before| before != ran) {
            self.due = true;
        }
        self.ran = Some(ran);
    }

    pub(super) fn poll(&mut self, socket: &Path) {
        if let Some((id, answer)) = &self.reading {
            let read = match answer.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => Err("The read failed".into()),
                Ok(read) => read,
            };
            self.read = Some((id.clone(), read));
            self.reading = None;
        }
        let Some(id) = self.id.clone().filter(|_| self.due) else {
            return;
        };
        self.due = false;
        let (socket, asked) = (socket.to_owned(), Some(id.clone()));
        // Every other worker is asked: one that hangs holds no other call.
        let answer = crate::background(move || {
            crate::server::dedicated(&socket)
                .and_then(|server| server.request(&ScheduleHistory { id: asked }))
                .map_err(|error| format!("{error:#}"))
        });
        self.reading = Some((id, answer));
    }

    /// Whether every run asked for has been read.
    pub(super) fn settled(&self) -> bool {
        !self.due && self.reading.is_none()
    }

    /// Schedule `id`'s newest runs, `own` this worker's as it last listed them,
    /// after what is missing of them.
    pub(super) fn lines(&self, id: &str, own: &[Run], width: usize) -> Vec<Line<'static>> {
        let muted = |text: String| Line::styled(text, Style::default().fg(MUTED));
        let read = self.read.as_ref().filter(|(read, _)| read == id);
        let mut lines = Vec::new();
        let mut runs: Vec<Run> = own.iter().filter(|run| run.id == id).cloned().collect();
        match read {
            Some((_, Ok(every))) => {
                lines.extend(every.missing().into_iter().map(muted));
                for run in &every.history {
                    // This worker's last listing is newer than the read.
                    if !runs.iter().any(|own| own.started_ms == run.started_ms) {
                        runs.push(Run {
                            id: run.id.clone(),
                            started_ms: run.started_ms,
                            status: run.status.clone(),
                            error: run.error.clone(),
                        });
                    }
                }
            }
            Some((_, Err(error))) => {
                lines.push(muted(format!("Other workers' runs are missing: {error}")));
            }
            None => {}
        }
        if runs.is_empty() && lines.is_empty() {
            lines.push(muted(
                match read {
                    Some(_) if self.settled() => "No runs yet",
                    _ => "Reading its runs…",
                }
                .into(),
            ));
        }
        runs.sort_by_key(|run| std::cmp::Reverse(run.started_ms));
        lines.extend(runs.iter().take(SHOWN).map(|run| line(run, width)));
        lines
    }
}

fn line(run: &Run, width: usize) -> Line<'static> {
    let (label, color) = run_label(&run.status);
    let at = DateTime::from_timestamp_millis(run.started_ms).map_or_else(String::new, when);
    let mut spans = vec![
        Span::styled(format!("{at:<20}"), Style::default().fg(MUTED)),
        Span::styled(label, Style::default().fg(color)),
    ];
    if let Some(error) = &run.error {
        let error = dialog::head(error, width.saturating_sub(40).max(10));
        spans.push(Span::styled(
            format!(" · {error}"),
            Style::default().fg(MUTED),
        ));
    }
    Line::from(spans)
}
