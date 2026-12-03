//! Agents' and plugins' Live Activities. The worker keeps them; each router
//! rereads them after a `live` event (or a resync) and hands the whole list to
//! its transport with each activity's chat. The status activity counts the
//! Overview's lanes: the router rereads the worker's `overview` after agents
//! change, at most every [`OVERVIEW_GAP`], and hands the lanes on with each
//! agent's chat. Beside them, each provider's usage left, read with the
//! `agent_info` the apps' usage strip reads, of the Master's conversation for
//! its provider and of the most pressing other agent for the rest, at most
//! every [`USAGE_EVERY`]. Only the app shows them.

use super::Router;
use crate::Destination;
use serde::Deserialize;
use serde_json::json;

/// The soonest the overview is read again after agents change.
const OVERVIEW_GAP: std::time::Duration = std::time::Duration::from_secs(2);
/// The overview is read at least this often, changes or not.
const OVERVIEW_EVERY: std::time::Duration = std::time::Duration::from_secs(60);
/// Usage changes slowly: read at most this often, unless the providers in
/// use change.
const USAGE_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

#[derive(Default)]
pub(super) struct Live {
    /// A reread is due; true at the start so the first tick reads the list.
    pub(super) due: bool,
    pub(super) read: bool,
    /// Agents changed since the overview was last read.
    pub(super) overview_due: bool,
    overview_read: Option<std::time::Instant>,
    /// Each project's colour as the worker last gave them, and when.
    colors: Vec<(String, Option<String>, u32)>,
    colors_read: Option<std::time::Instant>,
    /// Each provider's usage as last read, the providers it was read for, and when.
    usage: Vec<(String, Vec<vendetta_kit::live::Usage>)>,
    usage_providers: Vec<String>,
    usage_read: Option<std::time::Instant>,
}

/// One agent of the Overview's lanes as the status activity shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct StatusAgent {
    /// As the Overview titles it: clean, else the provider's name.
    pub title: String,
    pub destination: Option<Destination>,
    /// It waits on an approval, not a question.
    pub approval: bool,
}

/// One project with agents that need the owner or work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectCount {
    /// As people see it: a shared one with its sharer.
    pub name: String,
    pub color: Option<u32>,
    pub needs: u32,
    pub working: u32,
}

/// The Overview's live lanes, as the dashboard draws them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StatusSource {
    /// The longest wait first.
    pub needs: Vec<StatusAgent>,
    /// The most recently active first.
    pub working: Vec<StatusAgent>,
    /// Those needing the owner first, then the busiest, then by name.
    pub projects: Vec<ProjectCount>,
    /// One provider's weekly and 5-hour windows, or each provider's weekly.
    pub usage: Vec<vendetta_kit::live::Usage>,
}

/// What the status shows of each provider's windows: one provider's weekly
/// and 5-hour, several providers' weekly each (the owner cares most for it).
pub(crate) fn shown_usage(
    read: &[(String, Vec<vendetta_kit::live::Usage>)],
) -> Vec<vendetta_kit::live::Usage> {
    match read {
        [(_, windows)] => windows.clone(),
        _ => read
            .iter()
            .filter_map(|(_, windows)| windows.first().cloned())
            .take(vendetta_kit::live::MAX_USAGE)
            .collect(),
    }
}

/// Whose `agent_info` says each provider's usage: the Master's conversation
/// for its provider, as the apps' strip reads it, else the provider's first
/// agent of the lanes (needing the owner, working, ready), this sandbox's
/// before a project sandbox's; never another person's. One per harness with
/// `usage_limits`, the Master's first, then in the worker's order.
pub(crate) fn usage_targets(
    overview: &serde_json::Value,
    master: Option<&str>,
    harnesses: &vendetta_protocol::Harnesses,
) -> Vec<(String, String)> {
    let mut agents: Vec<&serde_json::Value> = ["attention", "running", "ready"]
        .iter()
        .flat_map(|lane| overview[*lane].as_array().into_iter().flatten())
        .filter(|agent| agent["person"].is_null())
        .collect();
    // A sandbox's agents use the owner's account through its proxy; this
    // sandbox's own come first.
    agents.sort_by_key(|agent| !agent["sandbox"].is_null());
    let key = |agent: &serde_json::Value| {
        agent["conversation_key"]
            .as_str()
            .filter(|key| !key.is_empty())
            .map(str::to_owned)
    };
    let master = master.and_then(|master| {
        agents
            .iter()
            .find(|agent| agent["conversation_key"] == master)
            .copied()
    });
    let mut providers: Vec<&str> = harnesses
        .iter()
        .filter(|harness| harness.has(vendetta_protocol::Capability::UsageLimits))
        .map(|harness| harness.id.as_str())
        .collect();
    if let Some(first) = master.and_then(|master| master["provider"].as_str())
        && let Some(index) = providers.iter().position(|provider| *provider == first)
    {
        providers[..=index].rotate_right(1);
    }
    providers
        .into_iter()
        .filter_map(|provider| {
            master
                .into_iter()
                .chain(agents.iter().copied())
                .find(|agent| agent["provider"] == provider)
                .and_then(key)
                .map(|key| (provider.to_owned(), key))
        })
        .take(vendetta_kit::live::MAX_USAGE)
        .collect()
}

