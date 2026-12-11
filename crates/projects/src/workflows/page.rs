//! Settings' Workflows page (docs/dev/plugin-ui-settings.md), which the
//! worker publishes as plugin `vendetta` and answers itself, the owner's
//! alone: installed workflows (on or off, your text by part, scope, Update,
//! Remove, the text itself), what waits for the owner (fetched, its whole
//! text or its changes, pinned to the commit shown), what applies by project
//! and role, and the public index's workflows to review. Fetches run in a
//! thread of their own; the page shows where each stands as the worker's UI
//! is built again (`people::connections::start`).

use super::store;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeSet,
    sync::Mutex,
    time::{Duration, Instant},
};
use vendetta_base::install::index::Entry;
use vendetta_base::source::Source;
use vendetta_protocol::rpc::workflows::{Part, Role, WorkflowEntry};

pub const PAGE: &str = "workflows";
/// How long a read index is kept.
const INDEX_FOR: Duration = Duration::from_secs(10 * 60);
/// Reviews kept at once.
const MAX_JOBS: usize = 4;
/// A text node's most: a node holds 16 KiB.
/// The most declaration lines a review shows: every one a manifest may have.
const MAX_DECLARED_LINES: usize = 96;
const CHUNK: usize = 12 * 1024;
/// The most of the owner's text an edit's field starts with; more is edited
/// in the config.
const MAX_PREFILL: usize = 12 * 1024;

enum State {
    Fetching,
    Ready(Box<store::Review>),
    Installing,
    Failed(String),
}

struct Job {
    id: u64,
    source: Source,
    /// The installed workflow it updates.
    update_of: Option<String>,
    state: State,
}

vendetta_instance::instance_local! {
    static JOBS: Mutex<Vec<Job>> = Mutex::new(Vec::new());
}
vendetta_instance::instance_local! {
    static NEXT: Mutex<u64> = Mutex::new(1);
}
type Index = Option<(Instant, Result<Vec<Entry>, String>)>;
vendetta_instance::instance_local! {
    static INDEX: Mutex<Index> = Mutex::new(None);
}
vendetta_instance::instance_local! {
    static LOADING: Mutex<bool> = Mutex::new(false);
}

/// What one waiting review shows.
pub struct JobView {
    pub id: u64,
    pub source: String,
    pub update: bool,
    pub state: &'static str,
    pub error: Option<String>,
    pub name: String,
    pub version: String,
    pub commit: String,
    /// Its whole text by file, for a new install.
    pub files: Vec<(String, String)>,
    /// What changed from the installed files, for an update.
    pub changes: Vec<String>,
    /// One line for each agent and schedule it declares.
    pub declared: Vec<String>,
}

/// What applies to one project (`""`: every project) and role.
pub struct Applies {
    pub project: String,
    pub role: Role,
    pub workflows: Vec<String>,
}

/// What the page is built from.
pub struct Input {
    pub installed: Vec<WorkflowEntry>,
    pub jobs: Vec<JobView>,
    pub applies: Vec<Applies>,
    pub index: Option<Result<Vec<Entry>, String>>,
    pub index_location: String,
    /// The config's layers, for where each switch's value comes from.
    pub layers: vendetta_base::settings::shared::Layers,
}

/// The page was opened: read the index again once it is old.
pub fn opened() {
    let stale = INDEX
        .lock()
        .unwrap()
        .as_ref()
        .is_none_or(|(at, _)| at.elapsed() > INDEX_FOR);
    let mut loading = LOADING.lock().unwrap();
    if !stale || *loading {
        return;
    }
    *loading = true;
    let _ = vendetta_instance::Builder::new()
        .name("workflow-index".into())
        .spawn(|| {
            let location = vendetta_base::install::index::location();
            let read = vendetta_base::install::index::load(&location)
                .map(|listing| listing.workflows)
                .map_err(|e| format!("{e:#}"));
            *INDEX.lock().unwrap() = Some((Instant::now(), read));
            *LOADING.lock().unwrap() = false;
        });
}

fn config_path() -> std::path::PathBuf {
    vendetta_people::secrets::config_path()
}

/// What applies where: every project, then each project a workflow names.
fn applies(installed: &[WorkflowEntry]) -> Vec<Applies> {
    let mut projects = BTreeSet::new();
    for entry in installed.iter().filter(|entry| entry.enabled) {
        projects.extend(entry.scope.projects.iter().flatten().cloned());
    }
    let mut out = Vec::new();
    for project in std::iter::once(String::new()).chain(projects) {
        for role in Role::ALL {
            let effective = super::resolve::effective(&project, &[role], &[]);
            out.push(Applies {
                project: project.clone(),
                role,
                workflows: effective
                    .sections
                    .into_iter()
                    .map(|section| section.workflow)
                    .collect(),
            });
        }
    }
    out
}

