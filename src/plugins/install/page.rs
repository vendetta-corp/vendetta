//! Settings' Plugins page (docs/dev/plugin-ui-settings.md), which the worker
//! publishes as plugin `vendetta` and answers itself, the owner's alone:
//! installed plugins (on or off, Update, Remove), what waits for the owner's
//! confirmation (fetched, with what it asks for), and the public index's
//! plugins to review. Fetching and building run in a thread of their own,
//! each command bounded; the page shows where each stands as the worker's
//! UI is built again (`people::connections::start`).

use super::{Record, Reviewed, index::Entry, source::Source};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value, json};
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

pub const PAGE: &str = "plugins";
/// Where a fleet install is confirmed: a worker's page shows its row too, and
/// its Install is refused there with this.
const CONFIRM_THERE: &str = "Confirm it in the app paired with your coordinator.";
/// How long a read index is kept.
const INDEX_FOR: Duration = Duration::from_secs(10 * 60);
/// Reviews and installs kept at once.
const MAX_JOBS: usize = 8;

enum State {
    Fetching,
    Ready(Box<Reviewed>),
    Installing,
    Failed(String),
}

struct Job {
    id: u64,
    source: Source,
    /// The installed plugin it updates.
    update_of: Option<Record>,
    state: State,
    /// What it asks for, as shown.
    asks: Vec<String>,
    title: String,
    commit: String,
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

/// What one job shows.
pub struct JobView {
    pub id: u64,
    pub title: String,
    pub source: String,
    pub state: &'static str,
    pub error: Option<String>,
    pub asks: Vec<String>,
    pub commit: String,
    pub update: bool,
}

/// One of Vendetta's own plugin groups.
pub struct OwnView {
    pub name: String,
    pub label: String,
    pub installed: bool,
    /// Building or removing it now; why it failed last.
    pub busy: bool,
    pub error: Option<String>,
}

vendetta_instance::instance_local! {
    /// Vendetta's own groups being built or removed, and the last failure of each.
    static OWN: Mutex<Vec<(String, Option<String>)>> = Mutex::new(Vec::new());
}

/// What the page is built from.
pub struct Input {
    /// Vendetta's own plugin groups, but the core.
    pub own: Vec<OwnView>,
    pub installed: Vec<(Record, bool)>,
    pub jobs: Vec<JobView>,
    pub index: Option<Result<Vec<Entry>, String>>,
    pub index_location: String,
    /// The config's layers, for where each switch's value comes from.
    pub layers: vendetta_base::settings::shared::Layers,
    /// Plugins the config turns on that this worker lacks (`auto`).
    pub wanted: Vec<super::auto::WantView>,
    /// The coordinator's installs waiting for the owner or still going.
    pub fleet: Vec<vendetta_protocol::rpc::coordinator::FleetInstall>,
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
        .name("plugin-index".into())
        .spawn(|| {
            let read = super::index::load(&super::index::location())
                .map(|listing| listing.plugins)
                .map_err(|e| format!("{e:#}"));
            *INDEX.lock().unwrap() = Some((Instant::now(), read));
            *LOADING.lock().unwrap() = false;
        });
}

fn config_path() -> std::path::PathBuf {
    vendetta_people::secrets::config_path()
}

/// The Settings row and the page, on the admin's worker.
pub fn published() -> Option<(Value, (String, Value))> {
    if vendetta_base::settings::person::is_person() {
        return None;
    }
    let config = config_path();
    let installed = super::list()
        .into_iter()
        .map(|record| {
            let on = super::enabled(&record.name, &config);
            (record, on)
        })
        .collect();
    let jobs = JOBS
        .lock()
        .unwrap()
        .iter()
        .map(|job| {
            let (state, error) = match &job.state {
                State::Fetching => ("fetching", None),
                State::Ready(_) => ("ready", None),
                State::Installing => ("installing", None),
                State::Failed(why) => ("failed", Some(why.clone())),
            };
            JobView {
                id: job.id,
                title: job.title.clone(),
                source: job.source.text.clone(),
                state,
                error,
                asks: job.asks.clone(),
                commit: job.commit.clone(),
                update: job.update_of.is_some(),
            }
        })
        .collect();
    let index = INDEX.lock().unwrap().as_ref().map(|(_, read)| read.clone());
    let own_state = OWN.lock().unwrap();
    let own = super::first_party::groups()
        .into_iter()
        .filter(|group| group.default != "always")
        .map(|group| {
            let state = own_state.iter().find(|(name, _)| *name == group.name);
            OwnView {
                installed: super::first_party::installed(&group),
                busy: state.is_some_and(|(_, error)| error.is_none()),
                error: state.and_then(|(_, error)| error.clone()),
                name: group.name,
                label: group.label,
            }
        })
        .collect();
    drop(own_state);
    let input = Input {
        own,
        installed,
        jobs,
        index,
        index_location: super::index::location(),
        layers: vendetta_base::settings::shared::Layers::read(&config).unwrap_or_default(),
        wanted: super::auto::views(),
        fleet: super::auto::fleet(),
    };
    Some((contribution(), (PAGE.to_owned(), page(&input))))
}

pub fn contribution() -> Value {
    json!({"id": PAGE, "slot": "settings", "label": "Plugins",
        "icon": {"symbol": "box"}, "order": 30, "modes": ["advanced"], "on": {"page": PAGE}})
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

/// What a plugin asks for, as one line of an ask.
fn asks_line(asks: &[String]) -> String {
    clip(&asks.join("; "), 360)
}

fn short(commit: &str) -> &str {
    &commit[..commit.len().min(12)]
}

/// The page for `input`.
pub fn page(input: &Input) -> Value {
    let mut nodes = Map::new();
    let mut add = |key: String, node: Value| {
        nodes.insert(key.clone(), node);
        key
    };
    let on = input.installed.iter().filter(|(_, on)| *on).count();
    let subtitle = match input.installed.len() {
        0 => "None installed".to_owned(),
        count => format!("{count} installed, {on} on"),
    };
    let mut top = vec![add(
        "header".into(),
        json!({"kind": "header", "title": "Plugins", "subtitle": subtitle}),
    )];
    // For every worker: the coordinator's installs.
    if !input.fleet.is_empty() {
        let rows: Vec<String> = input
            .fleet
            .iter()
            .map(|entry| add(format!("fleet:{}", entry.id), fleet_row(entry)))
            .collect();
        top.push(add(
            "fleet".into(),
            json!({"kind": "section", "title": "For all your workers", "children": rows}),
        ));
    }
    // Waiting for the owner.
    if !input.jobs.is_empty() || !input.wanted.is_empty() {
        let mut rows = Vec::new();
        for want in &input.wanted {
            rows.push(add(format!("want:{}", want.name), want_row(want)));
        }
        for job in &input.jobs {
            let (status, tone) = match job.state {
                "fetching" => ("Fetching", "muted"),
                "ready" => ("Waiting for you", "ask"),
                "installing" => ("Installing", "muted"),
                _ => ("Failed", "alarm"),
            };
            let detail = match &job.error {
                Some(error) => error.clone(),
                None if job.asks.is_empty() => job.source.clone(),
                None => job.asks.join(" · "),
            };
            let mut row = json!({"kind": "toggle_row", "title": clip(&job.title, 120),
                "status": status, "tone": tone, "detail": clip(&detail, 600)});
            let discard = json!({"label": "Discard",
                "on": {"action": "discard", "args": {"job": job.id}}});
            if job.state == "ready" {
                let verb = if job.update { "Update" } else { "Install" };
                let after = if job.update {
                    "Your settings stay; it restarts if it is on."
                } else {
                    "It stays off until you turn it on."
                };
                let on =
                    json!({"action": "install", "args": {"job": job.id, "commit": job.commit}});
                row["actions"] = json!([
                    {"label": verb, "on": on,
                     "ask": {"title": clip(&format!("{verb} {}?", job.title), 120),
                             "text": format!("It asks for: {}", asks_line(&job.asks)),
                             "note": clip(&format!("From {} at {}. {after}", job.source, short(&job.commit)), 400),
                             "choices": [{"label": verb, "style": "primary", "on": on}]}},
                    discard]);
            } else if job.state != "installing" && job.state != "fetching" {
                row["actions"] = json!([discard]);
            }
            rows.push(add(format!("job:{}", job.id), row));
        }
        top.push(add(
            "jobs".into(),
            json!({"kind": "section", "title": "To confirm", "children": rows}),
        ));
    }
    // Vendetta's own.
    let mut rows = Vec::new();
    for own in &input.own {
        let mut row = json!({"kind": "toggle_row", "title": own.name, "detail": own.label});
        if own.busy {
            row["status"] = json!("Working");
            row["tone"] = json!("muted");
        } else if own.installed {
            row["status"] = json!("Installed");
            row["tone"] = json!("ok");
            let remove = json!({"action": "remove_own", "args": {"name": own.name}});
            row["actions"] = json!([{"label": "Remove", "on": remove,
                "ask": {"title": format!("Remove {}?", own.name),
                        "text": "Its binaries are removed; its settings stay in your config.",
                        "choices": [{"label": "Remove", "style": "destructive", "on": remove}]}}]);
        } else {
            let install = json!({"action": "install_own", "args": {"name": own.name}});
            row["actions"] = json!([{"label": "Install", "on": install,
                "ask": {"title": format!("Install {}?", own.name),
                        "text": "It is built from the checkout Vendetta was installed from, at the same commit. This can take a few minutes.",
                        "choices": [{"label": "Install", "style": "primary", "on": install}]}}]);
            if let Some(error) = &own.error {
                row["status"] = json!("Failed");
                row["tone"] = json!("alarm");
                row["detail"] = json!(clip(&format!("{} · {error}", own.label), 600));
            }
        }
        rows.push(add(format!("own:{}", own.name), row));
    }
    if !rows.is_empty() {
        top.push(add(
            "own".into(),
            json!({"kind": "section", "title": "Vendetta's own", "children": rows}),
        ));
    }
    // Installed.
    let mut rows = Vec::new();
    for (record, enabled) in &input.installed {
        let detail = format!(
            "{} · {} at {} · {}",
            record.version,
            record.source.text,
            record.short_commit(),
            record.description
        );
        let mut row = json!({"kind": "toggle_row", "title": record.name, "detail": detail,
            "value": enabled,
            "on": {"action": "enable", "args": {"name": record.name, "on": !enabled}},
            "actions": [
                {"label": "Update", "on": {"action": "update", "args": {"name": record.name}}},
                {"label": "Remove", "on": {"action": "remove", "args": {"name": record.name}},
                 "ask": {"title": format!("Remove {}?", record.name),
                         "text": "Its table leaves your config and its folder is deleted.",
                         "choices": [{"label": "Remove", "style": "destructive",
                                      "on": {"action": "remove", "args": {"name": record.name}}}]}}]});
        if !enabled {
            let turn_on = json!({"action": "enable", "args": {"name": record.name, "on": true}});
            row["ask"] = json!({"title": format!("Turn on {}?", record.name),
                "text": format!("It runs as you, with: {}", asks_line(&record.asks)),
                "choices": [{"label": "Turn on", "style": "primary", "on": turn_on}]});
        }
        vendetta_base::settings::edit::mark(
            &mut row,
            &input.layers,
            &format!("plugins.{}.enabled", record.name),
        );
        rows.push(add(format!("installed:{}", record.name), row));
    }
    if rows.is_empty() {
        rows.push(add(
            "installed:empty".into(),
            json!({"kind": "empty", "title": "No plugins installed",
                   "text": "Review one below, or install one from its repository."}),
        ));
    }
    rows.push(add(
        "installed:add".into(),
        json!({"kind": "button", "label": "Install from a repository", "icon": "plus",
            "style": "secondary", "on": {"action": "review", "args": {}},
            "ask": {"title": "Install from a repository",
                    "text": "Vendetta fetches it and shows what it asks for before anything runs.",
                    "fields": [{"id": "source", "label": "Repository",
                                "placeholder": "owner/repo or git.example.com/owner/repo"}],
                    "choices": [{"label": "Fetch", "style": "primary",
                                 "on": {"action": "review", "args": {}}}]}}),
    ));
    top.push(add(
        "installed".into(),
        json!({"kind": "section", "title": "Installed", "children": rows}),
    ));
    // The index.
    let mut rows = Vec::new();
    match &input.index {
        None => rows.push(add(
            "index:loading".into(),
            json!({"kind": "empty", "title": "Reading the plugin index"}),
        )),
        Some(Err(error)) => rows.push(add(
            "index:error".into(),
            json!({"kind": "notice", "tone": "alarm", "text": format!("The plugin index: {error}")}),
        )),
        Some(Ok(entries)) => {
            for entry in entries {
                let installed = input
                    .installed
                    .iter()
                    .any(|(record, _)| record.name == entry.name);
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
                    json!({"kind": "empty", "title": "The index lists no plugins yet"}),
                ));
            }
        }
    }
    rows.push(add(
        "index:note".into(),
        json!({"kind": "text", "style": "caption",
               "text": format!("From {}. Plugins run as you: install only those you trust.", input.index_location)}),
    ));
    top.push(add(
        "index".into(),
        json!({"kind": "section", "title": "Available", "children": rows}),
    ));
    add(
        "root".into(),
        json!({"kind": "stack", "axis": "column", "children": top}),
    );
    json!({"page": PAGE, "version": 1, "title": "Plugins", "root": "root", "nodes": nodes})
}