/// Each project with agents in Needs you or Working, counted as the lanes
/// count them, in the order the status shows them.
pub(crate) fn project_counts(
    lanes: &vendetta_protocol::overview::Lanes,
    colors: &[(String, Option<String>, u32)],
) -> Vec<ProjectCount> {
    let mut counts: Vec<(String, u32, u32)> = Vec::new();
    for (lane, needs) in [(&lanes.needs, true), (&lanes.working, false)] {
        for agent in lane {
            let project = agent["project"].as_str().unwrap_or_default().to_owned();
            let at = match counts.iter().position(|(name, ..)| *name == project) {
                Some(at) => at,
                None => {
                    counts.push((project, 0, 0));
                    counts.len() - 1
                }
            };
            if needs {
                counts[at].1 += 1;
            } else {
                counts[at].2 += 1;
            }
        }
    }
    counts.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then((b.1 + b.2).cmp(&(a.1 + a.2)))
            .then(a.0.cmp(&b.0))
    });
    counts
        .into_iter()
        .map(|(project, needs, working)| {
            let (name, person) = match crate::split_shared_project(&project) {
                Some((name, person)) => (name, Some(person)),
                None => (project.as_str(), None),
            };
            let color = colors
                .iter()
                .find(|(listed, by, _)| listed == name && by.as_deref() == person)
                .map(|(.., color)| *color);
            ProjectCount {
                name: if project.is_empty() {
                    "No project".into()
                } else {
                    crate::project_label(&project).into_owned()
                },
                color,
                needs,
                working,
            }
        })
        .collect()
}

/// One activity as the worker lists it, and its chat.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Listed {
    pub id: String,
    #[serde(default)]
    #[cfg(feature = "testing")]
    pub conversation_key: Option<String>,
    #[serde(default)]
    #[cfg(not(feature = "testing"))]
    pub(crate) conversation_key: Option<String>,
    pub content: vendetta_kit::live::Content,
    pub started_ms: i64,
    #[cfg(feature = "testing")]
    pub updated_ms: i64,
    #[cfg(not(feature = "testing"))]
    pub(crate) updated_ms: i64,
    pub state: String,
    #[serde(default)]
    pub dismiss_ms: Option<i64>,
    /// What started it: an agent, a plugin, or a process.
    #[serde(default, deserialize_with = "vendetta_protocol::rpc::lenient")]
    pub origin: Option<crate::router::Origin>,
}

impl Router {
    pub(super) fn deliver_live(&mut self) {
        if self.observed.inbox().is_none() || self.live.read && !self.live.due {
            return;
        }
        self.live.due = false;
        let listed = match self.call("live", json!({})).and_then(|value| {
            Ok(serde_json::from_value::<Vec<Listed>>(
                value["activities"].clone(),
            )?)
        }) {
            Ok(listed) => listed,
            Err(_) => {
                self.live.due = true;
                return;
            }
        };
        self.live.read = true;
        let shown: Vec<(Listed, Option<Destination>)> = listed
            .into_iter()
            .map(|activity| {
                let destination = activity.conversation_key.as_deref().and_then(|key| {
                    self.state
                        .topics
                        .iter()
                        .rev()
                        .find(|topic| {
                            topic.conversation_key == key && !topic.deleted && !topic.superseded
                        })
                        .and_then(|topic| topic.destination.clone())
                });
                (activity, destination)
            })
            .collect();
        if self.commit_or_skip() {
            self.transport.unrecorded().live_activities(&shown);
        }
    }
}

