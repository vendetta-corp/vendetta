//! The Overview page (docs/dev/plugin-ui.md, "The dashboard page"): the
//! worker's overview as lanes of agent cards by what they need from the owner,
//! with what the filters offer, the notices, and what comes up. The apps
//! filter it themselves from each card's facets and search texts.

use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap, HashSet};
use vendetta_protocol::overview;

/// The page's id, and the nav contribution's.
pub const PAGE: &str = "overview";

/// Each lane: its id, the overview's list it shows, its title, its tab's
/// title, its state glyph, and what it says when empty.
const LANES: [(&str, &str, &str, &str, &str, &str); 4] = [
    (
        "needs",
        "attention",
        "Needs you",
        "Needs you",
        "question",
        "Nothing waiting",
    ),
    (
        "working",
        "running",
        "Working",
        "Working",
        "running",
        "Nothing working",
    ),
    ("ready", "ready", "Ready", "Ready", "idle", "Nothing ready"),
    (
        "ended",
        "ended",
        "Ended today",
        "Ended",
        "exited",
        "Nothing ended today",
    ),
];

/// The page and the agents needing the owner, for the nav badge.
pub struct Built {
    pub page: Value,
    /// The conversations, sorted: their order on the page is no news to the badge.
    pub needs: Vec<String>,
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn list<'a>(overview: &'a Value, name: &str) -> &'a [Value] {
    overview[name]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
}

/// A card's key: its conversation, live or ended, so it keeps its place as
/// it changes lanes.
fn key(agent: &Value) -> String {
    overview::lane_key(agent).to_owned()
}

/// The title the apps show: clean, else the provider's name.
fn title(agent: &Value) -> String {
    let clean = vendetta_app_wire::clean_title(text(&agent["title"]), None);
    if !clean.is_empty() {
        return clean;
    }
    let provider = text(&agent["provider"]);
    let mut chars = provider.chars();
    chars.next().map_or_else(
        || "Agent".into(),
        |first| first.to_uppercase().chain(chars).collect(),
    )
}

/// Every manager above `key`, at any depth, and `key` itself: what the team
/// filter matches, so picking a manager shows it with its whole team.
fn team(key: &str, managers: &HashMap<String, Vec<String>>) -> Vec<String> {
    let mut seen: Vec<String> = vec![key.to_owned()];
    let mut at = 0;
    while at < seen.len() {
        for manager in managers.get(&seen[at]).into_iter().flatten() {
            if !seen.contains(manager) {
                seen.push(manager.clone());
            }
        }
        at += 1;
    }
    seen
}

/// What a schedule is called: a project file's by its id there, any other by its own.
fn schedule_name(schedule: &Value) -> &str {
    schedule["name"]
        .as_str()
        .unwrap_or_else(|| text(&schedule["id"]))
}

/// A schedule's notice: what it says ahead of the name, the name with what to do, and its tone.
/// `recovery`: it does not run until the owner has checked its last run.
fn problem(schedule: &Value) -> (&'static str, String, &'static str) {
    let name = schedule_name(schedule).to_owned();
    match text(&schedule["status"]) {
        "recovery" => ("Paused", format!("{name}: check the last run"), "ask"),
        "uncertain" => ("Last run: outcome unknown", name, "ask"),
        _ => ("Last run failed", name, "alarm"),
    }
}

/// What a project file waiting on the owner needs.
fn file_line(file: &Value) -> String {
    let pending = file["pending"].as_array().map_or(0, Vec::len);
    let error = file["error"].as_str().filter(|error| !error.is_empty());
    match (text(&file["state"]), error) {
        ("untrusted", Some(error)) => {
            format!("vendetta.toml does not check; fix it before trusting its folder: {error}")
        }
        ("untrusted", None) => "vendetta.toml waits for you to trust its folder".into(),
        ("invalid", Some(error)) => format!("vendetta.toml is invalid: {error}"),
        ("invalid", None) => "vendetta.toml is invalid".into(),
        ("missing", _) => "vendetta.toml is missing; what it declared runs on".into(),
        _ => format!(
            "{pending} added to vendetta.toml wait{} for your approval",
            if pending == 1 { "s" } else { "" }
        ),
    }
}

fn project(name: &str) -> Value {
    json!({"name": name})
}

/// The project an agent is shown in, by its title: another person's may bear
/// the name of one's own.
fn project_of(agent: &Value) -> String {
    match text(&agent["project"]) {
        "" => String::new(),
        name => vendetta_app_wire::project_title(name, agent["shared"]["by"].as_str()),
    }
}

/// The longest node key the worker takes.
const MAX_KEY: usize = 200;

/// The most live agents a project's row names, each 19 bytes: the worker takes nodes of 16 KiB.
const MAX_AWAKE: usize = 700;

/// A node's key: `PREFIX:NAME`, or, when that is longer than the worker
/// takes (sandboxes' conversation keys are long, and a team's names two),
/// `PREFIX#` and a stable hash of the name.
fn node_key(prefix: &str, name: &str) -> String {
    let key = format!("{prefix}:{name}");
    if key.len() <= MAX_KEY && !key.chars().any(char::is_control) {
        return key;
    }
    format!("{prefix}#{}", overview::short_key(name))
}

/// Each manager's tree: its card's `team` lists `team:MANAGER:MEMBER` nodes,
/// one per direct member with a card, in lane order, each its card's copy
/// (keeping `muted` filter rules), with its own `team` when it manages one.
fn trees(
    nodes: &mut serde_json::Map<String, Value>,
    carded: &[(String, bool)],
    managers: &HashMap<String, Vec<String>>,
) {
    let members = |manager: &str| -> Vec<&str> {
        carded
            .iter()
            .filter(|(member, _)| {
                member != manager
                    && managers
                        .get(member)
                        .is_some_and(|above| above.iter().any(|m| m == manager))
            })
            .map(|(member, _)| member.as_str())
            .collect()
    };
    let team_keys = |manager: &str| -> Vec<String> {
        members(manager)
            .into_iter()
            .map(|member| node_key("team", &format!("{manager}:{member}")))
            .collect()
    };
    for (manager, _) in carded {
        let team = team_keys(manager);
        if team.is_empty() {
            continue;
        }
        for member in members(manager) {
            let Some(card) = nodes.get(&node_key("agent", member)) else {
                continue;
            };
            let mut node = json!({
                "kind": "agent",
                "style": "card",
                "agent": card["agent"],
                "facets": card["facets"],
                "search": card["search"],
            });
            if let Some(only) = card.get("only") {
                node["only"] = only.clone();
            }
            if card["answers"] == true {
                node["answers"] = json!(true);
            }
            let sub = team_keys(member);
            if !sub.is_empty() {
                node["team"] = json!(sub);
            }
            nodes.insert(node_key("team", &format!("{manager}:{member}")), node);
        }
        if let Some(card) = nodes.get_mut(&node_key("agent", manager)) {
            card["team"] = json!(team);
        }
    }
}

