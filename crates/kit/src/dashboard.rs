//! The dashboard's lanes: the overview's agents by what they need from the
//! owner, narrowed by the owner's project, provider, and team filters and
//! search.
//! Lanes keep the server's order; a card's `key` follows its conversation
//! from lane to lane, so clients animate it moving.
//! Only iOS's native dashboard uses this, until its plugin page renderer
//! lands; it goes then (docs/dev/plugin-ui.md). The dashboard itself is
//! `plugins/dashboard`.

use crate::fold::Matcher;
use muxscope_app_wire::{Overview, OverviewAgent};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// What the owner narrowed the dashboard to; empty lists keep everything.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Filter {
    #[serde(default)]
    pub projects: Vec<String>,
    #[serde(default)]
    pub providers: Vec<String>,
    #[serde(default)]
    pub query: String,
    /// Managers' chats picked: each shows with its whole team, members and
    /// their own teams at any depth.
    #[serde(default)]
    pub managers: Vec<String>,
    /// Every chat's managers' chats, as the chats' `managers` say: what the
    /// team filter follows, not a filter itself.
    #[serde(default)]
    pub teams: std::collections::HashMap<String, Vec<String>>,
}

/// A lane: the keys of its cards, in order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lane {
    /// `needs`, `working`, `ready`, or `ended`.
    pub id: String,
    pub cards: Vec<Card>,
}

/// One agent on the dashboard: which list of the overview it is in, at
/// which index, under a key that stays the same as it changes lanes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Card {
    pub key: String,
    /// `attention`, `running`, `ready`, or `ended`.
    pub list: String,
    pub index: u32,
}

/// The lanes, and the projects and providers the filters offer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dashboard {
    pub lanes: Vec<Lane>,
    /// Every project with an agent on the dashboard, those needing the
    /// owner first, then by name.
    pub projects: Vec<String>,
    /// Every provider with an agent on the dashboard, by name.
    pub providers: Vec<String>,
    /// The chats of the managers with a card on the dashboard, by title,
    /// which the team filter offers.
    pub managers: Vec<String>,
}

/// The lanes in their order, each with the overview's list it shows.
pub const LANES: [(&str, &str); 4] = [
    ("needs", "attention"),
    ("working", "running"),
    ("ready", "ready"),
    ("ended", "ended"),
];

/// A card's key: its conversation, live or ended, so it keeps its place in
/// the client's animation as it moves between lanes.
pub fn key(agent: &OverviewAgent) -> String {
    if agent.conversation_key.is_empty() {
        agent.id.clone()
    } else {
        agent.conversation_key.clone()
    }
}

fn list<'a>(overview: &'a Overview, name: &str) -> &'a [OverviewAgent] {
    match name {
        "attention" => &overview.attention,
        "running" => &overview.running,
        "ready" => &overview.ready,
        _ => &overview.ended,
    }
}

/// The chats in the picked managers' teams, the managers' own among them:
/// every chat whose managers lead, at any depth, to one picked.
pub fn team_chats(filter: &Filter) -> HashSet<String> {
    let mut chats: HashSet<String> = filter.managers.iter().cloned().collect();
    // Grows until no chat joins: a member of a member's team joins too,
    // and a cycle of managers ends.
    loop {
        let before = chats.len();
        for (chat, managers) in &filter.teams {
            if !chats.contains(chat) && managers.iter().any(|manager| chats.contains(manager)) {
                chats.insert(chat.clone());
            }
        }
        if chats.len() == before {
            return chats;
        }
    }
}

/// Whether an agent passes the filter: its project and provider among those
/// picked, its chat in a picked manager's team, and the search found in its
/// title, what it does or asks, its project, or its provider.
pub fn passes(
    agent: &OverviewAgent,
    filter: &Filter,
    search: &Matcher,
    team: Option<&HashSet<String>>,
) -> bool {
    team.is_none_or(|team| {
        agent
            .topic
            .as_ref()
            .is_some_and(|topic| team.contains(topic))
    }) && (filter.projects.is_empty() || filter.projects.contains(&agent.project))
        && (filter.providers.is_empty() || filter.providers.contains(&agent.provider))
        && (filter.query.trim().is_empty()
            || [&agent.title, &agent.detail, &agent.project, &agent.provider]
                .iter()
                .any(|text| search.matches(text)))
}

/// The dashboard for an overview and a filter. A conversation in two lists
/// (an ended entry of one that is live again) shows once, in its live lane.
pub fn lanes(overview: &Overview, filter: &Filter) -> Dashboard {
    let search = Matcher::new(filter.query.trim());
    let team = (!filter.managers.is_empty()).then(|| team_chats(filter));
    let mut seen = HashSet::new();
    let lanes = LANES
        .iter()
        .map(|(id, name)| Lane {
            id: (*id).to_owned(),
            cards: list(overview, name)
                .iter()
                .enumerate()
                .filter(|(_, agent)| seen.insert(key(agent)))
                .filter(|(_, agent)| passes(agent, filter, &search, team.as_ref()))
                .map(|(index, agent)| Card {
                    key: key(agent),
                    list: (*name).to_owned(),
                    index: index as u32,
                })
                .collect(),
        })
        .collect();
    let mut projects: Vec<(bool, &str)> = Vec::new();
    let mut providers: Vec<&str> = Vec::new();
    for (_, name) in LANES {
        for agent in list(overview, name) {
            let needs = name == "attention";
            match projects.iter_mut().find(|(_, p)| *p == agent.project) {
                Some(entry) => entry.0 |= needs,
                None => projects.push((needs, &agent.project)),
            }
            if !providers.contains(&agent.provider.as_str()) {
                providers.push(&agent.provider);
            }
        }
    }
    projects.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
    let leading: HashSet<&String> = filter.teams.values().flatten().collect();
    let mut managers: Vec<(&str, &str)> = Vec::new();
    for (_, name) in LANES {
        for agent in list(overview, name) {
            if let Some(topic) = agent.topic.as_ref().filter(|topic| leading.contains(topic))
                && !managers.iter().any(|(chat, _)| chat == topic)
            {
                managers.push((topic, &agent.title));
            }
        }
    }
    managers.sort_by(|a, b| a.1.cmp(b.1).then(a.0.cmp(b.0)));
    providers.sort_unstable();
    Dashboard {
        lanes,
        projects: projects
            .into_iter()
            .filter(|(_, p)| !p.is_empty())
            .map(|(_, p)| p.to_owned())
            .collect(),
        providers: providers.into_iter().map(str::to_owned).collect(),
        managers: managers
            .into_iter()
            .map(|(chat, _)| chat.to_owned())
            .collect(),
    }
}

/// [`lanes`] over JSON, as the apps call it: the overview as the server sent
/// it and the filter, the dashboard back.
pub fn lanes_json(overview: &str, filter: &str) -> String {
    let Ok(overview) = serde_json::from_str::<Overview>(overview) else {
        return serde_json::json!({"lanes": LANES.iter().map(|(id, _)| serde_json::json!({"id": id, "cards": []})).collect::<Vec<_>>(), "projects": [], "providers": [], "managers": []}).to_string();
    };
    let filter: Filter = serde_json::from_str(filter).unwrap_or_default();
    serde_json::to_string(&lanes(&overview, &filter)).unwrap_or_default()
}
