//! The built-in notifications section: the worker's alerts, newest first,
//! each with its agent, project, what happened, and all it said, its Markdown
//! shown as it would be in its chat. While the
//! card is folded, each shows for a few seconds after it came, over a bar
//! that runs out with it; hovering shows them all, scrolling past a few.
use crate::{
    config, markdown,
    section::{Color, Row, Section, Span, Text, Timer},
};
use anyhow::{Result, ensure};
use muxscope_protocol::{Client, Heartbeat, Topic};
use muxscope_ui_common::{
    icons::{Icon, IconSet},
    plugin::control_socket,
};
use serde::Deserialize;
use serde_json::json;
use std::{
    sync::mpsc::{self, Receiver},
    thread,
    time::Duration,
};

pub const ID: &str = "notifications";
pub const TITLE: &str = "Notifications";
pub const ICON: Icon = Icon::Bell;
const READ: Duration = Duration::from_secs(5);
const WAIT: Duration = Duration::from_secs(1);
const WATCHDOG: Duration = Duration::from_secs(120);

/// One alert, as the worker keeps it.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Notice {
    pub id: u64,
    pub agent: String,
    pub project: String,
    /// The tmux pane it ran in, which a click opens; empty outside tmux.
    pub pane: String,
    pub event: String,
    /// All the agent said, or what it asks, in lines.
    pub text: String,
    pub at_ms: i64,
}

/// The chooser's state colors for what happened.
fn event_color(event: &str) -> Color {
    match event {
        "finished" => Color::hex(0xa6e3a1),
        "needs input" => Color::hex(0xf9e2af),
        "needs approval" => Color::hex(0xf38ba8),
        "test" => Color::Primary,
        _ => Color::Error,
    }
}

