//! Agents' and plugins' Live Activities. The worker keeps them; each router
//! rereads them after a `live` event (or a resync) and hands the whole list to
//! its transport with each activity's chat. The status activity counts the
//! Overview's lanes: the router rereads the worker's `overview` after agents
//! change, at most every [`OVERVIEW_GAP`], and hands the lanes on with each
//! agent's chat. Beside them, each account's usage left, read with the
//! `agent_info` the apps' usage strip reads, of the Master's conversation for
//! its harness and of the most pressing other agent of each harness on each
//! worker and sandbox, at most every [`USAGE_EVERY`]: harnesses on one
//! account show as one, its freshest reading. Only the app shows them.

use super::Router;
use crate::Destination;
use serde::Deserialize;
use serde_json::json;

/// The soonest the overview is read again after agents change.
const OVERVIEW_GAP: std::time::Duration = std::time::Duration::from_secs(2);

/// [`OVERVIEW_GAP`]; `VENDETTA_TEST_OVERVIEW_GAP_MS` in a test.
fn overview_gap() -> std::time::Duration {
    crate::timer("OVERVIEW_GAP", OVERVIEW_GAP)
}
/// The overview is read at least this often, changes or not.
const OVERVIEW_EVERY: std::time::Duration = std::time::Duration::from_secs(60);
/// Usage changes slowly: read at most this often, unless the harnesses in
/// use change.
const USAGE_EVERY: std::time::Duration = std::time::Duration::from_secs(60);
/// One usage read waits at most this long for a worker (a linked one may
/// be slow), and all of a reread at most [`USAGE_BUDGET`], well inside the
/// router's watch; a target not read in time keeps its last reading.
const USAGE_CALL: std::time::Duration = std::time::Duration::from_secs(10);
const USAGE_BUDGET: std::time::Duration = std::time::Duration::from_secs(20);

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
    /// Each target's reading as last read, the targets it was read for, and when.
    usage: Vec<(String, Reading)>,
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
    /// One account's weekly and 5-hour windows, or each account's weekly.
    pub usage: Vec<vendetta_kit::live::Usage>,
}

/// What the status shows of each account's windows: one account's weekly
/// and 5-hour, several accounts' weekly each (the owner cares most for it).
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

/// Harness readings of the account they use, at most this many a read.
const MAX_TARGETS: usize = 8;

/// One harness's reading of the account its agent uses: the vendor serving
/// its model, as people write it, its plan, and its limits.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Reading {
    pub vendor: String,
    pub plan: Option<String>,
    pub limits: Vec<vendetta_kit::live::Limit>,
}

impl Reading {
    /// When it last learned of its account.
    fn as_of(&self) -> Option<i64> {
        self.limits.iter().filter_map(|limit| limit.as_of_ms).max()
    }

    /// The latest moment one of its windows of all use resets.
    fn resets(&self) -> Option<i64> {
        self.limits
            .iter()
            .filter(|limit| limit.scope.is_none())
            .filter_map(|limit| limit.resets_at_ms)
            .max()
    }

    /// Whether `other` reads the same account: the same vendor, and the longest window of all
    /// use both read resets at the same moment, which the vendor sets per account. A window of a
    /// day or more keeps its cadence, so whole windows apart match too (one reading predates a
    /// reset); a shorter one starts at an account's first use after it ends, so it matches only
    /// at the same moment, and only when the two share no longer window.
    fn same_account(&self, other: &Reading) -> bool {
        /// Vendors may round a reset time this much.
        const SLACK_MS: i64 = 60_000;
        /// Windows at least this long reset on a fixed cadence.
        const CADENCE_MINUTES: u32 = 24 * 60;
        let windows = |reading: &Reading| -> Vec<(u32, i64)> {
            reading
                .limits
                .iter()
                .filter(|limit| limit.scope.is_none())
                .filter_map(|limit| Some((limit.window_minutes?, limit.resets_at_ms?)))
                .collect()
        };
        let theirs = windows(other);
        let longest = windows(self)
            .into_iter()
            .filter_map(|(minutes, resets)| {
                let (_, their_resets) = theirs.iter().find(|(their, _)| *their == minutes)?;
                Some((minutes, resets, *their_resets))
            })
            .max_by_key(|&(minutes, _, _)| minutes);
        let Some((minutes, resets, their_resets)) = longest else {
            return false;
        };
        let apart = (resets - their_resets).abs();
        let off = if minutes >= CADENCE_MINUTES {
            let window = i64::from(minutes) * 60_000;
            (apart % window).min(window - apart % window)
        } else {
            apart
        };
        self.vendor == other.vendor && off <= SLACK_MS
    }
}

