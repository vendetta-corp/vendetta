//! How the workers' lists become one: each entry marked as its worker's, its
//! numbers and places named so that none meets another worker's. Used by a
//! worker that lists the fleet (`src/worker/fleet.rs`) and by the coordinator's
//! own lists (`joined.rs`).

use serde_json::{Value, json};
use std::collections::HashSet;
use vendetta_agents::agents::teams::Teams;
use vendetta_people::people::remote::{extend, text};
use vendetta_protocol::rpc::harnesses::{HarnessList, UnfoundProgram};
use vendetta_protocol::{HarnessInfo, Harnesses};
use vendetta_protocol::{
    project_file::{FileStatus, Listing},
    rpc::coordinator::WorkerPlace,
    worker_identity,
};

/// An enrolled worker that gave no answer, and why, in the owner's words
/// (a place row shows its name beside it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unanswered {
    pub id: String,
    pub name: String,
    pub why: String,
    /// Linked, though its listing failed: a call to it may still go through.
    pub linked: bool,
}

/// Another worker's entry as this worker lists it: nothing in it reads as
/// this worker's own process or pane (docs/protocol.md, "Routing"). The
/// other worker's `pid`, `pane`, `window`, and tmux session move to `worker`
/// with its id and name, the top-level fields zeroed as a sandbox's and a
/// person's are, and a sandbox's attach pane on that worker is none here.
/// Its `picture` goes: that file is the other worker's, and this one draws
/// its own, the same bytes, which its apps fetch from it. `master`: whether
/// that worker runs the Master.
pub fn entry(entry: &mut Value, id: &str, name: &str, master: bool) {
    let Some(map) = entry.as_object_mut() else {
        return;
    };
    // A history entry has no window, and names its session `tmux_session`.
    let theirs = |fields: &[&str], none: Value| {
        fields
            .iter()
            .find_map(|field| map.get(*field).filter(|value| !value.is_null()).cloned())
            .unwrap_or(none)
    };
    let worker = json!({"id": id, "name": name, "pid": theirs(&["pid"], json!(0)),
        "pane": theirs(&["pane"], json!("")), "window": theirs(&["window"], json!("")),
        "session": theirs(&["tmux_session_id", "tmux_session"], json!(""))});
    for field in ["pid", "pane_index", "window_index"] {
        if map.contains_key(field) {
            map.insert(field.into(), json!(0));
        }
    }
    for field in [
        "pane",
        "window",
        "window_name",
        "tmux_session_id",
        "tmux_session",
    ] {
        if map.contains_key(field) {
            map.insert(field.into(), json!(""));
        }
    }
    if map.contains_key("sessions") {
        map.insert("sessions".into(), json!([]));
    }
    if let Some(sandbox) = map.get_mut("sandbox").and_then(Value::as_object_mut) {
        sandbox.insert("host_pane".into(), Value::Null);
    }
    map.remove("picture");
    if !master {
        map.remove("master");
    }
    map.insert("worker".into(), worker);
}

/// Adds the managers `teams` gives `entry`,
/// another worker's: its listing names only those on that worker, since the
/// coordinator passes no worker's word on another's agents.
pub fn managed(entry: &mut Value, teams: &Teams) {
    let keys = vendetta_agents::agents::joining::keys(
        text(entry, "conversation_key"),
        text(entry, "process_key"),
    );
    let mut managers = teams.managers_of_any(&keys);
    if managers.is_empty() {
        return;
    }
    let named = entry["managers"].as_array().cloned().unwrap_or_default();
    managers.extend(named.iter().filter_map(Value::as_str));
    let mut seen = HashSet::new();
    managers.retain(|manager| seen.insert(*manager));
    entry["managers"] = json!(managers);
}

/// The entries of `value`'s `list` that are objects: another worker writes them
/// as it likes, and a field set on anything else panics.
pub fn objects(value: &Value, list: &str) -> Vec<Value> {
    let entries = value[list].as_array().cloned().unwrap_or_default();
    entries.into_iter().filter(Value::is_object).collect()
}