impl Router {
    /// Rereads the overview after agents changed, at most every
    /// [`OVERVIEW_GAP`] and at least every [`OVERVIEW_EVERY`], and hands its
    /// lanes to the transport.
    pub(super) fn deliver_overview(&mut self) {
        if self.observed.inbox().is_none() {
            return;
        }
        let elapsed = self.live.overview_read.map(|at| at.elapsed());
        let due = match elapsed {
            None => true,
            Some(elapsed) => {
                (self.live.overview_due && elapsed >= OVERVIEW_GAP) || elapsed >= OVERVIEW_EVERY
            }
        };
        if !due {
            return;
        }
        // A failed read is tried again after the gap, not every tick.
        self.live.overview_read = Some(std::time::Instant::now());
        let Ok(overview) = self.call("overview", json!({})) else {
            self.live.overview_due = true;
            return;
        };
        self.live.overview_due = false;
        let lanes = vendetta_protocol::overview::lanes(&overview);
        let missing = lanes.needs.iter().chain(&lanes.working).any(|agent| {
            let project = agent["project"].as_str().unwrap_or_default();
            !project.is_empty()
                && !self.live.colors.iter().any(|(name, person, _)| {
                    crate::split_shared_project(project)
                        .map_or(name == project && person.is_none(), |(shared, by)| {
                            name == shared && person.as_deref() == Some(by)
                        })
                })
        });
        if self
            .live
            .colors_read
            .is_none_or(|at| at.elapsed() >= OVERVIEW_EVERY)
            || missing
                && self
                    .live
                    .colors_read
                    .is_some_and(|at| at.elapsed() >= OVERVIEW_GAP)
        {
            self.live.colors_read = Some(std::time::Instant::now());
            if let Ok(listed) = self.call("project_colors", json!({})) {
                self.live.colors = listed["colors"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|entry| {
                        Some((
                            entry["project"].as_str()?.to_owned(),
                            entry["person"].as_str().map(str::to_owned),
                            u32::try_from(entry["color"].as_u64()?)
                                .ok()
                                .filter(|c| *c < 12)?,
                        ))
                    })
                    .collect();
            }
        }
        let agent = |agent: &&serde_json::Value| {
            let key = agent["conversation_key"].as_str().unwrap_or_default();
            let destination = self
                .state
                .topics
                .iter()
                .rev()
                .find(|topic| {
                    !key.is_empty()
                        && topic.conversation_key == key
                        && !topic.deleted
                        && !topic.superseded
                })
                .and_then(|topic| topic.destination.clone());
            StatusAgent {
                title: overview_title(agent),
                destination,
                approval: agent["state"] == "approval",
            }
        };
        let mut source = StatusSource {
            needs: lanes.needs.iter().map(agent).collect(),
            working: lanes.working.iter().map(agent).collect(),
            projects: project_counts(&lanes, &self.live.colors),
            usage: Vec::new(),
        };
        let master = self.personal_master.as_ref().map(|(key, _)| key.clone());
        self.read_usage(&overview, master.as_deref());
        source.usage = shown_usage(&self.live.usage);
        if self.commit_or_skip() {
            self.transport.unrecorded().live_status(&source);
        }
    }

    /// Rereads each provider's usage at most every [`USAGE_EVERY`], or at
    /// once when the providers in use change; a failed read keeps that
    /// provider's last.
    fn read_usage(&mut self, overview: &serde_json::Value, master: Option<&str>) {
        let harnesses = self.harnesses().clone();
        let targets = usage_targets(overview, master, &harnesses);
        let providers: Vec<String> = targets
            .iter()
            .map(|(provider, _)| provider.clone())
            .collect();
        if providers == self.live.usage_providers
            && self
                .live
                .usage_read
                .is_some_and(|at| at.elapsed() < USAGE_EVERY)
        {
            return;
        }
        self.live.usage_read = Some(std::time::Instant::now());
        let mut read = Vec::new();
        for (provider, conversation) in targets {
            let usage = match self.call("agent_info", json!({"conversation_key": conversation})) {
                Ok(info) => {
                    let limits: Vec<vendetta_kit::live::Limit> = info["limits"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|limit| serde_json::from_value(limit.clone()).ok())
                        .collect();
                    let name = self
                        .harnesses()
                        .name(info["provider"].as_str().unwrap_or(&provider));
                    Some(vendetta_kit::live::usage(&name, &limits))
                }
                Err(_) => self
                    .live
                    .usage
                    .iter()
                    .find(|(known, _)| *known == provider)
                    .map(|(_, usage)| usage.clone()),
            };
            if let Some(usage) = usage.filter(|usage| !usage.is_empty()) {
                read.push((provider, usage));
            }
        }
        self.live.usage = read;
        self.live.usage_providers = providers;
    }
}