/// A member's node in its manager's tree: a short, stable key, as node keys are at most 200
/// bytes and two conversation keys (a sandbox's are wrapped) can pass that.
#[cfg(test)]
fn team_key(manager: &str, member: &str) -> String {
    node_key("team", &format!("{manager}:{member}"))
}

fn push_file_notices(
    overview: &Value,
    nodes: &mut serde_json::Map<String, Value>,
    notices: &mut Vec<String>,
) {
    for file in list(overview, "project_files") {
        let name = text(&file["project"]);
        let error = file["error"].as_str().is_some_and(|e| !e.is_empty());
        let (folder, worker) = (text(&file["folder"]), text(&file["worker"]));
        let named = match worker {
            "" => folder.to_owned(),
            worker => format!("{worker}:{folder}"),
        };
        let key = node_key("notice:file", &named);
        if nodes.contains_key(&key) {
            continue;
        }
        nodes.insert(
            key.clone(),
            json!({"kind": "notice", "kicker": name, "text": file_line(file),
                "tone": if error { "alarm" } else { "ask" },
                "on": {"navigate": {"project": {"name": name}}}}),
        );
        notices.push(key);
    }
}

/// The page for the worker's `overview`, with every chat's managers by
/// conversation key (the worker's `teams`).
#[cfg(test)]
pub fn build(overview: &Value, managers: &HashMap<String, Vec<String>>) -> Built {
    build_with(overview, managers, &Value::Null)
}