/// The entries of worker `id`'s `list` that have a number, each with one that
/// meets no other worker's: its own number when `plain`, which one worker's may
/// have, as the numbers phones hold.
pub fn numbered(id: &str, list: &str, result: &Value, plain: bool) -> Vec<Value> {
    let mut added = Vec::new();
    for mut entry in result[list].as_array().cloned().unwrap_or_default() {
        let Some(own) = entry["id"].as_u64() else {
            continue;
        };
        entry["id"] = json!(number(id, own, plain));
        entry["worker"] = json!(id);
        added.push(entry);
    }
    added
}

/// Worker `id`'s own number as [`numbered`] has it.
pub fn number(id: &str, own: u64, plain: bool) -> u64 {
    if plain { own } else { alert_id(id, own) }
}

/// Worker `id`'s Live Activities: an agent's named by its wrapped conversation,
/// any other's by its worker too, unless `plain` as [`numbered`]'s.
pub fn activities(id: &str, result: &Value, plain: bool) -> Vec<Value> {
    let mut added = Vec::new();
    for mut activity in objects(result, "activities") {
        let own = text(&activity, "id").to_owned();
        activity["id"] = json!(match activity["conversation_key"].as_str() {
            Some(key) if own.starts_with("agent:") => format!("agent:{key}"),
            _ if plain => own,
            _ => format!("{own}:{id}"),
        });
        activity["worker"] = json!(id);
        added.push(activity);
    }
    added
}

/// Set in another worker's alert's number here, and in none of a worker's own,
/// a clock's milliseconds times a thousand (`alerts.rs`), until 2112.
pub const ELSEWHERE: u64 = 1 << 52;
/// The low bits of its own number that one keeps: twelve days of them.
pub const OWN_BITS: u32 = 40;

/// Another worker's alert `id` in this worker's listing, below 2^53 as apps
/// read ids as numbers: marked, its worker's range, and the end of its own
/// number. That is not all of it, so the worker's listing gives it back.
pub fn alert_id(worker: &str, id: u64) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in worker.bytes() {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    ELSEWHERE | (hash % 0x1000) << OWN_BITS | (id & ((1 << OWN_BITS) - 1))
}

/// The project files the workers `answered` with, each with its worker and its
/// agents' places as the asking worker names them; `me` is that one's id, whose
/// own keys are plain, and `own` its name.
pub fn files(
    answered: Vec<(String, String, Value)>,
    me: Option<&str>,
    own: &str,
    workers: &[String],
) -> Vec<FileStatus> {
    let mut files = Vec::new();
    for (_, worker, result) in answered {
        let Ok(listed) = serde_json::from_value::<Listing>(result) else {
            continue;
        };
        for mut file in listed.files {
            let pending = file.pending.iter_mut();
            let pending = pending.filter_map(|item| item.agent.as_mut());
            for agent in file.agents.iter_mut().chain(pending) {
                if let Some(key) = &mut agent.conversation_key
                    && let Some((id, inner)) = worker_identity(key)
                    && Some(id) == me
                {
                    *key = inner.to_owned();
                }
                if let Some(place) = &mut agent.place {
                    *place = placed(place, &worker, own, workers);
                }
            }
            file.worker = Some(worker.clone());
            files.push(file);
        }
    }
    files
}

/// `place` as `by` names it, as the worker `me` does: `by`'s own host and
/// sandboxes are on `by`, another worker's as they are, and `me`'s its own.
pub fn placed(place: &str, by: &str, me: &str, workers: &[String]) -> String {
    use vendetta_protocol::rpc::projects::HOST;
    let (first, inside) = match place.split_once('/') {
        Some((first, inside)) => (first, Some(inside)),
        None => (place, None),
    };
    if place == HOST {
        by.to_owned()
    } else if first == me {
        inside.unwrap_or(HOST).to_owned()
    } else if workers.iter().any(|worker| worker == first) {
        place.to_owned()
    } else {
        format!("{by}/{place}")
    }
}

