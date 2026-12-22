//! The chats the owner snoozed or settled leave the Overview as they leave the list. Only
//! messaging knows them, so it is the one place that decides it for every app: the dashboard's
//! pages and nav entry (docs/dev/plugin-ui-dashboard.md) mark what counts agents, and this puts
//! those cards behind the page's `away` facet, names them on the line that shows them, and counts
//! the rest. A muted one stays behind Show muted alone.
use crate::app::lifecycle::Away;
use serde_json::{Map, Value, json};
use std::collections::{BTreeSet, HashMap};
use vendetta_kit::ui::{AWAY, put_away_words};
use vendetta_protocol::overview;

/// Why each conversation put away is, by its key.
pub(super) type PutAway = HashMap<String, Away>;

/// Whether a node counts agents, so it follows their chats.
pub(super) fn counts(node: &Value) -> bool {
    !node["awake"].is_null()
}

/// Leaves a page's cards of chats put away out until asked for, and counts the others.
/// `nodes` hold every agent and every marked node of the page, as the worker has them.
pub(super) fn apply(nodes: &mut [(&str, &mut Value)], away: &PutAway) {
    let (mut needs, mut working) = (0, 0);
    let (mut snoozed, mut settled) = (Vec::new(), Vec::new());
    // The projects with an agent live, and those with one that needs the owner.
    let mut active: BTreeSet<String> = BTreeSet::new();
    let mut asking: BTreeSet<String> = BTreeSet::new();
    for (key, node) in nodes.iter_mut() {
        if node["kind"] != "agent" || node["facets"][AWAY].is_null() {
            continue;
        }
        // A team's copies of the cards have no lane.
        let lane = node.as_object_mut().and_then(|node| node.remove("lane"));
        let put = away.get(overview::lane_key(&node["agent"]));
        let project = text(&node["facets"]["project"][0]).to_owned();
        if put.is_none() && lane.as_ref().is_some_and(|lane| lane == "needs") {
            asking.insert(project.clone());
        }
        if overview::quiet(&node["agent"]) {
            continue;
        }
        if put.is_some() {
            node["only"] = json!({AWAY: ["show"]});
        }
        let Some(lane) = lane else { continue };
        match put {
            Some(Away::Snoozed) => snoozed.push((*key).to_owned()),
            Some(Away::Settled) => settled.push((*key).to_owned()),
            None => {
                needs += usize::from(lane == "needs");
                working += usize::from(lane == "working");
                if lane != "ended" && !project.is_empty() {
                    active.insert(project);
                }
            }
        }
    }
    let mut marks: Vec<(&mut Value, Value)> = nodes
        .iter_mut()
        .filter_map(|(_, node)| {
            let mark = node.as_object_mut()?.remove("awake")?;
            Some((&mut **node, mark))
        })
        .collect();
    let short: HashMap<String, Away> = if marks.iter().any(|(_, mark)| mark["chats"].is_array()) {
        let short = |(key, why): (&String, &Away)| (overview::short_key(key), *why);
        away.iter().map(short).collect()
    } else {
        HashMap::new()
    };
    // The Projects page: each row's place, by its key.
    let mut places: HashMap<String, Place> = HashMap::new();
    for (node, mark) in &mut marks {
        if mark["chats"].is_array() {
            let live = project(node, mark, &short);
            if live != [0; 3] {
                active.insert(text(&node["title"]).to_owned());
            }
            places.insert(text(&mark["row"]).to_owned(), place(node, mark, live));
        }
    }
    for (node, mark) in marks {
        let projects = mark["projects"].as_u64().map(|n| n as usize);
        match (node["kind"].as_str(), projects) {
            (Some("header"), None) => node["subtitle"] = json!(overview::verdict(needs, working)),
            (Some("header"), Some(total)) => {
                // A project of more agents than its row names keeps no mark, and is active.
                let active = active.len() + total.saturating_sub(places.len());
                node["subtitle"] = json!(overview::projects_subtitle(total, active));
            }
            (Some("lanes"), _) => node["open"] = json!(overview::open_lane(needs)),
            (Some("row"), Some(total)) => {
                node["spans"][0]["text"] = json!(overview::projects_text(total, active.len()));
            }
            (Some("list"), _) => order(node, &places),
            (Some("filter_bar"), _) => {
                let Some(facets) = node["facets"].as_array_mut() else {
                    continue;
                };
                // With none put away there is no such view: a device that had it on forgets it.
                if snoozed.is_empty() && settled.is_empty() {
                    facets.retain(|facet| facet["id"] != AWAY);
                }
                let projects = facets.iter_mut().find(|facet| facet["id"] == "project");
                if let Some(options) = projects.and_then(|facet| facet["options"].as_array_mut()) {
                    options.sort_by_cached_key(|option| {
                        let name = text(&option["value"]);
                        overview::project_option_key(name, asking.contains(name))
                    });
                }
            }
            (Some("row"), None) if mark == true => {
                node["put_away"] = json!({"snoozed": snoozed, "settled": settled});
                node.as_object_mut().map(|node| node.remove("only"));
            }
            _ => {}
        }
    }
}