/// The Settings row and the page, on the admin's worker.
pub fn published() -> Option<(Value, (String, Value))> {
    if vendetta_base::settings::person::is_person() {
        return None;
    }
    let installed = super::resolve::entries();
    let jobs = JOBS.lock().unwrap().iter().map(view).collect();
    let index = INDEX.lock().unwrap().as_ref().map(|(_, read)| read.clone());
    let input = Input {
        applies: applies(&installed),
        installed,
        jobs,
        index,
        index_location: vendetta_base::install::index::location(),
        layers: vendetta_base::settings::shared::Layers::read(&config_path()).unwrap_or_default(),
    };
    Some((contribution(), (PAGE.to_owned(), page(&input))))
}

fn view(job: &Job) -> JobView {
    let (state, error) = match &job.state {
        State::Fetching => ("fetching", None),
        State::Ready(_) => ("ready", None),
        State::Installing => ("installing", None),
        State::Failed(why) => ("failed", Some(why.clone())),
    };
    let mut view = JobView {
        id: job.id,
        source: job.source.text.clone(),
        update: job.update_of.is_some(),
        state,
        error,
        name: job
            .update_of
            .clone()
            .unwrap_or_else(|| job.source.text.clone()),
        version: String::new(),
        commit: String::new(),
        files: Vec::new(),
        changes: Vec::new(),
        declared: Vec::new(),
    };
    if let State::Ready(review) = &job.state {
        view.name = review.workflow.manifest.name.clone();
        view.version = review.workflow.manifest.version.clone();
        view.commit = review.staged.commit.clone();
        view.declared = review.workflow.manifest.declared();
        match &job.update_of {
            Some(name) => {
                view.changes = store::installed_files(name)
                    .map(|before| store::changes(&before, &review.files))
                    .unwrap_or_default();
            }
            None => view.files = review.files.clone(),
        }
    }
    view
}

pub fn contribution() -> Value {
    json!({"id": PAGE, "slot": "settings", "label": "Workflows",
        "icon": {"symbol": "list"}, "order": 31, "modes": ["advanced"], "on": {"page": PAGE}})
}

/// `text` on one line within `max` characters, cut with an ellipsis.
fn clip(text: &str, max: usize) -> String {
    let line = text.replace(['\n', '\r'], " ");
    if line.chars().count() <= max {
        return line;
    }
    let mut cut: String = line.chars().take(max - 1).collect();
    cut.push('…');
    cut
}

fn short(commit: &str) -> &str {
    &commit[..commit.len().min(12)]
}