/// The Overview page with project count summary from `list_projects`.
pub fn build_with(
    overview: &Value,
    managers: &HashMap<String, Vec<String>>,
    projects_list: &Value,
) -> Built {
    let mut nodes = serde_json::Map::new();
    let mut managers = managers.clone();
    for (_, name, ..) in LANES {
        for agent in list(overview, name) {
            let listed: Vec<String> = agent["managers"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|m| m.as_str().map(str::to_owned))
                .collect();
            if !listed.is_empty() {
                managers.entry(key(agent)).or_insert(listed);
            }
        }
    }
    let leading: HashSet<&String> = managers.values().flatten().collect();

    let shown = overview::lanes(overview);
    // What shows before the owner asks for the muted ones too.
    let seen = |lane: &[&Value]| -> Vec<String> {
        lane.iter()
            .filter(|agent| !overview::quiet(agent))
            .map(|agent| key(agent))
            .collect()
    };
    let (asking, busy) = (seen(&shown.needs), seen(&shown.working));
    let mut lanes = Vec::new();
    let mut projects: Vec<(bool, String)> = Vec::new();
    let mut live_projects = BTreeSet::new();
    let mut providers = BTreeSet::new();
    let mut leaders: Vec<(String, String)> = Vec::new();
    // Every card in lane order: its key, and whether it needs the owner.
    let mut carded: Vec<(String, bool)> = Vec::new();
    for (id, name, lane_title, tab_title, state, empty) in LANES {
        let mut cards = Vec::new();
        let mut lane: Vec<&Value> = match name {
            "attention" => shown.needs.clone(),
            "running" => shown.working.clone(),
            "ready" => shown.ready.clone(),
            _ => shown.ended.clone(),
        };
        lane.sort_by(|a, b| overview::json_order_key(a).cmp(&overview::json_order_key(b)));
        for agent in lane {
            let card = key(agent);
            let needs = id == "needs";
            let agent_project = project_of(agent);
            let provider = text(&agent["provider"]).to_owned();
            if name != "ended" && !agent_project.is_empty() && !overview::quiet(agent) {
                live_projects.insert(agent_project.clone());
            }
            match projects.iter_mut().find(|(_, p)| *p == agent_project) {
                Some(entry) => entry.0 |= needs,
                None => projects.push((needs, agent_project.clone())),
            }
            if !provider.is_empty() {
                providers.insert(provider.clone());
            }
            let name = title(agent);
            if leading.contains(&card) && !leaders.iter().any(|(k, _)| *k == card) {
                leaders.push((card.clone(), name.clone()));
            }
            let card_key = node_key("agent", &card);
            let mut node = json!({
                "kind": "agent",
                "style": "card",
                "lane": id,
                "agent": agent,
                "facets": {
                    "project": [&agent_project],
                    "provider": [provider],
                    "team": team(&card, &managers),
                    "muted": ["show"],
                    "away": ["show"],
                },
                "search": [name, text(&agent["detail"]), &agent_project, text(&agent["provider"])],
            });
            // One out of usage waits with nothing to answer.
            if needs && agent["state"] != "limited" {
                node["answers"] = json!(true);
            }
            if overview::quiet(agent) {
                node["only"] = json!({"muted": ["show"]});
            }
            carded.push((card.clone(), needs));
            if agent["manager"] == true || leading.contains(&card) {
                node["actions"] = json!([{"label": "Show team", "aria": "Show the team of {title}", "icon": {"symbol": "team"},
                    "on": {"filter": {"team": [card]}}}]);
            }
            nodes.insert(card_key.clone(), node);
            cards.push(card_key);
        }
        let mut lane = json!({
            "kind": "lane", "id": id, "title": lane_title, "state": state,
            "count": "visible", "empty": empty, "children": cards,
        });
        if id == "ended" {
            lane["tab_count"] = json!(false);
        }
        if tab_title != lane_title {
            lane["tab_title"] = json!(tab_title);
        }
        if id == "needs" {
            lane["tone"] = json!("ask");
            lane["footer"] = json!(["coming"]);
        }
        let lane_key = format!("lane:{id}");
        nodes.insert(lane_key.clone(), lane);
        lanes.push(lane_key);
    }
    trees(&mut nodes, &carded, &managers);
    let open = overview::open_lane(asking.len());
    nodes.insert(
        "lanes".into(),
        json!({"kind": "lanes", "open": open, "awake": true, "animate": "move", "children": lanes}),
    );
    // What shows or hides the cards put away: messaging fills it in, as it alone knows the chats
    // the owner snoozed or settled. It does not show until then.
    nodes.insert(
        "away:line".into(),
        json!({"kind": "row", "awake": true, "only": {"away": ["never"]},
            "on": {"filter": {"away": ["show"]}}}),
    );
    nodes.insert(
        "away".into(),
        json!({"kind": "list", "children": ["away:line"]}),
    );

    // The filters.
    projects.sort_by_cached_key(|(needs, name)| overview::project_option_key(name, *needs));
    leaders.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
    let project_options: Vec<Value> = projects
        .iter()
        .filter(|(_, p)| !p.is_empty())
        .map(|(_, p)| json!({"value": p, "label": p, "project": project(p)}))
        .collect();
    let provider_options: Vec<Value> = providers
        .iter()
        .map(|p| json!({"value": p, "label": p, "provider": p}))
        .collect();
    let team_options: Vec<Value> = leaders
        .iter()
        .map(|(k, name)| json!({"value": k, "label": name}))
        .collect();
    nodes.insert(
        "filters".into(),
        json!({"kind": "filter_bar", "awake": true, "facets": [
            {"id": "muted", "label": "Hide muted", "style": "toggle",
                "options": [{"value": "show", "label": "Show muted"}]},
            {"id": "project", "label": "Project", "style": "menu", "options": project_options},
            {"id": "provider", "label": "Harness", "style": "menu", "options": provider_options},
            {"id": "team", "label": "Team", "style": "menu", "icon": {"symbol": "team"}, "options": team_options},
            {"id": "away", "label": "Put away", "style": "line",
                "options": [{"value": "show", "label": "Shown"}]},
        ]}),
    );

    // The top bar.
    nodes.insert(
        "head".into(),
        json!({"kind": "header", "title": "Overview",
            "subtitle": overview::verdict(asking.len(), busy.len()), "awake": true,
            "search": true, "search_label": "Search agents", "trailing": ["projects_btn", "new"]}),
    );
    nodes.insert(
        "projects_btn".into(),
        json!({"kind": "button", "label": "Projects", "icon": {"symbol": "cards"},
            "style": "secondary", "on": {"page": "projects"}}),
    );
    nodes.insert(
        "new".into(),
        json!({"kind": "button", "label": "New agent", "icon": {"symbol": "plus"},
            "style": "primary", "show": "wide", "on": {"navigate": {"new_agent": {}}}}),
    );

    // Notices: a worker an install left on its old build, schedule runs, and
    // project files waiting on the owner.
    let mut notices = Vec::new();
    if overview["replaced_binary"]
        .as_str()
        .is_some_and(|path| !path.is_empty())
    {
        nodes.insert(
            "notice:worker".into(),
            json!({"kind": "notice", "kicker": "Restart the worker", "tone": "alarm",
                "text": "It still runs the old build"}),
        );
        notices.push("notice:worker".to_owned());
    }
    for schedule in list(&overview["schedules"], "problems") {
        let id = text(&schedule["id"]);
        let (kicker, says, tone) = problem(schedule);
        let mut notice = json!({"kind": "notice", "kicker": kicker, "tone": tone, "text": says,
            "on": {"navigate": {"schedule": {"id": id}}}});
        let name = text(&schedule["project"]);
        if !name.is_empty() {
            notice["project"] = project(name);
        }
        let key = node_key("notice:schedule", id);
        nodes.insert(key.clone(), notice);
        notices.push(key);
    }
    push_file_notices(overview, &mut nodes, &mut notices);
    nodes.insert(
        "notices".into(),
        json!({"kind": "list", "style": "notices", "children": notices}),
    );

    // What comes up: the next runs and today's tasks.
    let schedules = &overview["schedules"];
    let tasks = &overview["tasks"];
    let zone = text(&tasks["timezone"]);
    let zone = (!zone.is_empty()).then_some(zone);
    let next: &[Value] = if schedules["available"] == true {
        list(schedules, "next")
    } else {
        &[]
    };
    let today: Vec<&Value> = if tasks["available"] == true {
        list(tasks, "items").iter().collect()
    } else {
        Vec::new()
    };
    // A run's time is on the viewer's clock, a task's in the task list's zone.
    let run_time = |schedule: &Value| -> Option<Value> {
        let at = schedule["next_ms"].as_i64()?;
        Some(json!({"time": at, "style": "run"}))
    };
    let due_time = |task: &Value| -> Option<Value> {
        let at = task["due_ms"].as_i64()?;
        let mut span = json!({"time": at, "style": "due", "all_day": task["all_day"] == true});
        if let Some(zone) = zone {
            span["zone"] = json!(zone);
        }
        if task["overdue"] == true {
            span["tone"] = json!("alarm");
        }
        Some(span)
    };
    let mut coming = Vec::new();
    for schedule in next.iter().take(3) {
        let id = text(&schedule["id"]);
        let mut row = json!({"kind": "row", "title": schedule_name(schedule),
            "spans": run_time(schedule).into_iter().collect::<Vec<_>>(),
            "on": {"navigate": {"schedule": {"id": id}}}});
        let name = text(&schedule["project"]);
        if !name.is_empty() {
            row["project"] = project(name);
        }
        let key = node_key("run", id);
        nodes.insert(key.clone(), row);
        coming.push(key);
    }
    for task in &today {
        let id = text(&task["id"]);
        let mut row = json!({"kind": "row", "title": text(&task["title"]),
            "spans": due_time(task).into_iter().collect::<Vec<_>>(),
            "on": {"navigate": {"task": {"id": id}}}});
        if task["overdue"] == true {
            row["tone"] = json!("alarm");
        }
        let key = node_key("task", id);
        nodes.insert(key.clone(), row);
        coming.push(key);
    }
    let total_projects = {
        let mut seen: BTreeSet<String> = projects
            .iter()
            .filter(|(_, p)| !p.is_empty())
            .map(|(_, p)| p.clone())
            .collect();
        for item in list(projects_list, "projects") {
            let name = text(&item["record"]["name"]);
            if !name.is_empty() {
                seen.insert(name.to_owned());
            }
        }
        seen.len()
    };
    let projects_text = overview::projects_text(total_projects, live_projects.len());
    let projects_awake = json!({"projects": total_projects});
    nodes.insert(
        "coming:projects".into(),
        json!({"kind": "row", "title": "Projects",
            "spans": [{"text": projects_text, "faint": true}], "awake": projects_awake,
            "on": {"page": "projects"}}),
    );
    coming.push("coming:projects".into());
    nodes.insert(
        "coming".into(),
        json!({"kind": "list", "title": "Coming up", "show": "narrow", "children": coming}),
    );

    nodes.insert(
        "strip:projects".into(),
        json!({"kind": "row", "kicker": "Projects", "label": "Projects",
            "spans": [{"text": projects_text, "faint": total_projects == 0, "mono": true}],
            "awake": projects_awake,
            "on": {"page": "projects"}}),
    );

    // One thing a part and how many more there are: a name may be cut short, a time or a count not.
    let more = |count: usize| {
        (count > 1).then(|| json!({"text": format!("+{}", count - 1), "faint": true, "mono": true}))
    };
    let mut next_spans = Vec::new();
    if let Some(schedule) = next.first() {
        next_spans.extend(run_time(schedule));
        next_spans.push(json!({"text": schedule_name(schedule)}));
        let name = text(&schedule["project"]);
        if !name.is_empty() {
            next_spans.push(json!({"text": name, "faint": true}));
        }
        next_spans.extend(more(next.len()));
    } else {
        next_spans.push(json!({"text": "Nothing scheduled", "faint": true}));
    }
    nodes.insert(
        "strip:next".into(),
        json!({"kind": "row", "kicker": "Next", "label": "Next runs", "spans": next_spans,
            "on": {"navigate": {"schedules": {}}}}),
    );
    let mut today_spans = Vec::new();
    let overdue = today.iter().filter(|t| t["overdue"] == true).count();
    if overdue > 0 {
        today_spans.push(json!({"text": format!("{overdue} overdue"), "tone": "alarm"}));
    }
    let first = today
        .iter()
        .find(|t| t["overdue"] == true)
        .or(today.first());
    if let Some(task) = first {
        today_spans.push(json!({"text": text(&task["title"])}));
        today_spans.extend(more(today.len()));
    } else {
        today_spans.push(json!({"text": if tasks["available"] == true { "Nothing due" } else { "Tasks are off" }, "faint": true}));
    }
    nodes.insert(
        "strip:today".into(),
        json!({"kind": "row", "kicker": "Today", "label": "Today's tasks", "spans": today_spans,
            "on": {"navigate": {"tasks": {}}}}),
    );
    nodes.insert("usage".into(), json!({"kind": "usage"}));
    nodes.insert(
        "strip".into(),
        json!({"kind": "stack", "axis": "row", "style": "strip", "show": "wide", "title": "Coming up",
            "children": ["strip:projects", "strip:next", "strip:today", "usage"]}),
    );
    nodes.insert(
        "top".into(),
        json!({"kind": "stack", "children": ["head", "filters", "notices", "lanes", "away", "strip"]}),
    );
    Built {
        page: json!({"page": PAGE, "title": "Overview", "root": "top", "nodes": nodes}),
        needs: {
            let mut needs = asking;
            needs.sort_unstable();
            needs
        },
    }
}