/// Adds to `listing`, a worker's projects, the places the others `answered`
/// with: `WORKER` for its own and `WORKER/PLACE` for its sandboxes'; a project
/// only another worker has is listed with its places alone. Those `unanswered`
/// are places too, as `known` has them; `runs` are the workers that are runs.
pub fn projects(
    listing: &mut Value,
    answered: Vec<(String, String, Value)>,
    unanswered: Vec<Unanswered>,
    known: &[WorkerPlace],
    runs: &[String],
) {
    // A worker that answered but lacks a project (its copy of the records
    // behind) is still a place of it, as one linked.
    let mut missing: Vec<Unanswered> = answered
        .iter()
        .map(|(id, name, _)| Unanswered {
            id: id.clone(),
            name: name.clone(),
            why: String::new(),
            linked: true,
        })
        .collect();
    missing.extend(unanswered);
    let names = known.iter().map(|place| &place.place);
    let mut names: Vec<String> = names.filter(|name| !name.contains('/')).cloned().collect();
    names.extend(answered.iter().map(|(_, name, _)| name.clone()));
    for (id, name, result) in answered {
        for run in objects(&result, "runs") {
            let listed = listing["runs"].as_array();
            if !listed.is_some_and(|runs| runs.iter().any(|known| known["kind"] == run["kind"])) {
                extend(listing, "runs", vec![run]);
            }
        }
        for mut project in objects(&result, "projects") {
            let places: Vec<Value> = objects(&project, "places")
                .into_iter()
                .map(|mut place| {
                    place_of(&mut place, &id, &name);
                    place
                })
                .collect();
            let record = text(&project, "id").to_owned();
            let listed = listing["projects"]
                .as_array_mut()
                .and_then(|projects| projects.iter_mut().find(|p| text(p, "id") == record));
            match listed {
                Some(listed) => extend(listed, "places", places),
                None => {
                    // The coordinator's records may not have it here yet: its
                    // default place and checkouts are named as here, so a
                    // launch by it goes there.
                    project["places"] = json!(places);
                    placed_project(&mut project, &id, &name, &names);
                    extend(listing, "projects", vec![project]);
                }
            }
        }
    }
    missing_places(listing, &missing, known);
    leave_out_runs(listing, runs);
}

/// `place`, one of worker `id`'s own as it lists it, as others list it: its own
/// host is a host, and its sandboxes and the runs it makes are on it.
pub fn place_of(place: &mut Value, id: &str, name: &str) {
    let own = text(place, "place").to_owned();
    if own == vendetta_protocol::rpc::projects::HOST {
        place["kind"] = json!("host");
        place["place"] = json!(name);
    } else {
        if place["kind"] != "run" {
            place["kind"] = json!("sandbox");
        }
        place["on"] = json!(name);
        place["place"] = json!(format!("{name}/{own}"));
    }
    place["worker"] = json!(id);
}

/// Names the default place and the checkouts of `project`, as worker `id`
/// lists it, as others name them: its record may hold other workers' too, by
/// their `names`.
pub fn placed_project(project: &mut Value, id: &str, name: &str, names: &[String]) {
    let default = text(project, "default_place");
    project["default_place"] = json!(placed(default, name, "", names));
    project["checkouts"] = json!(objects(project, "checkouts"));
    for checkout in project["checkouts"].as_array_mut().into_iter().flatten() {
        if text(checkout, "worker").is_empty() {
            checkout["place"] = json!(placed(text(checkout, "place"), name, "", names));
            checkout["worker"] = json!(id);
        }
    }
}

/// Drops the runs `listing`, a contained worker's projects, offers: it makes
/// none.
pub fn leave_out_made_runs(listing: &mut Value) {
    if let Some(listing) = listing.as_object_mut() {
        listing.remove("runs");
    }
    each_place(listing, |places| {
        places.retain(|place| place["kind"] != "run")
    });
}

/// Refuses a launch on every place in `listing`, a worker's projects as they
/// last were: it cannot be reached, and `why`.
pub fn unreachable(listing: &mut Value, why: &str) {
    use vendetta_protocol::rpc::projects::refusals::WORKER_UNREACHABLE;
    each_place(listing, |places| {
        for place in places.iter_mut().filter(|place| place.is_object()) {
            place["clonable"] = json!(false);
            place["reason"] = json!(format!("{WORKER_UNREACHABLE}: {why}"));
        }
    });
}

