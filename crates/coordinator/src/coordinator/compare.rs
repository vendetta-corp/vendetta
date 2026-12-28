//! `vendetta coordinator compare`: the lists the coordinator joins itself
//! (`joined.rs`) beside today's answers, which one worker gives for the whole
//! fleet as the app reads them. It tells counts, keys, and the names of the
//! fields that differ, never a title or a message, so it may run on a live
//! coordinator.

use super::{
    joined, joins,
    link::lists::{self, List},
    plugins,
    serve::Coordinator,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::{Duration, Instant},
};
use vendetta_people::people::remote::{SECTIONS, text};
use vendetta_protocol::rpc::coordinator::{Comparison, ListComparison, ListReads};

/// The lists compared.
const LISTS: [&str; 9] = [
    "list_agents",
    "overview",
    "list_history",
    "list_projects",
    "project_files",
    "alerts",
    "agent_notes",
    "live",
    "notifications",
];

/// How long the lists of a worker that just linked are waited for.
const FIRST: Duration = Duration::from_secs(30);
/// How long the worker has for one of today's answers.
const ANSWER: Duration = Duration::from_secs(25);
fn answer_time() -> Duration {
    vendetta_protocol::deadline("COMPARE_ANSWER", ANSWER)
}

/// Today's answers may be some seconds old, so what differs is looked at again:
/// so many times in all, this far apart.
const ROUNDS: usize = 3;
const APART: Duration = Duration::from_secs(6);
/// One of today's answers that took this long is asked for once only.
const SLOW: Duration = Duration::from_secs(3);
/// The longest a comparison takes, for whoever asks for one.
const WHOLE: Duration = Duration::from_secs(300);

/// Compares every list once, and what differs again.
pub(super) fn run(coordinator: &Arc<Coordinator>) -> Result<Comparison> {
    let _alone = (coordinator.joined.comparing.try_lock())
        .ok()
        .context("busy: another comparison runs")?;
    let (began, cpu) = (Instant::now(), used());
    (coordinator.joined).settled(vendetta_protocol::timer("COMPARE_FIRST", FIRST));
    let (relay, link) =
        plugins::pick(coordinator).context("coordinator_unreachable: no worker is linked")?;
    let mut channel = plugins::Channel::open(coordinator, &link, &relay, "app")?;
    let mut lists = LISTS.map(Compared::of);
    for round in 0..ROUNDS {
        if round > 0 {
            std::thread::sleep(vendetta_protocol::timer("COMPARE_APART", APART));
        }
        for list in lists.iter_mut().filter(|list| list.open) {
            if channel.broken() {
                channel = plugins::Channel::open(coordinator, &link, &relay, "app")?;
            }
            list.look(coordinator, &relay, &mut channel);
        }
        if lists.iter().all(|list| !list.open) {
            break;
        }
    }
    Ok(Comparison {
        relay,
        told: coordinator.joined.lines(),
        cpu_ms: used().saturating_sub(cpu).as_millis() as u64,
        took_ms: began.elapsed().as_millis() as u64,
        lists: lists.into_iter().map(|list| list.found).collect(),
    })
}

fn arguments(list: &str) -> Value {
    lists::list(list).map_or_else(|| json!({}), List::arguments)
}

/// The CPU time this process has used.
fn used() -> Duration {
    // SAFETY: getrusage writes one rusage.
    let usage = unsafe {
        let mut usage = std::mem::zeroed::<libc::rusage>();
        libc::getrusage(libc::RUSAGE_SELF, &mut usage);
        usage
    };
    let time = |time: libc::timeval| {
        Duration::from_secs(time.tv_sec.unsigned_abs())
            + Duration::from_micros(u64::try_from(time.tv_usec).unwrap_or(0))
    };
    time(usage.ru_utime) + time(usage.ru_stime)
}

struct Compared {
    found: ListComparison,
    /// It is to be looked at again: something differs.
    open: bool,
    differs: Option<Differences>,
}

impl Compared {
    fn of(list: &str) -> Self {
        Self {
            found: ListComparison {
                list: list.to_owned(),
                ..ListComparison::default()
            },
            open: true,
            differs: None,
        }
    }

