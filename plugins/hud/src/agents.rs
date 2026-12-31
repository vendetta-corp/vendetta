//! The built-in agents section: the worker's live agents, running first and
//! then most recent, with a count of their states. A click opens one.
use crate::section::{Color, Row, Section, Span, Text};
use anyhow::{Result, ensure};
use std::{
    sync::mpsc::{self, Receiver},
    thread,
    time::Duration,
};
use vendetta_plugin_rt::Feed;
use vendetta_protocol::{AgentInfo, Harnesses, State};
use vendetta_protocol_rt::Heartbeat;
use vendetta_ui_common::{
    icons::{Icon, IconSet, Rgb},
    rank::ranked,
    team::MANAGER_TAG,
};

pub const TITLE: &str = "Agents";
pub const ICON: Icon = Icon::Active;
const FEED: Duration = Duration::from_millis(200);
const WATCHDOG: Duration = Duration::from_secs(120);

/// The chooser's state colors.
const STATES: [(State, Color); 5] = [
    (State::Running, Color::hex(0xa6e3a1)),
    (State::Input, Color::hex(0xf9e2af)),
    (State::Approval, Color::hex(0xf38ba8)),
    (State::Idle, Color::hex(0x89b4fa)),
    (State::Unknown, Color::hex(0x7f849c)),
];

/// The worker's agents, and the harnesses that say how each shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Listing {
    pub agents: Vec<AgentInfo>,
    pub harnesses: Harnesses,
}

pub type Agents = Result<Listing, String>;

/// The worker's agents, reread on each change on a thread of their own. A
/// lost worker connection ends the feed, and with it the plugin.
pub fn feed() -> Result<Receiver<Agents>> {
    let mut feed = Feed::connect("hud")?;
    let (sender, receiver) = mpsc::channel();
    thread::Builder::new()
        .name("hud-agents".into())
        .spawn(move || {
            let heartbeat = Heartbeat::new("HUD agents", WATCHDOG);
            let result = (|| -> Result<()> {
                let mut sent: Option<Listing> = None;
                loop {
                    heartbeat.beat();
                    feed.wait(FEED)?;
                    ensure!(!feed.closed(), "Control connection closed");
                    let mut next = sent.clone().unwrap_or_default();
                    if feed.dirty() {
                        match feed.agents() {
                            Ok(agents) => next.agents = agents,
                            Err(error) => eprintln!("vendetta-hud: {error:#}"),
                        }
                    }
                    next.harnesses = feed.harnesses().clone();
                    if sent.as_ref() != Some(&next) && !feed.dirty() {
                        if sender.send(Ok(next.clone())).is_err() {
                            return Ok(());
                        }
                        sent = Some(next);
                    }
                }
            })();
            if let Err(error) = result {
                let _ = sender.send(Err(format!("{error:#}")));
            }
        })?;
    Ok(receiver)
}

/// The chooser's manager color, and its quieter member tag.
const MANAGER: Color = Color::hex(0xf5c2e7);
const MEMBER: Color = Color::hex(0xb08ca8);

fn state_color(state: State) -> Color {
    STATES
        .iter()
        .find(|(candidate, _)| *candidate == state)
        .map_or(Color::Muted, |(_, color)| *color)
}

fn terminal_color(Rgb(red, green, blue): Rgb) -> Color {
    Color::Rgb(red, green, blue)
}