/// The Projects management page (`projects`): every known project with its
/// live agent counts as the Overview counts them, pin state, and quick actions
/// (Open project, New agent here, Pin/Unpin project).
pub fn build_projects(overview: &Value, projects_list: &Value, pins: &Value) -> Value {
    let mut nodes = serde_json::Map::new();
    let shown = overview::lanes(overview);

    #[derive(Default)]
    struct Counts {
        needs: Vec<String>,
        working: Vec<String>,
        ready: Vec<String>,
        ended: Vec<String>,
        default_place: String,
    }

    let mut by_name: HashMap<String, Counts> = HashMap::new();
    for item in list(projects_list, "projects") {
        let name = text(&item["record"]["name"]);
        if name.is_empty() {
            continue;
        }
        let entry = by_name.entry(name.to_owned()).or_default();
        let place = text(&item["record"]["default_place"]);
        if !place.is_empty() {
            entry.default_place = place.to_owned();
        }
    }
    for (slot, list) in [
        ("needs", &shown.needs),
        ("working", &shown.working),
        ("ready", &shown.ready),
        ("ended", &shown.ended),
    ] {
        for agent in list {
            let name = project_of(agent);
            if name.is_empty() || overview::quiet(agent) {
                continue;
            }
            let entry = by_name.entry(name).or_default();
            match slot {
                "needs" => entry.needs.push(key(agent)),
                "working" => entry.working.push(key(agent)),
                "ready" => entry.ready.push(key(agent)),
                _ => entry.ended.push(key(agent)),
            }
        }
    }

    let pinned_order: Vec<&str> = list(pins, "projects")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let mut ordered: Vec<(String, Counts)> = by_name.into_iter().collect();
    // Chats first, then the pinned in their order, then the rest.
    let rank = |name: &str| match name {
        vendetta_protocol::CHATS => 0,
        _ => {
            1 + pinned_order
                .iter()
                .position(|p| *p == name)
                .unwrap_or(pinned_order.len())
        }
    };
    ordered.sort_by_key(|(name, counts)| {
        (
            rank(name),
            counts.needs.is_empty(),
            counts.working.is_empty(),
            counts.ready.is_empty(),
            name.clone(),
        )
    });

    let mut children = Vec::new();
    for (name, counts) in &ordered {
        let is_chats = name == vendetta_protocol::CHATS;
        let pinned = !is_chats && pinned_order.iter().any(|p| p == name);
        let mut spans = Vec::new();
        if pinned {
            spans.push(json!({"text": "Pinned", "tone": "accent"}));
        }
        let lead = spans.len();
        spans.extend(overview::project_spans(
            [&counts.needs, &counts.working, &counts.ready, &counts.ended].map(Vec::len),
        ));
        let counted = spans.len() - lead;
        if !counts.default_place.is_empty() && counts.default_place != "host" {
            spans.push(json!({"text": counts.default_place, "faint": true, "mono": true}));
        }
        let mut actions = vec![json!({
            "label": "New agent here",
            "icon": {"symbol": "plus"},
            "on": {"navigate": {"new_agent": {"project": name}}}
        })];
        if !is_chats {
            actions.push(json!({
                "label": if pinned { "Unpin project" } else { "Pin project" },
                "icon": {"symbol": "pin"},
                "on": {"action": "pin_project", "args": {"project": name, "pinned": !pinned}}
            }));
        }
        actions.push(json!({
            "label": "Open project",
            "on": {"navigate": {"project": {"name": name}}}
        }));
        let key = node_key("project", name);
        let mut row = json!({
            "kind": "row",
            "project": project(name),
            "title": name,
            "spans": spans,
            "search": [name, counts.default_place],
            "on": {"navigate": {"project": {"name": name}}},
            "actions": actions,
        });
        // Messaging counts these again without the chats put away, and orders the rows by it.
        let live = [&counts.needs, &counts.working, &counts.ready];
        let short = |lane: &Vec<String>| -> Vec<String> {
            lane.iter().map(|key| overview::short_key(key)).collect()
        };
        if live.map(Vec::len).iter().sum::<usize>() <= MAX_AWAKE {
            row["awake"] = json!({"spans": [lead, counted], "chats": live.map(short),
                "ended": counts.ended.len(), "row": key, "rank": rank(name)});
        }
        nodes.insert(key.clone(), row);
        children.push(key);
    }

    let mut notices = Vec::new();
    push_file_notices(overview, &mut nodes, &mut notices);
    nodes.insert(
        "notices".into(),
        json!({"kind": "list", "style": "notices", "children": notices}),
    );

    let active = ordered
        .iter()
        .filter(|(_, c)| c.needs.len() + c.working.len() + c.ready.len() > 0)
        .count();
    nodes.insert(
        "head".into(),
        json!({"kind": "header", "title": "Projects", "awake": {"projects": ordered.len()},
            "subtitle": overview::projects_subtitle(ordered.len(), active),
            "search": true, "search_label": "Search projects", "trailing": ["back", "new"]}),
    );
    nodes.insert(
        "back".into(),
        json!({"kind": "button", "label": "Overview", "back": true,
            "style": "ghost", "on": {"page": PAGE}}),
    );
    nodes.insert(
        "new".into(),
        json!({"kind": "button", "label": "New agent", "icon": {"symbol": "plus"},
            "style": "primary", "on": {"navigate": {"new_agent": {}}}}),
    );
    if children.is_empty() {
        nodes.insert(
            "list".into(),
            json!({"kind": "empty", "title": "No projects yet",
                "text": "Start an agent in a folder to track its project here."}),
        );
    } else {
        nodes.insert(
            "list".into(),
            json!({"kind": "list", "children": children, "awake": true}),
        );
    }
    nodes.insert(
        "top".into(),
        json!({"kind": "stack", "children": ["head", "notices", "list"]}),
    );
    json!({"page": "projects", "title": "Projects", "root": "top", "nodes": nodes})
}

