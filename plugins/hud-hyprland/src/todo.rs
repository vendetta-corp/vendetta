//! The built-in to-do section: the Personal Hub's unfinished tasks from
//! `hub_projection`, reread when the hub changes. It never edits them.
use crate::{
    section::{Color, Row, Section, Span, Text},
    tasks::{Due, Priority, Status, Tasks},
};
use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use muxscope_protocol::{Client, Event, Heartbeat, Topic};
use muxscope_ui_common::{
    icons::{Icon, IconSet},
    plugin::control_socket,
};
use serde_json::{Value, json};
use std::{
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};

pub const TITLE: &str = "To-do";
pub const ICON: Icon = Icon::Task;
const HUB: Duration = Duration::from_secs(10);
/// Without a change, the tasks are reread this often, and sooner after an error.
const REFRESH: Duration = Duration::from_secs(60);
const RETRY: Duration = Duration::from_secs(10);
const WATCHDOG: Duration = Duration::from_secs(120);
const TODAY: Color = Color::hex(0xf9e2af);

/// The hub's snapshot, or why it could not be read.
pub type Snapshot = Result<Value, String>;

/// The hub's tasks, reread on each change on a thread of their own. A lost
/// worker connection ends the feed, and with it the plugin.
pub fn feed() -> Result<Receiver<Result<Snapshot, String>>> {
    let client = Client::connect(&control_socket()?, "hud-hyprland")?;
    client.subscribe(&[Topic::Tasks, Topic::Resync])?;
    let (sender, receiver) = mpsc::channel();
    thread::Builder::new()
        .name("hud-todo".into())
        .spawn(move || {
            let heartbeat = Heartbeat::new("HUD to-do", WATCHDOG);
            let result = (|| -> Result<()> {
                loop {
                    heartbeat.beat();
                    let snapshot = client
                        .call_timeout("hub_projection", json!({}), HUB)
                        .map_err(|error| format!("{error:#}"));
                    let wait = if snapshot.is_ok() { REFRESH } else { RETRY };
                    if sender.send(Ok(snapshot)).is_err() {
                        return Ok(());
                    }
                    let deadline = Instant::now() + wait;
                    while Instant::now() < deadline {
                        heartbeat.beat();
                        ensure!(!client.closed(), "Control connection closed");
                        if let Some(event) = client.next_event(Duration::from_secs(1))?
                            && matches!(event, Event::Tasks | Event::Resync)
                        {
                            break;
                        }
                    }
                }
            })();
            if let Err(error) = result {
                let _ = sender.send(Err(format!("{error:#}")));
            }
        })?;
    Ok(receiver)
}

pub fn section(snapshot: &Snapshot, max: usize, now: DateTime<Utc>, icons: &IconSet) -> Section {
    let section = Section {
        title: TITLE.into(),
        icon: icons.get(ICON).into(),
        empty: "Nothing to do".into(),
        ..Section::default()
    };
    let tasks = match snapshot.clone().and_then(|value| Tasks::parse(&value, now)) {
        Ok(tasks) => tasks,
        Err(error) => return Section { error, ..section },
    };
    let mut summary = vec![Span {
        text: format!("{} open", tasks.tasks.len()),
        color: None,
    }];
    let overdue = tasks.overdue(now);
    if overdue > 0 {
        summary.push(Span {
            text: " · ".into(),
            color: None,
        });
        summary.push(Span::new(format!("{overdue} overdue"), Color::Error));
    }
    let rows = tasks
        .tasks
        .iter()
        .take(max)
        .map(|task| {
            // The chooser's status marks.
            let mark = match task.status {
                Status::Open => Span::new("○", Color::hex(0x7f849c)),
                Status::InProgress => Span::new("◐", Color::hex(0x89b4fa)),
                Status::Blocked => Span::new("⊘", Color::hex(0xf38ba8)),
            };
            let mut text = Vec::new();
            match task.priority {
                Priority::Urgent => text.push(Span::new("‼ ", Color::Error)),
                Priority::High => text.push(Span::new("! ", TODAY)),
                Priority::Normal | Priority::Low => {}
            }
            text.push(Span {
                text: task.title.clone(),
                color: None,
            });
            let (when, due) = task.when(tasks.zone, now);
            let color = match due {
                Due::Overdue => Color::Error,
                Due::Today => TODAY,
                Due::Later | Due::None => Color::Muted,
            };
            Row {
                icons: vec![mark],
                text: Text::Spans(text),
                detail: Text::Spans(vec![Span::new(when, color)]),
                tooltip: match &task.project {
                    Some(project) => format!("{} · {project}", task.title),
                    None => task.title.clone(),
                },
                ..Row::default()
            }
        })
        .collect();
    let more = tasks.tasks.len().saturating_sub(max);
    Section {
        summary: Text::Spans(summary),
        rows,
        footer: if more > 0 {
            format!("+{more} more").into()
        } else {
            Text::default()
        },
        ..section
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use muxscope_ui_common::icons::Icons;

    #[test]
    fn tasks_become_rows_and_errors_replace_them() {
        let now = "2026-10-27T10:00:00Z".parse().unwrap();
        let icons = IconSet::detect(Icons::Text);
        let snapshot = json!({
            "complete": true,
            "timezone": "UTC",
            "tasks": [
                {"id": "1", "hash": "a", "title": "Pay", "status": "open", "priority": "urgent",
                 "deadline": {"date": "2026-10-20", "zone": "UTC"}},
                {"id": "2", "hash": "b", "title": "Read", "status": "in_progress"},
                {"id": "3", "hash": "c", "title": "Walk", "status": "open"},
            ],
        });
        let section = section(&Ok(snapshot), 2, now, &icons);
        assert_eq!(section.rows.len(), 2);
        assert_eq!(section.footer, Text::from("+1 more"));
        assert_eq!(
            section.rows[0].text,
            Text::Spans(vec![
                Span::new("‼ ", Color::Error),
                Span {
                    text: "Pay".into(),
                    color: None
                }
            ])
        );
        assert_eq!(
            section.rows[0].detail,
            Text::Spans(vec![Span::new("overdue · Tue 20 Oct", Color::Error)])
        );
        assert_eq!(section.rows[1].icons[0].text, "◐");
        let Text::Spans(summary) = &section.summary else {
            panic!("a summary");
        };
        assert_eq!(summary[0].text, "3 open");
        assert_eq!(summary[2], Span::new("1 overdue", Color::Error));
        let failed = super::section(&Err("Personal hub is disabled".into()), 2, now, &icons);
        assert_eq!(failed.error, "Personal hub is disabled");
        assert!(failed.rows.is_empty());
    }
}
