//! A message's actions, `.` on it, as the apps' message menu: copy its
//! text, a code block, or a link; open a link; read it in full; reply. Picked
//! by digit, or ↑↓ and Enter.
use super::markdown::{clip, web_links};
use crate::dialog::{BG, BLUE, FG, MUTED};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph};
use vendetta_kit::markdown::{self, blocks};
use vendetta_kit::models::Message;

/// What an entry does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Act {
    Copy(String),
    Open(String),
    Read,
    Reply,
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
    let width = usize::from(area.width).saturating_sub(4).max(8);
    let mut lines = vec![Line::styled(
        "Message · 1–9 or ↑↓ Enter · Esc closes",
        Style::default().fg(MUTED),
    )];
    for (index, entry) in menu.entries.iter().enumerate() {
        let number = if index < 9 {
            format!("{} ", index + 1)
        } else {
            "  ".to_owned()
        };
        let selected = index == menu.at;
        let style = if selected {
            Style::default().fg(BLUE).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(FG)
        };
        lines.push(Line::from(vec![
            Span::styled(if selected { "▌" } else { " " }, Style::default().fg(BLUE)),
            Span::styled(number, Style::default().fg(MUTED)),
            Span::styled(clip(&entry.label, width), style),
        ]));
    }
    let height = (lines.len() as u16 + 2).min(area.height);
    let rect = Rect {
        y: area.y + area.height - height,
        height,
        ..area
    };
    frame.render_widget(Clear, rect);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(BLUE))
        .style(Style::default().bg(BG).fg(FG));
    let inner = block.inner(rect);
    frame.render_widget(block, rect);
    frame.render_widget(Paragraph::new(lines), inner);
}
