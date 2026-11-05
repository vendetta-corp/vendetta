//! The rows an owned panel shows, and the renderer that runs inside it.
use anyhow::Result;
use muxscope_protocol::{AgentInfo, Provider, State};
use muxscope_ui_common::{
    icons::{IconSet, Icons},
    process::process_start,
    rank::ranked,
};
use ratatui::text::Span;
use serde::{Deserialize, Serialize};
use std::{fs, path::Path, time::Duration};

pub fn clipped(value: &str, width: usize) -> String {
    let mut text = String::new();
    let mut used = 0;
    for ch in value.chars().filter(|ch| !ch.is_control()) {
        let cells = Span::raw(ch.to_string()).width();
        if used + cells > width {
            break;
        }
        text.push(ch);
        used += cells;
    }
    text
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Row {
    pub provider: Provider,
    pub state: State,
    pub label: String,
}

#[derive(Serialize, Deserialize)]
pub struct Display {
    pub rows: Vec<Row>,
    pub icons: String,
    pub updated_ms: i64,
}

pub fn icon_name(mode: Icons) -> &'static str {
    match mode {
        Icons::Auto => "auto",
        Icons::Nerd => "nerd",
        Icons::Text => "text",
    }
}

/// The panel rows: running agents first, then most recent.
pub fn rows(agents: &[AgentInfo], count: usize) -> Vec<Row> {
    ranked(agents, count)
        .iter()
        .map(|item| Row {
            provider: item.agent.provider,
            state: item.agent.state,
            label: clipped(
                &format!(
                    "{}:{} {}",
                    item.placement.project,
                    item.placement.window_index,
                    if item.agent.title.is_empty() {
                        &item.placement.window_name
                    } else {
                        &item.agent.title
                    }
                ),
                512,
            ),
        })
        .collect()
}

fn draw(frame: &mut ratatui::Frame, rows: &[Row], icons: &IconSet) {
    use ratatui::{
        layout::Rect,
        style::{Color, Style},
        text::{Line, Span},
        widgets::{Block, BorderType, Borders, Paragraph},
    };
    let area = frame.area();
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::Rgb(137, 180, 250)))
        .style(
            Style::default()
                .bg(Color::Rgb(30, 30, 46))
                .fg(Color::Rgb(205, 214, 244)),
        );
    let inner = block.inner(area);
    frame.render_widget(block, area);
    for (index, row) in rows.iter().take(inner.height as usize).enumerate() {
        let (provider, provider_color) = icons.provider(row.provider);
        let color = match row.state {
            State::Running => Color::Rgb(166, 227, 161),
            State::Input => Color::Rgb(249, 226, 175),
            State::Approval => Color::Rgb(243, 139, 168),
            State::Idle => Color::Rgb(137, 180, 250),
            State::Unknown => Color::Rgb(127, 132, 156),
        };
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(format!("{provider} "), provider_color),
                Span::styled(format!("{} ", icons.state(row.state)), color),
                Span::raw(&row.label),
            ])),
            Rect::new(inner.x, inner.y + index as u16, inner.width, 1),
        );
    }
}

/// Draw the owned panel until its data file or its parent process goes away.
pub fn view(path: &Path, parent: u32, parent_start: &str) -> Result<()> {
    let mut terminal = ratatui::init();
    let result = (|| -> Result<()> {
        let mut mode = Icons::Auto;
        let mut icons = IconSet::detect(mode);
        let mut previous = Vec::new();
        let mut size = None;
        while process_start(parent) == parent_start {
            let Ok(raw) = fs::read(path) else {
                break;
            };
            let next_size = terminal.size()?;
            if raw != previous || size != Some(next_size) {
                let display: Display = serde_json::from_slice(&raw)?;
                let next = match display.icons.as_str() {
                    "nerd" => Icons::Nerd,
                    "text" => Icons::Text,
                    _ => Icons::Auto,
                };
                if mode != next {
                    mode = next;
                    icons = IconSet::detect(mode);
                }
                terminal.draw(|frame| draw(frame, &display.rows, &icons))?;
                previous = raw;
                size = Some(next_size);
            }
            if crossterm::event::poll(Duration::from_millis(200))? {
                let _ = crossterm::event::read()?;
            }
        }
        Ok(())
    })();
    ratatui::restore();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use muxscope_protocol::Placement;

    fn agent(pid: u32, state: State, updated_ms: i64) -> AgentInfo {
        AgentInfo {
            provider: Provider::Codex,
            title: "界 Task".into(),
            state,
            pid,
            process_key: String::new(),
            project: "project".into(),
            pane: format!("%{pid}"),
            window: format!("@{pid}"),
            updated_ms,
            tmux_session_id: "$1".into(),
            managed: false,
            pane_index: 0,
            window_index: pid,
            window_name: "tab".into(),
            sessions: vec![Placement {
                tmux_session_id: "$1".into(),
                project: "project".into(),
                window_index: pid,
                window_name: "tab".into(),
            }],
            muted: false,
            machine: None,
        }
    }

    #[test]
    fn rectangular_rows_keep_icons_titles_and_literal_data() {
        let mut agents = vec![agent(1, State::Running, 1)];
        agents[0].title = "界 #[reverse]\x1b\nTask".into();
        let rows = rows(&agents, 3);
        assert_eq!(rows[0].label, "project:1 界 #[reverse]Task");
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(48, 3)).unwrap();
        terminal
            .draw(|frame| draw(frame, &rows, &IconSet::detect(Icons::Text)))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let text: String = buffer.content().iter().map(|cell| cell.symbol()).collect();
        assert!(text.contains("Codex ▶ project:1"));
        assert!(text.contains("#[reverse]Task"));
        assert!(text.contains('╭') && text.contains('╯'));
        assert_eq!(buffer[(7, 1)].fg, ratatui::style::Color::Rgb(166, 227, 161));
        assert_eq!(clipped("界ab", 3), "界a");
    }

    #[test]
    fn empty_titles_fall_back_to_the_window_name() {
        let mut agents = vec![agent(2, State::Idle, 1)];
        agents[0].title.clear();
        assert_eq!(rows(&agents, 3)[0].label, "project:2 tab");
    }
}
