use muxscope_protocol::{AgentInfo, State};
use muxscope_ui_common::icons::IconSet;
use ratatui::text::Span;
use std::collections::{BTreeMap, HashMap, HashSet};

pub fn title(value: &str, width: usize) -> String {
    let clean: String = value.chars().filter(|c| !c.is_control()).collect();
    let clipped = Span::raw(&clean).width() > width;
    let limit = width.saturating_sub(usize::from(clipped));
    let mut used = 0;
    let mut output = String::new();
    for c in clean.chars() {
        used += Span::raw(c.to_string()).width();
        if used > limit {
            break;
        }
        output.push(c);
    }
    if clipped {
        output.push('…');
    }
    // The label is inserted as a user option, without E: re-expansion. Escape
    // hashes as well so title text cannot introduce tmux styling directives.
    output.replace('#', "##")
}

/// One label per window that holds agents, keyed by tmux window ID. Agents
/// follow pane order, then process ID; a managed window shows `Agents`.
pub fn labels(agents: &[AgentInfo], icons: &IconSet, width: usize) -> HashMap<String, String> {
    let mut windows = BTreeMap::<_, BTreeMap<_, _>>::new();
    for agent in agents {
        windows
            .entry(agent.window.as_str())
            .or_default()
            .insert((agent.pane_index, agent.pid, agent.provider), agent);
    }
    windows
        .into_iter()
        .map(|(window, agents)| {
            if agents.values().any(|agent| agent.managed) {
                return (window.to_owned(), "Agents".to_owned());
            }
            let mut seen = HashSet::new();
            let parts: Vec<_> = agents
                .values()
                .filter_map(|agent| {
                    if !seen.insert((agent.provider, agent.pid)) {
                        return None;
                    }
                    let (provider, provider_color) = icons.provider(agent.provider);
                    let color = match agent.state {
                        State::Running => "#a6e3a1",
                        State::Input => "#f9e2af",
                        State::Approval => "#f38ba8",
                        State::Idle => "#89b4fa",
                        State::Unknown => "#7f849c",
                    };
                    let name = if agent.title.is_empty() {
                        &agent.window_name
                    } else {
                        &agent.title
                    };
                    // Theme formats change their default foreground while drawing
                    // tab numbers/separators. Use Muxscope's text color explicitly;
                    // leave the theme's current/inactive background untouched.
                    Some(format!(
                        "#[fg={provider_color}]{} #[fg={color}]{} #[fg=#cdd6f4]{}",
                        provider,
                        icons.state(agent.state),
                        title(name, width)
                    ))
                })
                .collect();
            (window.to_owned(), parts.join(" · "))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use muxscope_protocol::Provider;
    use muxscope_ui_common::icons::Icons;

    fn agent(pid: u32, pane_index: u32, title: &str) -> AgentInfo {
        AgentInfo {
            provider: Provider::Codex,
            title: title.into(),
            state: State::Running,
            pid,
            process_key: String::new(),
            project: "project".into(),
            pane: format!("%{pid}"),
            window: "@1".into(),
            updated_ms: 0,
            tmux_session_id: "$1".into(),
            managed: false,
            pane_index,
            window_index: 1,
            window_name: "tab".into(),
            sessions: Vec::new(),
        }
    }

    #[test]
    fn labels_follow_pane_order_escape_hashes_and_name_managed_windows() {
        let icons = IconSet::detect(Icons::Text);
        let mut agents = vec![agent(9, 1, "Second #[x]"), agent(5, 0, "First")];
        let label = &labels(&agents, &icons, 40)["@1"];
        assert!(label.find("First").unwrap() < label.find("Second").unwrap());
        assert!(label.contains("Second ##[x]") && label.contains(" · "));
        assert_eq!(title("界界界", 4), "界…");
        agents[0].managed = true;
        assert_eq!(labels(&agents, &icons, 40)["@1"], "Agents");
        agents[0].managed = false;
        agents[1].title.clear();
        assert!(labels(&agents, &icons, 40)["@1"].contains("#[fg=#cdd6f4]tab"));
    }
}
