//! A message's actions, `.` on it, as the apps' message menu: copy its
//! text, a code block, or a link; open a link; read it in full; reply. Picked
//! by digit, or ↑↓ and Enter.
use super::markdown::{clip, web_links};
use crate::dialog::{BLUE, FG, MUTED};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};
use vendetta_app_wire::Receipt;
use vendetta_kit::markdown::{self, blocks};
use vendetta_kit::models::{Delivery, Message};

/// What an entry does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Act {
    Copy(String),
    Open(String),
    Read,
    Reply,
    /// The owner's own message: send a failed or refused one again, discard a
    /// failed one, or, while it waits, stop the turn so it goes now, or cancel it.
    SendAgain,
    Discard,
    SendNow,
    Cancel,
    /// In a group: ask a member again or let it answer, take back what it was asked, and open
    /// a member's own chat.
    AskAgain {
        row: u64,
        no: u32,
    },
    CancelAsk {
        row: u64,
        no: u32,
    },
    OpenChat(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub label: String,
    pub act: Act,
}

/// The open menu: the message's id and its entries, `at` highlighted.
#[derive(Clone, Debug)]
pub(crate) struct Menu {
    pub message: String,
    pub entries: Vec<Entry>,
    pub at: usize,
}

/// A message's entries; `opens` when links can open on this screen.
pub(crate) fn entries(message: &Message, opens: bool) -> Vec<Entry> {
    let mut out = Vec::new();
    let text = message.text.trim();
    if !text.is_empty() {
        out.push(Entry {
            label: "Copy text".into(),
            act: Act::Copy(text.to_owned()),
        });
    }
    let codes: Vec<(Option<String>, String)> = blocks(&message.text)
        .into_iter()
        .filter_map(|block| match block {
            markdown::Block::Code { language, text } => Some((language, text)),
            _ => None,
        })
        .collect();
    for (language, code) in &codes {
        let first = code
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or_default();
        let mut label = "Copy code".to_owned();
        if let Some(language) = language {
            label.push_str(&format!(" · {language}"));
        }
        if codes.len() > 1 {
            label.push_str(&format!(" · {}", first.trim()));
        }
        out.push(Entry {
            label,
            act: Act::Copy(code.clone()),
        });
    }
    let links = message
        .links
        .clone()
        .filter(|links| !links.is_empty())
        .unwrap_or_else(|| web_links(&message.text));
    for link in &links {
        let shown = shown_url(link);
        if opens {
            out.push(Entry {
                label: format!("Open link · {shown}"),
                act: Act::Open(link.clone()),
            });
        }
        out.push(Entry {
            label: format!("Copy link · {shown}"),
            act: Act::Copy(link.clone()),
        });
    }
    if !text.is_empty() {
        out.push(Entry {
            label: "Read in full".into(),
            act: Act::Read,
        });
    }
    out.push(Entry {
        label: "Reply".into(),
        act: Act::Reply,
    });
    out
}

/// The press that stops the agent's turn so the owner's waiting message goes next.
pub(crate) const SEND_NOW: &str = "n:now";
/// The press that takes the owner's waiting message back before the agent has it.
pub(crate) const CANCEL_WAITING: &str = "n:cancel";

/// The owner's own message's entries, as the apps' menu has them: Send now
/// while it waits on a `working` agent, Cancel while Vendetta can still keep
/// it back, Send again on a failed or refused send that can go `again` as it
/// was, warning when it may run `twice`, and Discard on a failed one.
pub(crate) fn own_entries(
    message: &Message,
    working: bool,
    again: bool,
    twice: bool,
) -> Vec<Entry> {
    let entry = |label: &str, act| Entry {
        label: label.into(),
        act,
    };
    let mut out = Vec::new();
    if !message.is_own() {
        return out;
    }
    let failed = message.delivery == Some(Delivery::Failed);
    let rejected = message.delivery == Some(Delivery::Rejected);
    if message.receipt == Some(Receipt::Waiting) && !failed && !rejected {
        if working && !message.is_held() {
            out.push(entry("Send now · stops the agent's turn", Act::SendNow));
        }
        if message.cancellable || message.is_held() {
            out.push(entry("Cancel · it is never sent", Act::Cancel));
        }
    }
    if again {
        let label = if twice {
            "Send again · check the chat first: it may run twice"
        } else {
            "Send again"
        };
        out.push(entry(label, Act::SendAgain));
    }
    if failed && message.client_id.is_some() {
        out.push(entry("Discard", Act::Discard));
    }
    out
}

fn shown_url(url: &str) -> &str {
    url.strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url)
}

/// Whether a link opens on the screen the chooser shows on: not over SSH,
/// where it would open on the host instead.
pub(crate) fn opens_here() -> bool {
    std::env::var_os("SSH_CONNECTION").is_none()
        && (cfg!(target_os = "macos")
            || std::env::var_os("WAYLAND_DISPLAY").is_some()
            || std::env::var_os("DISPLAY").is_some())
}

/// Opens `url` in the desktop's browser, detached.
pub(crate) fn open(url: &str) -> std::io::Result<()> {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(opener)
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(drop)
}

/// The menu at the bottom of `area`, over the transcript.
pub(crate) fn draw(frame: &mut Frame, area: Rect, menu: &Menu) {
    let labels: Vec<(&str, bool)> = menu
        .entries
        .iter()
        .map(|e| (e.label.as_str(), true))
        .collect();
    draw_list(
        frame,
        area,
        "Message · 1–9 or ↑↓ Enter · Esc closes",
        &labels,
        menu.at,
    );
}

/// A numbered menu titled `title` at the bottom of `area`, `at` highlighted;
/// an entry not enabled now is dimmed.
pub(crate) fn draw_list(
    frame: &mut Frame,
    area: Rect,
    title: &str,
    labels: &[(&str, bool)],
    at: usize,
) {
    let width = usize::from(area.width).saturating_sub(4).max(8);
    let mut lines = vec![Line::styled(title.to_owned(), Style::default().fg(MUTED))];
    for (index, &(label, enabled)) in labels.iter().enumerate() {
        let number = if index < 9 {
            format!("{} ", index + 1)
        } else {
            "  ".to_owned()
        };
        let selected = index == at;
        let style = match (selected, enabled) {
            (_, false) => Style::default().fg(MUTED),
            (true, true) => Style::default().fg(BLUE).add_modifier(Modifier::BOLD),
            (false, true) => Style::default().fg(FG),
        };
        lines.push(Line::from(vec![
            Span::styled(if selected { "▌" } else { " " }, Style::default().fg(BLUE)),
            Span::styled(number, Style::default().fg(MUTED)),
            Span::styled(clip(label, width), style),
        ]));
    }
    let height = (lines.len() as u16 + 2).min(area.height);
    let rect = Rect {
        y: area.y + area.height - height,
        height,
        ..area
    };
    crate::dialog::scrim(frame, rect);
    let block = Block::default()
        .borders(ratatui::widgets::Borders::TOP)
        .border_set(crate::dialog::BLANK)
        .style(Style::default().bg(crate::dialog::RAISED).fg(FG));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    frame.render_widget(Paragraph::new(lines), inner);
}