fn each_place(listing: &mut Value, mut change: impl FnMut(&mut Vec<Value>)) {
    let projects = listing.get_mut("projects").and_then(Value::as_array_mut);
    for project in projects.into_iter().flatten() {
        if let Some(places) = project.get_mut("places").and_then(Value::as_array_mut) {
            change(places);
        }
    }
}

/// A run is of one project: `runs`, workers by id, are places of those they
/// have a checkout of alone.
fn leave_out_runs(listing: &mut Value, runs: &[String]) {
    for project in listing["projects"].as_array_mut().into_iter().flatten() {
        if let Some(places) = project["places"].as_array_mut() {
            places.retain(|place| {
                place["checkout"].is_string()
                    || !runs.iter().any(|run| run == text(place, "worker"))
            });
        }
    }
}

/// Drops the host and the sandboxes of `closed`, the worker no agent may start on
/// (`Worker::no_agents`), by id: those without a worker too when they are its `own`.
/// The runs it makes are machines elsewhere.
pub fn leave_out_closed(listing: &mut Value, closed: Option<&str>, own: bool) {
    let Some(closed) = closed else {
        return;
    };
    each_place(listing, |places| {
        places.retain(|place| {
            let on = text(place, "worker");
            place["kind"] == "run" || !(on == closed || own && on.is_empty())
        });
    });
}

/// Marks each project of the whole `listing` that a launch may name the place
/// `auto` for: there is more than one computer to pick from, those with a
/// checkout alone where none can be cloned. The workers `apart`, by id or name,
/// take no turn: runs, and hosts that workers made.
pub fn offer_auto(listing: &mut Value, apart: &[String]) {
    for project in listing["projects"].as_array_mut().into_iter().flatten() {
        let clones = project["chats"] == true || text(project, "id").starts_with("git:");
        let places = project["places"].as_array().into_iter().flatten();
        let computers = places
            .filter(|place| place["kind"] == "host")
            .filter(|place| clones || place["checkout"].is_string())
            .filter(|place| {
                let named = |field| apart.iter().any(|worker| worker == text(place, field));
                !named("worker") && !named("place")
            });
        if computers.count() > 1 {
            project["auto"] = json!(true);
        }
    }
}

/// Each enrolled worker given, as a place of every project that lacks it,
/// with its system and tags as the coordinator last said and its checkout
/// there when the record knows one. One linked (its listing failed, or
/// lacked the project) is offered as its own would be: a launch there asks
/// it directly, and it refuses what it cannot start. One not linked is
/// refused `worker_unreachable` with why.
pub fn missing_places(
    listing: &mut Value,
    unanswered: &[Unanswered],
    known: &[vendetta_protocol::rpc::coordinator::WorkerPlace],
) {
    use vendetta_protocol::rpc::projects::refusals::WORKER_UNREACHABLE;
    for project in listing["projects"].as_array_mut().into_iter().flatten() {
        let mut added = Vec::new();
        for worker in unanswered {
            let listed = project["places"].as_array().is_some_and(|places| {
                places
                    .iter()
                    .any(|place| text(place, "place") == worker.name)
            });
            if listed {
                continue;
            }
            let place = known
                .iter()
                .find(|place| place.worker == worker.id && place.place == worker.name);
            let checkout = project["checkouts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|checkout| {
                    text(checkout, "worker") == worker.id
                        && text(checkout, "place") == worker.name
                        && checkout["state"]
                            .as_str()
                            .is_none_or(|state| state == "present")
                })
                .filter_map(|checkout| checkout["path"].as_str())
                .min_by_key(|path| path.len());
            let chats = project["chats"] == true;
            let mut choice = json!({
                "place": worker.name,
                "kind": "host",
                "worker": worker.id,
                "os": place.map(|place| place.os.as_str()).unwrap_or_default(),
                "tags": place.map(|place| place.tags.clone()).unwrap_or_default(),
                // Only a repository with a remote clones elsewhere.
                "clonable": worker.linked && !chats && checkout.is_none()
                    && (text(project, "id").starts_with("git:") || project["origin"].is_string()),
            });
            if !worker.linked {
                choice["reason"] = json!(format!("{WORKER_UNREACHABLE}: {}", worker.why));
            }
            if let Some(path) = checkout {
                choice["checkout"] = json!(path);
            }
            added.push(choice);
        }
        extend(project, "places", added);
    }
}