    /// Reads today's answer between two readings of the joined list, and keeps
    /// what differs from both, and did each time before.
    fn look(&mut self, coordinator: &Coordinator, relay: &str, channel: &mut plugins::Channel) {
        let list = self.found.list.clone();
        let before = coordinator.joined.answer(coordinator, &list);
        let asked = Instant::now();
        let today = channel.call(&list, arguments(&list), answer_time());
        let slow = asked.elapsed() >= SLOW;
        let after = coordinator.joined.answer(coordinator, &list);
        let today = match today {
            Ok(today) => today,
            Err(error) => {
                (self.open, self.found.refused) = (false, Some(code(&error)));
                return;
            }
        };
        let names = Names::of(coordinator, relay);
        let (before, today, after) = (
            Rows::of(&list, before, &names),
            Rows::of(&list, today, &names),
            Rows::of(&list, after, &names),
        );
        let behind: BTreeSet<&str> = (before.behind.iter().chain(&after.behind))
            .map(|worker| worker.id.as_str())
            .collect();
        let mut differs = Differences::between(&before, &today, &behind)
            .and(&Differences::between(&after, &today, &behind));
        if let Some(earlier) = &self.differs {
            differs = differs.and(earlier);
        }
        let found = &mut self.found;
        (found.today, found.joined) = (today.rows.len(), after.rows.len());
        let both = today.rows.iter().filter(|(key, row)| {
            !row.is_of(&behind) && before.rows.contains_key(*key) && after.rows.contains_key(*key)
        });
        found.compared = both.count();
        found.renumbered = today.renumbered.iter().cloned().collect();
        let of_behind = |rows: &Rows| rows.rows.values().filter(|row| row.is_of(&behind)).count();
        found.apart = of_behind(&today).max(of_behind(&after)) + today.people.max(after.people);
        if list == "agent_notes" {
            // Those from before the reading began are not told apart from one missed.
            found.apart += std::mem::take(&mut differs.missing).len();
        }
        found.missing = differs.missing.iter().cloned().collect();
        found.extra = differs.extra.iter().cloned().collect();
        found.fields = BTreeMap::new();
        for (field, key) in &differs.fields {
            let keys = found.fields.entry(field.clone()).or_default();
            keys.push(key.clone());
        }
        self.open = !differs.is_empty() && !slow;
        self.differs = Some(differs);
        drop(behind);
        self.found.behind = after.behind;
    }
}

/// The code an error begins with, without its words, which may name anything.
fn code(error: &anyhow::Error) -> String {
    let said = format!("{error:#}");
    let code = said.split(':').next().unwrap_or_default();
    let plain = |c: char| c.is_ascii_lowercase() || c == '_';
    if !code.is_empty() && code.chars().all(plain) {
        code.to_owned()
    } else {
        "It gave no answer".into()
    }
}

/// How the worker that answers today names what is its own.
struct Names {
    relay: String,
    name: String,
    /// Whether it runs the Master.
    master: bool,
    /// Every enrolled worker's name, and its id by it.
    workers: Vec<String>,
    ids: BTreeMap<String, String>,
}

impl Names {
    fn of(coordinator: &Coordinator, relay: &str) -> Self {
        let records = coordinator.registry.records();
        let ids: BTreeMap<_, _> = (records.into_iter())
            .map(|record| (record.name, record.id))
            .collect();
        Self {
            relay: relay.to_owned(),
            name: coordinator.registry.name(relay).unwrap_or_default(),
            master: joined::master(coordinator).as_deref() == Some(relay),
            workers: ids.keys().cloned().collect(),
            ids,
        }
    }

    fn placed(&self, place: &mut Value) {
        if let Some(own) = place.as_str() {
            *place = json!(joins::placed(own, &self.name, "", &self.workers));
        }
    }
}

struct Row {
    /// The worker it is of, unless of several.
    worker: Option<String>,
    fields: Map<String, Value>,
}

impl Row {
    fn is_of(&self, workers: &BTreeSet<&str>) -> bool {
        (self.worker.as_deref()).is_some_and(|worker| workers.contains(worker))
    }
}

/// One answer's rows by key, each as the coordinator names it, whoever
/// answered.
struct Rows {
    rows: BTreeMap<String, Row>,
    /// Agents of people that are listed as another worker's than the one that
    /// answers today: it knows only of those who share with it.
    people: usize,
    /// Those whose number the app has today is another in the joined list.
    renumbered: BTreeSet<String>,
    behind: Vec<ListReads>,
}

