//! The built-in notifications section: the worker's alerts, newest first.
//! While the card is folded, each shows for a few seconds after it came;
//! hovering shows the newest of them all, scrolling past a few rows.
use crate::section::{Color, Row, Section, Span, Text};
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
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Notice {
    pub id: u64,
    pub title: String,
    #[serde(default)]
    pub body: String,
    pub at_ms: i64,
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
    seconds: u64,
    max: usize,
    visible: usize,
    now_ms: i64,
    icons: &IconSet,
) -> Section {
    let window = i64::try_from(seconds.saturating_mul(1000)).unwrap_or(i64::MAX);
    let shown = &notices[..notices.len().min(max)];
    let fresh = shown
        .iter()
        .take_while(|notice| now_ms - notice.at_ms < window)
        .count();
    let rows = shown
        .iter()
        .map(|notice| {
            // A label the worker adds goes on the same line.
            let body = notice
                .body
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
            let mut text = vec![Span {
                text: notice.title.clone(),
                color: None,
            }];
            if !body.is_empty() {
                text.push(Span::new(format!("  {body}"), Color::Muted));
            }
            Row {
                text: Text::Spans(text),
                detail: ago(now_ms - notice.at_ms).into(),
                tooltip: notice.body.clone(),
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
        visible,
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
        let notice = |id: u64, ago: i64, body: &str| Notice {
            id,
            title: format!("Agent {id}"),
            body: body.into(),
            at_ms: now - ago,
        };
        let notices = [
            notice(4, 1_000, "The tests pass.\nlaptop"),
            notice(3, 9_000, ""),
            notice(2, 61_000, "Needs input"),
            notice(1, 7_200_000, ""),
        ];
        let icons = IconSet::detect(Icons::Text);
        let section = section(&notices, 10, 3, 8, now, &icons);
        assert_eq!((section.peek, section.visible), (2, 8));
        assert_eq!(section.rows.len(), 3, "the newest max only");
        assert_eq!(
            section.rows[0].text,
            Text::Spans(vec![
                Span {
                    text: "Agent 4".into(),
                    color: None
                },
                Span::new("  The tests pass. · laptop", Color::Muted)
            ])
        );
        assert_eq!(section.rows[0].detail, Text::from("now"));
        assert_eq!(section.rows[2].detail, Text::from("1m"));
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
        section(notices, 10, 50, 8, now, &IconSet::detect(Icons::Text))
    }
}
