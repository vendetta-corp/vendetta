//! The overview: what needs the owner, what runs, what just finished or
//! ended, what is scheduled next, and today's tasks, in one snapshot that the
//! chooser and the apps render alike.

use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use vendetta_scheduler::Record;

/// How far back ended conversations are shown.
const ENDED_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;
const ENDED_LIMIT: usize = 10;
const SCHEDULE_LIMIT: usize = 6;

/// The overview from `list_agents`, `list_history`, the schedule snapshot,
/// and the hub's tasks, each as their callers return them. The Master's
/// entries (`master`) are named Master, as notifications name them: its
/// terminal title is often a stale task name.
pub(crate) fn build(
    agents: &Value,
    history: &Value,
    schedules: Option<&vendetta_scheduler::Snapshot>,
    tasks: Value,
    now: DateTime<Utc>,
) -> Value {
    let now_ms = now.timestamp_millis();
    // A live agent's own time moves with every status record; its history
    // entry's is when it last started, finished, or asked for something.
    let changed: std::collections::HashMap<&str, &Value> = history["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| entry["exited"] != true)
        .filter_map(|entry| Some((entry["process_key"].as_str()?, &entry["updated_ms"])))
        .collect();
    let live: Vec<Value> = agents["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|entry| {
            let mut agent = agent(entry);
            if let Some(at) = entry["process_key"]
                .as_str()
                .and_then(|key| changed.get(key))
                .filter(|at| at.is_i64())
            {
                agent["updated_ms"] = (*at).clone();
            }
            agent
        })
        .collect();
    let section = |states: &[&str]| -> Vec<Value> {
        live.iter()
            .filter(|agent| states.contains(&agent["state"].as_str().unwrap_or_default()))
            .cloned()
            .collect()
    };
    let mut attention = section(&["question", "approval"]);
    let mut running = section(&["running", "starting", "team_working"]);
    let mut ready = section(&["limited", "idle", "unknown"]);
    // The longest wait first; the newest activity first otherwise.
    attention.sort_by_key(|agent| agent["updated_ms"].as_i64().unwrap_or_default());
    for list in [&mut running, &mut ready] {
        list.sort_by_key(|agent| {
            std::cmp::Reverse(agent["updated_ms"].as_i64().unwrap_or_default())
        });
    }
    let mut ended: Vec<Value> = history["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| entry["exited"] == true)
        .filter(|entry| {
            entry["updated_ms"]
                .as_i64()
                .is_some_and(|at| now_ms - at <= ENDED_WINDOW_MS)
        })
        .map(|entry| {
            let project = shown_project(entry)
                .or(entry["tmux_session"].as_str())
                .unwrap_or_default();
            // Untitled, as history names it: by its tab.
            let title = entry["title"]
                .as_str()
                .filter(|title| !title.is_empty())
                .or(entry["tab"].as_str())
                .unwrap_or_default();
            // A pane title's own glyphs read without them.
            let title = entry["provider"]
                .as_str()
                .and_then(crate::agents::harness::registry::get)
                .filter(|harness| harness.capabilities.titles_pane)
                .map_or_else(
                    || title.to_owned(),
                    |harness| harness.declaration.pane_title.apply(title, None, "", ""),
                );
            let mut ended = json!({"id":entry["id"],"title":title,"provider":entry["provider"],
                "project":project,"state":"exited","detail":"","updated_ms":entry["updated_ms"],
                "pane":"","pid":entry["pid"],"process_key":entry["process_key"],
                "conversation_key":entry["conversation_key"],"muted":entry["muted"] == true,
                "kept":entry["kept"] == true,"master":entry["master"] == true,
                "ephemeral":entry["ephemeral"] == true,
                "manager":entry["manager"] == true,"managers":managers(entry)});
            if let Some(at) = entry.get("deletes_ms") {
                ended["deletes_ms"] = at.clone();
            }
            if let Some(declared) = entry.get("declared") {
                ended["declared"] = declared.clone();
            }
            ended
        })
        .collect();
    ended.sort_by_key(|entry| std::cmp::Reverse(entry["updated_ms"].as_i64().unwrap_or_default()));
    ended.truncate(ENDED_LIMIT);
    let named = |list: &mut Vec<Value>| {
        for agent in list.iter_mut() {
            if agent["master"] == true {
                agent["title"] = json!("Master");
            }
        }
    };
    for list in [&mut attention, &mut running, &mut ready, &mut ended] {
        named(list);
    }
    json!({
        "as_of_ms": now_ms,
        "attention": attention,
        "running": running,
        "ready": ready,
        "ended": ended,
        "schedules": schedules.map_or_else(
            || json!({"available":false,"worker_running":false,"paused":0,"next":[],"problems":[]}),
            |snapshot| schedule_summary(snapshot, now),
        ),
        "tasks": tasks,
    })
}

/// An entry's managers, oldest first, as `list_agents` gives them.
fn managers(entry: &Value) -> Value {
    match &entry["managers"] {
        Value::Array(managers) => Value::Array(managers.clone()),
        _ => json!([]),
    }
}

/// A live agent as the overview shows it; a waiting `input` is a question.
pub(super) fn agent(entry: &Value) -> Value {
    let state = match entry["state"].as_str().unwrap_or_default() {
        "running" => "running",
        "idle" if entry["team_working"] == true => "team_working",
        "idle" => "idle",
        "input" => "question",
        "approval" => "approval",
        "limited" => "limited",
        _ if entry["question_pending"] == true => "question",
        _ if entry["starting"] == true => "starting",
        _ => "unknown",
    };
    // A native bridge's detail marks its own records; it says nothing about the work.
    let native = entry["provider"]
        .as_str()
        .map(|id| vendetta_harness::native::detail(id, ""))
        .unwrap_or_default();
    let detail = entry["detail"]
        .as_str()
        .filter(|detail| native.is_empty() || !detail.starts_with(&native))
        .unwrap_or_default();
    let mut agent = json!({"id":entry["id"],"title":entry["title"],"provider":entry["provider"],
        "project":shown_project(entry).unwrap_or_default(),"state":state,"detail":detail,
        "updated_ms":entry["updated_ms"],"pane":entry["pane"],"pid":entry["pid"],
        "process_key":entry["process_key"],"conversation_key":entry["conversation_key"],
        "muted":entry["muted"] == true,"kept":entry["kept"] == true,"master":entry["master"] == true,
        "ephemeral":entry["ephemeral"] == true,"manager":entry["manager"] == true,
        "managers":managers(entry)});
    if let Some(at) = entry.get("deletes_ms") {
        agent["deletes_ms"] = at.clone();
    }
    if let Some(declared) = entry.get("declared") {
        agent["declared"] = declared.clone();
    }
    agent
}

/// Each project with live agents, those needing the owner first, then the
/// busiest: the order new projects take their colours in.
/// The project an entry is shown in: its record's name, which a project's
/// worktrees and terminal sessions share, else its session or folder.
fn shown_project(entry: &Value) -> Option<&str> {
    [&entry["project_name"], &entry["project"]]
        .into_iter()
        .filter_map(Value::as_str)
        .find(|name| !name.is_empty())
}

pub(crate) fn live_projects(agents: &Value) -> Vec<String> {
    let live: Vec<Value> = agents["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .map(agent)
        .collect();
    projects(&live)
}

fn projects(live: &[Value]) -> Vec<String> {
    let mut counts: BTreeMap<&str, [u64; 3]> = BTreeMap::new();
    for agent in live {
        let slot = match agent["state"].as_str().unwrap_or_default() {
            "question" | "approval" => 0,
            "running" | "team_working" => 1,
            _ => 2,
        };
        counts
            .entry(agent["project"].as_str().unwrap_or_default())
            .or_default()[slot] += 1;
    }
    let mut projects: Vec<_> = counts.into_iter().collect();
    projects.sort_by(|(a, x), (b, y)| y[0].cmp(&x[0]).then(y[1].cmp(&x[1])).then(a.cmp(b)));
    projects
        .into_iter()
        .map(|(name, _)| name.to_owned())
        .collect()
}

/// The next runs, soonest first, and schedules whose last run failed, was
/// uncertain, or that wait for recovery.
fn schedule_summary(snapshot: &vendetta_scheduler::Snapshot, now: DateTime<Utc>) -> Value {
    let describe = |record: &Record| {
        let schedule = &record.schedule;
        let named = schedule
            .placement
            .as_ref()
            .and_then(|placement| crate::projects::registry::name_of(&placement.project_id));
        let project = match named {
            Some(name) => name,
            None if schedule.tmux_session.is_empty() => {
                crate::agents::discovery::project(&schedule.cwd)
            }
            None => schedule.tmux_session.clone(),
        };
        let prompt: String = schedule
            .prompt
            .lines()
            .find(|line| !line.trim().is_empty())
            .unwrap_or_default()
            .trim()
            .chars()
            .take(120)
            .collect();
        let mut summary = json!({"id":schedule.id,"provider":schedule.provider,"project":project,
            "prompt":prompt,"reminder":schedule.master});
        if schedule.source.is_some() {
            summary["file"] = json!(true);
        }
        if let Some(plugin) = &schedule.plugin {
            summary["plugin"] = json!(plugin);
        }
        summary
    };
    let mut next: Vec<(DateTime<Utc>, &Record)> = snapshot
        .records
        .iter()
        .filter_map(|record| Some((vendetta_scheduler::next_run(record, now)?, record)))
        .collect();
    next.sort_by_key(|(at, record)| (*at, record.schedule.id.clone()));
    let problems: Vec<Value> = snapshot
        .records
        .iter()
        .filter_map(|record| {
            let (status, at_ms) = if record.recovery_needed {
                ("recovery", record.last_outcome.as_ref().map(|o| o.at_ms))
            } else {
                let outcome = record.last_outcome.as_ref()?;
                if !matches!(outcome.status.as_str(), "failed" | "uncertain") {
                    return None;
                }
                (outcome.status.as_str(), Some(outcome.at_ms))
            };
            let mut problem = describe(record);
            problem["status"] = json!(status);
            problem["at_ms"] = json!(at_ms);
            Some(problem)
        })
        .collect();
    // Paused ones never show among the next runs; say how many there are.
    let paused = snapshot
        .records
        .iter()
        .filter(|record| !record.schedule.enabled && !vendetta_scheduler::finished(record, now))
        .count();
    json!({
        "available": true,
        "worker_running": snapshot.running,
        "paused": paused,
        "next": next
            .into_iter()
            .take(SCHEDULE_LIMIT)
            .map(|(at, record)| {
                let mut entry = describe(record);
                entry["next_ms"] = json!(at.timestamp_millis());
                entry
            })
            .collect::<Vec<_>>(),
        "problems": problems,
    })
}

/// Tasks when the Personal Hub is off or unreadable: nothing, never a shorter list.
pub(crate) fn no_tasks(reason: Option<String>) -> Value {
    json!({"available":false,"timezone":"UTC","items":[],"pending":0,"message":reason})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live(id: &str, state: &str, project: &str, updated_ms: i64) -> Value {
        json!({"id":id,"title":id,"provider":"codex","project":project,"state":state,
            "detail":"","updated_ms":updated_ms,"pane":"%1","pid":1,"question_pending":false,
            "process_key":format!("key-{id}"),"conversation_key":""})
    }

    #[test]
    fn a_worktrees_agents_are_shown_in_their_projects_record() {
        let now = DateTime::from_timestamp_millis(10_000_000_000).unwrap();
        let mut worktree = live("side", "running", "coord-proxies2", 5);
        worktree["project_name"] = json!("vendetta");
        let main = live("main", "question", "vendetta", 4);
        let agents = json!({"agents":[worktree, main]});
        let history = json!({"entries":[{"id":"gone","exited":true,
            "project":"coord-proxies2","project_name":"vendetta",
            "updated_ms":10_000_000_000_i64 - 60_000}]});
        let overview = build(&agents, &history, None, no_tasks(None), now);
        assert_eq!(overview["running"][0]["project"], "vendetta");
        assert_eq!(overview["ended"][0]["project"], "vendetta");
        assert_eq!(live_projects(&agents), ["vendetta"]);
    }

    #[test]
    fn agents_are_grouped_by_what_they_need_and_ordered_by_urgency() {
        let now = DateTime::from_timestamp_millis(10_000_000_000).unwrap();
        let mut working = live("running", "running", "alpha", 3);
        working["detail"] = json!("codex-native-running");
        let mut loading = live("loading", "unknown", "alpha", 0);
        loading["starting"] = json!(true);
        let mut lead = live("lead", "idle", "alpha", 1);
        lead["team_working"] = json!(true);
        let mut master = live("approval-early", "approval", "gamma", 2);
        master["master"] = json!(true);
        let agents = json!({"agents":[
            live("ready-old","idle","beta",1), live("ready-new","idle","beta",5),
            live("ready-limited","limited","beta",6),
            working, live("asked-late","input","alpha",9),
            master, loading, lead,
        ]});
        let ended = |id: &str, ago_ms: i64| {
            json!({"id":id,"title":"","tab":"1: agent","provider":"fixture","project":"",
                "tmux_session":"delta","exited":true,"updated_ms":10_000_000_000 - ago_ms})
        };
        let claude = json!({"id":"claude","title":"Old task","provider":"fixture",
            "project":"delta","exited":true,"updated_ms":10_000_000_000_i64 - 120_000});
        let history = json!({"entries":[
            ended("recent", 60_000), ended("yesterday", 2 * ENDED_WINDOW_MS), claude,
            {"id":"live","exited":false,"updated_ms":10_000_000_000_i64},
            {"id":"ready-old","exited":false,"updated_ms":7,"process_key":"key-ready-old"},
        ]});
        let overview = build(&agents, &history, None, no_tasks(None), now);
        let ids = |key: &str| -> Vec<String> {
            overview[key]
                .as_array()
                .unwrap()
                .iter()
                .map(|item| item["id"].as_str().unwrap().to_owned())
                .collect()
        };
        assert_eq!(ids("attention"), ["approval-early", "asked-late"]);
        assert_eq!(overview["attention"][0]["title"], "Master");
        assert_eq!(overview["attention"][1]["title"], "asked-late");
        assert_eq!(overview["attention"][1]["state"], "question");
        assert_eq!(ids("running"), ["running", "lead", "loading"]);
        assert_eq!(overview["running"][0]["detail"], "");
        assert_eq!(overview["running"][1]["state"], "team_working");
        assert_eq!(overview["running"][2]["state"], "starting");
        assert_eq!(ids("ready"), ["ready-old", "ready-limited", "ready-new"]);
        assert_eq!(overview["ready"][1]["state"], "limited");
        assert_eq!(overview["ready"][0]["updated_ms"], 7);
        assert_eq!(ids("ended"), ["recent", "claude"]);
        assert_eq!(overview["ended"][1]["title"], "Old task");
        assert_eq!(overview["ended"][0]["project"], "delta");
        assert_eq!(overview["ended"][0]["title"], "1: agent");
        assert_eq!(live_projects(&agents), ["alpha", "gamma", "beta"]);
        assert!(overview.get("projects").is_none());
        assert_eq!(overview["schedules"]["available"], false);
        assert_eq!(overview["tasks"]["available"], false);
    }

    #[test]
    fn schedules_show_the_next_runs_and_every_problem() {
        let now = DateTime::parse_from_rfc3339("2099-01-01T08:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let record = |id: &str, at: &str, enabled: bool| {
            serde_json::from_value::<Record>(json!({
                "schedule":{"id":id,"at":at,"enabled":enabled,"provider":"codex",
                    "session_id":null,"session_file":null,"cwd":"/work/site","tmux_session":"",
                    "prompt":"\n  Review the open pull requests\nthen report"},
                "created_minute":0,"last_claimed_minute":null,"last_outcome":null
            }))
            .unwrap()
        };
        let mut failed = record("failed", "2099-01-01T07:00:00Z", false);
        failed.last_claimed_at = failed.schedule.at.clone();
        failed.last_outcome = Some(vendetta_scheduler::Outcome {
            at_ms: 7,
            occurrence: String::new(),
            status: "failed".into(),
            finished: true,
        });
        let snapshot = vendetta_scheduler::Snapshot {
            records: vec![
                record("later", "2099-01-02T09:00:00Z", true),
                record("sooner", "2099-01-01T09:00:00Z", true),
                record("paused", "2099-01-01T08:30:00Z", false),
                failed,
            ],
            running: true,
            runs: Vec::new(),
        };
        let overview = build(&json!({}), &json!({}), Some(&snapshot), no_tasks(None), now);
        let schedules = &overview["schedules"];
        assert_eq!(schedules["worker_running"], true);
        assert_eq!(schedules["next"][0]["id"], "sooner");
        assert_eq!(schedules["next"][1]["id"], "later");
        assert_eq!(schedules["next"].as_array().unwrap().len(), 2);
        assert_eq!(schedules["paused"], 1);
        assert_eq!(
            schedules["next"][0]["prompt"],
            "Review the open pull requests"
        );
        assert_eq!(schedules["next"][0]["project"], "site");
        assert_eq!(
            schedules["next"][0]["next_ms"],
            DateTime::parse_from_rfc3339("2099-01-01T09:00:00Z")
                .unwrap()
                .timestamp_millis()
        );
        assert_eq!(schedules["problems"][0]["id"], "failed");
        assert_eq!(schedules["problems"][0]["status"], "failed");
        assert_eq!(schedules["problems"].as_array().unwrap().len(), 1);
    }
}