impl Rows {
    fn of(list: &str, mut answer: Value, names: &Names) -> Self {
        let computers = answer.get_mut("computers").map(Value::take);
        let computers: Vec<ListReads> =
            serde_json::from_value(computers.unwrap_or_default()).unwrap_or_default();
        let mut rows = Self {
            rows: BTreeMap::new(),
            people: 0,
            renumbered: BTreeSet::new(),
            behind: (computers.into_iter())
                .filter(|worker| worker.why.is_some())
                .collect(),
        };
        match list {
            "list_agents" => rows.entries(&answer, "agents", "process_key", names),
            "list_history" => rows.entries(&answer, "entries", "conversation_key", names),
            "overview" => rows.overview(answer, names),
            "list_projects" => {
                for project in joins::objects(&answer, "projects") {
                    rows.project(project, names);
                }
                for run in joins::objects(&answer, "runs") {
                    rows.add(format!("run:{}", text(&run, "kind")), None, run);
                }
            }
            "project_files" => rows.files(&answer, "files", names),
            "alerts" | "notifications" => {
                let own = |own: &Value| joins::numbered(&names.relay, list, own, names.master);
                for (alert, renumbered) in own_or(&answer, list, own) {
                    let worker = text(&alert, "worker").to_owned();
                    let key = alert["id"].to_string();
                    rows.renumbered.extend(renumbered.then(|| key.clone()));
                    rows.add(key, Some(worker), alert);
                }
            }
            "live" => {
                let own = |own: &Value| joins::activities(&names.relay, own, names.master);
                for (activity, renumbered) in own_or(&answer, "activities", own) {
                    let worker = text(&activity, "worker").to_owned();
                    let key = text(&activity, "id").to_owned();
                    rows.renumbered.extend(renumbered.then(|| key.clone()));
                    rows.add(key, Some(worker), activity);
                }
            }
            "agent_notes" => {
                for note in joins::objects(&answer, "notes") {
                    let key = text(&note, "conversation_key");
                    let key = format!("{key} {}", digest(text(&note, "text")));
                    // Its number is the answering worker's own.
                    rows.add(key, None, json!({}));
                }
            }
            _ => {}
        }
        rows
    }

    /// Files `row` under `key`; one of a key already there is another row.
    fn add(&mut self, key: String, worker: Option<String>, row: Value) {
        let Value::Object(mut fields) = row else {
            return;
        };
        fields.retain(|_, value| !value.is_null());
        let mut unique = key.clone();
        for again in 2.. {
            if !self.rows.contains_key(&unique) {
                break;
            }
            unique = format!("{key} #{again}");
        }
        self.rows.insert(unique, Row { worker, fields });
    }

    fn entries(&mut self, answer: &Value, list: &str, by: &str, names: &Names) {
        for mut row in joins::objects(answer, list) {
            if row["worker"]["id"].as_str().is_none() {
                joins::entry(&mut row, &names.relay, &names.name, names.master);
            }
            let key = match text(&row, by) {
                "" => text(&row, "conversation_key"),
                key => key,
            };
            let (key, worker) = (key.to_owned(), text(&row["worker"], "id").to_owned());
            if let Some(managers) = row["managers"].as_array_mut() {
                managers.sort_by_key(Value::to_string);
            }
            let of_person = |(_, own)| vendetta_protocol::peer_identity(own).is_some();
            let shared = vendetta_protocol::worker_identity(&key).is_some_and(of_person);
            if shared && !(names.master && worker == names.relay) {
                self.people += 1;
                continue;
            }
            if let Some(row) = row.as_object_mut() {
                // A handle is a connection's, a picture a file of one worker's.
                row.remove("id");
                row.remove("picture");
                if row.get("managers") == Some(&json!([])) {
                    row.remove("managers");
                }
            }
            self.add(key, Some(worker), row);
        }
    }

    fn overview(&mut self, mut board: Value, names: &Names) {
        for section in SECTIONS {
            let rows = board.get_mut(section).and_then(Value::as_array_mut);
            for row in rows.into_iter().flatten() {
                if row.is_object() {
                    row["section"] = json!(section);
                }
            }
            self.entries(&board, section, "conversation_key", names);
        }
        self.files(&board, "project_files", names);
        // The rest is one worker's word: the Master's, joined here.
        if names.master
            && let Some(rest) = board.as_object_mut()
        {
            rest.retain(|field, _| {
                !SECTIONS.contains(&field.as_str())
                    && field != "project_files"
                    && field != "as_of_ms"
            });
            self.add("overview".into(), Some(names.relay.clone()), board);
        }
    }