/// What one worker of a fleet install will do, in a few words.
fn worker_does(state: &vendetta_protocol::rpc::coordinator::InstallState) -> String {
    use vendetta_protocol::rpc::coordinator::InstallState;
    match state {
        InstallState::NeedsConfirm => "installs it".into(),
        InstallState::Installing => "installing".into(),
        InstallState::Installed => "installed".into(),
        InstallState::Failed { reason } => format!("can't: {reason}"),
        InstallState::Keeps { source } => format!("keeps its own copy from {source}"),
    }
}

/// A fleet install's row: each target worker and what it will do, and, while
/// the owner has not confirmed it, Install for every worker, now and later.
fn fleet_row(entry: &vendetta_protocol::rpc::coordinator::FleetInstall) -> Value {
    use vendetta_protocol::rpc::coordinator::InstallState;
    let workers: Vec<String> = entry
        .workers
        .iter()
        .map(|worker| format!("{}: {}", worker.name, worker_does(&worker.state)))
        .collect();
    let failed = entry
        .workers
        .iter()
        .filter(|worker| matches!(worker.state, InstallState::Failed { .. }))
        .count();
    let (status, tone) = if !entry.confirmed && !entry.commit.is_empty() {
        (CONFIRM_THERE, "ask")
    } else if failed > 0 {
        ("Failed", "alarm")
    } else {
        ("Installing", "muted")
    };
    let mut row = json!({"kind": "toggle_row", "title": clip(&entry.plugin, 120),
        "status": status, "tone": tone, "detail": clip(&workers.join(" · "), 600)});
    if status == CONFIRM_THERE {
        // Those that will install it; the rest say why not in the note.
        let names: Vec<&str> = entry
            .workers
            .iter()
            .filter(|worker| {
                matches!(
                    worker.state,
                    InstallState::NeedsConfirm | InstallState::Installing
                )
            })
            .map(|worker| worker.name.as_str())
            .collect();
        let on = json!({"action": "fleet_install", "args": {"id": entry.id,
            "plugin": entry.plugin, "source": entry.source, "commit": entry.commit}});
        let at = if entry.source == super::auto::SHIPPED {
            "Built with each worker's own Vendetta".to_owned()
        } else {
            format!("From {} at {}", entry.source, short(&entry.commit))
        };
        row["actions"] = json!([{"label": "Install", "on": on,
            "ask": {"title": clip(&format!("Install {} on {}?", entry.plugin, and_list(&names)), 120),
                    "text": format!("It asks for: {}", asks_line(&entry.asks)),
                    "note": clip(&format!("{at}. {}. Workers that turn it on later install it too.",
                                          workers.join("; ")), 600),
                    "choices": [{"label": "Install", "style": "primary", "on": on}]}}]);
    }
    row
}