/// Each account the readings are of, in the order first read, named by its
/// vendor (and its plan, or a number, beside another account of that
/// vendor), as its freshest reading says it.
pub(crate) fn accounts(readings: &[Reading]) -> Vec<(String, Vec<vendetta_kit::live::Usage>)> {
    let mut groups: Vec<Vec<&Reading>> = Vec::new();
    for reading in readings.iter().filter(|reading| !reading.limits.is_empty()) {
        match groups
            .iter_mut()
            .find(|group| group.iter().any(|known| known.same_account(reading)))
        {
            Some(group) => group.push(reading),
            None => groups.push(vec![reading]),
        }
    }
    let freshest: Vec<&Reading> = groups
        .iter()
        .map(|group| {
            // A reading past a reset the other predates wins, then the
            // freshest; the first read wins a tie: the Master's.
            group
                .iter()
                .copied()
                .reduce(|best, next| {
                    if (next.resets(), next.as_of()) > (best.resets(), best.as_of()) {
                        next
                    } else {
                        best
                    }
                })
                .expect("a group holds a reading")
        })
        .collect();
    freshest
        .iter()
        .enumerate()
        .map(|(index, reading)| {
            let alike: Vec<&&Reading> = freshest
                .iter()
                .filter(|other| other.vendor == reading.vendor)
                .collect();
            let plan = |reading: &Reading| {
                reading
                    .plan
                    .as_deref()
                    .and_then(|plan| plan.split_whitespace().next())
                    .map(str::to_owned)
            };
            let name = if alike.len() < 2 {
                reading.vendor.clone()
            } else if let Some(own) = plan(reading)
                && alike
                    .iter()
                    .filter(|other| plan(other).as_ref() == Some(&own))
                    .count()
                    == 1
            {
                format!("{} {own}", reading.vendor)
            } else {
                let place = freshest[..index]
                    .iter()
                    .filter(|other| other.vendor == reading.vendor)
                    .count();
                if place == 0 {
                    reading.vendor.clone()
                } else {
                    format!("{} {}", reading.vendor, place + 1)
                }
            };
            let usage = vendetta_kit::live::usage(&name, &reading.limits);
            (name, usage)
        })
        .collect()
}

/// Where an agent runs, as its account goes: its worker, its sandbox, or here.
fn place(key: &str) -> String {
    let (worker, inner) = vendetta_protocol::worker_identity(key).unwrap_or(("", key));
    let sandbox = vendetta_protocol::sandbox_identity(inner).map_or("", |(name, _)| name);
    format!("{worker}/{sandbox}")
}

/// Whose `agent_info` says each account's usage: the Master's conversation
/// for its harness, as the apps' strip reads it, else the harness's first
/// agent of the lanes (needing the owner, working, ready) on each worker and
/// sandbox, this sandbox's before a project sandbox's; never another
/// person's. One per harness with `usage_limits` and place, the Master's
/// first, then in the worker's order; each named `harness@place`.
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
    let mut targets: Vec<(String, String)> = Vec::new();
    for provider in providers {
        for agent in master.into_iter().chain(agents.iter().copied()) {
            let Some(key) = key(agent).filter(|_| agent["provider"] == provider) else {
                continue;
            };
            let target = format!("{provider}@{}", place(&key));
            if !targets.iter().any(|(known, _)| *known == target) {
                targets.push((target, key));
            }
        }
    }
    targets.truncate(MAX_TARGETS);
    targets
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
                (self.live.overview_due && elapsed >= overview_gap()) || elapsed >= OVERVIEW_EVERY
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
                    .is_some_and(|at| at.elapsed() >= overview_gap())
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
        let readings: Vec<Reading> = self
            .live
            .usage
            .iter()
            .map(|(_, reading)| reading.clone())
            .collect();
        source.usage = shown_usage(&accounts(&readings));
        if self.commit_or_skip() {
            self.transport.unrecorded().live_status(&source);
        }
    }

    /// Rereads each target's usage at most every [`USAGE_EVERY`], or at
    /// once when the targets in use change; a failed read keeps that
    /// target's last.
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
        let known = std::mem::take(&mut self.live.usage);
        let last = |target: &str| {
            known
                .iter()
                .find(|(known, _)| known == target)
                .map(|(_, reading)| reading.clone())
        };
        let read = within(USAGE_BUDGET, targets, |target, conversation, left| {
            let info = self
                .read_within(
                    "agent_info",
                    json!({"conversation_key": conversation}),
                    left.min(USAGE_CALL),
                )
                .ok()?;
            let limits: Vec<vendetta_kit::live::Limit> = info["limits"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|limit| serde_json::from_value(limit.clone()).ok())
                .collect();
            // The vendor serving its model, else the harness's own name.
            let vendor = info["model"]["provider_name"]
                .as_str()
                .filter(|vendor| !vendor.trim().is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    let (provider, _) = target.split_once('@').unwrap_or((target, ""));
                    self.harnesses()
                        .name(info["provider"].as_str().unwrap_or(provider))
                });
            Some(Reading {
                vendor,
                plan: info["plan"].as_str().map(str::to_owned),
                limits,
            })
        })
        .into_iter()
        .filter_map(|(target, reading)| {
            let reading = reading.or_else(|| last(&target))?;
            (!reading.limits.is_empty()).then_some((target, reading))
        })
        .collect();
        self.live.usage = read;
        self.live.usage_providers = providers;
    }
}