/// The worker's alerts, reread on each new one on a thread of their own. A
/// lost worker connection ends the feed, and with it the plugin.
pub fn feed() -> Result<Receiver<Result<Vec<Notice>, String>>> {
    let client = Client::connect(&control_socket()?, "hud")?;
    client.subscribe(&[Topic::Notifications, Topic::Resync])?;
    let (sender, receiver) = mpsc::channel();
    thread::Builder::new()
        .name("hud-notifications".into())
        .spawn(move || {
            let heartbeat = Heartbeat::new("HUD notifications", WATCHDOG);
            let result = (|| -> Result<()> {
                loop {
                    heartbeat.beat();
                    if sender.send(Ok(read(&client)?)).is_err() {
                        return Ok(());
                    }
                    loop {
                        heartbeat.beat();
                        ensure!(!client.closed(), "Control connection closed");
                        if client.next_event(WAIT)?.is_some() {
                            // Alerts that came together are read once.
                            client.drain_events()?;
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

fn read(client: &Client) -> Result<Vec<Notice>> {
    #[derive(Deserialize)]
    struct Read {
        notifications: Vec<Notice>,
    }
    let read: Read =
        serde_json::from_value(client.call_timeout("notifications", json!({}), READ)?)?;
    Ok(read.notifications)
}

/// The newest `max` alerts, newest first: those younger than `seconds` lead
/// and stay shown while folded, and `visible` rows show before the rest scroll.
pub fn section(
    notices: &[Notice],
    settings: &config::Notifications,
    now_ms: i64,
    icons: &IconSet,
) -> Section {
    let window = i64::try_from(settings.seconds.saturating_mul(1000)).unwrap_or(i64::MAX);
    let shown = &notices[..notices.len().min(settings.max)];
    let fresh = shown
        .iter()
        .take_while(|notice| now_ms - notice.at_ms < window)
        .count();
    let rows = shown
        .iter()
        .enumerate()
        .map(|(index, notice)| {
            // The project first, so a long agent title never hides it.
            let mut text = Vec::new();
            if !notice.project.is_empty() {
                text.push(Span::plain(&notice.project).bold());
                text.push(Span::new(" · ", Color::Muted));
            }
            text.push(Span::plain(&notice.agent).bold());
            Row {
                text: Text::Spans(text),
                detail: Text::Spans(vec![
                    Span::new(&notice.event, event_color(&notice.event)),
                    Span::new(format!(" · {}", ago(now_ms - notice.at_ms)), Color::Muted),
                ]),
                note: markdown::text(&notice.text),
                agent: Some(notice.pane.clone()).filter(|pane| !pane.is_empty()),
                timer: (index < fresh).then_some(Timer {
                    start_ms: notice.at_ms,
                    end_ms: notice.at_ms.saturating_add(window),
                }),
                ..Row::default()
            }
        })
        .collect();
    Section {
        title: TITLE.into(),
        icon: icons.get(ICON).into(),
        summary: if fresh > 0 {
            Text::Spans(vec![Span::new(format!("{fresh} new"), Color::Primary)])
        } else {
            Text::default()
        },
        rows,
        empty: "No notifications yet".into(),
        peek: fresh,
        visible: settings.visible,
        lines: settings.lines,
        font_size: settings.font_size,
        ..Section::default()
    }
}

/// How long ago, briefly.
fn ago(ms: i64) -> String {
    let seconds = ms.max(0) / 1000;
    match seconds {
        0..60 => "now".into(),
        60..3600 => format!("{}m", seconds / 60),
        3600..86_400 => format!("{}h", seconds / 3600),
        _ => format!("{}d", seconds / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use muxscope_ui_common::icons::Icons;

    #[test]
    fn fresh_alerts_lead_and_older_ones_wait_in_the_history() {
        let now = 1_000_000;
        let notice = |id: u64, ago: i64, text: &str| Notice {
            id,
            agent: format!("Agent {id}"),
            project: "muxscope".into(),
            pane: format!("%{id}"),
            event: "finished".into(),
            text: text.into(),
            at_ms: now - ago,
        };
        let notices = [
            notice(4, 1_000, "The tests pass.\nAll of them.\n"),
            notice(3, 9_000, ""),
            notice(2, 61_000, "Which branch?"),
            notice(1, 7_200_000, ""),
        ];
        let icons = IconSet::detect(Icons::Text);
        let settings = config::Notifications {
            max: 3,
            ..config::Notifications::default()
        };
        let section = section(&notices, &settings, now, &icons);
        assert_eq!((section.peek, section.visible, section.lines), (2, 8, 6));
        assert_eq!(section.rows.len(), 3, "the newest max only");
        // The project, then the agent, both bold; what happened at the right.
        assert_eq!(
            section.rows[0].text,
            Text::Spans(vec![
                Span::plain("muxscope").bold(),
                Span::new(" · ", Color::Muted),
                Span::plain("Agent 4").bold(),
            ])
        );
        assert_eq!(
            section.rows[0].detail,
            Text::Spans(vec![
                Span::new("finished", Color::hex(0xa6e3a1)),
                Span::new(" · now", Color::Muted),
            ])
        );
        // A click opens the agent's pane.
        assert_eq!(section.rows[0].agent.as_deref(), Some("%4"));
        // All it said, in its lines, under the row; a bar runs out with it.
        assert_eq!(
            section.rows[0].note,
            Text::Spans(vec![Span::plain("The tests pass.\nAll of them.")])
        );
        assert_eq!(
            section.rows[0].timer,
            Some(Timer {
                start_ms: now - 1_000,
                end_ms: now + 9_000
            })
        );
        assert_eq!(section.rows[0].timer.unwrap().remaining(now), 0.9);
        assert!(section.rows[2].timer.is_none(), "timed out");
        assert_eq!(section.rows[2].detail.spans()[1].text, " · 1m");
        assert_eq!(
            section.summary,
            Text::Spans(vec![Span::new("2 new", Color::Primary)])
        );
        // Once they time out, none show while folded.
        let later = section_at(&notices, now + 60_000);
        assert_eq!(later.peek, 0);
        assert!(later.summary.is_empty());
    }

    fn section_at(notices: &[Notice], now: i64) -> Section {
        section(
            notices,
            &config::Notifications::default(),
            now,
            &IconSet::detect(Icons::Text),
        )
    }
}