/// `a`, `a and b`, `a, b, and c`.
fn and_list(names: &[&str]) -> String {
    match names {
        [] => "your workers".into(),
        [one] => (*one).to_owned(),
        [first, second] => format!("{first} and {second}"),
        [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
    }
}

/// A plugin the config turns on and this worker lacks: being read, waiting
/// for the owner (Install), installing, or failed (Retry).
fn want_row(want: &super::auto::WantView) -> Value {
    let (status, tone) = match want.state {
        "reading" => ("Fetching", "muted"),
        "ready" => ("Waiting for you", "ask"),
        "installing" => ("Installing", "muted"),
        _ => ("Failed", "alarm"),
    };
    let detail = match &want.error {
        Some(error) => error.clone(),
        None if want.asks.is_empty() => want.source.clone(),
        None => want.asks.join(" · "),
    };
    let mut row = json!({"kind": "toggle_row", "title": clip(&want.name, 120),
        "status": status, "tone": tone, "detail": clip(&detail, 600)});
    match want.state {
        "ready" => {
            let on = json!({"action": "install_wanted",
                "args": {"name": want.name, "commit": want.commit}});
            row["actions"] = json!([{"label": "Install", "on": on,
                "ask": {"title": clip(&format!("Install {}?", want.name), 120),
                        "text": format!("It asks for: {}", asks_line(&want.asks)),
                        "note": clip(&format!("From {} at {}. Your config turns it on.",
                                              want.source, short(&want.commit)), 400),
                        "choices": [{"label": "Install", "style": "primary", "on": on}]}}]);
        }
        "failed" => {
            row["actions"] = json!([{"label": "Retry",
                "on": {"action": "retry", "args": {"name": want.name}}}]);
        }
        _ => {}
    }
    row
}

fn next_id() -> u64 {
    let mut next = NEXT.lock().unwrap();
    let id = *next;
    *next += 1;
    id
}

fn set_state(id: u64, state: State, asks: Vec<String>, title: Option<String>, commit: String) {
    let mut jobs = JOBS.lock().unwrap();
    if let Some(job) = jobs.iter_mut().find(|job| job.id == id) {
        if let Some(title) = title {
            job.title = title;
        }
        if !asks.is_empty() {
            job.asks = asks;
        }
        if !commit.is_empty() {
            job.commit = commit;
        }
        job.state = state;
    }
}

/// Starts fetching `source` for the owner to review.
fn review(source: Source, update_of: Option<Record>) -> Result<Value> {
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
            title: update_of
                .as_ref()
                .map_or_else(|| source.text.clone(), |record| record.name.clone()),
            source: source.clone(),
            update_of,
            state: State::Fetching,
            asks: Vec::new(),
            commit: String::new(),
        });
    }
    let notice = json!({"notice": format!("Fetching {}", source.text)});
    vendetta_instance::Builder::new()
        .name("plugin-review".into())
        .spawn(move || {
            let before = JOBS
                .lock()
                .unwrap()
                .iter()
                .find(|job| job.id == id)
                .and_then(|job| job.update_of.clone());
            let read = super::review(&source, true).and_then(|reviewed| {
                if let Some(before) = &before {
                    ensure!(
                        reviewed.manifest.name == before.name,
                        "Its repository now names {}: remove {} and install that",
                        reviewed.manifest.name,
                        before.name
                    );
                    ensure!(
                        reviewed.commit != before.commit,
                        "Up to date at {}",
                        before.short_commit()
                    );
                }
                Ok(reviewed)
            });
            match read {
                Ok(reviewed) => {
                    let asks = reviewed.asks_against(before.as_ref());
                    let title = format!("{} {}", reviewed.manifest.name, reviewed.manifest.version);
                    let commit = reviewed.commit.clone();
                    set_state(
                        id,
                        State::Ready(Box::new(reviewed)),
                        asks,
                        Some(title),
                        commit,
                    );
                }
                Err(error) => set_state(
                    id,
                    State::Failed(format!("{error:#}")),
                    Vec::new(),
                    None,
                    String::new(),
                ),
            }
        })?;
    Ok(notice)
}

