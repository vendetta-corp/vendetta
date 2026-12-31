//! `tab_labels`: tmux windows titled after their agents. Publishes only the
//! per-window `@vendetta-tab-label` option, which a theme's window format reads.
use anyhow::{Result, ensure};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    time::{Duration, Instant},
};
use vendetta_plugin_rt::{Feed, terminating};
use vendetta_protocol::{AgentInfo, Harnesses, State};
use vendetta_protocol_rt::Heartbeat;
use vendetta_tmux::Tmux;
use vendetta_ui_common::icons::IconSet;
use vendetta_ui_common::team::width as cells;

const LABEL: &str = "@vendetta-tab-label";
/// How often published labels are reconciled with tmux, which also repairs
/// labels that were cleared or changed externally.
const RECONCILE: Duration = Duration::from_secs(1);

/// Label windows until the worker ends this plugin, then leave none behind.
pub fn run(tmux: &Tmux, icons: &IconSet, width: usize) -> Result<()> {
    let result = label(tmux, icons, width);
    let _ = publish(tmux, &HashMap::new());
    result
}

fn label(tmux: &Tmux, icons: &IconSet, width: usize) -> Result<()> {
    let mut feed = Feed::connect("terminal-tmux")?;
    let heartbeat = Heartbeat::new("Tab labels", Duration::from_secs(120));
    let mut agents: Vec<AgentInfo> = Vec::new();
    let mut published: Option<HashMap<String, String>> = None;
    let mut reconciled = Instant::now() - RECONCILE;
    while !terminating() {
        heartbeat.beat();
        feed.wait(RECONCILE.saturating_sub(reconciled.elapsed()))?;
        ensure!(!feed.closed(), "Control connection closed");
        if feed.dirty() {
            match feed.agents() {
                Ok(next) => agents = next,
                Err(error) => eprintln!("vendetta-terminal-tmux: {error:#}"),
            }
        }
        let labels = labels(&agents, icons, feed.harnesses(), width);
        if published.as_ref() != Some(&labels) || reconciled.elapsed() >= RECONCILE {
            if publish(tmux, &labels).is_ok() {
                published = Some(labels);
            }
            reconciled = Instant::now();
        }
    }
    Ok(())
}

fn publish(tmux: &Tmux, labels: &HashMap<String, String>) -> Result<()> {
    let windows = tmux.call(&[
        "list-windows",
        "-a",
        "-F",
        &format!("#{{window_id}}\t#{{{LABEL}}}"),
    ])?;
    let mut seen = HashSet::new();
    for line in windows.lines() {
        let Some((window, previous)) = line.split_once('\t') else {
            continue;
        };
        if !seen.insert(window) {
            continue;
        }
        let next = labels.get(window).map(String::as_str).unwrap_or_default();
        if previous != next {
            // Windows can close between discovery and publishing. The next pass
            // reconciles labels, including cleared or externally changed options.
            let _ = if next.is_empty() {
                tmux.call(&["set-option", "-wuq", "-t", window, LABEL])
            } else {
                tmux.call(&["set-option", "-w", "-t", window, LABEL, next])
            };
        }
    }
    Ok(())
}

pub fn title(value: &str, width: usize) -> String {
    let clean: String = value.chars().filter(|c| !c.is_control()).collect();
    let clipped = cells(&clean) > width;
    let limit = width.saturating_sub(usize::from(clipped));
    let mut used = 0;
    let mut output = String::new();
    for c in clean.chars() {
        used += cells(c.encode_utf8(&mut [0; 4]));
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
pub fn labels(
    agents: &[AgentInfo],
    icons: &IconSet,
    harnesses: &Harnesses,
    width: usize,
) -> HashMap<String, String> {
    let mut windows = BTreeMap::<_, BTreeMap<_, _>>::new();
    for agent in agents {
        windows.entry(agent.window.as_str()).or_default().insert(
            (agent.pane_index, agent.pid, agent.provider.as_str()),
            agent,
        );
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
                    if !seen.insert((agent.provider.as_str(), agent.pid)) {
                        return None;
                    }
                    let (provider, provider_color) =
                        icons.harness(harnesses.get(agent.provider.as_str()));
                    let color = match agent.state {
                        State::Running => "#a6e3a1",
                        State::Input => "#f9e2af",
                        State::Approval => "#f38ba8",
                        State::Limited => "#fab387",
                        State::Idle => "#89b4fa",
                        State::Unknown => "#7f849c",
                    };
                    let name = if agent.title.is_empty() {
                        &agent.window_name
                    } else {
                        &agent.title
                    };
                    // Theme formats change their default foreground while drawing
                    // tab numbers/separators. Use Vendetta's text color explicitly;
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
    use vendetta_ui_common::icons::Icons;

    fn agent(pid: u32, pane_index: u32, title: &str) -> AgentInfo {
        AgentInfo {
            early_keys: Vec::new(),
            log_chat: None,
            chat: None,
            process_key_spent: false,
            provider: serde_json::from_value(serde_json::json!("codex")).unwrap(),
            title: title.into(),
            state: State::Running,
            pid,
            process_key: String::new(),
            project: "project".into(),
            project_id: String::new(),
            project_name: String::new(),
            branch: String::new(),
            checkout: None,
            pane: format!("%{pid}"),
            window: "@1".into(),
            updated_ms: 0,
            tmux_session_id: "$1".into(),
            managed: false,
            pane_index,
            window_index: 1,
            window_name: "tab".into(),
            sessions: Vec::new(),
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
            limit_resets_ms: None,
            auth_failed: None,
            stale_build: None,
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

    fn harnesses() -> Harnesses {
        serde_json::from_value(serde_json::json!([{
            "id": "codex", "name": "Codex", "capabilities": [],
            "icon": {"glyph": "\u{ec81}", "fallback": "Codex", "color": "#cba6f7"},
        }]))
        .unwrap()
    }

    #[test]
    fn labels_follow_pane_order_escape_hashes_and_name_managed_windows() {
        let icons = IconSet::detect(Icons::Text);
        let harnesses = harnesses();
        let mut agents = vec![agent(9, 1, "Second #[x]"), agent(5, 0, "First")];
        let label = &labels(&agents, &icons, &harnesses, 40)["@1"];
        assert!(label.find("First").unwrap() < label.find("Second").unwrap());
        assert!(label.contains("Second ##[x]") && label.contains(" · "));
        assert!(label.starts_with("#[fg=#CBA6F7]Codex "), "{label}");
        assert_eq!(title("界界界", 4), "界…");
        agents[0].managed = true;
        assert_eq!(labels(&agents, &icons, &harnesses, 40)["@1"], "Agents");
        agents[0].managed = false;
        agents[1].title.clear();
        assert!(labels(&agents, &icons, &harnesses, 40)["@1"].contains("#[fg=#cdd6f4]tab"));
    }

    #[test]
    fn an_agent_of_an_unknown_harness_shows_the_generic_icon() {
        let icons = IconSet::detect(Icons::Text);
        let label = &labels(&[agent(5, 0, "First")], &icons, &Harnesses::default(), 40)["@1"];
        assert!(label.starts_with("#[fg=#7F849C]Agent "), "{label}");
    }
}
