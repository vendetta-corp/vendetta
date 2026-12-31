//! The one live-agent ordering: running first, then recency, with a stable
//! tie-break, and one entry per process even when windows are linked.
use std::{cmp::Ordering, collections::HashSet};
use vendetta_protocol::{AgentInfo, Placement, State};

/// The ordering inputs of one displayed agent.
pub struct Key<'a> {
    pub state: State,
    pub updated_ms: i64,
    pub pid: u32,
    pub session: &'a str,
}

pub fn compare(a: &Key, b: &Key) -> Ordering {
    (a.state != State::Running)
        .cmp(&(b.state != State::Running))
        .then_with(|| b.updated_ms.cmp(&a.updated_ms))
        .then_with(|| a.pid.cmp(&b.pid))
        .then_with(|| a.session.cmp(b.session))
}

pub struct Ranked<'a> {
    pub agent: &'a AgentInfo,
    pub placement: Placement,
}

impl Ranked<'_> {
    /// The agent's name as a panel shows it: its title, else its tab's name.
    pub fn shown_title(&self) -> &str {
        if self.agent.title.trim().is_empty() {
            &self.placement.window_name
        } else {
            &self.agent.title
        }
    }
}

/// Every agent's team, so a member listed names its manager.
pub fn roster(agents: &[AgentInfo]) -> crate::team::Roster {
    let mut teams = crate::team::Roster::default();
    for item in ranked(agents, usize::MAX) {
        teams.add(
            &item.agent.conversation_key,
            item.agent.manager,
            &item.agent.managers,
            item.shown_title(),
        );
    }
    teams
}

/// The first `count` agents in display order. A pane linked into several
/// sessions is shown once, under its lowest session ID.
pub fn ranked(agents: &[AgentInfo], count: usize) -> Vec<Ranked<'_>> {
    let mut items: Vec<_> = agents
        .iter()
        .flat_map(|agent| {
            agent
                .placements()
                .into_iter()
                .map(move |placement| Ranked { agent, placement })
        })
        .collect();
    fn key<'a>(item: &'a Ranked) -> Key<'a> {
        Key {
            state: item.agent.state,
            updated_ms: item.agent.updated_ms,
            pid: item.agent.pid,
            session: &item.placement.tmux_session_id,
        }
    }
    items.sort_by(|a, b| compare(&key(a), &key(b)));
    let mut seen = HashSet::new();
    items.retain(|item| seen.insert((item.agent.provider.clone(), item.agent.pid)));
    items.truncate(count);
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(pid: u32, state: State, updated_ms: i64) -> AgentInfo {
        AgentInfo {
            early_keys: Vec::new(),
            chat: None,
            process_key_spent: false,
            provider: serde_json::from_value(serde_json::json!("codex")).unwrap(),
            title: String::new(),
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
            log_chat: None,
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
    fn running_first_then_recency_and_linked_panes_use_the_lowest_session() {
        let mut agents = vec![
            agent(1, State::Input, 400),
            agent(2, State::Running, 100),
            agent(3, State::Running, 300),
            agent(4, State::Approval, 200),
        ];
        agents[2].sessions = vec![
            Placement {
                tmux_session_id: "$2".into(),
                project: "later".into(),
                ..Placement::default()
            },
            Placement {
                tmux_session_id: "$1".into(),
                project: "first".into(),
                ..Placement::default()
            },
        ];
        let order: Vec<_> = ranked(&agents, 3)
            .iter()
            .map(|item| item.agent.pid)
            .collect();
        assert_eq!(order, [3, 2, 1]);
        assert_eq!(ranked(&agents, 3)[0].placement.project, "first");
        assert_eq!(ranked(&agents, 20).len(), 4);
    }
}
