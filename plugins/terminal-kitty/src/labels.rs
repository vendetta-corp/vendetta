//! Optional tab titles from the agents in each tab. A tab with none gets its
//! own title back, so a Kitty tab reads as itself once its agents end.
use crate::{kitty::Kitty, rc};
use anyhow::Result;
use serde_json::json;
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
    thread::JoinHandle,
    time::Duration,
};
use vendetta_plugin_rt::terminating;
use vendetta_protocol::{AgentInfo, Event, Topic};
use vendetta_protocol_rt::{Client, Heartbeat};

const WAIT: Duration = Duration::from_secs(5);
const LONGEST: usize = 40;

/// Each Kitty tab with agents, and its title: the agents in pane order.
fn labels(agents: &[AgentInfo]) -> BTreeMap<String, String> {
    let mut windows: BTreeMap<&str, Vec<&AgentInfo>> = BTreeMap::new();
    for agent in agents.iter().filter(|agent| agent.pane.starts_with("%k")) {
        windows.entry(&agent.window).or_default().push(agent);
    }
    windows
        .into_iter()
        .map(|(window, mut found)| {
            found.sort_by_key(|agent| agent.pane_index);
            let titles: Vec<String> = found
                .iter()
                .map(|agent| {
                    let title = if agent.title.is_empty() {
                        agent.provider.as_str()
                    } else {
                        &agent.title
                    };
                    title.chars().take(LONGEST).collect()
                })
                .collect();
            (window.to_owned(), titles.join(" · "))
        })
        .collect()
}

/// The Kitty process and tab a tab ID names.
fn tab_of(window: &str) -> Option<(u32, u64)> {
    let (pid, tab) = window.strip_prefix("@k")?.split_once('_')?;
    Some((pid.parse().ok()?, tab.parse().ok()?))
}

fn set_title(kitty: &Kitty, window: &str, title: &str) {
    let Some((pid, tab)) = tab_of(window) else {
        return;
    };
    if let Some(instance) = kitty.instance_with_pid(pid) {
        let _ = rc::call(
            &instance.socket,
            "set-tab-title",
            json!({"title": title, "match": format!("id:{tab}")}),
        );
    }
}

/// Every tab this process titled gets its own title back: an empty title is
/// Kitty's own again.
fn clear(kitty: &Kitty, shown: &mut HashMap<String, String>) {
    for (window, _) in shown.drain() {
        set_title(kitty, &window, "");
    }
}

/// Keep tab titles current from the worker's agent list until the worker asks
/// this plugin to end, then give the tabs their own titles back. Worker trouble
/// ends the process, whose supervisor restarts it.
pub fn watch(kitty: Arc<Kitty>, client: Arc<Client>) -> Result<JoinHandle<()>> {
    client.subscribe(&[Topic::Agents, Topic::Resync])?;
    Ok(std::thread::Builder::new()
        .name("tab-labels".into())
        .spawn(move || {
            let heartbeat = Heartbeat::new("Tab labels", Duration::from_secs(120));
            let mut shown: HashMap<String, String> = HashMap::new();
            while !terminating() {
                heartbeat.beat();
                let listed = client.call("list_agents", json!({})).and_then(|value| {
                    Ok(serde_json::from_value::<Vec<AgentInfo>>(
                        value["agents"].clone(),
                    )?)
                });
                let Ok(agents) = listed else {
                    clear(&kitty, &mut shown);
                    if terminating() {
                        return;
                    }
                    eprintln!("vendetta-terminal-kitty: lost the worker");
                    std::process::exit(1);
                };
                let wanted = labels(&agents);
                shown.retain(|window, _| {
                    let keep = wanted.contains_key(window);
                    if !keep {
                        set_title(&kitty, window, "");
                    }
                    keep
                });
                for (window, title) in wanted {
                    if shown.get(&window) != Some(&title) {
                        set_title(&kitty, &window, &title);
                        shown.insert(window, title);
                    }
                }
                let _: Result<Option<Event>> = client.next_event(WAIT);
            }
            clear(&kitty, &mut shown);
        })?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_protocol::State;

    fn agent(pane: &str, window: &str, index: u32, title: &str) -> AgentInfo {
        AgentInfo {
            early_keys: Vec::new(),
            log_chat: None,
            chat: None,
            process_key_spent: false,
            provider: serde_json::from_value(serde_json::json!("codex")).unwrap(),
            title: title.into(),
            state: State::Running,
            pid: 1,
            process_key: String::new(),
            project: "p".into(),
            project_id: String::new(),
            project_name: String::new(),
            branch: String::new(),
            checkout: None,
            pane: pane.into(),
            window: window.into(),
            updated_ms: 0,
            tmux_session_id: String::new(),
            managed: false,
            pane_index: index,
            window_index: 0,
            window_name: String::new(),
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

    #[test]
    fn tabs_list_their_agents_in_pane_order_and_only_kittys() {
        let found = labels(&[
            agent("%k9_2", "@k9_1", 1, "second"),
            agent("%k9_1", "@k9_1", 0, "first"),
            agent("%3", "@3", 0, "in tmux"),
            agent("%k9_5", "@k9_4", 0, ""),
        ]);
        assert_eq!(found["@k9_1"], "first · second");
        assert_eq!(found["@k9_4"], "codex");
        assert!(!found.contains_key("@3"));
    }

    #[test]
    fn tab_ids_name_their_kitty() {
        assert_eq!(tab_of("@k12_3"), Some((12, 3)));
        assert_eq!(tab_of("@3"), None);
    }
}
