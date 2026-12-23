//! The overview: what needs the owner, what runs, what just finished or
//! ended, what is scheduled next, and today's tasks, in one snapshot that the
//! chooser and the apps render alike.

use chrono::{DateTime, Utc};
use serde_json::Value;
use std::collections::BTreeMap;
use vendetta_protocol::rpc::overview::{
    Dashboard, DeclaredMark, NextRun, OverviewAgent, ScheduleLine, ScheduleProblem,
    ScheduleSummary, TasksToday,
};
use vendetta_scheduler::Record;

/// How far back ended conversations are shown.
const ENDED_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;
const ENDED_LIMIT: usize = 10;
const SCHEDULE_LIMIT: usize = 6;
/// A ready member's detail once idle past `[teams] idle_after`.
const IDLE_MEMBER: &str = "Idle member, nothing to do";

/// The overview from `list_agents`, `list_history`, the schedule snapshot,
/// and the hub's tasks, each as their callers return them. The Master's
/// entries (`master`) are named Master, as notifications name them: its
/// terminal title is often a stale task name.
pub fn build(
    agents: &Value,
    history: &Value,
    schedules: Option<&vendetta_scheduler::Snapshot>,
    tasks: TasksToday,
    now: DateTime<Utc>,
) -> Dashboard {
    let now_ms = now.timestamp_millis();
    // A live agent's own time moves with every status record; its history
    // entry's is when it last started, finished, or asked for something.
    let changed: std::collections::HashMap<&str, i64> = history["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| entry["exited"] != true)
        .filter_map(|entry| {
            Some((
                entry["process_key"].as_str()?,
                entry["updated_ms"].as_i64()?,
            ))
        })
        .collect();
    let live: Vec<OverviewAgent> = agents["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|entry| {
            let mut agent = agent(entry);
            if let Some(at) = entry["process_key"]
                .as_str()
                .and_then(|key| changed.get(key))
            {
                agent.updated_ms = *at;
            }
            agent
        })
        .collect();
    let section = |states: &[&str]| -> Vec<OverviewAgent> {
        live.iter()
            .filter(|agent| states.contains(&agent.state.as_str()))
            .cloned()
            .collect()
    };
    let mut attention = section(&["question", "approval"]);
    let mut running = section(&["running", "starting", "team_working"]);
    let mut ready = section(&["limited", "idle", "unknown"]);
    let mut ended: Vec<OverviewAgent> = history["entries"]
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
                .and_then(vendetta_base::harnesses::get)
                .filter(|harness| harness.capabilities.titles_pane)
                .map_or_else(
                    || title.to_owned(),
                    |harness| harness.declaration.pane_title.apply(title, None, "", ""),
                );
            OverviewAgent {
                title,
                project: project.to_owned(),
                state: "exited".into(),
                detail: String::new(),
                pane: String::new(),
                ..shared(entry)
            }
        })
        .collect();
    ended.sort_by_key(|entry| std::cmp::Reverse(entry.updated_ms));
    ended.truncate(ENDED_LIMIT);
    for list in [&mut attention, &mut running, &mut ready, &mut ended] {
        sort_list(list);
        for agent in list.iter_mut().filter(|agent| agent.master) {
            agent.title = "Master".into();
        }
    }
    Dashboard {
        as_of_ms: now_ms,
        attention,
        running,
        ready,
        ended,
        schedules: schedules.map_or_else(ScheduleSummary::default, |snapshot| {
            schedule_summary(snapshot, now)
        }),
        tasks,
        project_files: Vec::new(),
        replaced_binary: None,
    }
}

fn sort_key(agent: &OverviewAgent) -> (std::cmp::Reverse<i64>, std::cmp::Reverse<i64>, &str) {
    let key = if agent.conversation_key.is_empty() {
        agent.id.as_str()
    } else {
        agent.conversation_key.as_str()
    };
    let last_reply_ms = agent.last_reply_ms.filter(|ts| *ts > 0).or_else(|| {
        let peek = agent.peek.as_ref()?;
        vendetta_protocol::overview::reply_ms_from_peek(
            &agent.state,
            peek.iter()
                .map(|m| (m.owner, m.response, m.text.as_str(), m.ts_ms)),
        )
    });
    vendetta_protocol::overview::order_key(
        &agent.state,
        last_reply_ms,
        agent.peek.is_some(),
        agent.updated_ms,
        key,
    )
}