    fn files(&mut self, answer: &Value, list: &str, names: &Names) {
        for mut file in joins::objects(answer, list) {
            // The worker that answered may not have said its own name.
            if text(&file, "worker").is_empty() {
                file["worker"] = json!(names.name);
            }
            for agent in file["agents"].as_array_mut().into_iter().flatten() {
                if agent.is_object() {
                    names.placed(&mut agent["place"]);
                }
            }
            for item in file["pending"].as_array_mut().into_iter().flatten() {
                if item["agent"].is_object() {
                    names.placed(&mut item["agent"]["place"]);
                }
            }
            let worker = names.ids.get(text(&file, "worker")).cloned();
            // A folder's path may say what it is about.
            let key = format!(
                "file:{}:{}",
                worker.as_deref().unwrap_or_default(),
                digest(text(&file, "folder"))
            );
            self.add(key, worker, file);
        }
    }

    fn project(&mut self, mut project: Value, names: &Names) {
        for place in project["places"].as_array_mut().into_iter().flatten() {
            if place.is_object() && text(place, "worker").is_empty() {
                joins::place_of(place, &names.relay, &names.name);
            }
        }
        joins::placed_project(&mut project, &names.relay, &names.name, &names.workers);
        for list in ["places", "checkouts"] {
            if let Some(places) = project[list].as_array_mut() {
                places.sort_by_key(|place| {
                    (
                        text(place, "place").to_owned(),
                        text(place, "path").to_owned(),
                    )
                });
            }
        }
        self.add(text(&project, "id").to_owned(), None, project);
    }
}

/// `answer`'s rows that name a worker, and the others as `own` marks them; with
/// each, whether that gave it another number.
fn own_or(answer: &Value, list: &str, own: impl Fn(&Value) -> Vec<Value>) -> Vec<(Value, bool)> {
    let mut marked = Vec::new();
    for row in joins::objects(answer, list) {
        if row["worker"].is_string() {
            marked.push((row, false));
            continue;
        }
        let number = row["id"].clone();
        let named = own(&json!({ list: [row] })).into_iter();
        marked.extend(named.map(|row| {
            let another = row["id"] != number;
            (row, another)
        }));
    }
    marked
}

fn digest(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    digest[..6]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// What two answers do not have alike.
#[derive(Debug, Default, PartialEq)]
struct Differences {
    missing: BTreeSet<String>,
    extra: BTreeSet<String>,
    /// `(field, key)`.
    fields: BTreeSet<(String, String)>,
}

impl Differences {
    /// How `joined` differs from `today`, but for the rows of the workers whose
    /// copies are `behind`.
    fn between(joined: &Rows, today: &Rows, behind: &BTreeSet<&str>) -> Self {
        let mut found = Self::default();
        for (key, row) in &today.rows {
            if row.is_of(behind) {
                continue;
            }
            let Some(other) = joined.rows.get(key) else {
                found.missing.insert(key.clone());
                continue;
            };
            let fields: BTreeSet<&String> = row.fields.keys().chain(other.fields.keys()).collect();
            for field in fields {
                let current = |row: &Row| row.fields.get(field).map(|value| of(value, behind));
                if current(row) != current(other) {
                    found.fields.insert((field.clone(), key.clone()));
                }
            }
        }
        for (key, row) in &joined.rows {
            if !row.is_of(behind) && !today.rows.contains_key(key) {
                found.extra.insert(key.clone());
            }
        }
        found
    }

    fn and(&self, other: &Self) -> Self {
        fn both<T: Ord + Clone>(a: &BTreeSet<T>, b: &BTreeSet<T>) -> BTreeSet<T> {
            a.intersection(b).cloned().collect()
        }
        Self {
            missing: both(&self.missing, &other.missing),
            extra: both(&self.extra, &other.extra),
            fields: both(&self.fields, &other.fields),
        }
    }

    fn is_empty(&self) -> bool {
        self.missing.is_empty() && self.extra.is_empty() && self.fields.is_empty()
    }
}

/// `value` without the places of the workers whose copies are `behind`.
fn of(value: &Value, behind: &BTreeSet<&str>) -> Value {
    let mut value = value.clone();
    if let Some(items) = value.as_array_mut() {
        items.retain(|item| !(item["place"].is_string() && behind.contains(text(item, "worker"))));
    }
    value
}

/// `vendetta coordinator compare`.
pub(crate) fn command(json: bool) -> Result<()> {
    let client = super::enroll::client()?;
    let answer = client.call_timeout("coordinator_compare", json!({}), WHOLE)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&answer)?);
        return Ok(());
    }
    let compared: Comparison = serde_json::from_value(answer)?;
    ensure!(
        !compared.lists.is_empty(),
        "The coordinator compared nothing"
    );
    print!("{}", told(&compared));
    Ok(())
}