pub fn section(listing: &Listing, max: usize, icons: &IconSet) -> Section {
    let agents = listing.agents.as_slice();
    let mut summary = Vec::new();
    for (state, color) in STATES {
        let count = agents.iter().filter(|agent| agent.state == state).count();
        if count > 0 {
            if !summary.is_empty() {
                summary.push(Span::plain("   "));
            }
            summary.push(Span::new(icons.state(state), color));
            summary.push(Span::plain(format!(" {count}")));
        }
    }
    // Every agent the worker lists, so a member's manager has its name.
    let teams = vendetta_ui_common::rank::roster(agents);
    let rows = ranked(agents, max)
        .iter()
        .map(|item| {
            let agent = item.agent;
            let (glyph, color) = icons.harness(listing.harnesses.get(agent.provider.as_str()));
            let title = item.shown_title();
            // The HUD lists every agent on its own: a manager's tag leads its
            // name, and a member's names its manager after it.
            let tags = teams.tags(&agent.conversation_key);
            let mut text = Vec::new();
            if tags.manager {
                let mut tag = Span::new(format!("{MANAGER_TAG} "), MANAGER);
                tag.bold = true;
                text.push(tag);
            }
            text.push(Span::plain(title.trim()));
            let tag = tags.member.map_or_else(Text::default, |member| {
                Text::Spans(vec![Span::new(member, MEMBER)])
            });
            let place = if agent.pane.is_empty() {
                item.placement.project.clone()
            } else {
                format!("{}:{}", item.placement.project, item.placement.window_index)
            };
            let mut shown = vec![
                Span::new(glyph, terminal_color(color)),
                Span::new(icons.state(agent.state), state_color(agent.state)),
            ];
            if agent.muted {
                shown.push(Span::new(icons.get(Icon::Muted), Color::Muted));
            }
            Row {
                icons: shown,
                text: Text::Spans(text),
                tag,
                detail: place.into(),
                tooltip: "Open this agent".into(),
                agent: Some(agent.process_key.clone()),
                ..Row::default()
            }
        })
        .collect();
    Section {
        title: TITLE.into(),
        icon: icons.get(ICON).into(),
        summary: if summary.is_empty() {
            "none running".into()
        } else {
            Text::Spans(summary)
        },
        rows,
        empty: "No agents are running".into(),
        ..Section::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_protocol::Placement;
    use vendetta_ui_common::icons::Icons;

    fn listing(agents: Vec<AgentInfo>) -> Listing {
        Listing {
            agents,
            harnesses: serde_json::from_value(serde_json::json!([{
                "id": "claude", "name": "Claude", "capabilities": [],
                "icon": {"glyph": "\u{ec82}", "fallback": "Claude", "color": "#fab387"},
            }]))
            .unwrap(),
        }
    }

    fn agent(pid: u32, state: State, title: &str) -> AgentInfo {
        AgentInfo {
            early_keys: Vec::new(),
            log_chat: None,
            chat: None,
            process_key_spent: false,
            provider: serde_json::from_value(serde_json::json!("claude")).unwrap(),
            title: title.into(),
            state,
            pid,
            process_key: format!("boot:claude:{pid}:1"),
            project: "vendetta".into(),
            project_id: String::new(),
            project_name: String::new(),
            branch: String::new(),
            checkout: None,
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
                project: "vendetta".into(),
                window_index: 0,
                window_name: "Agents".into(),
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
    fn a_row_leads_with_its_harness_icon_and_an_unknown_harness_with_the_generic_one() {
        let icons = IconSet::detect(Icons::Text);
        let known = section(&listing(vec![agent(1, State::Idle, "Known")]), 5, &icons);
        assert_eq!(
            known.rows[0].icons[0],
            Span::new("Claude", Color::Rgb(0xfa, 0xb3, 0x87))
        );
        let unknown = Listing {
            agents: vec![agent(1, State::Idle, "Unknown")],
            harnesses: Harnesses::default(),
        };
        assert_eq!(section(&unknown, 5, &icons).rows[0].icons[0].text, "Agent");
    }

    #[test]
    fn running_agents_lead_and_open_on_click() {
        let icons = IconSet::detect(Icons::Text);
        let mut agents = vec![
            agent(1, State::Idle, "Older idle"),
            agent(2, State::Running, ""),
            agent(3, State::Input, "Asks"),
        ];
        agents[2].muted = true;
        let section = section(&listing(agents.clone()), 2, &icons);
        assert_eq!(section.rows.len(), 2);
        assert_eq!(
            section.rows[0].text,
            Text::Spans(vec![Span::plain("Agents")])
        );
        assert_eq!(section.rows[0].detail, Text::from("vendetta:0"));
        assert_eq!(section.rows[0].agent.as_deref(), Some("boot:claude:2:1"));
        assert_eq!(
            section.rows[0].icons[1],
            Span::new("▶", Color::hex(0xa6e3a1))
        );
        assert_eq!(section.rows[0].icons.len(), 2, "unmuted");
        assert_eq!(
            section.rows[1].icons[2],
            Span::new("⊘", Color::Muted),
            "a muted agent says so"
        );
        let Text::Spans(summary) = &section.summary else {
            panic!("a summary of states");
        };
        let text: String = summary.iter().map(|span| span.text.as_str()).collect();
        assert_eq!(text, "▶ 1   ? 1   ○ 1");
        assert_eq!(
            super::section(&Listing::default(), 5, &icons).summary,
            Text::from("none running")
        );
    }

    #[test]
    fn a_manager_leads_with_its_tag_and_a_member_names_its_manager() {
        let icons = IconSet::detect(Icons::Text);
        let mut agents = vec![
            agent(1, State::Running, "Lead the release"),
            agent(2, State::Running, "Fix the parser"),
            agent(3, State::Idle, "Stray"),
        ];
        agents[0].conversation_key = "lead".into();
        agents[0].manager = true;
        agents[1].conversation_key = "member".into();
        agents[1].managers = vec!["lead".into()];
        agents[2].conversation_key = "stray".into();
        agents[2].managers = vec!["gone".into()];
        let section = section(&listing(agents.clone()), 5, &icons);
        let row = |title: &str| {
            section
                .rows
                .iter()
                .find(|row| row.text.spans().iter().any(|span| span.text == title))
                .unwrap()
        };
        let lead = row("Lead the release").text.spans();
        assert_eq!(lead[0].text, "[Manager] ");
        assert!(lead[0].bold && lead[0].color == Some(MANAGER));
        assert!(row("Lead the release").tag.is_empty());
        assert_eq!(
            row("Fix the parser").tag,
            Text::Spans(vec![Span::new("↳ Lead the release", MEMBER)])
        );
        // An unlisted manager gives no tag.
        assert!(row("Stray").tag.is_empty());
        assert_eq!(row("Stray").text.spans().len(), 1);
    }
}