fn sort_list(list: &mut [OverviewAgent]) {
    list.sort_by(|a, b| sort_key(a).cmp(&sort_key(b)));
}

/// Sorts each overview lane by last reply/finished turn, newest first,
/// breaking ties by last activity (`updated_ms`), newest first.
pub fn sort(dashboard: &mut Dashboard) {
    for list in [
        &mut dashboard.attention,
        &mut dashboard.running,
        &mut dashboard.ready,
        &mut dashboard.ended,
    ] {
        sort_list(list);
    }
}

fn text(entry: &Value, key: &str) -> String {
    entry[key].as_str().unwrap_or_default().to_owned()
}

/// What a live agent and an ended conversation show alike, from its
/// `list_agents` or `list_history` entry.
fn shared(entry: &Value) -> OverviewAgent {
    OverviewAgent {
        id: text(entry, "id"),
        title: text(entry, "title"),
        provider: text(entry, "provider"),
        updated_ms: entry["updated_ms"].as_i64().unwrap_or_default(),
        pid: entry["pid"]
            .as_u64()
            .and_then(|pid| u32::try_from(pid).ok())
            .unwrap_or_default(),
        process_key: text(entry, "process_key"),
        conversation_key: text(entry, "conversation_key"),
        muted: entry["muted"] == true,
        kept: entry["kept"] == true,
        master: entry["master"] == true,
        ephemeral: entry["ephemeral"] == true,
        manager: entry["manager"] == true,
        // Its managers, oldest first, as `list_agents` gives them.
        managers: serde_json::from_value(entry["managers"].clone()).unwrap_or_default(),
        deletes_ms: entry["deletes_ms"].as_i64(),
        declared: entry
            .get("declared")
            .and_then(|declared| serde_json::from_value::<DeclaredMark>(declared.clone()).ok()),
        shared: entry
            .get("shared")
            .and_then(|shared| serde_json::from_value(shared.clone()).ok()),
        ..OverviewAgent::default()
    }
}

