//! The Overview page (docs/dev/plugin-ui.md, "The dashboard page"): the
//! worker's overview as lanes of agent cards by what they need from the owner,
//! with what the filters offer, the notices, and what comes up. The apps
//! filter it themselves from each card's facets and search texts.

use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap, HashSet};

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

/// The page and the count of agents needing the owner, for the nav badge.
pub struct Built {
    pub page: Value,
    pub needs: usize,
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
    vendetta_protocol::overview::lane_key(agent).to_owned()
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

/// The top bar's verdict: how many need the owner and how many work.
pub fn verdict(needs: usize, working: usize) -> String {
    let parts: Vec<String> = [
        (needs > 0).then(|| {
            format!(
                "{needs} {} you",
                if needs == 1 {
                    "agent needs"
                } else {
                    "agents need"
                }
            )
        }),
        (working > 0).then(|| format!("{working} working")),
    ]
    .into_iter()
    .flatten()
    .collect();
    if parts.is_empty() {
        "all quiet".into()
    } else {
        parts.join(" · ")
    }
}

fn problem(status: &str) -> Option<&'static str> {
    match status {
        "failed" => Some("Last run failed"),
        "uncertain" => Some("Last run uncertain"),
        "recovery" => Some("Needs recovery"),
        _ => None,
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

/// The longest node key the worker takes.
const MAX_KEY: usize = 200;

/// A node's key: `PREFIX:NAME`, or, when that is longer than the worker
/// takes (sandboxes' conversation keys are long, and a team's names two),
/// `PREFIX#` and a stable hash of the name.
fn node_key(prefix: &str, name: &str) -> String {
    let key = format!("{prefix}:{name}");
    if key.len() <= MAX_KEY && !key.chars().any(char::is_control) {
        return key;
    }
    // FNV-1a: the same name keys the same node on every build.
    let hash = name.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{prefix}#{hash:016x}")
}

/// Each manager's tree: its card's `team` lists `team:MANAGER:MEMBER` nodes,
/// one per direct member with a card, in lane order, each its card's copy
/// shown only in Top level, with its own `team` when it manages one.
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
                "only": {"level": ["top"]},
            });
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

