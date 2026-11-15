//! Agents' and plugins' Live Activities. The worker keeps them; each router
//! rereads them after a `live` event (or a resync) and hands the whole list to
//! its transport with each activity's chat. The status activity counts the
//! Overview's lanes: the router rereads the worker's `overview` after agents
//! change, at most every [`OVERVIEW_GAP`], and hands the lanes on with each
//! agent's chat. Only the app shows them.

use super::Router;
use crate::Destination;
use serde::Deserialize;
use serde_json::json;

/// The soonest the overview is read again after agents change.
const OVERVIEW_GAP: std::time::Duration = std::time::Duration::from_secs(2);
/// The overview is read at least this often, changes or not.
const OVERVIEW_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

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
}

/// One agent of the Overview's lanes as the status activity shows it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct StatusAgent {
    /// As the Overview titles it: clean, else the provider's name.
    pub title: String,
    pub destination: Option<Destination>,
    /// It waits on an approval, not a question.
    pub approval: bool,
}

/// One project with agents that need the owner or work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ProjectCount {
    /// As people see it: a shared one with its sharer.
    pub name: String,
    pub color: Option<u32>,
    pub needs: u32,
    pub working: u32,
}

/// The Overview's live lanes, as the dashboard draws them.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct StatusSource {
    /// The longest wait first.
    pub needs: Vec<StatusAgent>,
    /// The most recently active first.
    pub working: Vec<StatusAgent>,
    /// Those needing the owner first, then the busiest, then by name.
    pub projects: Vec<ProjectCount>,
}

/// Each project with agents in Needs you or Working, counted as the lanes
/// count them, in the order the status shows them.
pub(crate) fn project_counts(
    lanes: &muxscope_protocol::overview::Lanes,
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
pub(crate) struct Listed {
    pub id: String,
    #[serde(default)]
    pub conversation_key: Option<String>,
    pub content: muxscope_kit::live::Content,
    pub started_ms: i64,
    pub updated_ms: i64,
    pub state: String,
    #[serde(default)]
    pub dismiss_ms: Option<i64>,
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
        self.transport.live_activities(&shown);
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
        let lanes = muxscope_protocol::overview::lanes(&overview);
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
        let source = StatusSource {
            needs: lanes.needs.iter().map(agent).collect(),
            working: lanes.working.iter().map(agent).collect(),
            projects: project_counts(&lanes, &self.live.colors),
        };
        self.transport.live_status(&source);
    }
}

/// The title the Overview shows: clean, else the provider's name.
fn overview_title(agent: &serde_json::Value) -> String {
    let clean = muxscope_app_wire::clean_title(agent["title"].as_str().unwrap_or_default(), None);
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
                {"id": "a", "conversation_key": "a", "project": "muxscope", "muted": true},
                {"id": "b", "conversation_key": "b", "project": "muxscope", "muted": true},
                {"id": "c", "conversation_key": "c", "project": "dot"},
                {"id": "q2", "conversation_key": "q", "project": "fit"},
                {"id": "d", "conversation_key": "d", "project": "fit"},
                {"id": "e", "conversation_key": "e", "project": ""},
            ],
            "ready": [{"id": "r", "conversation_key": "r", "project": "idle-only"}],
            "ended": [],
        });
        let lanes = muxscope_protocol::overview::lanes(&overview);
        let colors = vec![
            ("muxscope".to_owned(), None, 6),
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
                ("muxscope".to_owned(), Some(6), 0, 2),
                ("No project".to_owned(), None, 0, 1),
                ("dot".to_owned(), None, 0, 1),
            ]
        );
    }
}