/// The title the Overview shows: clean, else the provider's name.
fn overview_title(agent: &serde_json::Value) -> String {
    let clean = vendetta_app_wire::clean_title(agent["title"].as_str().unwrap_or_default(), None);
    if !clean.is_empty() {
        return clean;
    }
    let provider = agent["provider"].as_str().unwrap_or_default();
    let mut chars = provider.chars();
    chars.next().map_or_else(
        || "Agent".into(),
        |first| first.to_uppercase().chain(chars).collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_count_the_lanes_needing_the_owner_first_then_the_busiest() {
        let overview = json!({
            "attention": [{"id": "q", "conversation_key": "q", "project": "fit"}],
            "running": [
                {"id": "a", "conversation_key": "a", "project": "vendetta", "muted": true},
                {"id": "b", "conversation_key": "b", "project": "vendetta", "muted": true},
                {"id": "c", "conversation_key": "c", "project": "dot"},
                {"id": "q2", "conversation_key": "q", "project": "fit"},
                {"id": "d", "conversation_key": "d", "project": "fit"},
                {"id": "e", "conversation_key": "e", "project": ""},
            ],
            "ready": [{"id": "r", "conversation_key": "r", "project": "idle-only"}],
            "ended": [],
        });
        let lanes = vendetta_protocol::overview::lanes(&overview);
        let colors = vec![
            ("vendetta".to_owned(), None, 6),
            ("fit".to_owned(), None, 2),
        ];
        let rows: Vec<_> = project_counts(&lanes, &colors)
            .into_iter()
            .map(|row| (row.name, row.color, row.needs, row.working))
            .collect();
        assert_eq!(
            rows,
            [
                ("fit".to_owned(), Some(2), 1, 1),
                ("vendetta".to_owned(), Some(6), 0, 2),
                ("No project".to_owned(), None, 0, 1),
                ("dot".to_owned(), None, 0, 1),
            ]
        );
    }

    #[test]
    fn usage_reads_the_masters_provider_from_the_master_and_each_other_from_its_first_agent() {
        let overview = json!({
            "attention": [{"conversation_key": "asks", "provider": "codex"}],
            "running": [
                {"conversation_key": "member", "provider": "claude"},
                {"conversation_key": "theirs", "provider": "codex", "person": "nora"},
                {"conversation_key": "omp", "provider": "omp"},
            ],
            "ready": [{"conversation_key": "master", "provider": "claude"}],
            "ended": [{"conversation_key": "old", "provider": "claude"}],
        });
        let harnesses = crate::router::harness::fixture_harnesses();
        let pairs = |master| {
            usage_targets(&overview, master, &harnesses)
                .into_iter()
                .map(|(provider, key)| format!("{provider}:{key}"))
                .collect::<Vec<_>>()
        };
        assert_eq!(pairs(Some("master")), ["claude:master", "codex:asks"]);
        assert_eq!(pairs(None), ["codex:asks", "claude:member"]);
        let sandbox = json!({"running": [{"conversation_key": "box", "provider": "claude", "sandbox": {"name": "box"}},
                                          {"conversation_key": "here", "provider": "claude"}],
                             "ended": [{"conversation_key": "old", "provider": "claude"}]});
        assert_eq!(
            usage_targets(&sandbox, None, &harnesses),
            [("claude".to_owned(), "here".to_owned())]
        );
        let away = json!({"running": [{"conversation_key": "box", "provider": "claude", "sandbox": {"name": "box"}}],
                          "ended": [{"conversation_key": "old", "provider": "claude"}]});
        assert_eq!(
            usage_targets(&away, None, &harnesses),
            [("claude".to_owned(), "box".to_owned())]
        );
    }

    #[test]
    fn one_provider_shows_its_week_and_five_hours_and_several_their_weeks() {
        let window = |name: &str, window: &str, left| vendetta_kit::live::Usage {
            name: name.into(),
            left,
            window: window.into(),
            resets: None,
        };
        let claude = vec![window("Claude", "wk", 79), window("Claude", "5h", 62)];
        let codex = vec![window("Codex", "wk", 50), window("Codex", "5h", 88)];
        assert_eq!(shown_usage(&[("claude".into(), claude.clone())]), claude);
        assert_eq!(
            shown_usage(&[("claude".into(), claude), ("codex".into(), codex)]),
            [window("Claude", "wk", 79), window("Codex", "wk", 50)]
        );
        assert!(shown_usage(&[]).is_empty());
    }
}
