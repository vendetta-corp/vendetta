//! What the panel shows: the live agents, running first and then most
//! recent, and a count of their states for the header.
use gtk::{glib, prelude::*};
use gtk4 as gtk;
use muxscope_protocol::{AgentInfo, Provider, State};
use muxscope_ui_common::{icons::IconSet, rank::ranked};
use ratatui::style::Color;

/// The chooser's state colors.
const STATES: [(State, &str); 5] = [
    (State::Running, "#a6e3a1"),
    (State::Input, "#f9e2af"),
    (State::Approval, "#f38ba8"),
    (State::Idle, "#89b4fa"),
    (State::Unknown, "#7f849c"),
];

pub const CSS: &str = "
    .hud-glyph { min-width: 1.3em; }
    .hud-place { margin-left: 6px; }
";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub provider: Provider,
    pub state: State,
    pub title: String,
    pub place: String,
    /// The tmux pane that opens it; empty for an agent outside tmux.
    pub pane: String,
}

pub fn rows(agents: &[AgentInfo], count: usize) -> Vec<Row> {
    ranked(agents, count)
        .iter()
        .map(|item| {
            let agent = item.agent;
            let title = if agent.title.trim().is_empty() {
                &item.placement.window_name
            } else {
                &agent.title
            };
            Row {
                provider: agent.provider,
                state: agent.state,
                title: literal(title),
                place: if agent.pane.is_empty() {
                    literal(&item.placement.project)
                } else {
                    literal(&format!(
                        "{}:{}",
                        item.placement.project, item.placement.window_index
                    ))
                },
                pane: agent.pane.clone(),
            }
        })
        .collect()
}

/// One line of plain text, bounded.
fn literal(value: &str) -> String {
    value
        .chars()
        .filter(|ch| !ch.is_control())
        .take(200)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn state_color(state: State) -> &'static str {
    STATES
        .iter()
        .find(|(candidate, _)| *candidate == state)
        .map_or("#7f849c", |(_, color)| color)
}

fn colored(glyph: &str, color: &str) -> String {
    format!(
        "<span foreground=\"{color}\">{}</span>",
        glib::markup_escape_text(glyph)
    )
}

/// How many agents are in each state, as Pango markup.
pub fn summary(agents: &[AgentInfo], icons: &IconSet) -> String {
    let parts: Vec<String> = STATES
        .iter()
        .filter_map(|(state, color)| {
            let count = agents.iter().filter(|agent| agent.state == *state).count();
            (count > 0).then(|| format!("{} {count}", colored(icons.state(*state), color)))
        })
        .collect();
    if parts.is_empty() {
        "none running".into()
    } else {
        parts.join("   ")
    }
}

/// A row that opens its agent when clicked, if it has a pane.
pub fn widget(row: &Row, icons: &IconSet, open: impl Fn(String) + 'static) -> gtk::Box {
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    line.add_css_class("panel-row");
    let (glyph, color) = icons.provider(row.provider);
    for markup in [
        colored(glyph, &hex(color)),
        colored(icons.state(row.state), state_color(row.state)),
    ] {
        let label = gtk::Label::new(None);
        label.set_markup(&markup);
        label.add_css_class("hud-glyph");
        line.append(&label);
    }
    let title = gtk::Label::new(Some(&row.title));
    title.set_hexpand(true);
    title.set_xalign(0.0);
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    line.append(&title);
    let place = gtk::Label::new(Some(&row.place));
    place.add_css_class("panel-muted");
    place.add_css_class("hud-place");
    place.set_ellipsize(gtk::pango::EllipsizeMode::Start);
    place.set_max_width_chars(18);
    line.append(&place);
    if !row.pane.is_empty() {
        line.add_css_class("panel-link");
        line.set_cursor_from_name(Some("pointer"));
        line.set_tooltip_text(Some("Open this agent"));
        let click = gtk::GestureClick::new();
        let pane = row.pane.clone();
        click.connect_released(move |_, _, _, _| open(pane.clone()));
        line.add_controller(click);
    }
    line
}

fn hex(color: Color) -> String {
    match color {
        Color::Rgb(red, green, blue) => format!("#{red:02x}{green:02x}{blue:02x}"),
        _ => "#cdd6f4".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use muxscope_protocol::Placement;
    use muxscope_ui_common::icons::Icons;

    fn agent(pid: u32, state: State, title: &str) -> AgentInfo {
        AgentInfo {
            provider: Provider::Claude,
            title: title.into(),
            state,
            pid,
            process_key: String::new(),
            project: "muxscope".into(),
            pane: format!("%{pid}"),
            window: format!("@{pid}"),
            updated_ms: i64::from(pid),
            tmux_session_id: "$1".into(),
            managed: true,
            pane_index: 0,
            window_index: 0,
            window_name: "Agents".into(),
            sessions: vec![Placement {
                tmux_session_id: "$1".into(),
                project: "muxscope".into(),
                window_index: 0,
                window_name: "Agents".into(),
            }],
        }
    }

    #[test]
    fn running_agents_lead_and_titles_stay_literal() {
        let agents = vec![
            agent(1, State::Idle, "Older <b>idle</b>\n"),
            agent(2, State::Running, ""),
            agent(3, State::Input, "Asks"),
        ];
        let rows = rows(&agents, 2);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].state, State::Running);
        assert_eq!(rows[0].title, "Agents");
        assert_eq!(rows[0].place, "muxscope:0");
        assert_eq!(rows[0].pane, "%2");
        let all = super::rows(&agents, 5);
        assert_eq!(all[2].title, "Older <b>idle</b>");
        let summary = summary(&agents, &IconSet::detect(Icons::Text));
        assert_eq!(
            summary,
            "<span foreground=\"#a6e3a1\">▶</span> 1   \
             <span foreground=\"#f9e2af\">?</span> 1   \
             <span foreground=\"#89b4fa\">○</span> 1"
        );
        assert_eq!(
            super::summary(&[], &IconSet::detect(Icons::Text)),
            "none running"
        );
    }
}