/// The keys shown of each difference; `--json` has all.
const SHOWN: usize = 3;

fn told(compared: &Comparison) -> String {
    use std::fmt::Write;
    let mut said = String::new();
    let keys = |keys: &[String]| {
        let more = keys.len().saturating_sub(SHOWN);
        let shown = keys[..keys.len().min(SHOWN)].join("\n      ");
        match more {
            0 => shown,
            _ => format!("{shown}\n      and {more} more"),
        }
    };
    for list in &compared.lists {
        let _ = write!(said, "{}: ", list.list);
        if let Some(why) = &list.refused {
            let _ = writeln!(said, "not compared: {why}");
            continue;
        }
        let same = list.missing.is_empty() && list.extra.is_empty() && list.fields.is_empty();
        let verdict = match same {
            false => "differs",
            true if list.compared == 0 && (list.apart > 0 || !list.behind.is_empty()) => {
                "nothing compared"
            }
            true if !list.renumbered.is_empty() => "the same but for numbers",
            true => "the same",
        };
        let _ = writeln!(
            said,
            "{verdict}; today {}, joined {}, left out {}",
            list.today, list.joined, list.apart
        );
        let mut differs = |what: String, found: &[String]| {
            if !found.is_empty() {
                let _ = writeln!(said, "  {what}: {}\n      {}", found.len(), keys(found));
            }
        };
        differs("only today".into(), &list.missing);
        differs("only joined".into(), &list.extra);
        differs("another number than today".into(), &list.renumbered);
        for (field, found) in &list.fields {
            differs(format!("field {field}"), found);
        }
        for worker in &list.behind {
            let why = worker.why.as_deref().unwrap_or_default();
            let _ = writeln!(said, "  worker {}: {why}", worker.id);
        }
    }
    let _ = writeln!(said, "Today's answers came from worker {}.", compared.relay);
    for (id, told) in &compared.told {
        let _ = writeln!(
            said,
            "Worker {id}, linked for {} s, told {} lines with {} rows, {} of them whole lists.",
            told.linked_ms / 1000,
            told.lines,
            told.rows,
            told.whole
        );
    }
    let _ = writeln!(
        said,
        "It took {} ms, and the coordinator used {} ms of CPU time.",
        compared.took_ms, compared.cpu_ms
    );
    said
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "00112233aabbccdd";
    const B: &str = "ffeeddccbbaa9988";

    fn names() -> Names {
        let ids = [("one", A), ("two", B)].map(|(name, id)| (name.to_owned(), id.to_owned()));
        Names {
            relay: A.into(),
            name: "one".into(),
            master: true,
            workers: vec!["one".into(), "two".into()],
            ids: ids.into(),
        }
    }

    fn differs(list: &str, joined: Value, today: Value) -> Differences {
        let joined = Rows::of(list, joined, &names());
        let behind = joined.behind.clone();
        let behind = behind.iter().map(|worker| worker.id.as_str()).collect();
        Differences::between(&joined, &Rows::of(list, today, &names()), &behind)
    }

    #[test]
    fn the_answering_workers_own_rows_read_as_the_joined_ones() {
        let joined = json!({"agents": [
            {"id": "", "process_key": "p", "conversation_key": "c", "pid": 0, "pane": "",
                "window": "",
                "managers": ["m", "k"],
                "worker": {"id": A, "name": "one", "pid": 7, "pane": "%1", "window": "@2", "session": ""}},
        ]});
        let today = json!({"agents": [
            {"id": "h1", "process_key": "p", "conversation_key": "c", "pid": 7, "pane": "%1",
                "window": "@2", "managers": ["k", "m"], "picture": "/a.png", "plan": null},
        ]});
        let found = differs("list_agents", joined, today);
        assert_eq!(found, Differences::default());

        let alert = json!({"alerts": [{"id": 5, "worker": A, "seconds": 3}]});
        let own = json!({"alerts": [{"id": 5, "seconds": 3}]});
        assert_eq!(differs("alerts", alert, own), Differences::default());
        let activity = json!({"activities": [{"id": "timer", "worker": A}]});
        let own = json!({"activities": [{"id": "timer"}]});
        assert_eq!(differs("live", activity, own), Differences::default());
    }

    #[test]
    fn a_number_that_changes_is_told() {
        let own = json!({"alerts": [{"id": 5}, {"id": joins::alert_id(B, 6), "worker": B}]});
        // Not the Master's worker, whose numbers stay.
        let names = Names {
            master: false,
            ..names()
        };
        let rows = Rows::of("alerts", own, &names);
        assert_eq!(rows.renumbered, [joins::alert_id(A, 5).to_string()].into());
        let own = json!({"activities": [{"id": "timer"},
            {"id": "agent:c", "conversation_key": "c"}]});
        let rows = Rows::of("live", own, &names);
        assert_eq!(rows.renumbered, [format!("timer:{A}")].into());
    }

    #[test]
    fn rows_left_out_are_not_said_to_be_the_same() {
        let said = |list: ListComparison| {
            told(&Comparison {
                lists: vec![ListComparison {
                    list: "alerts".into(),
                    ..list
                }],
                ..Comparison::default()
            })
        };
        let left_out = said(ListComparison {
            today: 4,
            joined: 4,
            apart: 4,
            ..ListComparison::default()
        });
        assert!(
            left_out.starts_with("alerts: nothing compared;"),
            "{left_out}"
        );
        let some = ListComparison {
            compared: 1,
            apart: 3,
            ..ListComparison::default()
        };
        assert!(said(some.clone()).starts_with("alerts: the same;"));
        let renumbered = said(ListComparison {
            renumbered: vec!["7".into()],
            ..some
        });
        assert!(renumbered.starts_with("alerts: the same but for numbers;"));
        assert!(renumbered.contains("another number than today: 1"));
    }

    #[test]
    fn a_persons_agents_through_another_worker_are_left_out() {
        let own = vendetta_protocol::conversation_key("boot", "claude", 7, "11", "s");
        let theirs = vendetta_protocol::peer_key("ana", &own).unwrap();
        let listed = |id: &str| {
            let key = vendetta_protocol::relayed_key(id, &theirs).unwrap();
            let entry = json!({"conversation_key": key, "worker": {"id": id, "name": "x"}});
            let rows = Rows::of("list_history", json!({"entries": [entry]}), &names());
            (rows.rows.len(), rows.people)
        };
        assert_eq!((listed(A), listed(B)), ((1, 0), (0, 1)));
    }

    #[test]
    fn a_difference_names_its_key_and_field_and_no_words() {
        let row = |key: &str, title: &str| json!({"conversation_key": key, "title": title, "worker": {"id": B, "name": "two"}});
        let joined =
            json!({"entries": [row("same", "a"), row("changed", "secret"), row("new", "b")]});
        let today =
            json!({"entries": [row("same", "a"), row("changed", "words"), row("old", "c")]});
        let found = differs("list_history", joined.clone(), today.clone());
        assert_eq!(found.missing, ["old".to_owned()].into());
        assert_eq!(found.extra, ["new".to_owned()].into());
        assert_eq!(
            found.fields,
            [("title".to_owned(), "changed".to_owned())].into()
        );
        // One that did not last to the next look is none.
        assert!(found.and(&Differences::default()).is_empty());

        // A worker whose copy is behind is not compared.
        let mut joined = joined;
        joined["computers"] = json!([{"id": B, "why": "Not linked"}]);
        assert!(differs("list_history", joined, today).is_empty());
    }

    #[test]
    fn a_projects_places_are_compared_by_the_names_all_workers_use() {
        let joined = json!({"projects": [{"id": "git:x", "default_place": "one/box",
            "checkouts": [{"place": "one", "path": "/x", "worker": A}],
            "places": [
                {"place": "two", "kind": "host", "worker": B},
                {"place": "one", "kind": "host", "worker": A},
                {"place": "one/box", "kind": "sandbox", "on": "one", "worker": A}]}]});
        let today = json!({"projects": [{"id": "git:x", "default_place": "box",
            "checkouts": [{"place": "host", "path": "/x"}],
            "places": [
                {"place": "host", "kind": "host"},
                {"place": "box", "kind": "sandbox"},
                {"place": "two", "kind": "host", "worker": B}]}]});
        assert_eq!(
            differs("list_projects", joined, today),
            Differences::default()
        );
    }

    #[test]
    fn an_error_is_told_by_its_code_alone() {
        let of = |said: &str| code(&anyhow::anyhow!("{said}"));
        assert_eq!(
            of("worker_unreachable: laptop is off"),
            "worker_unreachable"
        );
        assert_eq!(of("No such file /home/me: x"), "It gave no answer");
    }
}