/// Where a project's row stands on the Projects page: pinned as the owner has them, then those
/// that need them, work, and are ready.
type Place = (u64, bool, bool, bool, String);

fn place(node: &Value, mark: &Value, [needs, working, ready]: [usize; 3]) -> Place {
    let rank = mark["rank"].as_u64().unwrap_or(u64::MAX);
    let name = text(&node["title"]).to_owned();
    (rank, needs == 0, working == 0, ready == 0, name)
}

fn order(list: &mut Value, places: &HashMap<String, Place>) {
    let Some(rows) = list["children"].as_array_mut() else {
        return;
    };
    if rows.iter().all(|row| places.contains_key(text(row))) {
        rows.sort_by(|a, b| places[text(a)].cmp(&places[text(b)]));
    }
}

/// A project's row, its live agents counted again: by lane.
fn project(node: &mut Value, mark: &Value, away: &HashMap<String, Away>) -> [usize; 3] {
    let (mut snoozed, mut settled) = (0, 0);
    let mut live = [0; 3];
    for (lane, left) in live.iter_mut().enumerate() {
        for key in mark["chats"][lane].as_array().into_iter().flatten() {
            match away.get(text(key)) {
                None => *left += 1,
                Some(Away::Snoozed) => snoozed += 1,
                Some(Away::Settled) => settled += 1,
            }
        }
    }
    let at = |value: &Value| value.as_u64().and_then(|n| usize::try_from(n).ok());
    let (Some(first), Some(count)) = (at(&mark["spans"][0]), at(&mark["spans"][1])) else {
        return live;
    };
    let counted = if snoozed + settled > 0 && live == [0; 3] {
        vec![json!({"text": put_away_words(snoozed, settled), "faint": true})]
    } else {
        let [needs, working, ready] = live;
        let ended = at(&mark["ended"]).unwrap_or(0);
        overview::project_spans([needs, working, ready, ended])
    };
    if let Some(spans) = node["spans"].as_array_mut()
        && first + count <= spans.len()
    {
        spans.splice(first..first + count, counted);
    }
    live
}

/// The nav entries, each `badge` without the chats put away that it counted.
pub(super) fn badges(frame: &mut Value, away: &PutAway) {
    for entry in frame["contributions"].as_array_mut().into_iter().flatten() {
        let Some(entry) = entry.as_object_mut() else {
            continue;
        };
        if let Some(chats) = entry.remove("badge_chats") {
            badge(entry, &chats, away);
        }
    }
}

