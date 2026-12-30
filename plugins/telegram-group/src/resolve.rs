//! Strict 1:1 resolution of a group binding to a Vendetta agent or resumable conversation.

use crate::config::GroupBinding;
use anyhow::{Context, Result};
use regex::Regex;
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};
use vendetta_protocol::{
    AgentInfo, Declared, State,
    rpc::{agents::HistoryListing, projects::CheckoutRef},
};

/// A resolved target for a group binding: either a live agent or a resumable history entry.
#[derive(Clone, Debug)]
pub enum TargetAgent {
    Live(Box<AgentInfo>),
    History(Box<HistoryListing>),
}

impl TargetAgent {
    pub fn conversation_key(&self) -> &str {
        match self {
            Self::Live(agent) => &agent.conversation_key,
            Self::History(entry) => &entry.conversation_key,
        }
    }

    pub fn title(&self) -> &str {
        match self {
            Self::Live(agent) => &agent.title,
            Self::History(entry) => &entry.entry.title,
        }
    }

    pub fn project_label(&self) -> &str {
        match self {
            Self::Live(agent) => {
                if !agent.project_name.is_empty() {
                    &agent.project_name
                } else {
                    &agent.project
                }
            }
            Self::History(entry) => entry
                .project_name
                .as_deref()
                .filter(|name| !name.is_empty())
                .unwrap_or(&entry.entry.project),
        }
    }

    pub fn is_live(&self) -> bool {
        matches!(self, Self::Live(_))
    }

    pub fn state_summary(&self) -> &'static str {
        match self {
            Self::Live(agent) => match agent.state {
                State::Running => "running",
                State::Input if agent.question_pending => "waiting for input",
                State::Input => "ready",
                State::Approval => "waiting for approval",
                State::Limited => "usage limited",
                State::Idle => "idle",
                State::Unknown => "unknown",
            },
            Self::History(entry) => {
                if entry.declared.as_ref().is_some_and(|d| d.idle_stopped) {
                    "idle-stopped (resumable)"
                } else {
                    "exited (resumable)"
                }
            }
        }
    }
}

/// Strict 1:1 resolution result for a single [`GroupBinding`].
#[derive(Clone, Debug)]
pub enum Resolution {
    None,
    Exact(TargetAgent),
    Ambiguous(usize),
}

/// Resolution result for a [`GroupBinding`] in the context of all configured
/// bindings, flagging 1:1 exclusivity conflicts.
#[derive(Clone, Debug)]
pub enum BindingStatus {
    None,
    Exact(TargetAgent),
    Ambiguous(usize),
    Conflicted(String),
    Invalid(String),
}

/// Aggregate resolution of all bindings, including conflict sets.
#[derive(Clone, Debug, Default)]
pub struct ResolvedBindings {
    pub per_binding: Vec<BindingStatus>,
    pub conflicted_keys: HashSet<String>,
}

struct Candidate<'a> {
    id: &'a str,
    conversation_key: &'a str,
    process_key: &'a str,
    session_id: &'a str,
    title: &'a str,
    project: &'a str,
    project_name: &'a str,
    project_id: &'a str,
    checkout: Option<&'a CheckoutRef>,
    cwd: &'a Path,
    declared: Option<&'a Declared>,
}

impl<'a> Candidate<'a> {
    fn from_live(agent: &'a AgentInfo) -> Self {
        Self {
            id: &agent.id,
            conversation_key: &agent.conversation_key,
            process_key: &agent.process_key,
            session_id: &agent.session_id,
            title: &agent.title,
            project: &agent.project,
            project_name: &agent.project_name,
            project_id: &agent.project_id,
            checkout: agent.checkout.as_ref(),
            cwd: &agent.cwd,
            declared: agent.declared.as_ref(),
        }
    }

    fn from_history(entry: &'a HistoryListing) -> Self {
        Self {
            id: &entry.id,
            conversation_key: &entry.conversation_key,
            process_key: &entry.process_key,
            session_id: &entry.entry.session_id,
            title: &entry.entry.title,
            project: &entry.entry.project,
            project_name: entry.project_name.as_deref().unwrap_or(""),
            project_id: &entry.project_id,
            checkout: entry.checkout.as_ref(),
            cwd: Path::new(&entry.entry.cwd),
            declared: entry.declared.as_ref(),
        }
    }