/// The page for the worker's `overview`, with every chat's managers by
/// conversation key (the worker's `teams`).
pub fn build(overview: &Value, managers: &HashMap<String, Vec<String>>) -> Built {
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

    // The lanes: each conversation once, in its first (live) lane, as the
    // status Live Activity counts them.
    let shown = vendetta_protocol::overview::lanes(overview);
    let mut lanes = Vec::new();
    let mut counts = HashMap::new();
    let mut projects: Vec<(bool, String)> = Vec::new();
    let mut providers = BTreeSet::new();
    let mut leaders: Vec<(String, String)> = Vec::new();
    // Every card in lane order: its key, and whether it needs the owner.
    let mut carded: Vec<(String, bool)> = Vec::new();
    let has_card: HashSet<String> = [&shown.needs, &shown.working, &shown.ready, &shown.ended]
        .into_iter()
        .flatten()
        .map(|agent| key(agent))
        .collect();
    for (id, name, lane_title, tab_title, state, empty) in LANES {
        let mut cards = Vec::new();
        let lane = match name {
            "attention" => &shown.needs,
            "running" => &shown.working,
            "ready" => &shown.ready,
            _ => &shown.ended,
        };
        for agent in lane.iter().copied() {
            let card = key(agent);
            let needs = id == "needs";
            let agent_project = text(&agent["project"]).to_owned();
            let provider = text(&agent["provider"]).to_owned();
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
                "agent": agent,
                "facets": {
                    "project": [agent_project],
                    "provider": [provider],
                    "team": team(&card, &managers),
                },
                "search": [name, text(&agent["detail"]), text(&agent["project"]), text(&agent["provider"])],
            });
            if needs {
                node["answers"] = json!(true);
            }
            // Top level: no manager with a card here, or it needs the owner.
            let led = managers
                .get(&card)
                .is_some_and(|above| above.iter().any(|m| m != &card && has_card.contains(m)));
            if !led || needs {
                node["facets"]["level"] = json!(["top"]);
            }
            carded.push((card.clone(), needs));
            if agent["manager"] == true || leading.contains(&card) {
                node["actions"] = json!([{"label": "Show team", "aria": "Show the team of {title}", "icon": {"symbol": "team"},
                    "on": {"filter": {"team": [card]}}}]);
            }
            nodes.insert(card_key.clone(), node);
            cards.push(card_key);
        }
        counts.insert(id, cards.len());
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
    let needs = counts["needs"];
    let open = if needs > 0 {
        "lane:needs"
    } else {
        "lane:working"
    };
    nodes.insert(
        "lanes".into(),
        json!({"kind": "lanes", "open": open, "animate": "move", "children": lanes}),
    );

    // The filters.
    // Chats first, then those needing the owner, then by name.
    projects.sort_by_key(|(needs, name)| (name != vendetta_protocol::CHATS, !needs, name.clone()));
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
        json!({"kind": "filter_bar", "facets": [
            {"id": "level", "label": "All agents", "style": "toggle",
                "options": [{"value": "top", "label": "Top level"}]},
            {"id": "project", "label": "Project", "style": "chips", "options": project_options},
            {"id": "provider", "label": "Provider", "style": "menu", "options": provider_options},
            {"id": "team", "label": "Team", "style": "menu", "icon": {"symbol": "team"}, "options": team_options},
        ]}),
    );

    // The top bar.
    nodes.insert(
        "head".into(),
        json!({"kind": "header", "title": "Overview",
            "subtitle": verdict(shown.needs.len(), shown.working.len()),
            "search": true, "search_label": "Search agents", "trailing": ["new"]}),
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
        let kicker = problem(text(&schedule["status"])).unwrap_or("Last run failed");
        let prompt = text(&schedule["prompt"]);
        let mut notice = json!({"kind": "notice", "kicker": kicker, "tone": "alarm",
            "text": if prompt.is_empty() { id } else { prompt },
            "on": {"navigate": {"schedule": {"id": id}}}});
        let name = text(&schedule["project"]);
        if !name.is_empty() {
            notice["project"] = project(name);
        }
        let key = node_key("notice:schedule", id);
        nodes.insert(key.clone(), notice);
        notices.push(key);
    }
    for file in list(overview, "project_files") {
        let name = text(&file["project"]);
        let error = file["error"].as_str().is_some_and(|e| !e.is_empty());
        let key = node_key("notice:file", text(&file["folder"]));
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
    nodes.insert(
        "notices".into(),
        json!({"kind": "list", "style": "notices", "children": notices}),
    );

    // What comes up: the next runs and today's tasks.
    let schedules = &overview["schedules"];
    let tasks = &overview["tasks"];
    let zone = text(&tasks["timezone"]);
    let zone = (!zone.is_empty()).then_some(zone);
    let next: Vec<&Value> = if schedules["available"] == true {
        list(schedules, "next").iter().take(3).collect()
    } else {
        Vec::new()
    };
    let today: Vec<&Value> = if tasks["available"] == true {
        list(tasks, "items").iter().collect()
    } else {
        Vec::new()
    };
    let run_time = |schedule: &Value| -> Option<Value> {
        let at = schedule["next_ms"].as_i64()?;
        let mut span = json!({"time": at, "style": "run"});
        if let Some(zone) = zone {
            span["zone"] = json!(zone);
        }
        Some(span)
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
    for schedule in &next {
        let id = text(&schedule["id"]);
        let mut row = json!({"kind": "row", "title": id,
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
    nodes.insert(
        "coming".into(),
        json!({"kind": "list", "title": "Coming up", "show": "narrow", "children": coming}),
    );

    let mut next_spans = Vec::new();
    for schedule in &next {
        next_spans.extend(run_time(schedule));
        next_spans.push(json!({"text": text(&schedule["id"])}));
        let name = text(&schedule["project"]);
        if !name.is_empty() {
            next_spans.push(json!({"text": format!(" · {name}"), "faint": true}));
        }
    }
    if next.is_empty() {
        next_spans.push(json!({"text": "Nothing scheduled", "faint": true}));
    }
    nodes.insert(
        "strip:next".into(),
        json!({"kind": "row", "kicker": "Next", "label": "Next runs", "spans": next_spans,
            "on": {"navigate": {"schedules": {}}}}),
    );
    let mut today_spans = Vec::new();
    if today.is_empty() {
        today_spans.push(json!({"text": if tasks["available"] == true { "Nothing due" } else { "Tasks are off" }, "faint": true}));
    } else {
        today_spans.push(json!({"text": today.len().to_string(), "mono": true}));
        let overdue = today.iter().filter(|t| t["overdue"] == true).count();
        if overdue > 0 {
            today_spans.push(json!({"text": format!("{overdue} overdue"), "tone": "alarm"}));
        }
        for task in today.iter().take(2) {
            let mut span = json!({"text": text(&task["title"])});
            if task["overdue"] == true {
                span["tone"] = json!("alarm");
            }
            today_spans.push(span);
        }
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
            "children": ["strip:next", "strip:today", "usage"]}),
    );
    nodes.insert(
        "top".into(),
        json!({"kind": "stack", "children": ["head", "filters", "notices", "lanes", "strip"]}),
    );
    Built {
        page: json!({"page": PAGE, "title": "Overview", "root": "top", "nodes": nodes}),
        needs: counts["needs"],
    }
}

/// The nav entry that opens the page, with the count needing the owner.
pub fn contributions(needs: usize) -> Value {
    json!([{"id": PAGE, "slot": "nav", "label": "Overview", "icon": {"symbol": "grid"},
        "home": true, "modes": ["advanced"], "order": 0, "badge": needs,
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
        assert_eq!(built.needs, 1);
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
        assert_eq!(nodes["head"]["subtitle"], "1 agent needs you · 1 working");
        let facets = nodes["filters"]["facets"].as_array().unwrap();
        let values = |i: usize| -> Vec<&str> {
            facets[i]["options"]
                .as_array()
                .unwrap()
                .iter()
                .map(|o| o["value"].as_str().unwrap())
                .collect()
        };
        assert_eq!(facets[0]["style"], "toggle");
        assert_eq!(values(0), ["top"]);
        assert_eq!(values(1), ["web", "api"]);
        assert_eq!(values(2), ["claude", "codex", "omp"]);
        assert_eq!(values(3), ["lead", "sub"]);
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
        assert_eq!(built.needs, 0);
        assert_eq!(contributions(built.needs)[0]["badge"], 0);

        let mut asking = idle;
        asking["state"] = json!("approval");
        asking["detail"] = json!("cargo publish");
        let built = build(&json!({"attention": [asking]}), &HashMap::new());
        let needs = nodes(&built);
        assert_eq!(needs["lane:needs"]["children"], json!(["agent:fixture"]));
        assert_eq!(needs["lane:ready"]["children"], json!([]));
        assert_eq!(needs["agent:fixture"]["answers"], true);
        assert_eq!(needs["agent:fixture"]["agent"]["state"], "approval");
        let entry = &contributions(built.needs)[0];
        assert!(
            entry["home"] == true && entry["slot"] == "nav" && entry["badge"] == 1,
            "{entry}"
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
    fn top_level_cards_open_their_teams_as_trees() {
        let mut overview = overview();
        overview["ready"]
            .as_array_mut()
            .unwrap()
            .push(agent("solo", "web", "omp", "idle"));
        let built = build(&overview, &HashMap::new());
        let nodes = nodes(&built);
        let level = |key: &str| nodes[key]["facets"]["level"].clone();
        assert_eq!(level("agent:lead"), json!(["top"]));
        assert_eq!(level("agent:solo"), json!(["top"]));
        assert!(level("agent:sub").is_null(), "led by a manager with a card");
        assert_eq!(level("agent:member"), json!(["top"]), "it needs the owner");
        assert_eq!(
            nodes["agent:lead"]["team"],
            json!([team_key("lead", "sub")])
        );
        assert_eq!(
            nodes["agent:sub"]["team"],
            json!([team_key("sub", "member")])
        );
        assert!(nodes["agent:solo"]["team"].is_null());
        let sub = &nodes[&team_key("lead", "sub")];
        assert_eq!(sub["only"], json!({"level": ["top"]}));
        assert_eq!(sub["team"], json!([team_key("sub", "member")]));
        assert_eq!(sub["facets"], nodes["agent:sub"]["facets"]);
        assert_eq!(sub["agent"]["conversation_key"], "sub");
        assert_eq!(nodes[&team_key("sub", "member")]["answers"], true);
        assert!(nodes[&team_key("sub", "member")]["team"].is_null());
        // Tree nodes are no layout's children.
        for lane in ["lane:needs", "lane:working", "lane:ready", "lane:ended"] {
            assert!(!nodes[lane]["children"].to_string().contains("team:"));
        }
        // In Top level, sub shows only in lead's tree; with All agents, as its card.
        let page: vendetta_kit::ui::Page = serde_json::from_value(built.page.clone()).unwrap();
        let top = vendetta_kit::ui::Filter {
            facets: [("level".to_owned(), vec!["top".to_owned()])].into(),
            query: String::new(),
        };
        let shown = vendetta_kit::ui::visible(&page, &top);
        assert!(shown.hidden.contains(&"agent:sub".to_owned()));
        assert!(!shown.hidden.contains(&team_key("lead", "sub")));
        assert_eq!(
            shown.trees["agent:lead"],
            vendetta_kit::ui::TeamTree {
                members: 2,
                working: 0,
                shown: true
            }
        );
        let all = vendetta_kit::ui::visible(&page, &vendetta_kit::ui::Filter::default());
        assert!(!all.hidden.contains(&"agent:sub".to_owned()));
        assert!(all.hidden.contains(&team_key("lead", "sub")));
        assert!(!all.trees["agent:lead"].shown);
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
            "Last run uncertain"
        );
        assert_eq!(nodes["notice:schedule:weekly"]["text"], "weekly");
        assert_eq!(
            nodes["notice:file:/p/api"]["text"],
            "vendetta.toml waits for you to trust its folder"
        );
        assert_eq!(
            nodes["coming"]["children"],
            json!(["run:nightly", "task:t1"])
        );
        assert_eq!(nodes["task:t1"]["spans"][0]["zone"], "Europe/Athens");
        assert_eq!(nodes["strip:today"]["spans"][1]["text"], "1 overdue");
    }

    #[test]
    fn a_quiet_overview_opens_on_working() {
        let built = build(&json!({}), &HashMap::new());
        let nodes = nodes(&built);
        assert_eq!(nodes["lanes"]["open"], "lane:working");
        assert_eq!(nodes["head"]["subtitle"], "all quiet");
        assert_eq!(nodes["strip:today"]["spans"][0]["text"], "Tasks are off");
        assert_eq!(contributions(0)[0]["badge"], 0);
    }
}