/// The nav entry that opens the page, with the count needing the owner.
pub fn contributions(needs: &[String]) -> Value {
    json!([{"id": PAGE, "slot": "nav", "label": "Overview", "icon": {"symbol": "grid"},
        "home": true, "order": 0, "badge": needs.len(), "badge_chats": needs,
        "on": {"page": PAGE}}])
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_tree_node_key_stays_short_for_sandbox_conversations() {
        // Two wrapped sandbox conversation keys passed the 200-byte node key limit and the
        // plugin exited on every render.
        let manager = format!(
            "vendetta:machine:v1/15:acme-web-company/73:vendetta:conversation:v1/6:claude/36:{}",
            "a".repeat(36)
        );
        let member = format!(
            "vendetta:machine:v1/15:acme-web-company/73:vendetta:conversation:v1/6:claude/36:{}",
            "b".repeat(36)
        );
        let key = team_key(&manager, &member);
        assert!(key.len() <= 200 && key.starts_with("team"));
        assert_eq!(key, team_key(&manager, &member));
        assert_ne!(key, team_key(&member, &manager));
    }

    use super::*;

    fn agent(conversation: &str, project: &str, provider: &str, state: &str) -> Value {
        json!({"id": format!("id-{conversation}"), "conversation_key": conversation,
            "title": format!("Agent {conversation}"), "project": project, "provider": provider,
            "state": state, "detail": format!("doing {conversation}"), "updated_ms": 1,
            "managers": []})
    }

    fn overview() -> Value {
        let mut lead = agent("lead", "web", "claude", "running");
        lead["manager"] = json!(true);
        let mut member = agent("member", "web", "codex", "question");
        member["managers"] = json!(["sub"]);
        let mut sub = agent("sub", "api", "claude", "idle");
        sub["managers"] = json!(["lead"]);
        sub["manager"] = json!(true);
        let mut again = agent("lead", "web", "claude", "exited");
        again["id"] = json!("old");
        json!({
            "attention": [member],
            "running": [lead],
            "ready": [sub],
            "ended": [again, agent("gone", "", "omp", "exited")],
            "schedules": {"available": true, "next": [{"id": "nightly", "project": "web", "next_ms": 5}],
                "problems": [{"id": "weekly", "prompt": "", "status": "uncertain"}]},
            "tasks": {"available": true, "timezone": "Europe/Athens",
                "items": [{"id": "t1", "title": "Pay", "due_ms": 9, "overdue": true}]},
            "project_files": [{"folder": "/p/api", "project": "api", "state": "untrusted"}],
        })
    }

    fn nodes(built: &Built) -> &serde_json::Map<String, Value> {
        built.page["nodes"].as_object().unwrap()
    }

    #[test]
    fn lanes_hold_each_conversation_once_with_its_facets() {
        let built = build(&overview(), &HashMap::new());
        let nodes = nodes(&built);
        assert_eq!(built.needs.len(), 1);
        assert_eq!(nodes["lane:needs"]["children"], json!(["agent:member"]));
        assert_eq!(nodes["lane:working"]["children"], json!(["agent:lead"]));
        // The ended copy of a live conversation stays out.
        assert_eq!(nodes["lane:ended"]["children"], json!(["agent:gone"]));
        assert_eq!(nodes["lanes"]["open"], "lane:needs");
        // The team filter follows managers at any depth.
        assert_eq!(
            nodes["agent:member"]["facets"]["team"],
            json!(["member", "sub", "lead"])
        );
        assert_eq!(nodes["agent:member"]["answers"], true);
        assert!(nodes["agent:lead"]["answers"].is_null());
        assert_eq!(
            nodes["agent:sub"]["actions"][0]["on"],
            json!({"filter": {"team": ["sub"]}})
        );
        assert!(nodes["agent:member"]["actions"].is_null());
        assert_eq!(nodes["head"]["subtitle"], "1 needs you · 1 working");
        let facets = nodes["filters"]["facets"].as_array().unwrap();
        let values = |i: usize| -> Vec<&str> {
            facets[i]["options"]
                .as_array()
                .unwrap()
                .iter()
                .map(|o| o["value"].as_str().unwrap())
                .collect()
        };
        assert_eq!(facets[0]["id"], "muted");
        assert_eq!(facets[0]["label"], "Hide muted");
        assert_eq!(facets[0]["style"], "toggle");
        assert_eq!(values(0), ["show"]);
        assert_eq!(values(1), ["web", "api"]);
        assert_eq!(values(2), ["claude", "codex", "omp"]);
        assert_eq!(values(3), ["lead", "sub"]);
        assert_eq!(nodes["head"]["trailing"], json!(["projects_btn", "new"]));
        assert_eq!(nodes["projects_btn"]["on"], json!({"page": "projects"}));
        assert_eq!(nodes["strip:projects"]["on"], json!({"page": "projects"}));
        assert_eq!(nodes["coming:projects"]["on"], json!({"page": "projects"}));
    }

    /// An agent's card moves from Ready to Needs you under the same key when
    /// it waits for an approval, still linked to its chat, and the nav's
    /// badge, on the home entry, follows.
    #[test]
    fn a_card_moves_to_needs_you_under_its_key_and_the_badge_follows() {
        let mut idle = agent("fixture", "ui-project", "claude", "idle");
        idle["topic"] = json!("chat-1");
        let built = build(&json!({"ready": [idle.clone()]}), &HashMap::new());
        let ready = nodes(&built);
        assert_eq!(ready["lane:ready"]["children"], json!(["agent:fixture"]));
        let card = &ready["agent:fixture"];
        assert_eq!(card["agent"]["topic"], "chat-1");
        assert_eq!(card["agent"]["state"], "idle");
        assert_eq!(card["facets"]["project"], json!(["ui-project"]));
        assert_eq!(built.needs.len(), 0);
        assert_eq!(contributions(&built.needs)[0]["badge"], 0);

        let mut asking = idle;
        asking["state"] = json!("approval");
        asking["detail"] = json!("cargo publish");
        let built = build(&json!({"attention": [asking]}), &HashMap::new());
        let needs = nodes(&built);
        assert_eq!(needs["lane:needs"]["children"], json!(["agent:fixture"]));
        assert_eq!(needs["lane:ready"]["children"], json!([]));
        assert_eq!(needs["agent:fixture"]["answers"], true);
        assert_eq!(needs["agent:fixture"]["agent"]["state"], "approval");
        let entry = &contributions(&built.needs)[0];
        assert!(
            entry["home"] == true && entry["slot"] == "nav" && entry["badge"] == 1,
            "{entry}"
        );
    }

    /// Needs you is the apps' own: an agent out of usage among those that ask,
    /// and a muted one only while it waits for an approval.
    #[test]
    fn the_page_counts_who_needs_the_owner_as_the_chat_list_does() {
        let muted = |conversation: &str, state: &str| {
            let mut agent = agent(conversation, "web", "claude", state);
            agent["muted"] = json!(true);
            agent
        };
        let built = build(
            &json!({
                "attention": [agent("asks", "web", "claude", "question"), muted("quiet", "question"),
                    muted("approves", "approval")],
                "running": [agent("works", "web", "claude", "running"), muted("member", "running")],
                "ready": [agent("spent", "web", "claude", "limited"), agent("done", "web", "claude", "idle")],
            }),
            &HashMap::new(),
        );
        let nodes = nodes(&built);
        assert_eq!(built.needs.len(), 3);
        assert_eq!(nodes["head"]["subtitle"], "3 need you · 1 working");
        let lane = |id: &str| -> BTreeSet<String> {
            list(&nodes[&format!("lane:{id}")], "children")
                .iter()
                .map(|key| text(key).to_owned())
                .collect()
        };
        assert_eq!(
            lane("needs"),
            ["agent:asks", "agent:quiet", "agent:approves", "agent:spent"]
                .map(str::to_owned)
                .into()
        );
        assert_eq!(lane("ready"), ["agent:done".to_owned()].into());
        // Those wait for Show muted; the approval does not.
        let hidden = |id: &str| nodes[&format!("agent:{id}")]["only"].is_object();
        assert!(hidden("quiet") && hidden("member"));
        assert!(!hidden("approves") && !hidden("spent"));
    }

    /// Messaging alone knows the chats put away: this is what it counts again without them.
    #[test]
    fn what_counts_agents_is_marked_for_messaging_and_draws_the_same_without_it() {
        let built = build(&overview(), &HashMap::new());
        let page = nodes(&built);
        for (card, lane) in [
            ("member", "needs"),
            ("lead", "working"),
            ("sub", "ready"),
            ("gone", "ended"),
        ] {
            assert_eq!(page[&format!("agent:{card}")]["lane"], lane);
        }
        assert!(
            page[&team_key("lead", "sub")]["lane"].is_null(),
            "a copy is not counted"
        );
        for key in ["head", "lanes", "filters", "away:line"] {
            assert_eq!(page[key]["awake"], true, "{key}");
        }
        for key in ["strip:projects", "coming:projects"] {
            assert_eq!(page[key]["awake"], json!({"projects": 2}), "{key}");
        }
        // Until messaging fills it in, the line does not show.
        let drawn: vendetta_kit::ui::Page = serde_json::from_value(built.page.clone()).unwrap();
        let seen = vendetta_kit::ui::visible(&drawn, &vendetta_kit::ui::Filter::default());
        assert!(seen.hidden.contains(&"away:line".to_owned()) && seen.lines.is_empty());

        // The badge names its chats, in one order however they sit in the lane.
        let asking = |order: [&str; 2]| {
            let agents = order.map(|id| agent(id, "web", "claude", "question"));
            contributions(&build(&json!({"attention": agents}), &HashMap::new()).needs)
        };
        assert_eq!(asking(["b", "a"])[0]["badge_chats"], json!(["a", "b"]));
        assert_eq!(asking(["b", "a"]), asking(["a", "b"]));
    }

    #[test]
    fn a_projects_row_names_its_live_agents_unless_they_are_too_many() {
        let many = |count: usize| {
            let agents: Vec<Value> = (0..count)
                .map(|n| agent(&format!("a{n}"), "web", "claude", "running"))
                .collect();
            let overview =
                json!({"running": agents, "ended": [agent("old", "web", "claude", "exited")]});
            let page = build_projects(&overview, &json!({}), &json!({}));
            page["nodes"]["project:web"].clone()
        };
        assert_eq!(
            many(1)["awake"],
            json!({"spans": [0, 1], "chats": [[], [overview::short_key("a0")], []],
                "ended": 1, "row": "project:web", "rank": 1})
        );
        assert!(many(MAX_AWAKE).to_string().len() < 16 * 1024);
        assert!(many(MAX_AWAKE + 1)["awake"].is_null());
    }

    #[test]
    fn a_file_schedule_goes_by_its_name_in_the_file() {
        let mut overview = overview();
        overview["schedules"]["next"][0]["name"] = json!("nightly-review");
        let built = build(&overview, &HashMap::new());
        let nodes = nodes(&built);
        assert_eq!(nodes["run:nightly"]["title"], "nightly-review");
        assert_eq!(nodes["strip:next"]["spans"][1]["text"], "nightly-review");
        assert_eq!(
            nodes["run:nightly"]["on"],
            json!({"navigate": {"schedule": {"id": "nightly"}}})
        );
    }

    #[test]
    fn chats_is_the_first_project() {
        let mut overview = overview();
        let mut master = agent("master", vendetta_protocol::CHATS, "claude", "idle");
        master["master"] = json!(true);
        overview["ready"].as_array_mut().unwrap().push(master);
        let built = build(&overview, &HashMap::new());
        let facets = nodes(&built)["filters"]["facets"]
            .as_array()
            .unwrap()
            .clone();
        let projects: Vec<&str> = facets[1]["options"]
            .as_array()
            .unwrap()
            .iter()
            .map(|option| option["value"].as_str().unwrap())
            .collect();
        assert_eq!(projects, [vendetta_protocol::CHATS, "web", "api"]);
    }

    #[test]
    fn sandboxes_teams_keep_keys_the_worker_takes() {
        // Two sandbox conversation keys make a team key longer than 200 bytes.
        let long = |id: &str| {
            format!(
                "vendetta:machine:v1/15:acme-web-company/73:vendetta:conversation:v1/6:claude/36:{id:0>36}"
            )
        };
        let mut lead = agent(&long("lead"), "company", "claude", "idle");
        lead["manager"] = json!(true);
        let mut member = agent(&long("member"), "company", "claude", "running");
        member["managers"] = json!([long("lead")]);
        let overview = json!({"attention": [], "running": [member], "ready": [lead], "ended": []});
        let built = build(&overview, &HashMap::new());
        let nodes = nodes(&built);
        for key in nodes.keys() {
            assert!(
                key.len() <= 200 && !key.chars().any(char::is_control),
                "{key}"
            );
        }
        let lead = &nodes[&node_key("agent", &long("lead"))];
        let team = lead["team"].as_array().expect("the lead's team");
        assert_eq!(team.len(), 1);
        let copy = &nodes[team[0].as_str().unwrap()];
        assert_eq!(copy["agent"]["conversation_key"], json!(long("member")));
        assert_eq!(node_key("team", "a:b"), "team:a:b");
    }

    #[test]
    fn muted_agents_and_team_members_are_hidden_by_default_and_shown_when_toggled() {
        let mut overview = overview();
        let mut solo = agent("solo", "web", "omp", "idle");
        solo["muted"] = json!(true);
        overview["ready"].as_array_mut().unwrap().push(solo);
        // Mark sub and member as muted team members.
        overview["ready"][0]["muted"] = json!(true);
        overview["attention"][0]["muted"] = json!(true);

        let built = build(&overview, &HashMap::new());
        let nodes = nodes(&built);
        assert_eq!(
            nodes["agent:lead"]["team"],
            json!([team_key("lead", "sub")])
        );
        assert_eq!(
            nodes["agent:sub"]["team"],
            json!([team_key("sub", "member")])
        );
        assert_eq!(nodes["agent:solo"]["only"], json!({"muted": ["show"]}));
        assert_eq!(nodes["agent:sub"]["only"], json!({"muted": ["show"]}));
        assert_eq!(
            nodes[&team_key("lead", "sub")]["only"],
            json!({"muted": ["show"]})
        );
        assert_eq!(nodes[&team_key("sub", "member")]["answers"], true);
        // Tree nodes are no layout's children.
        for lane in ["lane:needs", "lane:working", "lane:ready", "lane:ended"] {
            assert!(!nodes[lane]["children"].to_string().contains("team:"));
        }

        // Default filter hides all muted agents (including team members and team trees).
        let page: vendetta_kit::ui::Page = serde_json::from_value(built.page.clone()).unwrap();
        let default_shown = vendetta_kit::ui::visible(&page, &vendetta_kit::ui::Filter::default());
        assert!(default_shown.hidden.contains(&"agent:solo".to_owned()));
        assert!(default_shown.hidden.contains(&"agent:sub".to_owned()));
        assert!(default_shown.hidden.contains(&"agent:member".to_owned()));
        assert!(default_shown.hidden.contains(&team_key("lead", "sub")));
        assert!(!default_shown.hidden.contains(&"agent:lead".to_owned()));
        assert!(!default_shown.trees["agent:lead"].shown);
        assert_eq!(default_shown.counts["lane:needs"], 0);
        assert_eq!(default_shown.counts["lane:ready"], 0);

        // Toggling Show muted reveals muted agents and their team trees.
        let show_muted = vendetta_kit::ui::Filter {
            facets: [("muted".to_owned(), vec!["show".to_owned()])].into(),
            query: String::new(),
        };
        let shown = vendetta_kit::ui::visible(&page, &show_muted);
        assert!(!shown.hidden.contains(&"agent:solo".to_owned()));
        assert!(!shown.hidden.contains(&"agent:sub".to_owned()));
        assert!(!shown.hidden.contains(&"agent:member".to_owned()));
        assert!(!shown.hidden.contains(&team_key("lead", "sub")));
        assert_eq!(
            shown.trees["agent:lead"],
            vendetta_kit::ui::TeamTree {
                members: 2,
                working: 0,
                shown: true
            }
        );
    }

    #[test]
    fn agents_in_lanes_sort_by_last_reply_newest_first() {
        let mut older_reply = agent("older", "web", "claude", "idle");
        older_reply["updated_ms"] = json!(900);
        older_reply["last_reply_ms"] = json!(100);
        older_reply["peek"] =
            json!([{"owner": false, "response": false, "text": "Old", "ts_ms": 100}]);

        let mut newer_reply = agent("newer", "web", "claude", "idle");
        newer_reply["updated_ms"] = json!(250);
        newer_reply["peek"] =
            json!([{"owner": false, "response": false, "text": "New", "ts_ms": 200}]);

        let mut q_old = agent("q-old", "web", "codex", "question");
        q_old["updated_ms"] = json!(100);
        let mut q_new = agent("q-new", "web", "codex", "approval");
        q_new["updated_ms"] = json!(300);

        let built = build(
            &json!({
                "attention": [q_old, q_new],
                "ready": [older_reply, newer_reply],
            }),
            &HashMap::new(),
        );
        let nodes = nodes(&built);
        assert_eq!(
            nodes["lane:needs"]["children"],
            json!(["agent:q-new", "agent:q-old"])
        );
        assert_eq!(
            nodes["lane:ready"]["children"],
            json!(["agent:newer", "agent:older"])
        );
    }

    /// Another person's project of the name of one's own counts apart, and its
    /// buttons are its own.
    #[test]
    fn a_shared_project_is_a_row_of_its_own() {
        let mut theirs = agent("theirs", "api", "claude", "running");
        theirs["shared"] = json!({"by": "Ana", "person": "ana", "state": "linked"});
        let overview = json!({"running": [agent("mine", "api", "claude", "running"), theirs]});
        let page = build_projects(&overview, &json!({}), &json!({"projects": ["api · Ana"]}));
        let nodes = page["nodes"].as_object().unwrap();
        assert_eq!(
            nodes["list"]["children"],
            json!(["project:api · Ana", "project:api"])
        );
        assert_eq!(
            nodes["project:api · Ana"]["actions"][0]["on"],
            json!({"navigate": {"new_agent": {"project": "api · Ana"}}})
        );
        let board = build(&overview, &HashMap::new()).page;
        let options =
            board["nodes"].as_object().unwrap()["agent:theirs"]["facets"]["project"].clone();
        assert_eq!(options, json!(["api · Ana"]));
    }

    #[test]
    fn projects_page_lists_projects_counts_pins_and_actions() {
        let overview = overview();
        let projects_list = json!({"projects": [
            {"record": {"id": "p1", "name": "api", "default_place": "host"}},
            {"record": {"id": "p2", "name": "web", "default_place": "sandbox-1"}},
            {"record": {"id": "p3", "name": "idle-repo", "default_place": "host"}},
        ]});
        let pins = json!({"agents": [], "projects": ["api"]});
        let page = build_projects(&overview, &projects_list, &pins);
        let nodes = page["nodes"].as_object().unwrap();
        assert_eq!(page["page"], "projects");
        assert_eq!(
            nodes["list"]["children"],
            json!(["project:api", "project:web", "project:idle-repo"])
        );
        assert_eq!(
            nodes["project:api"]["on"],
            json!({"navigate": {"project": {"name": "api"}}})
        );
        assert_eq!(
            nodes["project:api"]["actions"][0]["on"],
            json!({"navigate": {"new_agent": {"project": "api"}}})
        );
        assert_eq!(nodes["project:api"]["actions"][1]["label"], "Unpin project");
        assert_eq!(
            nodes["project:api"]["actions"][1]["on"],
            json!({"action": "pin_project", "args": {"project": "api", "pinned": false}})
        );
        assert_eq!(nodes["project:web"]["actions"][1]["label"], "Pin project");
        assert_eq!(
            nodes["project:web"]["actions"][1]["on"],
            json!({"action": "pin_project", "args": {"project": "web", "pinned": true}})
        );
    }

    #[test]
    fn a_muted_agent_counts_for_its_project_only_while_it_waits_for_approval() {
        let muted = |id: &str, state: &str| {
            let mut agent = agent(id, "web", "claude", state);
            agent["muted"] = json!(true);
            agent
        };
        let counts = |overview: &Value| {
            build_projects(overview, &json!({}), &json!({}))["nodes"]["project:web"]["spans"][0]
                ["text"]
                .clone()
        };
        // The Overview calls the same projects active.
        let active = |overview: &Value| {
            build(overview, &HashMap::new()).page["nodes"]["strip:projects"]["spans"][0]["text"]
                .clone()
        };
        let working = json!({"running": [muted("a", "running")]});
        assert_eq!(counts(&working), json!(null));
        assert_eq!(active(&working), "1");
        let mine = json!({"running": [muted("a", "running"), agent("b", "web", "claude", "idle")]});
        assert_eq!(counts(&mine), "1 working");
        assert_eq!(active(&mine), "1 · 1 active");
        let asking = json!({"attention": [muted("a", "approval")]});
        assert_eq!(counts(&asking), "1 needs you");
        assert_eq!(active(&asking), "1 · 1 active");
    }

    #[test]
    fn a_manager_whose_team_works_sits_in_working() {
        let mut lead = agent("lead", "web", "claude", "team_working");
        lead["manager"] = json!(true);
        let mut worker = agent("worker", "web", "codex", "running");
        worker["managers"] = json!(["lead"]);
        let built = build(&json!({"running": [lead, worker]}), &HashMap::new());
        let nodes = nodes(&built);
        assert_eq!(
            nodes["lane:working"]["children"],
            json!(["agent:lead", "agent:worker"])
        );
        assert_eq!(
            nodes["agent:lead"]["team"],
            json!([team_key("lead", "worker")])
        );
        assert_eq!(nodes["head"]["subtitle"], "2 working");
    }

    #[test]
    fn a_worker_on_a_replaced_build_leads_the_notices() {
        let mut board = overview();
        board["replaced_binary"] = json!("/home/o/.local/bin/vendetta");
        let built = build(&board, &HashMap::new());
        let nodes = nodes(&built);
        assert_eq!(nodes["notices"]["children"][0], "notice:worker");
        assert_eq!(nodes["notice:worker"]["kicker"], "Restart the worker");
        assert_eq!(nodes["notice:worker"]["tone"], "alarm");
    }

    #[test]
    fn notices_and_what_comes_up() {
        let built = build(&overview(), &HashMap::new());
        let nodes = nodes(&built);
        assert_eq!(
            nodes["notices"]["children"],
            json!(["notice:schedule:weekly", "notice:file:/p/api"])
        );
        assert_eq!(
            nodes["notice:schedule:weekly"]["kicker"],
            "Last run: outcome unknown"
        );
        assert_eq!(nodes["notice:schedule:weekly"]["text"], "weekly");
        assert_eq!(
            nodes["notice:file:/p/api"]["text"],
            "vendetta.toml waits for you to trust its folder"
        );
        assert_eq!(
            nodes["coming"]["children"],
            json!(["run:nightly", "task:t1", "coming:projects"])
        );
        assert_eq!(nodes["coming:projects"]["on"], json!({"page": "projects"}));
        assert_eq!(nodes["task:t1"]["spans"][0]["zone"], "Europe/Athens");
        assert!(nodes["run:nightly"]["spans"][0]["zone"].is_null());
        assert_eq!(
            nodes["strip:today"]["spans"],
            json!([{"text": "1 overdue", "tone": "alarm"}, {"text": "Pay"}])
        );
    }

    #[test]
    fn the_last_line_names_one_thing_a_part_and_counts_the_rest() {
        let mut overview = overview();
        overview["schedules"]["next"] = json!([
            {"id": "nightly", "next_ms": 5, "project": "api"}, {"id": "weekly", "next_ms": 9}]);
        overview["tasks"]["items"] = json!([{"id": "a", "title": "Write"},
            {"id": "b", "title": "Pay", "overdue": true}, {"id": "c", "title": "Read"}]);
        let built = build(&overview, &HashMap::new());
        let nodes = nodes(&built);
        assert_eq!(
            nodes["strip:next"]["spans"],
            json!([{"time": 5, "style": "run"}, {"text": "nightly"},
                {"text": "api", "faint": true}, {"text": "+1", "faint": true, "mono": true}])
        );
        assert_eq!(
            nodes["strip:today"]["spans"],
            json!([{"text": "1 overdue", "tone": "alarm"}, {"text": "Pay"},
                {"text": "+2", "faint": true, "mono": true}])
        );
    }

    #[test]
    fn a_schedule_waiting_for_a_check_is_paused() {
        let mut overview = overview();
        overview["schedules"]["problems"] =
            json!([{"id": "weekly", "prompt": "Sum up", "status": "recovery", "project": "api"}]);
        let built = build(&overview, &HashMap::new());
        let notice = &nodes(&built)["notice:schedule:weekly"];
        assert_eq!(notice["kicker"], "Paused");
        assert_eq!(notice["text"], "weekly: check the last run");
        assert_eq!(notice["tone"], "ask");
        assert_eq!(notice["project"]["name"], "api");
    }

    #[test]
    fn a_quiet_overview_opens_on_working() {
        let built = build(&json!({}), &HashMap::new());
        let nodes = nodes(&built);
        assert_eq!(nodes["lanes"]["open"], "lane:working");
        assert_eq!(nodes["head"]["subtitle"], "All quiet");
        assert_eq!(nodes["strip:today"]["spans"][0]["text"], "Tasks are off");
        assert_eq!(contributions(&[])[0]["badge"], 0);
    }
}