    fn matches(
        &self,
        project_filter: Option<&str>,
        id_filter: Option<&str>,
        title_regex: Option<&Regex>,
    ) -> bool {
        if let Some(expected) = project_filter
            && !matches_project(self, expected)
        {
            return false;
        }
        if let Some(expected) = id_filter
            && !matches_id(self, expected)
        {
            return false;
        }
        if let Some(regex) = title_regex
            && !regex.is_match(self.title)
        {
            return false;
        }
        true
    }
}

fn matches_project(candidate: &Candidate<'_>, expected: &str) -> bool {
    let checkout_path = candidate.checkout.map(|c| c.path.as_str()).unwrap_or("");
    let checkout_base = candidate
        .checkout
        .and_then(|c| Path::new(&c.path).file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let cwd_str = candidate.cwd.to_str().unwrap_or("");
    let cwd_base = candidate
        .cwd
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    [
        candidate.project,
        candidate.project_name,
        candidate.project_id,
        checkout_path,
        checkout_base,
        cwd_str,
        cwd_base,
    ]
    .into_iter()
    .any(|value| !value.is_empty() && value.eq_ignore_ascii_case(expected))
}

fn matches_id(candidate: &Candidate<'_>, expected: &str) -> bool {
    let declared_id = candidate.declared.map(|d| d.id.as_str()).unwrap_or("");
    [
        candidate.conversation_key,
        candidate.process_key,
        candidate.session_id,
        candidate.id,
        declared_id,
    ]
    .into_iter()
    .any(|value| !value.is_empty() && value == expected)
}

/// Resolves `binding` strictly 1:1 against `agents`, falling back to resumable
/// `history` only when zero live agents match and `binding.auto_resume` is true.
pub fn resolve_binding(
    binding: &GroupBinding,
    agents: &[AgentInfo],
    history: &[HistoryListing],
) -> Result<Resolution> {
    let title_regex = binding
        .title
        .as_deref()
        .map(|pattern| {
            Regex::new(pattern)
                .with_context(|| format!("Invalid group binding title regex: {pattern}"))
        })
        .transpose()?;
    let project_filter = binding.project.as_deref();
    let id_filter = binding.id.as_deref();

    let mut live_matches = Vec::new();
    for agent in agents {
        let candidate = Candidate::from_live(agent);
        if candidate.matches(project_filter, id_filter, title_regex.as_ref()) {
            live_matches.push(TargetAgent::Live(Box::new(agent.clone())));
        }
    }
    if !live_matches.is_empty() {
        return Ok(match live_matches.len() {
            1 => Resolution::Exact(live_matches.into_iter().next().expect("checked len == 1")),
            count => Resolution::Ambiguous(count),
        });
    }

    let mut history_matches = Vec::new();
    if binding.auto_resume {
        for entry in history {
            let resumable = entry.exited
                || entry
                    .declared
                    .as_ref()
                    .is_some_and(|declared| declared.idle_stopped);
            if !resumable {
                continue;
            }
            let candidate = Candidate::from_history(entry);
            if candidate.matches(project_filter, id_filter, title_regex.as_ref()) {
                history_matches.push(TargetAgent::History(Box::new(entry.clone())));
            }
        }
    }

    Ok(match history_matches.len() {
        0 => Resolution::None,
        1 => Resolution::Exact(
            history_matches
                .into_iter()
                .next()
                .expect("checked len == 1"),
        ),
        count => Resolution::Ambiguous(count),
    })
}

/// Resolves every binding in `bindings` while enforcing strict 1:1 exclusivity
/// across `chat_id`s, explicit `id`s, and resolved `conversation_key`s.
pub fn resolve_all_bindings(
    bindings: &[&GroupBinding],
    agents: &[AgentInfo],
    history: &[HistoryListing],
) -> ResolvedBindings {
    let raw: Vec<Result<Resolution>> = bindings
        .iter()
        .map(|b| resolve_binding(b, agents, history))
        .collect();

    let mut chat_counts: HashMap<i64, usize> = HashMap::new();
    let mut id_counts: HashMap<&str, usize> = HashMap::new();
    let mut key_counts: HashMap<String, usize> = HashMap::new();

    for (binding, res) in bindings.iter().zip(&raw) {
        *chat_counts.entry(binding.chat_id).or_insert(0) += 1;
        if let Some(id) = binding
            .id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            *id_counts.entry(id).or_insert(0) += 1;
        }
        if let Ok(Resolution::Exact(target)) = res {
            let key = target.conversation_key();
            if !key.is_empty() {
                *key_counts.entry(key.to_owned()).or_insert(0) += 1;
            }
        }
    }

    let conflicted_chats: HashSet<i64> = chat_counts
        .into_iter()
        .filter_map(|(chat_id, count)| (count >= 2).then_some(chat_id))
        .collect();
    let conflicted_ids: HashSet<&str> = id_counts
        .into_iter()
        .filter_map(|(id, count)| (count >= 2).then_some(id))
        .collect();

    let mut conflicted_keys: HashSet<String> = key_counts
        .iter()
        .filter(|(_, count)| **count >= 2)
        .map(|(key, _)| key.clone())
        .collect();

    // Also flag when an explicit `id` targets a `conversation_key` resolved by
    // another binding (even if the explicit-id binding has `auto_resume = false`).
    for (idx, binding) in bindings.iter().enumerate() {
        if let Some(explicit) = binding
            .id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let other_resolves_to_explicit = raw.iter().enumerate().any(|(j, res)| {
                j != idx
                    && matches!(res, Ok(Resolution::Exact(t)) if t.conversation_key() == explicit)
            });
            if other_resolves_to_explicit {
                conflicted_keys.insert(explicit.to_owned());
            }
        }
    }

    // Any conversation resolved by a conflicted chat_id or id binding is also
    // treated as conflicted so replies and prompts stay blocked.
    for (binding, res) in bindings.iter().zip(&raw) {
        let binding_id_clashes = binding
            .id
            .as_deref()
            .map(str::trim)
            .is_some_and(|id| conflicted_ids.contains(id));
        if (conflicted_chats.contains(&binding.chat_id) || binding_id_clashes)
            && let Ok(Resolution::Exact(target)) = res
            && !target.conversation_key().is_empty()
        {
            conflicted_keys.insert(target.conversation_key().to_owned());
        }
    }

    let mut per_binding = Vec::with_capacity(bindings.len());
    for (binding, res) in bindings.iter().zip(raw) {
        if conflicted_chats.contains(&binding.chat_id) {
            per_binding.push(BindingStatus::Conflicted(
                "Conflict: duplicate Telegram group chat_id".to_owned(),
            ));
            continue;
        }
        if let Some(id) = binding
            .id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && (conflicted_ids.contains(id) || conflicted_keys.contains(id))
        {
            per_binding.push(BindingStatus::Conflicted(
                "Conflict: multiple groups target this conversation".to_owned(),
            ));
            continue;
        }
        let status = match res {
            Ok(Resolution::Exact(target)) => {
                if conflicted_keys.contains(target.conversation_key()) {
                    let count = key_counts
                        .get(target.conversation_key())
                        .copied()
                        .unwrap_or(2)
                        .max(2);
                    BindingStatus::Conflicted(format!(
                        "Conflict: {count} groups target this conversation"
                    ))
                } else {
                    BindingStatus::Exact(target)
                }
            }
            Ok(Resolution::Ambiguous(n)) => BindingStatus::Ambiguous(n),
            Ok(Resolution::None) => BindingStatus::None,
            Err(err) => BindingStatus::Invalid(format!("{err:#}")),
        };
        per_binding.push(status);
    }

    ResolvedBindings {
        per_binding,
        conflicted_keys,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use vendetta_protocol::{ProviderId, history, rpc::projects::CheckoutRef};

    fn live_agent(id: &str, key: &str, title: &str, project: &str) -> AgentInfo {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "provider": ProviderId::new("codex").unwrap(),
            "session_id": format!("sess-{id}"),
            "title": title,
            "state": "input",
            "pid": 100,
            "process_key": "vendetta:process:v1/1:b/5:codex/3:100/1:9",
            "project": project,
            "project_id": format!("pid-{project}"),
            "project_name": format!("Project {project}"),
            "checkout": {"place": "host", "path": format!("/work/{project}")},
            "cwd": PathBuf::from(format!("/work/{project}/subdir")),
            "conversation_key": key,
            "declared": {"folder": format!("/work/{project}"), "id": format!("decl-{id}"), "paused": false, "idle_stopped": false}
        }))
        .unwrap()
    }

    fn history_entry(
        id: &str,
        key: &str,
        title: &str,
        exited: bool,
        idle_stopped: bool,
    ) -> HistoryListing {
        HistoryListing {
            saves_messages: false,
            saves_voice: false,
            takes_given: false,
            early_keys: Vec::new(),
            closed: false,
            log_chat: None,
            process_key_spent: false,
            entry: history::Entry {
                boot: "b".into(),
                server: String::new(),
                managed: true,
                pane: String::new(),
                tmux_session: String::new(),
                provider: "codex".into(),
                pid: 10,
                process_start: "9".into(),
                session_id: format!("hsess-{id}"),
                cwd: "/work/vendetta".into(),
                session_file: String::new(),
                session_profile_id: None,
                exited,
                state: State::Idle,
                activity: None,
                detail: String::new(),
                background: Vec::new(),
                turn: None,
                updated_ms: 100,
                title: title.into(),
                project: "vendetta".into(),
                tab: String::new(),
            },
            id: id.into(),
            project_id: "pid-vendetta".into(),
            project_name: Some("Vendetta".into()),
            checkout: Some(CheckoutRef {
                place: "host".into(),
                path: "/work/vendetta".into(),
            }),
            branch: None,
            exited,
            observed: true,
            starting: false,
            resumed: false,
            named: true,
            conversation_key: key.into(),
            process_key: format!("proc-{id}"),
            master: false,
            manager: false,
            managers: Vec::new(),
            muted: false,
            kept: false,
            team_working: false,
            team_member: None,
            owner_only: false,
            team_updates: None,
            ephemeral: false,
            deletes_ms: None,
            deletion: None,
            created_ms: None,
            declared: if idle_stopped {
                Some(Declared {
                    folder: "/work/vendetta".into(),
                    worker: None,
                    id: format!("decl-{id}"),
                    paused: false,
                    idle_stopped: true,
                    failed: None,
                })
            } else {
                None
            },
            annotations: Default::default(),
            picture: None,
            sandbox: None,
            worker: None,
            shared: None,
        }
    }

    fn binding(project: Option<&str>, title: Option<&str>, id: Option<&str>) -> GroupBinding {
        GroupBinding {
            chat_id: -1001,
            project: project.map(str::to_owned),
            title: title.map(str::to_owned),
            id: id.map(str::to_owned),
            allowed_user_ids: vec![1],
            auto_resume: true,
            label: None,
        }
    }

    #[test]
    fn resolves_none_exact_and_ambiguous() {
        let agents = vec![
            live_agent("a1", "k1", "backend-api", "alpha"),
            live_agent("a2", "k2", "backend-worker", "alpha"),
            live_agent("a3", "k3", "backend-api", "beta"),
        ];

        assert!(matches!(
            resolve_binding(
                &binding(Some("alpha"), Some("^missing$"), None),
                &agents,
                &[]
            )
            .unwrap(),
            Resolution::None
        ));

        match resolve_binding(
            &binding(Some("alpha"), Some("^backend-api$"), None),
            &agents,
            &[],
        )
        .unwrap()
        {
            Resolution::Exact(target) => assert_eq!(target.conversation_key(), "k1"),
            other => panic!("expected Exact, got {other:?}"),
        }

        match resolve_binding(
            &binding(Some("alpha"), Some("^backend-"), None),
            &agents,
            &[],
        )
        .unwrap()
        {
            Resolution::Ambiguous(2) => {}
            other => panic!("expected Ambiguous(2), got {other:?}"),
        }
    }

    #[test]
    fn project_filter_matches_case_insensitively_across_fields() {
        let agents = vec![live_agent("a1", "k1", "bot", "MyRepo")];
        for proj in [
            "myrepo",
            "PROJECT MYREPO",
            "pid-myrepo",
            "/work/myrepo",
            "subdir",
        ] {
            assert!(
                matches!(
                    resolve_binding(&binding(Some(proj), Some("^bot$"), None), &agents, &[])
                        .unwrap(),
                    Resolution::Exact(_)
                ),
                "expected project filter {proj:?} to match"
            );
        }
    }

    #[test]
    fn id_matches_all_supported_identifiers_and_combines_with_title() {
        let agents = vec![live_agent("a1", "k1", "api-worker", "alpha")];
        for id in [
            "k1",
            "sess-a1",
            "a1",
            "decl-a1",
            "vendetta:process:v1/1:b/5:codex/3:100/1:9",
        ] {
            assert!(matches!(
                resolve_binding(&binding(None, None, Some(id)), &agents, &[]).unwrap(),
                Resolution::Exact(_)
            ));
        }
        // Both id and title must match when both are present.
        assert!(matches!(
            resolve_binding(&binding(None, Some("^other$"), Some("k1")), &agents, &[]).unwrap(),
            Resolution::None
        ));
    }

    #[test]
    fn live_wins_over_history_and_auto_resume_controls_history() {
        let agents = vec![live_agent("a1", "k1", "ops", "vendetta")];
        let history = vec![
            history_entry("h1", "k1", "ops", true, false),
            history_entry("h2", "k2", "idle-ops", false, true),
            history_entry("h3", "k3", "running-in-hist", false, false),
        ];

        // Deduplicated by conversation_key -> live wins over h1, single Exact match.
        match resolve_binding(&binding(None, Some("^ops$"), None), &agents, &history).unwrap() {
            Resolution::Exact(target) => assert!(target.is_live()),
            other => panic!("expected live Exact, got {other:?}"),
        }

        // idle_stopped history entry resolves when auto_resume = true.
        match resolve_binding(&binding(None, Some("^idle-ops$"), None), &agents, &history).unwrap()
        {
            Resolution::Exact(target) => {
                assert!(!target.is_live());
                assert_eq!(target.conversation_key(), "k2");
            }
            other => panic!("expected history Exact, got {other:?}"),
        }

        // auto_resume = false skips history.
        let mut no_resume = binding(None, Some("^idle-ops$"), None);
        no_resume.auto_resume = false;
        assert!(matches!(
            resolve_binding(&no_resume, &agents, &history).unwrap(),
            Resolution::None
        ));

        // Non-exited non-idle-stopped history entry is ignored.
        assert!(matches!(
            resolve_binding(
                &binding(None, Some("^running-in-hist$"), None),
                &agents,
                &history
            )
            .unwrap(),
            Resolution::None
        ));
    }

    #[test]
    fn live_agent_ignores_older_exited_history_with_same_title() {
        let agents = vec![live_agent("a1", "k-live", "ops", "vendetta")];
        let history = vec![history_entry("h-old", "k-old", "ops", true, false)];

        match resolve_binding(&binding(None, Some("^ops$"), None), &agents, &history).unwrap() {
            Resolution::Exact(TargetAgent::Live(agent)) => {
                assert_eq!(agent.conversation_key, "k-live");
            }
            other => panic!("expected Exact(Live), got {other:?}"),
        }
    }

    #[test]
    fn resolve_all_bindings_flags_target_overlaps_and_chat_id_clashes() {
        let agents = vec![
            live_agent("a1", "k1", "backend-api", "vendetta"),
            live_agent("a2", "k2", "frontend", "vendetta"),
        ];

        // Target overlap: two different groups resolve to k1.
        let mut g1 = binding(None, Some("^backend-api$"), None);
        g1.chat_id = -1001;
        let mut g2 = binding(None, None, Some("k1"));
        g2.chat_id = -1002;
        let mut g3 = binding(None, Some("^frontend$"), None);
        g3.chat_id = -1003;

        let resolved = resolve_all_bindings(&[&g1, &g2, &g3], &agents, &[]);
        assert!(resolved.conflicted_keys.contains("k1"));
        assert!(!resolved.conflicted_keys.contains("k2"));
        assert!(matches!(
            resolved.per_binding[0],
            BindingStatus::Conflicted(_)
        ));
        assert!(matches!(
            resolved.per_binding[1],
            BindingStatus::Conflicted(_)
        ));
        assert!(matches!(
            resolved.per_binding[2],
            BindingStatus::Exact(TargetAgent::Live(_))
        ));

        // chat_id clash: two bindings share chat_id -1001.
        let mut c1 = binding(None, Some("^backend-api$"), None);
        c1.chat_id = -1001;
        let mut c2 = binding(None, Some("^frontend$"), None);
        c2.chat_id = -1001;
        let resolved = resolve_all_bindings(&[&c1, &c2], &agents, &[]);
        assert!(resolved.conflicted_keys.contains("k1"));
        assert!(resolved.conflicted_keys.contains("k2"));
        assert!(matches!(
            resolved.per_binding[0],
            BindingStatus::Conflicted(_)
        ));
        assert!(matches!(
            resolved.per_binding[1],
            BindingStatus::Conflicted(_)
        ));
    }
}