/// `text` in pieces a node holds, cut at line ends where it can be.
fn chunks(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for line in text.split_inclusive('\n') {
        if current.len() + line.len() > CHUNK && !current.is_empty() {
            out.push(std::mem::take(&mut current));
        }
        if line.len() > CHUNK {
            let mut rest = line;
            while rest.len() > CHUNK {
                let mut cut = CHUNK;
                while !rest.is_char_boundary(cut) {
                    cut -= 1;
                }
                out.push(rest[..cut].to_owned());
                rest = &rest[cut..];
            }
            current.push_str(rest);
        } else {
            current.push_str(line);
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

fn part_label(part: Part) -> &'static str {
    match part {
        Part::All => "Every role",
        Part::Master => "Master",
        Part::Manager => "Managers",
        Part::Member => "Members",
        Part::Agent => "Agents in no team",
    }
}

const PARTS: [Part; 5] = [
    Part::All,
    Part::Master,
    Part::Manager,
    Part::Member,
    Part::Agent,
];

fn scope_line(entry: &WorkflowEntry) -> String {
    let mut line = match &entry.scope.projects {
        None => "Every project".to_owned(),
        Some(projects) => projects.join(", "),
    };
    if !entry.scope.skip_projects.is_empty() {
        line = format!("{line}, not {}", entry.scope.skip_projects.join(", "));
    }
    if let Some(roles) = &entry.scope.roles {
        let roles: Vec<&str> = roles.iter().map(|role| role.as_str()).collect();
        line = format!("{line} · {}", roles.join(", "));
    }
    if entry.order != 0 {
        line = format!("{line} · order {}", entry.order);
    }
    line
}

fn origin(entry: &WorkflowEntry) -> String {
    if entry.builtin {
        "Vendetta's own".to_owned()
    } else if entry.local {
        format!("{}, read live", entry.source)
    } else {
        match &entry.commit {
            Some(commit) => format!("{} at {}", entry.source, short(commit)),
            None => entry.source.clone(),
        }
    }
}

/// The page for `input`.
pub fn page(input: &Input) -> Value {
    let mut nodes = Map::new();
    let mut add = |key: String, node: Value| {
        nodes.insert(key.clone(), node);
        key
    };
    let on = input.installed.iter().filter(|entry| entry.enabled).count();
    let subtitle = match input.installed.len() {
        0 => "None installed".to_owned(),
        count => format!("{count} installed, {on} on"),
    };
    let mut top = vec![add(
        "header".into(),
        json!({"kind": "header", "title": "Workflows", "subtitle": subtitle}),
    )];
    // Waiting for the owner: each review with its whole text, or its changes.
    for job in &input.jobs {
        let mut children = Vec::new();
        let (status, tone) = match job.state {
            "fetching" => ("Fetching", "muted"),
            "ready" => ("Waiting for you", "ask"),
            "installing" => ("Installing", "muted"),
            _ => ("Failed", "alarm"),
        };
        let title = if job.version.is_empty() {
            job.name.clone()
        } else {
            format!("{} {}", job.name, job.version)
        };
        let detail = match &job.error {
            Some(error) => error.clone(),
            None if job.commit.is_empty() => job.source.clone(),
            None => format!("{} at {}", job.source, short(&job.commit)),
        };
        let mut row = json!({"kind": "toggle_row", "title": clip(&title, 120),
            "status": status, "tone": tone, "detail": clip(&detail, 600)});
        let discard =
            json!({"label": "Discard", "on": {"action": "discard", "args": {"job": job.id}}});
        if job.state == "ready" {
            let on = json!({"action": "install", "args": {"job": job.id, "commit": job.commit}});
            let (verb, ask) = if job.update {
                (
                    "Update",
                    json!({"title": clip(&format!("Update {}?", job.name), 120),
                        "text": "Your agents read the new text from their next turn, or their next first message.",
                        "note": clip(&format!("From {} at {}. Your settings stay.", job.source, short(&job.commit)), 400),
                        "choices": [{"label": "Update", "style": "primary", "on": on}]}),
                )
            } else {
                (
                    "Install",
                    json!({"title": clip(&format!("Install {}?", job.name), 120),
                        "text": "Your agents read it as your own instructions. Name projects to keep it to them; empty, it applies everywhere.",
                        "note": clip(&format!("From {} at {}.", job.source, short(&job.commit)), 400),
                        "fields": [{"id": "projects", "label": "Projects",
                                    "placeholder": "shop, web (empty: every project)"}],
                        "choices": [{"label": "Install", "style": "primary", "on": on}]}),
                )
            };
            row["actions"] = json!([{"label": verb, "on": on, "ask": ask}, discard]);
        } else if job.state != "installing" && job.state != "fetching" {
            row["actions"] = json!([discard]);
        }
        children.push(add(format!("job:{}", job.id), row));
        if !job.declared.is_empty() {
            children.push(add(
                format!("job:{}:declares", job.id),
                json!({"kind": "text", "style": "kicker", "text": "Starts in each trusted project it applies in"}),
            ));
        }
        for (index, line) in job.declared.iter().take(MAX_DECLARED_LINES).enumerate() {
            children.push(add(
                format!("job:{}:declared:{index}", job.id),
                json!({"kind": "text", "style": "caption", "text": clip(line, 200)}),
            ));
        }
        if job.update {
            if job.state == "ready" && job.changes.is_empty() {
                children.push(add(
                    format!("job:{}:same", job.id),
                    json!({"kind": "text", "style": "caption", "text": "Its text did not change."}),
                ));
            }
            for (index, change) in job.changes.iter().enumerate() {
                for (piece, text) in chunks(change).into_iter().enumerate() {
                    children.push(add(
                        format!("job:{}:change:{index}:{piece}", job.id),
                        json!({"kind": "text", "style": "mono", "text": text}),
                    ));
                }
            }
        } else {
            for (index, (file, text)) in job.files.iter().enumerate() {
                children.push(add(
                    format!("job:{}:file:{index}", job.id),
                    json!({"kind": "text", "style": "kicker", "text": clip(file, 200)}),
                ));
                for (piece, text) in chunks(text).into_iter().enumerate() {
                    children.push(add(
                        format!("job:{}:file:{index}:{piece}", job.id),
                        json!({"kind": "text", "style": "mono", "text": text}),
                    ));
                }
            }
        }
        let verb = if job.update {
            "To update"
        } else {
            "To install"
        };
        top.push(add(
            format!("jobs:{}", job.id),
            json!({"kind": "section", "title": format!("{verb}: {}", clip(&job.name, 80)), "children": children}),
        ));
    }
    // Installed, each with its text and the owner's.
    let mut rows = Vec::new();
    for entry in &input.installed {
        let name = &entry.name;
        let mut detail = format!("{} · {}", origin(entry), scope_line(entry));
        if !entry.version.is_empty() {
            detail = format!("{} · {detail}", entry.version);
        }
        if !entry.description.is_empty() {
            detail = format!("{detail} · {}", entry.description);
        }
        let toggle = json!({"action": "enable", "args": {"name": name, "on": !entry.enabled}});
        let scope_on = json!({"action": "scope", "args": {"name": name}});
        let projects = entry
            .scope
            .projects
            .as_ref()
            .map(|p| p.join(", "))
            .unwrap_or_default();
        let roles = entry
            .scope
            .roles
            .as_ref()
            .map(|roles| {
                roles
                    .iter()
                    .map(|r| r.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default();
        let mut actions = vec![json!({"label": "Scope", "on": scope_on,
            "ask": {"title": format!("Where {name} applies"),
                    "text": "Names separated by commas. Empty projects: every project; empty roles: every role it has text for.",
                    "fields": [
                        {"id": "projects", "label": "Projects", "value": projects, "placeholder": "every project"},
                        {"id": "skip", "label": "Not in", "value": entry.scope.skip_projects.join(", ")},
                        {"id": "roles", "label": "Roles", "value": roles, "placeholder": "master, manager, member, agent"},
                        {"id": "order", "label": "Order", "value": entry.order.to_string(), "placeholder": "0"}],
                    "choices": [{"label": "Save", "style": "primary", "on": scope_on}]}})];
        if !entry.local && !entry.builtin {
            actions.push(
                json!({"label": "Update", "on": {"action": "update", "args": {"name": name}}}),
            );
        }
        if !entry.builtin {
            let remove = json!({"action": "remove", "args": {"name": name}});
            actions.push(json!({"label": "Remove", "on": remove,
                "ask": {"title": format!("Remove {name}?"),
                        "text": if entry.local { "Its table leaves your config; your folder stays." }
                                else { "Its table, with your text and settings, leaves your config and its files are deleted." },
                        "choices": [{"label": "Remove", "style": "destructive", "on": remove}]}}));
        }
        let mut row = json!({"kind": "toggle_row", "title": name, "detail": clip(&detail, 600),
            "value": entry.enabled, "on": toggle, "actions": actions});
        vendetta_base::settings::edit::mark(
            &mut row,
            &input.layers,
            &format!("workflows.{name}.enabled"),
        );
        if let Some(error) = &entry.error {
            row["status"] = json!("Unreadable");
            row["tone"] = json!("alarm");
            row["detail"] = json!(clip(&format!("{error} · {detail}"), 600));
        }
        let mut children = vec![add(format!("installed:{name}"), row)];
        // Each part: the workflow's text and the owner's, to edit.
        for part in PARTS {
            let theirs = entry.instructions.get(&part);
            let mine = entry.added.get(&part);
            if theirs.is_none() && mine.is_none() {
                continue;
            }
            let key = format!("installed:{name}:{}", part.as_str());
            let edit = json!({"action": "add", "args": {"name": name, "part": part.as_str()}});
            let mut part_row = json!({"kind": "toggle_row", "title": part_label(part)});
            match mine {
                Some(text) => {
                    part_row["status"] = json!("Your text");
                    part_row["detail"] = json!(clip(text, 300));
                }
                None => part_row["detail"] = json!("Only the workflow's text"),
            }
            let mut field = json!({"id": "text", "label": "Your text", "kind": "multiline",
                "placeholder": "Read after the workflow's text for this role"});
            match mine {
                Some(text) if text.len() > MAX_PREFILL => {
                    part_row["actions"] = json!([]);
                    part_row["status"] = json!("Your text, long: edit it in config");
                }
                _ => {
                    if let Some(text) = mine {
                        field["value"] = json!(text);
                    }
                    part_row["actions"] = json!([{"label": "Edit", "on": edit,
                        "ask": {"title": format!("{name}: your text for {}", part_label(part).to_lowercase()),
                                "text": "Your agents read it after the workflow's text. Empty removes it.",
                                "fields": [field],
                                "choices": [{"label": "Save", "style": "primary", "on": edit}]}}]);
                }
            }
            children.push(add(key.clone(), part_row));
            if let Some(text) = theirs {
                for (piece, text) in chunks(text).into_iter().enumerate() {
                    children.push(add(
                        format!("{key}:text:{piece}"),
                        json!({"kind": "text", "style": "mono", "text": text}),
                    ));
                }
            }
        }
        rows.push(add(
            format!("installed:{name}:section"),
            json!({"kind": "section", "title": name, "collapsed": true, "children": children}),
        ));
    }
    if rows.is_empty() {
        rows.push(add(
            "installed:empty".into(),
            json!({"kind": "empty", "title": "No workflows installed",
                   "text": "Review one below, or install one from its repository."}),
        ));
    }
    let fetch = json!({"action": "review", "args": {}});
    rows.push(add(
        "installed:add".into(),
        json!({"kind": "button", "label": "Install from a repository", "icon": "plus",
            "style": "secondary", "on": fetch,
            "ask": {"title": "Install a workflow from a repository",
                    "text": "Vendetta fetches it and shows its whole text before any agent reads it.",
                    "fields": [{"id": "source", "label": "Repository",
                                "placeholder": "owner/repo/folder or git.example.com/owner/repo/folder"},
                               {"id": "ref", "label": "Branch or tag", "placeholder": "its default branch"}],
                    "choices": [{"label": "Fetch", "style": "primary", "on": fetch}]}}),
    ));
    top.push(add(
        "installed".into(),
        json!({"kind": "section", "title": "Installed", "children": rows}),
    ));
    // What applies, by project and role.
    let mut rows = Vec::new();
    for applies in &input.applies {
        let place = if applies.project.is_empty() {
            "Every project".to_owned()
        } else {
            applies.project.clone()
        };
        let what = if applies.workflows.is_empty() {
            "None".to_owned()
        } else {
            applies.workflows.join(", ")
        };
        rows.push(add(
            format!("applies:{}:{}", applies.project, applies.role.as_str()),
            json!({"kind": "toggle_row", "title": format!("{place} · {}", applies.role.as_str()),
                   "detail": clip(&what, 300)}),
        ));
    }
    if !input.installed.is_empty() {
        top.push(add(
            "applies".into(),
            json!({"kind": "section", "title": "What applies", "collapsed": true, "children": rows}),
        ));
    }
    // The index.
    let mut rows = Vec::new();
    match &input.index {
        None => rows.push(add(
            "index:loading".into(),
            json!({"kind": "empty", "title": "Reading the index"}),
        )),
        Some(Err(error)) => rows.push(add(
            "index:error".into(),
            json!({"kind": "notice", "tone": "alarm", "text": format!("The index: {error}")}),
        )),
        Some(Ok(entries)) => {
            for entry in entries {
                let installed = input.installed.iter().any(|have| have.name == entry.name);
                let mut detail = entry.description.clone();
                if !entry.tags.is_empty() {
                    detail = format!("{detail} · {}", entry.tags.join(", "));
                }
                let mut row = json!({"kind": "toggle_row", "title": entry.name, "detail": detail});
                if installed {
                    row["status"] = json!("Installed");
                    row["tone"] = json!("ok");
                } else {
                    row["actions"] = json!([{"label": "Review",
                        "on": {"action": "review", "args": {"source": entry.source}}}]);
                }
                rows.push(add(format!("index:{}", entry.name), row));
            }
            if entries.is_empty() {
                rows.push(add(
                    "index:empty".into(),
                    json!({"kind": "empty", "title": "The index lists no workflows yet"}),
                ));
            }
        }
    }
    rows.push(add(
        "index:note".into(),
        json!({"kind": "text", "style": "caption",
               "text": format!("From {}. Your agents follow a workflow as your own instructions: install only those you have read.", input.index_location)}),
    ));
    top.push(add(
        "index".into(),
        json!({"kind": "section", "title": "Available", "children": rows}),
    ));
    add(
        "root".into(),
        json!({"kind": "stack", "axis": "column", "children": top}),
    );
    json!({"page": PAGE, "version": 1, "title": "Workflows", "root": "root", "nodes": nodes})
}

fn next_id() -> u64 {
    let mut next = NEXT.lock().unwrap();
    let id = *next;
    *next += 1;
    id
}

fn set_state(id: u64, state: State) {
    if let Some(job) = JOBS.lock().unwrap().iter_mut().find(|job| job.id == id) {
        job.state = state;
    }
}

/// Starts fetching `source` for the owner to read.
fn review(source: Source, update_of: Option<String>) -> Result<Value> {
    let id = next_id();
    {
        let mut jobs = JOBS.lock().unwrap();
        ensure!(
            !jobs
                .iter()
                .any(|job| job.source.text == source.text && !matches!(job.state, State::Failed(_))),
            "{} is already being fetched",
            source.text
        );
        jobs.retain(|job| job.source.text != source.text);
        ensure!(jobs.len() < MAX_JOBS, "Confirm or discard what waits first");
        jobs.push(Job {
            id,
            source: source.clone(),
            update_of: update_of.clone(),
            state: State::Fetching,
        });
    }
    let notice = json!({"notice": format!("Fetching {}", source.text)});
    vendetta_instance::Builder::new()
        .name("workflow-review".into())
        .spawn(move || {
            let read = store::review(&source).and_then(|review| {
                if let Some(name) = &update_of {
                    ensure!(
                        &review.workflow.manifest.name == name,
                        "Its repository now names {}: remove {name} and install that",
                        review.workflow.manifest.name
                    );
                    let before = store::record(name)?;
                    ensure!(
                        before
                            .as_ref()
                            .is_none_or(|record| record.commit != review.staged.commit),
                        "Up to date at {}",
                        review.staged.short_commit()
                    );
                }
                Ok(review)
            });
            set_state(
                id,
                match read {
                    Ok(review) => State::Ready(Box::new(review)),
                    Err(error) => State::Failed(format!("{error:#}")),
                },
            );
        })?;
    Ok(notice)
}

fn text_arg<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args[key]
        .as_str()
        .filter(|text| !text.is_empty())
        .with_context(|| format!("ui_invalid: {key}"))
}

/// A field's names, separated by commas; `None` when it is empty.
fn names(fields: &Value, id: &str) -> Option<Vec<String>> {
    let list: Vec<String> = fields[id]
        .as_str()
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect();
    (!list.is_empty()).then_some(list)
}

/// Runs the owner's `action` on the page.
pub fn act(action: &str, args: &Value, fields: &Value) -> Result<Value> {
    let path = config_path();
    if let Some(done) = vendetta_base::settings::edit::act(action, args, &path) {
        return done;
    }
    match action {
        "review" => {
            let text = args["source"]
                .as_str()
                .or_else(|| fields["source"].as_str())
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .context("Name the workflow's repository")?;
            let git_ref = fields["ref"]
                .as_str()
                .map(str::trim)
                .filter(|text| !text.is_empty());
            review(Source::parse(text, git_ref)?, None)
        }
        "update" => {
            let name = text_arg(args, "name")?;
            let record = store::record(name)?
                .with_context(|| format!("{name} is not installed from a repository"))?;
            let mut source = record.source.clone();
            if let Some(table) =
                vendetta_base::install::config::table_in(store::SECTION, &path, name)?
            {
                source.git_ref = table
                    .get("ref")
                    .and_then(toml::Value::as_str)
                    .map(str::to_owned);
            }
            review(source, Some(name.to_owned()))
        }
        "install" => {
            let id = args["job"].as_u64().context("ui_invalid: job")?;
            let commit = text_arg(args, "commit")?.to_owned();
            let projects = names(fields, "projects");
            let (review, update) = {
                let mut jobs = JOBS.lock().unwrap();
                let job = jobs
                    .iter_mut()
                    .find(|job| job.id == id)
                    .context("It was discarded: fetch it again")?;
                match std::mem::replace(&mut job.state, State::Installing) {
                    State::Ready(review) if review.staged.commit == commit => {
                        (review, job.update_of.is_some())
                    }
                    State::Ready(review) => {
                        job.state = State::Ready(review);
                        bail!("It changed since you saw it: look again");
                    }
                    other => {
                        job.state = other;
                        bail!("It is not ready to install");
                    }
                }
            };
            let name = review.workflow.manifest.name.clone();
            let result = store::install(
                &review,
                Some(&commit),
                if update { None } else { projects },
                &path,
            );
            match result {
                Ok(_) => {
                    JOBS.lock().unwrap().retain(|job| job.id != id);
                    store::reload(&name, &path);
                    let verb = if update { "Updated" } else { "Installed" };
                    Ok(json!({"notice": format!("{verb} {name}")}))
                }
                Err(error) => {
                    set_state(id, State::Failed(format!("{error:#}")));
                    Err(error)
                }
            }
        }
        "discard" => {
            let id = args["job"].as_u64().context("ui_invalid: job")?;
            let mut jobs = JOBS.lock().unwrap();
            ensure!(
                !jobs
                    .iter()
                    .any(|job| job.id == id && matches!(job.state, State::Installing)),
                "It is installing"
            );
            jobs.retain(|job| job.id != id);
            Ok(json!({}))
        }
        "enable" => {
            let name = text_arg(args, "name")?;
            let on = args["on"].as_bool().context("ui_invalid: on")?;
            // On is the default, but not over a shared off.
            let shared = vendetta_base::settings::shared::Layers::read(&path)?.shared_has(&[
                "workflows",
                name,
                "enabled",
            ]);
            store::change(name, &path, |table| {
                table.enabled = if on {
                    shared.then_some(true)
                } else {
                    Some(false)
                };
                Ok(())
            })?;
            store::reload(name, &path);
            Ok(
                json!({"notice": if on { format!("{name} is on") } else { format!("{name} is off") }}),
            )
        }
        "add" => {
            let name = text_arg(args, "name")?;
            let part = Part::parse(text_arg(args, "part")?).context("ui_invalid: part")?;
            let text = fields["text"].as_str().unwrap_or_default().to_owned();
            ensure!(
                text.len() <= super::MAX_ADD,
                "At most {} bytes",
                super::MAX_ADD
            );
            store::change(name, &path, |table| {
                if text.trim().is_empty() {
                    table.add.remove(&part);
                } else {
                    table.add.insert(part, text.clone());
                }
                Ok(())
            })?;
            store::reload(name, &path);
            Ok(json!({"notice": format!("Saved your text for {name}")}))
        }
        "scope" => {
            let name = text_arg(args, "name")?;
            let roles = names(fields, "roles")
                .map(|roles| {
                    roles
                        .iter()
                        .map(|role| Role::parse(role).with_context(|| format!("No role {role}")))
                        .collect::<Result<Vec<_>>>()
                })
                .transpose()?;
            let order = match fields["order"]
                .as_str()
                .map(str::trim)
                .filter(|t| !t.is_empty())
            {
                Some(order) => order.parse::<i64>().context("Order is a whole number")?,
                None => 0,
            };
            let projects = names(fields, "projects");
            let skip = names(fields, "skip").unwrap_or_default();
            store::change(name, &path, |table| {
                table.projects = projects.clone();
                table.skip_projects = skip.clone();
                table.roles = roles.clone();
                table.order = order;
                Ok(())
            })?;
            store::reload(name, &path);
            Ok(json!({"notice": format!("Saved where {name} applies")}))
        }
        "remove" => {
            let name = text_arg(args, "name")?;
            store::remove(name, &path)?;
            super::resolve::refresh(name, None);
            Ok(json!({"notice": format!("Removed {name}")}))
        }
        _ => bail!("ui_unknown: no action {action}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_protocol::rpc::workflows::Scope;

    fn entry(name: &str) -> WorkflowEntry {
        WorkflowEntry {
            name: name.into(),
            version: "1.0.0".into(),
            description: "Reviewed changes".into(),
            source: "me/workflows/careful".into(),
            commit: Some("a".repeat(40)),
            enabled: true,
            scope: Scope {
                projects: Some(vec!["shop".into()]),
                ..Scope::default()
            },
            instructions: [(Part::Manager, "Review first.\n".to_owned())].into(),
            added: [(Part::Member, "Ask me first.".to_owned())].into(),
            ..WorkflowEntry::default()
        }
    }

    fn sample() -> Input {
        Input {
            installed: vec![entry("careful")],
            jobs: vec![
                JobView {
                    id: 2,
                    source: "me/workflows/new".into(),
                    update: false,
                    state: "ready",
                    error: None,
                    name: "new".into(),
                    version: "0.1.0".into(),
                    commit: "b".repeat(40),
                    files: vec![
                        ("vendetta-workflow.toml".into(), "name = \"new\"\n".into()),
                        ("manager.md".into(), "line\n".repeat(4000)),
                    ],
                    changes: Vec::new(),
                    declared: vec!["agent general, a manager".into()],
                },
                JobView {
                    id: 3,
                    source: "me/workflows/careful".into(),
                    update: true,
                    state: "ready",
                    error: None,
                    name: "careful".into(),
                    version: "1.1.0".into(),
                    commit: "c".repeat(40),
                    files: Vec::new(),
                    changes: vec![
                        "--- manager.md\n+++ manager.md\n-Review first.\n+Review twice.\n".into(),
                    ],
                    declared: Vec::new(),
                },
            ],
            applies: vec![Applies {
                project: "shop".into(),
                role: Role::Manager,
                workflows: vec!["careful".into()],
            }],
            index: Some(Ok(vec![Entry {
                name: "careful".into(),
                description: "Reviewed changes".into(),
                source: "me/workflows/careful".into(),
                tags: vec![],
            }])),
            index_location: "https://vendetta.sh/plugins.json".into(),
            layers: Default::default(),
        }
    }

    /// The page the web mock serves (`web/mock/workflows.ts`), as the worker
    /// builds it; `UPDATE_FIXTURES=1` writes it again.
    #[test]
    fn the_apps_fixture_is_current() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../web/mock/fixtures/workflows-page.json"
        );
        let built = serde_json::to_string_pretty(&page(&sample())).unwrap() + "\n";
        if vendetta_instance::var_os("UPDATE_FIXTURES").is_some() {
            std::fs::write(path, &built).unwrap();
        }
        assert_eq!(
            std::fs::read_to_string(path).unwrap_or_default(),
            built,
            "{path} is stale: run UPDATE_FIXTURES=1 cargo nextest run -p vendetta workflows::page"
        );
    }

    #[test]
    fn the_page_shows_installed_workflows_their_text_what_waits_and_the_index() {
        let page = page(&sample());
        vendetta_plugins::ui::set_page(u64::MAX - 9, "workflows-page-test", &page)
            .expect("the page passes");
        let nodes = &page["nodes"];
        let install = &nodes["job:2"]["actions"][0];
        assert_eq!(install["label"], "Install");
        assert_eq!(install["on"]["args"]["commit"], "b".repeat(40));
        assert_eq!(install["ask"]["fields"][0]["id"], "projects");
        // The whole text, in pieces a node holds.
        let pieces: String = (0..)
            .map_while(|piece| nodes[format!("job:2:file:1:{piece}")]["text"].as_str())
            .collect();
        assert_eq!(pieces, "line\n".repeat(4000));
        assert_eq!(
            nodes["job:2:declared:0"]["text"],
            "agent general, a manager"
        );
        assert_eq!(nodes["job:3"]["actions"][0]["label"], "Update");
        assert!(
            nodes["job:3:change:0:0"]["text"]
                .as_str()
                .unwrap()
                .contains("+Review twice.")
        );
        let row = &nodes["installed:careful"];
        assert_eq!(row["value"], true);
        assert_eq!(row["on"]["args"]["on"], false);
        assert!(row["detail"].as_str().unwrap().contains("shop"));
        let scope = &row["actions"][0]["ask"]["fields"];
        assert_eq!(scope[0]["value"], "shop");
        assert_eq!(
            nodes["installed:careful:manager"]["detail"],
            "Only the workflow's text"
        );
        assert_eq!(
            nodes["installed:careful:manager:text:0"]["text"],
            "Review first.\n"
        );
        let member = &nodes["installed:careful:member"];
        assert_eq!(member["status"], "Your text");
        let field = &member["actions"][0]["ask"]["fields"][0];
        assert_eq!(
            (field["kind"].as_str(), field["value"].as_str()),
            (Some("multiline"), Some("Ask me first."))
        );
        assert_eq!(nodes["applies:shop:manager"]["detail"], "careful");
        assert_eq!(nodes["index:careful"]["status"], "Installed");
        assert_eq!(
            nodes["root"]["children"],
            json!([
                "header",
                "jobs:2",
                "jobs:3",
                "installed",
                "applies",
                "index"
            ])
        );
    }

    #[test]
    fn nothing_installed_says_so() {
        let page = page(&Input {
            installed: Vec::new(),
            jobs: Vec::new(),
            applies: Vec::new(),
            index: Some(Err("offline".into())),
            index_location: "x".into(),
            layers: Default::default(),
        });
        vendetta_plugins::ui::set_page(u64::MAX - 10, "workflows-page-test-2", &page)
            .expect("the page passes");
        assert_eq!(page["nodes"]["header"]["subtitle"], "None installed");
        assert_eq!(
            page["nodes"]["root"]["children"],
            json!(["header", "installed", "index"])
        );
    }

    #[test]
    fn long_text_is_cut_in_pieces_a_node_holds() {
        let text = format!("{}\n{}", "a".repeat(CHUNK + 5), "b\n".repeat(10));
        let pieces = chunks(&text);
        assert!(pieces.iter().all(|piece| piece.len() <= CHUNK));
        assert_eq!(pieces.concat(), text);
    }
}
