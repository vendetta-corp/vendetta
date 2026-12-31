//! The rows an owned panel shows, and the renderer that runs inside it.
use anyhow::Result;
use vendetta_protocol::{AgentInfo, Harnesses, IconRef, State};
use vendetta_ui_common::{
    icons::{Icon, IconSet, Icons},
    process::process_start,
    rank::ranked,
    team,
};

/// The chooser's manager color, and its quieter member tag.
const MANAGER: ratatui::style::Color = ratatui::style::Color::Rgb(245, 194, 231);
const MEMBER: ratatui::style::Color = ratatui::style::Color::Rgb(176, 140, 168);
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
    /// Its harness's icon; none for one the worker does not list.
    pub icon: Option<IconRef>,
    pub state: State,
    pub label: String,
    /// Where the agent's name starts in `label`, after its place.
    #[serde(default)]
    pub name_at: usize,
    /// It manages a team: `[Manager]` leads its name.
    #[serde(default)]
    pub manager: bool,
    /// The member tag naming its manager, drawn after its name.
    #[serde(default)]
    pub member: Option<String>,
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

/// The panel rows: running agents first, then most recent. The panel lists
/// every agent on its own, so a member names its manager.
pub fn rows(agents: &[AgentInfo], harnesses: &Harnesses, count: usize) -> Vec<Row> {
    let teams = vendetta_ui_common::rank::roster(agents);
    ranked(agents, count)
        .iter()
        .map(|item| {
            let place = clipped(
                &format!(
                    "{}:{} ",
                    item.placement.project, item.placement.window_index
                ),
                256,
            );
            let tags = teams.tags(&item.agent.conversation_key);
            Row {
                icon: harnesses
                    .get(item.agent.provider.as_str())
                    .map(|harness| harness.icon.clone()),
                state: item.agent.state,
                name_at: place.len(),
                label: format!("{place}{}", clipped(item.shown_title(), 256)),
                manager: tags.manager,
                member: tags.member,
            }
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
        let (provider, vendetta_ui_common::icons::Rgb(red, green, blue)) =
            icons.icon(row.icon.as_ref());
        let provider_color = Color::Rgb(red, green, blue);
        let color = match row.state {
            State::Running => Color::Rgb(166, 227, 161),
            State::Input => Color::Rgb(249, 226, 175),
            State::Approval => Color::Rgb(243, 139, 168),
            State::Limited => Color::Rgb(250, 179, 135),
            State::Idle => Color::Rgb(137, 180, 250),
            State::Unknown => Color::Rgb(127, 132, 156),
        };
        let mut spans = vec![
            Span::styled(format!("{provider} "), provider_color),
            Span::styled(format!("{} ", icons.state(row.state)), color),
        ];
        let at = if row.label.is_char_boundary(row.name_at) {
            row.name_at
        } else {
            0
        };
        let (place, name) = row.label.split_at(at);
        // The name gives way before its tags; the place keeps at most half.
        let room = usize::from(inner.width).saturating_sub(Line::from(spans.clone()).width());
        let place = team::head(place, team::width(place).min(room / 2));
        let fitted = team::fit(
            name,
            row.manager,
            icons.get(Icon::Manager),
            row.member.as_deref(),
            room.saturating_sub(team::width(&place)),
        );
        spans.push(Span::raw(place));
        if !fitted.manager.is_empty() {
            spans.push(Span::styled(
                fitted.manager,
                Style::default().fg(MANAGER).bold(),
            ));
        }
        spans.push(Span::raw(fitted.name));
        if !fitted.member.is_empty() {
            spans.push(Span::styled(fitted.member, MEMBER));
        }
        frame.render_widget(
            Paragraph::new(Line::from(spans)),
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
    use vendetta_protocol::Placement;

    fn harnesses() -> Harnesses {
        serde_json::from_value(serde_json::json!([{
            "id": "codex", "name": "Codex", "capabilities": [],
            "icon": {"glyph": "\u{ec81}", "fallback": "Codex", "color": "#cba6f7"},
        }]))
        .unwrap()
    }

    fn agent(pid: u32, state: State, updated_ms: i64) -> AgentInfo {
        AgentInfo {
            early_keys: Vec::new(),
            chat: None,
            process_key_spent: false,
            provider: serde_json::from_value(serde_json::json!("codex")).unwrap(),
            title: "界 Task".into(),
            state,
            pid,
            process_key: String::new(),
            project: "project".into(),
            project_id: String::new(),
            project_name: String::new(),
            branch: String::new(),
            checkout: None,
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
            master: false,
            muted: false,
            conversation_key: String::new(),
            manager: false,
            managers: Vec::new(),
            team_working: false,
            team_member: None,
            owner_only: false,
            team_updates: None,
            idle_member_ms: None,
            sandbox: None,
            worker: None,
            shared: None,
            shares: Vec::new(),
            id: String::new(),
            session_id: String::new(),
            cwd: Default::default(),
            question_pending: false,
            saves_messages: false,
            saves_voice: false,
            takes_given: false,
            starting: false,
            bridge_stale_ms: None,
            limit_resets_ms: None,
            auth_failed: None,
            stale_build: None,
            launch_token: None,
            server_key: None,
            kept: false,
            ephemeral: false,
            annotations: Default::default(),
            log_chat: None,
            picture: None,
            deletes_ms: None,
            deletion: None,
            quiet: false,
            quiet_schedule: false,
            quiet_group: false,
            flagged: false,
            declared: None,
            stopping_ms: None,
            created_ms: None,
            background: None,
            running_jobs: 0,
            turn_started_ms: None,
            permission_mode: None,
            choice_ms: None,
            compacting_ms: None,
            headless: false,
        }
    }

    #[test]
    fn rectangular_rows_keep_icons_titles_and_literal_data() {
        let mut agents = vec![agent(1, State::Running, 1)];
        agents[0].title = "界 #[reverse]\x1b\nTask".into();
        let rows = rows(&agents, &harnesses(), 3);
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
    fn an_agent_of_an_unknown_harness_shows_the_generic_icon() {
        let rows = rows(&[agent(1, State::Running, 1)], &Harnesses::default(), 3);
        assert!(rows[0].icon.is_none());
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(48, 3)).unwrap();
        terminal
            .draw(|frame| draw(frame, &rows, &IconSet::detect(Icons::Text)))
            .unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(text.contains("Agent ▶ project:1"), "{text}");
    }

    #[test]
    fn empty_titles_fall_back_to_the_window_name() {
        let mut agents = vec![agent(2, State::Idle, 1)];
        agents[0].title.clear();
        assert_eq!(rows(&agents, &harnesses(), 3)[0].label, "project:2 tab");
    }

    #[test]
    fn a_manager_is_tagged_and_a_member_names_it_as_the_name_gives_way() {
        let mut agents = vec![
            agent(1, State::Running, 2),
            agent(2, State::Running, 1),
            agent(3, State::Idle, 0),
        ];
        agents[0].title = "Lead".into();
        agents[0].conversation_key = "lead".into();
        agents[0].manager = true;
        agents[1].title = "Fix the flaky parser test".into();
        agents[1].conversation_key = "member".into();
        agents[1].managers = vec!["lead".into()];
        agents[2].conversation_key = "stray".into();
        agents[2].managers = vec!["gone".into()];
        let rows = rows(&agents, &harnesses(), 3);
        assert!(rows[0].manager && rows[0].member.is_none());
        assert_eq!(rows[1].member.as_deref(), Some("↳ Lead"));
        assert_eq!(
            &rows[1].label[rows[1].name_at..],
            "Fix the flaky parser test"
        );
        assert_eq!(rows[2].member, None, "an unlisted manager");
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(36, 5)).unwrap();
        terminal
            .draw(|frame| draw(frame, &rows, &IconSet::detect(Icons::Text)))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let lines: Vec<String> = (0..5)
            .map(|y| (0..36).map(|x| buffer[(x, y)].symbol()).collect())
            .collect();
        assert!(lines[1].contains("[Manager] Lead"), "{lines:#?}");
        assert!(
            lines[2].contains("Fix t") && lines[2].contains("… ↳ Lead"),
            "{lines:#?}"
        );
    }
}