/// Each target with what `read` gave of it, in order, while `budget` lasts;
/// `read` gets the time left. Targets past the budget are not read.
fn within<T>(
    budget: std::time::Duration,
    targets: Vec<(String, String)>,
    mut read: impl FnMut(&str, &str, std::time::Duration) -> Option<T>,
) -> Vec<(String, Option<T>)> {
    let started = std::time::Instant::now();
    targets
        .into_iter()
        .map(|(target, conversation)| {
            let left = budget.saturating_sub(started.elapsed());
            let reading = if left.is_zero() {
                None
            } else {
                read(&target, &conversation, left)
            };
            (target, reading)
        })
        .collect()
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
    fn a_slow_usage_read_leaves_the_rest_unread_within_the_budget() {
        let budget = std::time::Duration::from_millis(60);
        let targets = ["a", "b", "c"]
            .map(|target| (target.to_owned(), format!("{target}-key")))
            .to_vec();
        let mut asked = Vec::new();
        let read = within(budget, targets, |target, _, left| {
            assert!(left <= budget);
            asked.push(target.to_owned());
            // sleep-ok: the stand-in usage read is slow by design: it spends the whole budget.
            std::thread::sleep(budget);
            Some(target.to_owned())
        });
        assert_eq!(asked, ["a"]);
        assert_eq!(
            read,
            [
                ("a".to_owned(), Some("a".to_owned())),
                ("b".to_owned(), None),
                ("c".to_owned(), None),
            ]
        );
    }

    #[test]
    fn usage_reads_the_masters_harness_from_the_master_and_each_other_once_per_place() {
        let inner = "vendetta:conversation:v1/6:claude/1:s";
        let on_mac = format!(
            "vendetta:worker:v1/16:57d7de7dc0f986f4/{}:{inner}",
            inner.len()
        );
        let in_box = format!("vendetta:machine:v1/3:box/{}:{inner}", inner.len());
        let on_mac = on_mac.as_str();
        let overview = json!({
            "attention": [{"conversation_key": "asks", "provider": "codex"}],
            "running": [
                {"conversation_key": "member", "provider": "claude"},
                {"conversation_key": "theirs", "provider": "codex", "person": "nora"},
                {"conversation_key": "omp", "provider": "omp"},
                {"conversation_key": on_mac, "provider": "claude"},
            ],
            "ready": [{"conversation_key": "master", "provider": "claude"}],
            "ended": [{"conversation_key": "old", "provider": "claude"}],
        });
        let harnesses = crate::router::harness::fixture_harnesses();
        let pairs = |master| {
            usage_targets(&overview, master, &harnesses)
                .into_iter()
                .map(|(target, key)| format!("{target}:{key}"))
                .collect::<Vec<_>>()
        };
        let mac = format!("claude@57d7de7dc0f986f4/:{on_mac}");
        assert_eq!(
            pairs(Some("master")),
            ["claude@/:master", mac.as_str(), "codex@/:asks"]
        );
        assert_eq!(
            pairs(None),
            ["codex@/:asks", "claude@/:member", mac.as_str()]
        );
        // A sandbox's agents are read apart from this worker's: it may have
        // its own login.
        let sandbox = json!({"running": [{"conversation_key": in_box, "provider": "claude", "sandbox": {"name": "box"}},
                                          {"conversation_key": "here", "provider": "claude"},
                                          {"conversation_key": "again", "provider": "claude"}],
                             "ended": [{"conversation_key": "old", "provider": "claude"}]});
        assert_eq!(
            usage_targets(&sandbox, None, &harnesses),
            [
                ("claude@/".to_owned(), "here".to_owned()),
                ("claude@/box".to_owned(), in_box.clone())
            ]
        );
    }

    #[test]
    fn harnesses_on_one_account_show_as_one_and_its_freshest_reading_wins() {
        use vendetta_kit::live::Limit;
        let week = |used: f64, resets: i64, as_of: i64| Limit {
            name: "weekly".into(),
            used_percent: used,
            window_minutes: Some(10_080),
            resets_at_ms: Some(resets),
            as_of_ms: Some(as_of),
            ..Limit::default()
        };
        let reading = |vendor: &str, plan: Option<&str>, limits| Reading {
            vendor: vendor.into(),
            plan: plan.map(str::to_owned),
            limits,
        };
        let left = |accounts: Vec<(String, Vec<vendetta_kit::live::Usage>)>| {
            accounts
                .into_iter()
                .map(|(name, usage)| (name, usage[0].left))
                .collect::<Vec<_>>()
        };
        // Claude Code read now, omp two days ago: one account, now's reading.
        let claude = reading("Claude", Some("max 20x"), vec![week(24.0, 900, 50)]);
        let omp = reading("Claude", None, vec![week(3.0, 900, 10)]);
        assert_eq!(
            left(accounts(&[claude.clone(), omp.clone()])),
            [("Claude".into(), 76)]
        );
        assert_eq!(
            left(accounts(&[omp.clone(), claude.clone()])),
            [("Claude".into(), 76)]
        );
        // Read before this week's reset, a week earlier: the same account,
        // the reading past the reset.
        let week_ms = 10_080 * 60_000;
        let before = reading("Claude", None, vec![week(97.0, 900 - week_ms, 70)]);
        assert_eq!(
            left(accounts(&[before.clone(), claude.clone()])),
            [("Claude".into(), 76)]
        );
        assert_eq!(
            left(accounts(&[claude.clone(), before])),
            [("Claude".into(), 76)]
        );
        // Another account of that vendor resets at another moment: its own row,
        // the two told apart by plan, else by number.
        let enterprise = reading(
            "Claude",
            Some("enterprise"),
            vec![week(40.0, 3_600_900, 60)],
        );
        assert_eq!(
            left(accounts(&[claude.clone(), enterprise.clone(), omp])),
            [("Claude max".into(), 76), ("Claude enterprise".into(), 60)]
        );
        let unnamed = reading("Claude", None, vec![week(40.0, 3_600_900, 60)]);
        let unplanned = reading("Claude", None, vec![week(24.0, 900, 50)]);
        assert_eq!(
            left(accounts(&[unplanned, unnamed])),
            [("Claude".into(), 76), ("Claude 2".into(), 60)]
        );
        // Another vendor with the same reset is another account.
        let codex = reading("OpenAI", None, vec![week(50.0, 900, 50)]);
        assert_eq!(
            left(accounts(&[
                claude,
                codex,
                reading("Gemini", None, Vec::new())
            ])),
            [("Claude".into(), 76), ("OpenAI".into(), 50)]
        );
    }

    #[test]
    fn five_hour_windows_never_join_two_accounts() {
        use vendetta_kit::live::Limit;
        let hour = 60 * 60_000;
        let limit = |minutes: u32, resets: i64| Limit {
            name: "limit".into(),
            used_percent: 10.0,
            window_minutes: Some(minutes),
            resets_at_ms: Some(resets),
            as_of_ms: Some(1),
            ..Limit::default()
        };
        let reading = |limits| Reading {
            vendor: "Claude".into(),
            plan: None,
            limits,
        };
        let count = |a: &Reading, b: &Reading| accounts(&[a.clone(), b.clone()]).len();
        // Five-hour windows whole windows apart are two accounts, not one read before a reset.
        let a = reading(vec![limit(300, 20 * hour)]);
        let b = reading(vec![limit(300, 25 * hour)]);
        assert_eq!(count(&a, &b), 2);
        assert_eq!(count(&a, &a.clone()), 1);
        // The same five-hour reset, rounded to the hour, but other weeks: two accounts.
        let a = reading(vec![limit(300, 20 * hour), limit(10_080, 100 * hour)]);
        let b = reading(vec![limit(300, 20 * hour), limit(10_080, 130 * hour)]);
        assert_eq!(count(&a, &b), 2);
        // The same week, read before a reset of both: one account.
        let before = reading(vec![
            limit(300, 3 * hour),
            limit(10_080, 100 * hour - 168 * hour),
        ]);
        assert_eq!(count(&a, &before), 1);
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