fn badge(entry: &mut Map<String, Value>, chats: &Value, away: &PutAway) {
    let chats = chats.as_array().into_iter().flatten();
    let gone = chats.filter(|key| away.contains_key(text(key))).count() as u64;
    if let Some(badge) = entry.get("badge").and_then(Value::as_u64) {
        entry.insert("badge".into(), json!(badge.saturating_sub(gone)));
    }
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(key: &str, lane: &str, project: &str) -> Value {
        json!({"kind": "agent", "lane": lane, "agent": {"conversation_key": key, "state": "idle"},
            "facets": {"project": [project], "muted": ["show"], "away": ["show"]}, "search": [key]})
    }

    fn away() -> PutAway {
        let all = [
            ("asleep", Away::Snoozed),
            ("done", Away::Settled),
            ("hush", Away::Settled),
        ];
        all.map(|(key, why)| (key.to_owned(), why)).into()
    }

    /// The Overview: a card in Needs you snoozed, one that works, one settled, a settled member
    /// that is muted, and the settled one's copy in a team.
    fn page() -> Vec<(&'static str, Value)> {
        let mut muted = card("hush", "ready", "quiet");
        muted["agent"]["muted"] = json!(true);
        muted["only"] = json!({"muted": ["show"]});
        let mut loud = card("loud", "needs", "zoo");
        loud["agent"]["muted"] = json!(true);
        loud["only"] = json!({"muted": ["show"]});
        let mut member = card("done", "", "api");
        member.as_object_mut().unwrap().remove("lane");
        vec![
            (
                "head",
                json!({"kind": "header", "subtitle": "2 need you", "awake": true}),
            ),
            (
                "lanes",
                json!({"kind": "lanes", "open": "lane:needs", "awake": true}),
            ),
            (
                "line",
                json!({"kind": "row", "awake": true, "only": {"away": ["never"]},
                "on": {"filter": {"away": ["show"]}}}),
            ),
            (
                "bar",
                json!({"kind": "filter_bar", "awake": true, "facets": [{"id": "muted"}, {"id": "away"},
                    {"id": "project", "options": [{"value": "Chats"}, {"value": "web"}, {"value": "api"}, {"value": "zoo"}]}]}),
            ),
            (
                "projects",
                json!({"kind": "row", "spans": [{"text": "4 · 3 active"}], "awake": {"projects": 4}}),
            ),
            ("asleep", card("asleep", "needs", "web")),
            ("up", card("up", "working", "app")),
            ("done", card("done", "ready", "api")),
            ("hush", muted),
            ("team", member),
            ("loud", loud),
        ]
    }

    fn applied(
        mut nodes: Vec<(&'static str, Value)>,
        away: &PutAway,
    ) -> HashMap<&'static str, Value> {
        let mut held: Vec<(&str, &mut Value)> = nodes.iter_mut().map(|(k, n)| (*k, n)).collect();
        apply(&mut held, away);
        nodes.into_iter().collect()
    }

    #[test]
    fn cards_put_away_leave_the_lanes_the_counts_and_the_lane_it_opens_on() {
        let nodes = applied(page(), &away());
        assert_eq!(nodes["head"]["subtitle"], "1 working");
        assert_eq!(nodes["lanes"]["open"], "lane:working");
        assert_eq!(nodes["projects"]["spans"][0]["text"], "4 · 1 active");
        let line = &nodes["line"];
        assert_eq!(
            line["put_away"],
            json!({"snoozed": ["asleep"], "settled": ["done"]})
        );
        assert!(line["only"].is_null());
        assert_eq!(
            nodes["bar"]["facets"],
            json!([{"id": "muted"}, {"id": "away"},
                {"id": "project", "options": [{"value": "Chats"}, {"value": "zoo"}, {"value": "api"}, {"value": "web"}]}]),
            "the one that asks leads, and none for a chat put away"
        );
        for key in ["asleep", "done", "team"] {
            assert_eq!(nodes[key]["only"], json!({"away": ["show"]}), "{key}");
        }
        assert!(nodes["up"]["only"].is_null());
        // A muted one is Show muted's, put away or not.
        assert_eq!(nodes["hush"]["only"], json!({"muted": ["show"]}));
        // What marks the nodes stays here.
        assert!(
            nodes
                .values()
                .all(|n| n["awake"].is_null() && n["lane"].is_null())
        );
    }

    #[test]
    fn with_none_put_away_the_page_is_the_dashboards_and_the_line_names_none() {
        let nodes = applied(page(), &PutAway::new());
        assert_eq!(nodes["head"]["subtitle"], "1 needs you · 1 working");
        assert_eq!(nodes["lanes"]["open"], "lane:needs");
        assert_eq!(nodes["projects"]["spans"][0]["text"], "4 · 3 active");
        assert_eq!(
            nodes["line"]["put_away"],
            json!({"snoozed": [], "settled": []})
        );
        assert_eq!(
            nodes["bar"]["facets"],
            json!([{"id": "muted"},
                {"id": "project", "options": [{"value": "Chats"}, {"value": "web"}, {"value": "zoo"}, {"value": "api"}]}])
        );
        assert!(nodes["asleep"]["only"].is_null());
        assert_eq!(nodes["hush"]["only"], json!({"muted": ["show"]}));
    }

    #[test]
    fn a_projects_row_its_place_and_the_count_of_active_ones_leave_them_out() {
        let row = |name: &str, rank: u64, chats: [&[&str]; 3]| {
            let chats = chats.map(|lane| {
                lane.iter()
                    .map(|k| overview::short_key(k))
                    .collect::<Vec<_>>()
            });
            json!({"kind": "row", "title": name, "spans": [{"text": "Pinned"}, {"text": "1 needs you"},
                {"text": "1 working"}, {"text": "box"}],
                "awake": {"spans": [1, 2], "chats": chats, "ended": 2, "row": name, "rank": rank}})
        };
        let page = || {
            vec![
                ("head", json!({"kind": "header", "awake": {"projects": 4}})),
                (
                    "list",
                    json!({"kind": "list", "children": ["pin", "a", "b", "c"], "awake": true}),
                ),
                ("pin", row("pin", 1, [&[], &[], &[]])),
                ("a", row("a", 2, [&["asleep"], &["done"], &[]])),
                ("b", row("b", 2, [&["asleep"], &["up"], &[]])),
                ("c", row("c", 2, [&["other"], &[], &["done"]])),
            ]
        };
        let nodes = applied(page(), &away());
        let said = |key: &str| -> Vec<&str> {
            let spans = nodes[key]["spans"].as_array().unwrap();
            spans.iter().map(|span| text(&span["text"])).collect()
        };
        assert_eq!(
            said("a"),
            ["Pinned", "1 snoozed and 1 settled chats", "box"]
        );
        assert_eq!(said("b"), ["Pinned", "1 working", "box"]);
        assert_eq!(said("c"), ["Pinned", "1 needs you", "box"]);
        assert_eq!(said("pin"), ["Pinned", "2 ended today", "box"]);
        assert_eq!(nodes["list"]["children"], json!(["pin", "c", "b", "a"]));
        assert_eq!(nodes["head"]["subtitle"], "4 projects · 2 active");
        // One with more agents than its row names stays where it is, and active.
        let mut big = page();
        big[4].1.as_object_mut().unwrap().remove("awake");
        let nodes = applied(big, &away());
        assert_eq!(nodes["list"]["children"], json!(["pin", "a", "b", "c"]));
        assert_eq!(nodes["head"]["subtitle"], "4 projects · 2 active");
    }

    #[test]
    fn the_badge_counts_the_others() {
        let mut frame = json!({"contributions": [
            {"id": "overview", "badge": 2, "badge_chats": ["asleep", "up"]}, {"id": "notes"}]});
        badges(&mut frame, &away());
        assert_eq!(
            frame["contributions"],
            json!([{"id": "overview", "badge": 1}, {"id": "notes"}])
        );
    }
}