/// A live agent as the overview shows it; a waiting `input` is a question,
/// and a turn it ended in `input` is ready.
pub(super) fn agent(entry: &Value) -> OverviewAgent {
    let asks = vendetta_protocol::history::asks(
        entry["question_pending"] == true,
        entry["detail"].as_str().unwrap_or_default(),
    );
    let state = match entry["state"].as_str().unwrap_or_default() {
        "input" if !asks => "idle",
        state => state,
    };
    let state = match state {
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
    // A member long idle with nothing to do, which its manager may have forgotten.
    let detail = match entry["idle_member_ms"].as_i64() {
        Some(_) if detail.is_empty() => IDLE_MEMBER.to_owned(),
        Some(_) => format!("{IDLE_MEMBER} · {detail}"),
        None => detail.to_owned(),
    };
    OverviewAgent {
        project: shown_project(entry).unwrap_or_default().to_owned(),
        state: state.into(),
        detail,
        pane: text(entry, "pane"),
        ..shared(entry)
    }
}

/// The project an entry is shown in: its record's name, which a project's
/// worktrees and terminal sessions share, else its session or folder.
fn shown_project(entry: &Value) -> Option<&str> {
    [&entry["project_name"], &entry["project"]]
        .into_iter()
        .filter_map(Value::as_str)
        .find(|name| !name.is_empty())
}

/// Each project with live agents, those needing the owner first, then the
/// busiest: the order new projects take their colours in.
pub fn live_projects(agents: &Value) -> Vec<String> {
    let live: Vec<OverviewAgent> = agents["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .map(agent)
        .collect();
    projects(&live)
}

fn projects(live: &[OverviewAgent]) -> Vec<String> {
    let mut counts: BTreeMap<&str, [u64; 3]> = BTreeMap::new();
    for agent in live {
        let slot = match agent.state.as_str() {
            "question" | "approval" => 0,
            "running" | "team_working" => 1,
            _ => 2,
        };
        counts.entry(agent.project.as_str()).or_default()[slot] += 1;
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
fn schedule_summary(
    snapshot: &vendetta_scheduler::Snapshot,
    now: DateTime<Utc>,
) -> ScheduleSummary {
    let describe = |record: &Record| {
        let schedule = &record.schedule;
        let named = schedule.placement.as_ref().and_then(|placement| {
            crate::agents::above::above().project_name(&placement.project_id)
        });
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
        ScheduleLine {
            id: schedule.id.clone(),
            provider: schedule.provider.clone(),
            project,
            prompt,
            reminder: schedule.master,
            file: schedule.source.is_some(),
            name: schedule.source.as_ref().map(|source| source.id.clone()),
            plugin: schedule.plugin.clone(),
        }
    };
    let mut next: Vec<(DateTime<Utc>, &Record)> = snapshot
        .records
        .iter()
        .filter_map(|record| Some((vendetta_scheduler::next_run(record, now)?, record)))
        .collect();
    next.sort_by_key(|(at, record)| (*at, record.schedule.id.clone()));
    let problems = snapshot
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
            Some(ScheduleProblem {
                schedule: describe(record),
                status: status.into(),
                at_ms,
            })
        })
        .collect();
    // Paused ones never show among the next runs; say how many there are.
    let paused = snapshot
        .records
        .iter()
        .filter(|record| !record.schedule.enabled && !vendetta_scheduler::finished(record, now))
        .count();
    ScheduleSummary {
        available: true,
        worker_running: snapshot.running,
        paused: u32::try_from(paused).unwrap_or(u32::MAX),
        next: next
            .into_iter()
            .take(SCHEDULE_LIMIT)
            .map(|(at, record)| NextRun {
                schedule: describe(record),
                next_ms: at.timestamp_millis(),
            })
            .collect(),
        problems,
    }
}

/// Tasks when the Personal Hub is off or unreadable: nothing, never a shorter list.
pub fn no_tasks(reason: Option<String>) -> TasksToday {
    TasksToday {
        available: false,
        timezone: "UTC".into(),
        items: Vec::new(),
        pending: 0,
        message: reason,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
        assert_eq!(overview.running[0].project, "vendetta");
        assert_eq!(overview.ended[0].project, "vendetta");
        assert_eq!(live_projects(&agents), ["vendetta"]);
    }

    #[test]
    fn agents_are_grouped_by_what_they_need_and_ordered_by_urgency() {
        let now = DateTime::from_timestamp_millis(10_000_000_000).unwrap();
        let mut working = live("running", "running", "alpha", 3);
        working["detail"] = json!("codex-native-running");
        let mut loading = live("loading", "unknown", "alpha", 0);
        loading["starting"] = json!(true);
        // A turn omp ended in `input` asks nothing.
        let mut done = live("done", "input", "beta", 4);
        done["detail"] = json!("Turn complete · ready for you");
        let mut lead = live("lead", "idle", "alpha", 1);
        lead["team_working"] = json!(true);
        let mut master = live("approval-early", "approval", "gamma", 2);
        master["master"] = json!(true);
        let agents = json!({"agents":[
            live("ready-old","idle","beta",1), live("ready-new","idle","beta",5),
            live("ready-limited","limited","beta",6),
            working, live("asked-late","input","alpha",9), done,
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
        let ids = |list: &[OverviewAgent]| -> Vec<String> {
            list.iter().map(|item| item.id.clone()).collect()
        };
        assert_eq!(ids(&overview.attention), ["asked-late", "approval-early"]);
        assert_eq!(overview.attention[0].title, "asked-late");
        assert_eq!(overview.attention[0].state, "question");
        assert_eq!(overview.attention[1].title, "Master");
        assert_eq!(ids(&overview.running), ["running", "lead", "loading"]);
        assert_eq!(overview.running[0].detail, "");
        assert_eq!(overview.running[1].state, "team_working");
        assert_eq!(overview.running[2].state, "starting");
        assert_eq!(
            ids(&overview.ready),
            ["ready-old", "ready-limited", "ready-new", "done"]
        );
        assert_eq!(overview.ready[1].state, "limited");
        assert_eq!(overview.ready[0].updated_ms, 7);
        assert_eq!(ids(&overview.ended), ["recent", "claude"]);
        assert_eq!(overview.ended[1].title, "Old task");
        assert_eq!(overview.ended[0].project, "delta");
        assert_eq!(overview.ended[0].title, "1: agent");
        assert_eq!(live_projects(&agents), ["alpha", "gamma", "beta"]);
        assert!(
            serde_json::to_value(&overview)
                .unwrap()
                .get("projects")
                .is_none()
        );
        assert!(!overview.schedules.available);
        assert!(!overview.tasks.available);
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
        let schedules = &overview.schedules;
        assert!(schedules.worker_running);
        assert_eq!(schedules.next[0].schedule.id, "sooner");
        assert_eq!(schedules.next[1].schedule.id, "later");
        assert_eq!(schedules.next.len(), 2);
        assert_eq!(schedules.paused, 1);
        assert_eq!(
            schedules.next[0].schedule.prompt,
            "Review the open pull requests"
        );
        assert_eq!(schedules.next[0].schedule.project, "site");
        assert_eq!(
            schedules.next[0].next_ms,
            DateTime::parse_from_rfc3339("2099-01-01T09:00:00Z")
                .unwrap()
                .timestamp_millis()
        );
        assert_eq!(schedules.problems[0].schedule.id, "failed");
        assert_eq!(schedules.problems[0].status, "failed");
        assert_eq!(schedules.problems.len(), 1);
    }

    #[test]
    fn agents_sort_by_last_reply_newest_first_without_jumping_on_activity() {
        use vendetta_protocol::rpc::overview::PeekMessage;
        let msg = |owner: bool, response: bool, text: &str, ts_ms: i64| PeekMessage {
            owner,
            response,
            text: text.into(),
            ts_ms,
        };
        let mut earlier_reply_later_poll = OverviewAgent {
            id: "earlier".into(),
            conversation_key: "c-earlier".into(),
            state: "idle".into(),
            updated_ms: 900,
            peek: Some(vec![msg(false, false, "First reply", 100)]),
            ..OverviewAgent::default()
        };
        let newer_reply = OverviewAgent {
            id: "newer".into(),
            conversation_key: "c-newer".into(),
            state: "idle".into(),
            updated_ms: 200,
            peek: Some(vec![msg(false, false, "Newer reply", 200)]),
            ..OverviewAgent::default()
        };
        let fresh_no_reply = OverviewAgent {
            id: "fresh".into(),
            conversation_key: "c-fresh".into(),
            state: "idle".into(),
            updated_ms: 1_000,
            peek: Some(vec![msg(true, false, "Starting prompt", 1_000)]),
            ..OverviewAgent::default()
        };
        let tied_a = OverviewAgent {
            id: "tied-a".into(),
            conversation_key: "c-tied-a".into(),
            state: "idle".into(),
            updated_ms: 300,
            peek: Some(vec![msg(false, false, "Tied A", 150)]),
            ..OverviewAgent::default()
        };
        let tied_b = OverviewAgent {
            id: "tied-b".into(),
            conversation_key: "c-tied-b".into(),
            state: "idle".into(),
            updated_ms: 350,
            peek: Some(vec![msg(false, false, "Tied B", 150)]),
            ..OverviewAgent::default()
        };
        let mut working_with_step = OverviewAgent {
            id: "working-step".into(),
            conversation_key: "c-working-step".into(),
            state: "running".into(),
            updated_ms: 800,
            last_reply_ms: Some(120),
            // Intermediate response while running must not jump ahead of newer final reply.
            peek: Some(vec![msg(false, true, "Running tool...", 800)]),
            ..OverviewAgent::default()
        };
        let working_newer_reply = OverviewAgent {
            id: "working-newer".into(),
            conversation_key: "c-working-newer".into(),
            state: "running".into(),
            updated_ms: 400,
            peek: Some(vec![
                msg(false, false, "Done with part 1", 300),
                msg(true, false, "Now do part 2", 400),
            ]),
            ..OverviewAgent::default()
        };
        let mut dashboard = Dashboard {
            ready: vec![
                earlier_reply_later_poll.clone(),
                fresh_no_reply,
                tied_a,
                tied_b,
                newer_reply,
            ],
            running: vec![working_with_step.clone(), working_newer_reply],
            ..Dashboard::default()
        };
        sort(&mut dashboard);
        let ready_ids: Vec<&str> = dashboard.ready.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ready_ids, ["newer", "tied-b", "tied-a", "earlier", "fresh"]);
        let running_ids: Vec<&str> = dashboard.running.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(running_ids, ["working-newer", "working-step"]);

        // Once a new final reply lands, that agent moves to the top.
        earlier_reply_later_poll.peek = Some(vec![msg(false, false, "Updated reply", 500)]);
        dashboard.ready[3] = earlier_reply_later_poll;
        sort(&mut dashboard);
        assert_eq!(dashboard.ready[0].id, "earlier");

        // Intermediate response while working doesn't jump; final reply does.
        working_with_step.peek = Some(vec![msg(false, false, "Finished turn", 950)]);
        working_with_step.last_reply_ms = Some(950);
        dashboard.running[1] = working_with_step;
        sort(&mut dashboard);
        assert_eq!(dashboard.running[0].id, "working-step");
    }
}