fn text_arg<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args[key]
        .as_str()
        .filter(|text| !text.is_empty())
        .with_context(|| format!("ui_invalid: {key}"))
}

/// Runs the owner's `action` on the page.
pub fn act(action: &str, args: &Value, fields: &Value) -> Result<Value> {
    if let Some(done) = vendetta_base::settings::edit::act(action, args, &config_path()) {
        return done;
    }
    match action {
        "review" => {
            let text = args["source"]
                .as_str()
                .or_else(|| fields["source"].as_str())
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .context("Name the plugin's repository")?;
            review(Source::parse(text, None)?, None)
        }
        "update" => {
            let name = text_arg(args, "name")?;
            let record =
                super::record(name)?.with_context(|| format!("{name} is not installed"))?;
            review(record.source.clone(), Some(record))
        }
        "install" => {
            let id = args["job"].as_u64().context("ui_invalid: job")?;
            let commit = text_arg(args, "commit")?;
            let reviewed = {
                let mut jobs = JOBS.lock().unwrap();
                let job = jobs
                    .iter_mut()
                    .find(|job| job.id == id)
                    .context("It was discarded: fetch it again")?;
                ensure!(
                    job.commit == commit,
                    "It changed since you saw it: look again"
                );
                match std::mem::replace(&mut job.state, State::Installing) {
                    State::Ready(reviewed) => reviewed,
                    other => {
                        job.state = other;
                        bail!("It is not ready to install");
                    }
                }
            };
            let name = reviewed.manifest.name.clone();
            vendetta_instance::Builder::new()
                .name("plugin-install".into())
                .spawn(
                    move || match super::install(*reviewed, &config_path(), true) {
                        Ok(_) => JOBS.lock().unwrap().retain(|job| job.id != id),
                        Err(error) => set_state(
                            id,
                            State::Failed(format!("{error:#}")),
                            Vec::new(),
                            None,
                            String::new(),
                        ),
                    },
                )?;
            Ok(json!({"notice": format!("Installing {name}")}))
        }
        "install_wanted" => {
            let name = text_arg(args, "name")?;
            super::auto::confirm_here(name, text_arg(args, "commit")?)?;
            Ok(json!({"notice": format!("Installing {name}")}))
        }
        "retry" => {
            let name = text_arg(args, "name")?;
            super::auto::retry(name)?;
            Ok(json!({"notice": format!("Fetching {name} again")}))
        }
        // The coordinator's app confirms these (`settings::edit::for_coordinator`).
        "fleet_install" => bail!("{CONFIRM_THERE}"),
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
            super::enable(name, on, &config_path())?;
            Ok(
                json!({"notice": if on { format!("{name} is on") } else { format!("{name} is off") }}),
            )
        }
        "remove" => {
            let name = text_arg(args, "name")?;
            super::remove(name, &config_path())?;
            Ok(json!({"notice": format!("Removed {name}")}))
        }
        "install_own" | "remove_own" => {
            let name = text_arg(args, "name")?.to_owned();
            let install = action == "install_own";
            let groups = if install {
                super::first_party::resolve(std::slice::from_ref(&name))?.0
            } else {
                super::first_party::to_remove(std::slice::from_ref(&name))?
            };
            let source = if install {
                Some(super::first_party::plan(std::slice::from_ref(&name))?.2)
            } else {
                None
            };
            {
                let mut own = OWN.lock().unwrap();
                ensure!(
                    !own.iter()
                        .any(|(busy, error)| error.is_none()
                            && groups.iter().any(|g| &g.name == busy)),
                    "It is being changed already"
                );
                own.retain(|(busy, _)| !groups.iter().any(|g| &g.name == busy));
                own.extend(groups.iter().map(|g| (g.name.clone(), None)));
            }
            vendetta_instance::Builder::new()
                .name("plugin-own".into())
                .spawn(move || {
                    let result = match &source {
                        Some(source) => {
                            let wanted: Vec<_> = groups
                                .iter()
                                .filter(|g| !super::first_party::installed(g))
                                .cloned()
                                .collect();
                            super::first_party::install(&wanted, source, true).map(|_| ())
                        }
                        None => super::first_party::remove(&groups).map(|_| ()),
                    };
                    let mut own = OWN.lock().unwrap();
                    own.retain(|(busy, _)| !groups.iter().any(|g| &g.name == busy));
                    if let Err(error) = result {
                        own.push((groups[0].name.clone(), Some(format!("{error:#}"))));
                    }
                })?;
            let verb = if install { "Installing" } else { "Removing" };
            Ok(json!({"notice": format!("{verb} {name}")}))
        }
        _ => bail!("ui_unknown: no action {action}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(name: &str) -> Record {
        Record {
            name: name.into(),
            version: "1.0".into(),
            description: "Your notes".into(),
            source: Source::parse("me/notes", None).unwrap(),
            commit: "a".repeat(40),
            installed_ms: 0,
            asks: vec!["Runs `./notes` as you".into(), "Serves: notes".into()],
            checkout: "/data/notes/aaaa".into(),
            shared: Vec::new(),
        }
    }

    /// The page the apps' mocks serve (`web/mock/plugins.ts`, iOS's
    /// `MockPlugins`), on a joined worker: the fleet's installs, what this
    /// worker's config turns on, a review waiting, and installed plugins whose
    /// switch comes from the coordinator or is set here over it.
    fn apps_sample() -> Input {
        use vendetta_protocol::rpc::coordinator::{FleetInstall, FleetInstallWorker, InstallState};
        let worker = |name: &str, state: InstallState| FleetInstallWorker {
            id: format!("{name}-id"),
            name: name.into(),
            state,
        };
        let want =
            |name: &str, state: &'static str, error: Option<&str>| super::super::auto::WantView {
                name: name.into(),
                source: format!("me/{name}"),
                commit: "c".repeat(40),
                asks: vec![format!("Runs `./{name}` as you")],
                state,
                error: error.map(str::to_owned),
            };
        let mut pager = record("pager");
        pager.description = "Pages you".into();
        pager.source = Source::parse("me/pager", None).unwrap();
        Input {
            own: Vec::new(),
            installed: vec![(record("notes"), true), (pager, false)],
            jobs: vec![JobView {
                id: 3,
                title: "digest 0.2".into(),
                source: "me/digest".into(),
                state: "ready",
                error: None,
                asks: vec!["Runs `./digest` as you".into()],
                commit: "b".repeat(40),
                update: false,
            }],
            index: Some(Ok(vec![Entry {
                name: "notes".into(),
                description: "Your notes".into(),
                source: "me/notes".into(),
                tags: vec![],
            }])),
            index_location: "https://vendetta.sh/plugins.json".into(),
            layers: vendetta_base::settings::shared::Layers {
                own: toml::from_str(
                    "[coordinator]\nurl = 'https://c.example'\n[plugins.pager]\nenabled = false\n",
                )
                .unwrap(),
                shared: Some(
                    toml::from_str(
                        "[plugins.notes]\nenabled = true\n[plugins.pager]\nenabled = true\n",
                    )
                    .unwrap(),
                ),
            },
            wanted: vec![
                want("alert-log", "ready", None),
                want("radio", "failed", Some("mac: no macOS build")),
            ],
            fleet: vec![
                FleetInstall {
                    id: 4,
                    plugin: "alert-log".into(),
                    source: "me/alert-log".into(),
                    commit: "c".repeat(40),
                    asks: vec!["Runs `./alert-log` as you".into(), "Serves: alerts".into()],
                    confirmed: false,
                    workers: vec![
                        worker("a", InstallState::NeedsConfirm),
                        worker("b", InstallState::NeedsConfirm),
                        worker(
                            "mac",
                            InstallState::Failed {
                                reason: "no macOS build".into(),
                            },
                        ),
                    ],
                },
                FleetInstall {
                    id: 5,
                    plugin: "radio".into(),
                    source: "me/radio".into(),
                    commit: "d".repeat(40),
                    asks: vec!["Runs `./radio` as you".into()],
                    confirmed: true,
                    workers: vec![
                        worker("a", InstallState::Installed),
                        worker("b", InstallState::Installing),
                    ],
                },
            ],
        }
    }

    /// `web/mock/fixtures/plugins-page.json` and iOS's `MockPluginsPage.swift`
    /// are the page the worker builds; `UPDATE_FIXTURES=1` writes them again.
    #[test]
    fn the_apps_fixture_is_current() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/");
        let page = page(&apps_sample());
        vendetta_plugins::ui::set_page(u64::MAX - 10, "plugins-page-fixture", &page)
            .expect("the page passes");
        let json = serde_json::to_string_pretty(&page).unwrap() + "\n";
        let swift = format!(
            "// Generated by src/plugins/install/page.rs `the_apps_fixture_is_current`; do not edit.\n\
             // The worker's Settings → Plugins page on a joined worker, as `MockPlugins` serves it.\n\n\
             #if DEBUG\n\nenum MockPluginsPage {{\n    static let json = #\"\"\"\n{json}\"\"\"#\n}}\n\n#endif\n"
        );
        for (file, built) in [
            ("web/mock/fixtures/plugins-page.json", &json),
            ("ios/App/Sources/Model/MockPluginsPage.swift", &swift),
        ] {
            let path = format!("{root}{file}");
            if vendetta_instance::var_os("UPDATE_FIXTURES").is_some() {
                std::fs::write(&path, built).unwrap();
            }
            assert_eq!(
                &std::fs::read_to_string(&path).unwrap_or_default(),
                built,
                "{file} is stale: run UPDATE_FIXTURES=1 cargo nextest run -p vendetta plugins::install::page"
            );
        }
    }

    #[test]
    fn the_page_shows_installed_plugins_what_waits_and_the_index() {
        let input = Input {
            own: Vec::new(),
            installed: vec![(record("notes"), false)],
            jobs: vec![JobView {
                id: 3,
                title: "pager 0.2".into(),
                source: "me/pager".into(),
                state: "ready",
                error: None,
                asks: vec!["Runs `./pager` as you".into(), "Role exposes: x".into()],
                commit: "b".repeat(40),
                update: false,
            }],
            index: Some(Ok(vec![
                Entry {
                    name: "notes".into(),
                    description: "Your notes".into(),
                    source: "me/notes".into(),
                    tags: vec![],
                },
                Entry {
                    name: "pager".into(),
                    description: "Pages you".into(),
                    source: "me/pager".into(),
                    tags: vec!["alerts".into()],
                },
            ])),
            index_location: "https://vendetta.sh/plugins.json".into(),
            layers: Default::default(),
            wanted: Vec::new(),
            fleet: Vec::new(),
        };
        let page = page(&input);
        // The kit takes it as the worker publishes it.
        vendetta_plugins::ui::set_page(u64::MAX - 7, "plugins-page-test", &page)
            .expect("the page passes");
        let nodes = &page["nodes"];
        let installed = &nodes["installed:notes"];
        assert_eq!(installed["value"], false);
        assert_eq!(installed["on"]["args"]["on"], true);
        assert!(
            installed["ask"]["text"]
                .as_str()
                .unwrap()
                .contains("Serves: notes")
        );
        let job = &nodes["job:3"];
        assert_eq!(job["status"], "Waiting for you");
        let install = &job["actions"][0];
        assert_eq!(install["label"], "Install");
        assert_eq!(install["on"]["args"]["commit"], "b".repeat(40));
        assert!(
            install["ask"]["text"]
                .as_str()
                .unwrap()
                .contains("Role exposes")
        );
        assert_eq!(nodes["index:notes"]["status"], "Installed");
        assert_eq!(
            nodes["index:pager"]["actions"][0]["on"]["args"]["source"],
            "me/pager"
        );
        assert_eq!(
            nodes["root"]["children"],
            json!(["header", "jobs", "installed", "index"])
        );
    }

    #[test]
    fn a_failed_index_and_nothing_installed_say_so() {
        let page = page(&Input {
            own: Vec::new(),
            installed: vec![],
            jobs: vec![],
            index: Some(Err("offline".into())),
            index_location: "x".into(),
            layers: Default::default(),
            wanted: Vec::new(),
            fleet: Vec::new(),
        });
        vendetta_plugins::ui::set_page(u64::MAX - 8, "plugins-page-test-2", &page)
            .expect("the page passes");
        assert_eq!(page["nodes"]["header"]["subtitle"], "None installed");
        assert!(
            page["nodes"]["index:error"]["text"]
                .as_str()
                .unwrap()
                .contains("offline")
        );
        assert_eq!(
            page["nodes"]["root"]["children"],
            json!(["header", "installed", "index"])
        );
    }

    #[test]
    fn vendettas_own_plugins_show_installed_or_an_install() {
        let own = |name: &str, installed: bool, busy: bool, error: Option<&str>| OwnView {
            name: name.into(),
            label: format!("{name} label"),
            installed,
            busy,
            error: error.map(str::to_owned),
        };
        let page = page(&Input {
            own: vec![
                own("telegram", true, false, None),
                own("discord", false, false, None),
                own("hud", false, true, None),
                own("tailscale", false, false, Some("no checkout")),
            ],
            installed: Vec::new(),
            jobs: Vec::new(),
            index: Some(Ok(Vec::new())),
            index_location: "index".into(),
            layers: Default::default(),
            wanted: Vec::new(),
            fleet: Vec::new(),
        });
        let node = |key: &str| page["nodes"][key].clone();
        assert_eq!(node("own")["title"], "Vendetta's own");
        assert_eq!(node("own:telegram")["status"], "Installed");
        assert_eq!(
            node("own:telegram")["actions"][0]["on"]["action"],
            "remove_own"
        );
        assert_eq!(
            node("own:discord")["actions"][0]["on"]["action"],
            "install_own"
        );
        assert_eq!(
            node("own:discord")["actions"][0]["on"]["args"]["name"],
            "discord"
        );
        assert_eq!(node("own:hud")["status"], "Working");
        assert!(node("own:hud")["actions"].is_null());
        assert_eq!(node("own:tailscale")["status"], "Failed");
        assert!(
            node("own:tailscale")["detail"]
                .as_str()
                .unwrap()
                .contains("no checkout")
        );
    }

    #[test]
    fn fleet_installs_and_plugins_the_config_turns_on_wait_for_the_owner() {
        use vendetta_protocol::rpc::coordinator::{FleetInstall, FleetInstallWorker, InstallState};
        let worker = |name: &str, state: InstallState| FleetInstallWorker {
            id: format!("{name}-id"),
            name: name.into(),
            state,
        };
        let want =
            |name: &str, state: &'static str, error: Option<&str>| super::super::auto::WantView {
                name: name.into(),
                source: "me/notes".into(),
                commit: "c".repeat(40),
                asks: vec!["Runs `./notes` as you".into()],
                state,
                error: error.map(str::to_owned),
            };
        let page = page(&Input {
            own: Vec::new(),
            installed: Vec::new(),
            jobs: Vec::new(),
            index: Some(Ok(Vec::new())),
            index_location: "index".into(),
            layers: Default::default(),
            wanted: vec![
                want("notes", "ready", None),
                want("pager", "failed", Some("no macOS build")),
            ],
            fleet: vec![FleetInstall {
                id: 4,
                plugin: "notes".into(),
                source: "me/notes".into(),
                commit: "c".repeat(40),
                asks: vec!["Runs `./notes` as you".into()],
                confirmed: false,
                workers: vec![
                    worker("arch", InstallState::NeedsConfirm),
                    worker(
                        "mac",
                        InstallState::Failed {
                            reason: "no macOS build".into(),
                        },
                    ),
                    worker(
                        "pi",
                        InstallState::Keeps {
                            source: "you/notes".into(),
                        },
                    ),
                ],
            }],
        });
        vendetta_plugins::ui::set_page(u64::MAX - 9, "plugins-page-test-3", &page)
            .expect("the page passes");
        let node = |key: &str| page["nodes"][key].clone();
        let fleet = node("fleet:4");
        assert_eq!(
            fleet["status"],
            "Confirm it in the app paired with your coordinator."
        );
        assert_eq!(
            fleet["detail"],
            "arch: installs it · mac: can't: no macOS build · pi: keeps its own copy from you/notes"
        );
        let install = &fleet["actions"][0];
        assert_eq!(install["on"]["action"], "fleet_install");
        assert_eq!(install["on"]["args"]["id"], 4);
        assert_eq!(install["ask"]["title"], "Install notes on arch?");
        assert!(
            install["ask"]["text"]
                .as_str()
                .unwrap()
                .contains("Runs `./notes`")
        );
        assert_eq!(
            node("want:notes")["actions"][0]["on"]["action"],
            "install_wanted"
        );
        assert_eq!(node("want:pager")["status"], "Failed");
        assert_eq!(
            act("fleet_install", &install["on"]["args"], &json!({}))
                .unwrap_err()
                .to_string(),
            "Confirm it in the app paired with your coordinator."
        );
        assert_eq!(node("want:pager")["actions"][0]["on"]["action"], "retry");
        assert_eq!(
            node("root")["children"],
            json!(["header", "fleet", "jobs", "installed", "index"])
        );
    }
}