/// `lists` as one: a harness as the first that has it declares it, one that any
/// starts or runs launchable or running, and one that any finds, or has declared,
/// neither `unfound` nor `undeclared`.
pub fn harnesses(lists: impl Iterator<Item = HarnessList>) -> HarnessList {
    let (mut joined, mut found) = (Vec::<HarnessInfo>::new(), HashSet::new());
    let (mut unfound, mut undeclared) = (Vec::<UnfoundProgram>::new(), Vec::new());
    for list in lists {
        for harness in &list.harnesses {
            if !list.unfound.iter().any(|lacks| lacks.id == harness.id) {
                found.insert(harness.id.clone());
            }
            match joined.iter_mut().find(|known| known.id == harness.id) {
                Some(known) => {
                    known.launchable |= harness.launchable;
                    known.running |= harness.running;
                }
                None => joined.push(harness.clone()),
            }
        }
        for lacks in list.unfound {
            if !unfound.iter().any(|known| known.id == lacks.id) {
                unfound.push(lacks);
            }
        }
        for id in list.undeclared {
            if !undeclared.contains(&id) {
                undeclared.push(id);
            }
        }
    }
    unfound.retain(|lacks| !found.contains(&lacks.id) && !undeclared.contains(&lacks.id));
    undeclared.retain(|id| !joined.iter().any(|harness| harness.id == *id));
    HarnessList {
        harnesses: Harnesses::new(joined),
        unfound,
        undeclared,
        partial: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worker(id: &str, name: &str, linked: bool) -> Unanswered {
        Unanswered {
            id: id.into(),
            name: name.into(),
            why: "Not linked to the coordinator now".into(),
            linked,
        }
    }

    #[test]
    fn another_workers_alert_number_is_never_one_of_this_workers_own() {
        // Alerts set now, and as this century ends.
        let own = [1_798_189_819_152_000_u64, 4_102_444_800_000_000];
        for own in own {
            assert_eq!(own & ELSEWHERE, 0);
            let there = alert_id("8ce1217ea890d002", own);
            assert_ne!(there & ELSEWHERE, 0);
            assert!(there < 1 << 53, "apps read numbers exactly below 2^53");
            // Another's of one worker, or one of another worker, has another number.
            assert_ne!(there, alert_id("8ce1217ea890d002", own + 1));
            assert_ne!(there, alert_id("9810591106d197ad", own));
        }
    }

    #[test]
    fn auto_is_offered_where_several_computers_take_turns() {
        let place = |name: &str, kind: &str| json!({"place": name, "worker": name, "kind": kind});
        let offered = |id: &str, places: Vec<Value>| {
            let mut listing = json!({"projects": [{"id": id, "places": places}]});
            offer_auto(&mut listing, &["run".into(), "made".into()]);
            listing["projects"][0]["auto"] == true
        };
        let (host, b) = (place("host", "host"), place("b", "host"));
        assert!(offered("git:x/y", vec![host.clone(), b.clone()]));
        // A sandbox, a run and a host another worker made take no turn.
        let others = ["run", "made"].map(|name| place(name, "host"));
        let mut one = vec![host.clone(), place("b/box", "sandbox")];
        one.extend(others);
        assert!(!offered("git:x/y", one));
        // With no remote to clone, those that have it alone.
        assert!(!offered("path:x", vec![host.clone(), b.clone()]));
        let has = |mut place: Value| {
            place["checkout"] = json!("/x");
            place
        };
        assert!(offered("path:x", vec![has(host), has(b)]));
    }

    #[test]
    fn a_declared_agents_place_is_named_as_this_worker_names_it() {
        let workers = ["b".to_owned(), "c".to_owned()];
        let at = |place| placed(place, "b", "a", &workers);
        assert_eq!(at("host"), "b");
        assert_eq!(at("shop"), "b/shop");
        assert_eq!(at("a"), "host");
        assert_eq!(at("a/shop"), "shop");
        assert_eq!(at("c"), "c");
        assert_eq!(at("c/shop"), "c/shop");
    }

    #[test]
    fn another_workers_entry_keeps_no_process_pane_or_picture_of_its() {
        let mut entry = json!({"conversation_key": "claude:a", "pid": 7, "pane": "%1",
            "window": "@2", "tmux_session_id": "$3", "picture": format!("gen-{}", "a".repeat(64))});
        super::entry(&mut entry, "w2", "studio", false);
        assert_eq!(
            entry,
            json!({"conversation_key": "claude:a", "pid": 0, "pane": "", "window": "",
                "tmux_session_id": "", "worker": {"id": "w2", "name": "studio", "pid": 7,
                "pane": "%1", "window": "@2", "session": "$3"}})
        );
    }

    #[test]
    fn another_workers_history_entry_names_its_session_and_no_null() {
        let mut entry = json!({"conversation_key": "claude:a", "pid": 7, "pane": "%1",
            "tmux_session": "$3"});
        super::entry(&mut entry, "w2", "studio", false);
        assert_eq!(
            entry,
            json!({"conversation_key": "claude:a", "pid": 0, "pane": "", "tmux_session": "",
                "worker": {"id": "w2", "name": "studio", "pid": 7, "pane": "%1", "window": "",
                "session": "$3"}})
        );
        // `vendetta agent find` decodes it as the protocol types it.
        serde_json::from_value::<vendetta_protocol::AgentWorker>(entry["worker"].clone()).unwrap();
    }

    #[test]
    fn a_worker_that_did_not_answer_is_still_a_place_of_every_project() {
        let mut listing = json!({"projects": [
            {"id": "git:example.dev/o/shop", "places": [{"place": "host"}], "checkouts": [
                {"worker": "w2", "place": "studio", "path": "/home/u/shop/wt", "state": "present"},
                {"worker": "w2", "place": "studio", "path": "/home/u/shop", "state": "present"}]},
            {"id": "local:host:ab", "places": [{"place": "host"}], "checkouts": []},
            {"id": "chats", "chats": true, "places": [{"place": "host"}], "checkouts": []},
            {"id": "git:example.dev/o/app", "places": [{"place": "host"}, {"place": "mac"}], "checkouts": []},
        ]});
        let known = [
            WorkerPlace {
                place: "mac".into(),
                worker: "w1".into(),
                os: "macos".into(),
                tags: vec!["m4".into()],
            },
            WorkerPlace {
                place: "mac/box".into(),
                worker: "w1".into(),
                os: "linux".into(),
                tags: Vec::new(),
            },
        ];
        missing_places(
            &mut listing,
            &[worker("w1", "mac", true), worker("w2", "studio", false)],
            &known,
        );
        let places = |index: usize| listing["projects"][index]["places"].clone();
        // Linked though its listing failed: a clone there, as its own would say.
        assert_eq!(
            places(0)[1],
            json!({"place": "mac", "kind": "host", "worker": "w1", "os": "macos", "tags": ["m4"], "clonable": true})
        );
        // Not linked: refused, its main checkout named.
        assert_eq!(
            places(0)[2],
            json!({"place": "studio", "kind": "host", "worker": "w2", "os": "", "tags": [], "clonable": false,
                   "checkout": "/home/u/shop",
                   "reason": "worker_unreachable: Not linked to the coordinator now"})
        );
        // A repository with no remote never clones elsewhere; Chats never clones.
        assert_eq!(places(1)[1]["clonable"], false);
        assert_eq!(places(2)[1]["clonable"], false);
        assert!(places(2)[1].get("reason").is_none());
        // A worker already listed is not listed again.
        assert_eq!(
            places(3)
                .as_array()
                .unwrap()
                .iter()
                .filter(|place| place["place"] == "mac")
                .count(),
            1
        );
    }
}
