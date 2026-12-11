//! `vendetta-personal-hub`: the Personal Hub as a Vendetta plugin. It serves
//! the owner's tasks as the `tasks` service, raising `tasks` when the vault's
//! tasks or inbox change, and the hub's own operations as the `personal-hub`
//! service (the Master's through `vendetta service call`, reminder receipts to
//! messaging). It keeps the hub's reminders and captures as its own schedules
//! that prompt the Master.

mod adapter;
mod gate;
mod hub;
mod mutation;

use adapter::Adapter;
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use vendetta_protocol::{Client, Event, Heartbeat, Master, ServiceCall, Topic, tasks};
use vendetta_ui_common::plugin::{load_config, terminating};

/// How often the vault's tasks and inbox are looked at for a change.
const VAULT_TICK: Duration = Duration::from_millis(500);
/// An adapter call may take 15 s; a method allows for it.
const ADAPTER_DEADLINE_MS: u64 = 20_000;
const MAX_ADAPTER: usize = adapter::MAX_BYTES + 64 * 1024;
/// The plugin's name, its hub service's name, and its schedules' prefix.
pub const PLUGIN: &str = "personal-hub";

#[derive(Default, Deserialize)]
#[serde(default)]
struct File {
    master: Master,
    plugins: Plugins,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Plugins {
    #[serde(rename = "personal-hub")]
    hub: Settings,
    #[serde(flatten)]
    _others: toml::Table,
}

/// Your Personal Hub tasks in the chooser, apps, and HUD, and its reminders and
/// captures as the Master's schedules.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    /// The `personal-hub` program: a name on `PATH` or an absolute path.
    executable: PathBuf,
    /// Your Personal Hub vault's folder, an absolute path. Required.
    #[schemars(extend("default" = null))]
    vault: PathBuf,
    /// How often the vault is checked for changes, in seconds, 1 to 3600.
    #[schemars(extend("x-shared" = true))]
    #[schemars(range(min = 1, max = 3600))]
    poll_seconds: u64,
    // The worker's own keys for every plugin.
    #[serde(rename = "command")]
    #[schemars(skip)]
    _command: Option<Vec<String>>,
    #[serde(rename = "enabled")]
    #[schemars(skip)]
    _enabled: Option<bool>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            executable: "personal-hub".into(),
            vault: PathBuf::new(),
            poll_seconds: 3,
            _command: None,
            _enabled: None,
        }
    }
}

fn validate(settings: &Settings, master: &Master) -> Result<()> {
    ensure!(
        (1..=3600).contains(&settings.poll_seconds),
        "plugins.personal-hub.poll_seconds must be 1..3600"
    );
    ensure!(
        settings.vault.is_absolute(),
        "plugins.personal-hub.vault must be absolute"
    );
    ensure!(
        !settings.executable.as_os_str().is_empty(),
        "plugins.personal-hub.executable is empty"
    );
    ensure!(
        master.on(),
        "The Personal Hub needs a Master: set [master.start]"
    );
    Ok(())
}

/// The service: what each method is for and who may call it. The worker
/// checks every caller; the Master is the configured one or runs under it.
fn declaration() -> Value {
    let adapter = |name: &str, callers: &[&str]| {
        json!({"name": name, "callers": callers, "deadline_ms": ADAPTER_DEADLINE_MS,
            "max_args": MAX_ADAPTER, "max_result": MAX_ADAPTER})
    };
    json!([
        {
            "name": PLUGIN,
            "methods": [
                adapter("snapshot", &["master"]),
                adapter("mutate", &["master"]),
                adapter("resolve", &["master"]),
                adapter("validate_reminder", &["master"]),
                adapter("context", &["any"]),
                adapter("record_change", &["any"]),
                // Messaging's questions about a reminder run it read.
                adapter("run_status", &["plugin"]),
                {"name": "run_receipt", "callers": ["plugin"], "deadline_ms": 60_000},
                // The scheduler asks it right before prompting the Master.
                {"name": "guard", "callers": ["any"], "deadline_ms": 30_000},
            ],
        },
        {
            "name": tasks::SERVICE,
            "events": [tasks::EVENT],
            "methods": [
                adapter(tasks::PROJECTION, &["owner", "plugin"]),
                adapter(tasks::TASK_MUTATE, &["owner", "plugin"]),
            ],
        },
    ])
}

struct Plugin {
    adapter: Adapter,
    project: String,
    path: PathBuf,
    state: Mutex<hub::State>,
    /// What the last pass ran over.
    gate: Mutex<gate::Gate>,
    /// The owner's projection, as the hub last gave it.
    projection: Mutex<gate::Cached>,
    /// The Master as the last listing found it, listed again only once an
    /// `agents` event says something changed: a listing walks `/proc`.
    master: Mutex<Option<Option<[String; 3]>>>,
    /// An `agents` event came since that listing.
    agents_changed: std::sync::atomic::AtomicBool,
    /// The plugin's schedules as the scheduler last recorded them, read
    /// again only once a `schedules` event says they changed: each read
    /// parsed the scheduler's whole state, every pass.
    records: Mutex<Option<Vec<Value>>>,
    /// A `schedules` event came since that read.
    schedules_changed: std::sync::atomic::AtomicBool,
}

impl Plugin {
    fn answer(&self, control: &Client, call: &ServiceCall) -> Result<Value> {
        let args = &call.args;
        let operation = |name| self.adapter.call(name, args);
        if !matches!(
            call.method.as_str(),
            "snapshot" | "projection" | "context" | "guard" | "run_status"
        ) {
            // It may change what the hub or this plugin holds.
            self.projection.lock().unwrap().clear();
            self.gate.lock().unwrap().forget();
        }
        if call.service == tasks::SERVICE {
            return match call.method.as_str() {
                tasks::PROJECTION => self.projection(),
                tasks::TASK_MUTATE => self.adapter.call("mutate", &mutation::task_mutation(args)?),
                other => anyhow::bail!("No method {other}"),
            };
        }
        match call.method.as_str() {
            "snapshot" => self.adapter.call("snapshot", &json!({})),
            "mutate" => operation("mutate"),
            "resolve" => operation("resolve"),
            "context" => operation("context"),
            "record_change" => operation("record-change"),
            "validate_reminder" => operation("validate-reminder"),
            "run_status" => {
                let text = |name: &str| {
                    args[name]
                        .as_str()
                        .with_context(|| format!("{name} is required"))
                };
                let run = {
                    let state = self.state.lock().unwrap();
                    hub::reminder_run(
                        &state,
                        text("provider")?,
                        text("session_id")?,
                        text("schedule")?,
                    )
                    .map(|(key, status)| (key.to_owned(), status.to_owned()))
                };
                let Some((key, status)) = run else {
                    return Ok(json!({"status": null}));
                };
                // Whether the hub still wants it said, asked only while it may be.
                let eligible = if status == "submitted" {
                    self.adapter
                        .call("validate-reminder", &json!({"key": key}))?["eligible"]
                        .as_bool()
                        .context("Invalid hub eligibility response")?
                } else {
                    false
                };
                Ok(json!({"status": status, "eligible": eligible}))
            }
            "run_receipt" => {
                let schedule = args["schedule"].as_str().context("schedule is required")?;
                let status = args["status"].as_str().context("status is required")?;
                let mut state = self.state.lock().unwrap();
                hub::mark(&mut state, schedule, status)?;
                hub::save(&self.path, &state)?;
                let acknowledged = hub::acknowledge(&mut state, &self.adapter, &|| fence(control));
                hub::save(&self.path, &state)?;
                acknowledged?;
                Ok(json!({}))
            }
            "guard" => Ok(json!({"eligible": self.eligible(args)?})),
            other => anyhow::bail!("No method {other}"),
        }
    }

    /// The hub's snapshot as the `tasks` contract carries it, reused while
    /// the vault and the hub's state are as they were, for at most
    /// [`gate::STALE`].
    fn projection(&self) -> Result<Value> {
        let inputs = gate::fingerprint(&(gate::vault(&self.adapter.vault), gate::hub_state()));
        if let Some(held) = self.projection.lock().unwrap().get(inputs) {
            return Ok(held);
        }
        let started = Instant::now();
        let snapshot = tasks::Projection::normalize(self.adapter.call("snapshot", &json!({}))?)
            .context("The hub's snapshot is not a tasks projection")?;
        self.projection
            .lock()
            .unwrap()
            .put(inputs, started, snapshot.clone());
        Ok(snapshot)
    }

    /// What a pass reads besides the clock: the vault, the hub's state, the
    /// Master, the plugin's schedules, and its own state.
    fn inputs(&self, control: &Client) -> Result<u64> {
        let changed = self
            .agents_changed
            .swap(false, std::sync::atomic::Ordering::AcqRel);
        let cached = self.master.lock().unwrap().clone().filter(|_| !changed);
        let master = match cached {
            Some(master) => master,
            None => {
                let listed = control.call("list_agents", json!({}))?;
                let agents = listed["agents"].as_array().cloned().unwrap_or_default();
                let master = match hub::unique_master(&agents, &self.project) {
                    Ok(master) => master.map(|master| {
                        ["provider", "session_id", "cwd"].map(|name| master[name].to_string())
                    }),
                    Err(error) => Some([format!("{error:#}"), String::new(), String::new()]),
                };
                *self.master.lock().unwrap() = Some(master.clone());
                master
            }
        };
        let records = serde_json::to_string(&self.own_records(control)?)?;
        let state = serde_json::to_string(&*self.state.lock().unwrap())?;
        Ok(gate::fingerprint(&(
            gate::vault(&self.adapter.vault),
            gate::hub_state(),
            master,
            records,
            state,
        )))
    }

    /// A pass, unless nothing it reads changed since the last, which ran less
    /// than [`gate::STALE`] ago.
    fn pass(&self, control: &Client) -> Result<()> {
        let inputs = self.inputs(control)?;
        {
            let mut gate = self.gate.lock().unwrap();
            if gate.unchanged(inputs) {
                return Ok(());
            }
            gate.ran(inputs);
        }
        self.poll(control)
    }

    /// The plugin's schedules: as last read, until a `schedules` event.
    fn own_records(&self, control: &Client) -> Result<Vec<Value>> {
        let changed = self
            .schedules_changed
            .swap(false, std::sync::atomic::Ordering::AcqRel);
        let mut held = self.records.lock().unwrap();
        if changed || held.is_none() {
            match own_records(control) {
                Ok(records) => *held = Some(records),
                Err(error) => {
                    self.schedules_changed
                        .store(true, std::sync::atomic::Ordering::Release);
                    return Err(error);
                }
            }
        }
        Ok(held.clone().unwrap_or_default())
    }

    /// Whether a reminder or capture may prompt the Master now.
    fn eligible(&self, args: &Value) -> Result<bool> {
        let key = args["key"].as_str().context("key is required")?;
        match args["kind"].as_str() {
            Some("reminder") => {
                let result = self
                    .adapter
                    .call("validate-reminder", &json!({"key": key}))?;
                result["eligible"]
                    .as_bool()
                    .context("Invalid hub eligibility response")
            }
            Some("capture") => {
                let scanned = self.adapter.call("scan", &json!({}))?;
                hub::complete(&scanned)?;
                Ok(hub::captures(&scanned)?
                    .iter()
                    .any(|(capture, _)| capture == key))
            }
            _ => anyhow::bail!("kind is reminder or capture"),
        }
    }

    /// One pass: the hub's reminders and captures, the Master, and the
    /// plugin's schedules brought in line, and the hub told what became of
    /// each reminder. An unreadable hub or Master changes nothing.
    fn poll(&self, control: &Client) -> Result<()> {
        let scanned = self.adapter.call("scan", &json!({}))?;
        let reminders = self.adapter.call("reminders", &json!({}))?;
        let listed = control.call("list_agents", json!({}))?;
        let agents = listed["agents"].as_array().cloned().unwrap_or_default();
        let master = hub::unique_master(&agents, &self.project)?;
        let mut state = self.state.lock().unwrap();
        let binding = match master {
            Some(master) => hub::Binding {
                vault: self.adapter.vault.clone(),
                project: self.project.clone(),
                provider: hub::field(master, "provider")?.into(),
                session_id: hub::field(master, "session_id")?.into(),
                cwd: hub::field(master, "cwd")?.into(),
            },
            None => state
                .binding
                .clone()
                .filter(|binding| {
                    binding.vault == self.adapter.vault && binding.project == self.project
                })
                .context("No configured unique master has been bound; refusing a fresh fallback")?,
        };
        let wanted = hub::wanted(&scanned, &reminders, &binding)?;
        let records = self.own_records(control)?;
        hub::settle(&mut state, &records);
        hub::save(&self.path, &state)?;
        if let Err(error) = hub::acknowledge(&mut state, &self.adapter, &|| fence(control)) {
            eprintln!("vendetta-personal-hub: reminder acknowledgement: {error:#}");
        }
        let changes = hub::reconcile(&mut state, &records, wanted, &binding);
        hub::save(&self.path, &state)?;
        let known: Vec<&str> = records
            .iter()
            .filter_map(|record| record["schedule"]["id"].as_str())
            .collect();
        // What this pass changes, the next reads afresh.
        if !changes.is_empty() {
            self.schedules_changed
                .store(true, std::sync::atomic::Ordering::Release);
        }
        for change in changes {
            let result = match &change {
                hub::Change::Upsert(schedule) => {
                    control.call("schedule_upsert", json!({"schedule": schedule}))
                }
                hub::Change::Remove(id) => control.call("schedule_remove", json!({"id": id})),
            };
            if let Err(error) = result {
                eprintln!("vendetta-personal-hub: {change:?}: {error:#}");
                // A schedule never added is not one someone deleted.
                if let hub::Change::Upsert(schedule) = &change
                    && let Some(id) = schedule["id"].as_str()
                    && !known.contains(&id)
                {
                    state.intents.remove(id);
                }
            }
        }
        hub::save(&self.path, &state)
    }
}

/// Whether this worker still holds the plugin's lease, at its epoch, as
/// the coordinator says (`lease_fence`); a worker alone always does.
fn fence(control: &Client) -> Result<()> {
    control.call("lease_fence", json!({})).map(drop)
}

/// The plugin's schedules as the scheduler records them.
fn own_records(control: &Client) -> Result<Vec<Value>> {
    let snapshot = control.request(&vendetta_protocol::rpc::schedules::ScheduleSnapshot {})?;
    snapshot
        .records
        .into_iter()
        .filter(|record| record.schedule.plugin.as_deref() == Some(PLUGIN))
        .map(|record| Ok(serde_json::to_value(record)?))
        .collect()
}

/// The vault's tasks folder and inbox, as names, sizes, and times.
fn vault_stamp(vault: &Path) -> u64 {
    let mut entries: Vec<_> = std::fs::read_dir(vault.join("Tasks"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let metadata = entry.metadata().ok()?;
            Some((
                entry.file_name(),
                metadata.len(),
                metadata.mtime(),
                metadata.mtime_nsec(),
            ))
        })
        .collect();
    entries.sort();
    let inbox = std::fs::metadata(vault.join("Inbox.md"))
        .ok()
        .map(|meta| (meta.len(), meta.mtime(), meta.mtime_nsec()));
    gate::fingerprint(&(entries, inbox))
}

fn main() {
    vendetta_protocol::run_main("vendetta-personal-hub", run);
}

fn run() -> Result<()> {
    vendetta_protocol::supervise()?;
    let file: File = load_config(None)?;
    let settings = file.plugins.hub;
    validate(&settings, &file.master)?;
    let directory = vendetta_protocol::state_directory().join(PLUGIN);
    vendetta_protocol::private_state_directory(&directory)?;
    let path = directory.join("state.json");
    let plugin = Arc::new(Plugin {
        adapter: Adapter {
            executable: settings.executable,
            vault: settings.vault,
        },
        project: vendetta_protocol::CHATS.to_owned(),
        state: Mutex::new(hub::load(&path)?),
        path,
        gate: Mutex::default(),
        projection: Mutex::default(),
        master: Mutex::default(),
        agents_changed: std::sync::atomic::AtomicBool::new(false),
        records: Mutex::default(),
        schedules_changed: std::sync::atomic::AtomicBool::new(false),
    });
    // Calls are read and answered here; the passes use their own connection,
    // so a slow one never holds a call back.
    let service = Arc::new(Client::from_env("personal-hub")?);
    service.call("set_services", json!({"services": declaration()}))?;
    service.subscribe(&[Topic::ServiceCalls])?;
    let control = Client::from_env("personal-hub-passes")?;
    // A listening connection's listings reuse the worker's newest scan.
    control.subscribe(&[Topic::Agents, Topic::Schedules, Topic::Resync])?;
    service.call("report_health", json!({"state": "running"}))?;
    let heartbeat = Heartbeat::new("Personal Hub", Duration::from_secs(120));
    let poll = Duration::from_secs(settings.poll_seconds);
    let mut last_poll: Option<Instant> = None;
    let mut stamp = None;
    while !terminating() {
        heartbeat.beat();
        ensure!(
            !service.closed() && !control.closed(),
            "Control connection closed"
        );
        while let Some(event) = control.next_event(Duration::ZERO)? {
            let (agents, schedules) = match event {
                Event::Agents => (true, false),
                Event::Schedules => (false, true),
                _ => (true, true),
            };
            if agents {
                plugin
                    .agents_changed
                    .store(true, std::sync::atomic::Ordering::Release);
            }
            if schedules {
                plugin
                    .schedules_changed
                    .store(true, std::sync::atomic::Ordering::Release);
            }
        }
        while let Some(event) = service.next_event(VAULT_TICK)? {
            if let Event::ServiceCall { call, .. } = event {
                let (service, plugin) = (service.clone(), plugin.clone());
                thread::Builder::new()
                    .name("hub-call".into())
                    .spawn(move || answer(&service, &plugin, call))?;
            }
        }
        let current = vault_stamp(&plugin.adapter.vault);
        if stamp
            .replace(current)
            .is_some_and(|before| before != current)
        {
            service.call("raise_event", json!({"kind": "tasks"}))?;
        }
        if last_poll.is_none_or(|at| at.elapsed() >= poll) {
            last_poll = Some(Instant::now());
            // A vault or sync error must not end the plugin or reconcile from
            // a partial view.
            if let Err(error) = plugin.pass(&control) {
                eprintln!("vendetta-personal-hub: reconciliation: {error:#}");
            }
        }
    }
    Ok(())
}

/// Reads one call, answers it, and never answers twice.
fn answer(service: &Client, plugin: &Plugin, call: u64) {
    let taken = service
        .call("service_take", json!({"call": call}))
        .and_then(|taken| Ok(serde_json::from_value::<ServiceCall>(taken)?));
    let Ok(taken) = taken else {
        return;
    };
    let reply = match plugin.answer(service, &taken) {
        Ok(result) => json!({"call": call, "result": result}),
        Err(error) => json!({"call": call, "error": format!("{error:#}")}),
    };
    if let Err(error) = service.call("service_reply", reply) {
        eprintln!(
            "vendetta-personal-hub: reply to {}: {error:#}",
            taken.method
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_schema_is_current() {
        vendetta_protocol::plugin_settings::check_settings_schema::<Settings>(
            "personal-hub",
            env!("CARGO_MANIFEST_DIR"),
        );
    }

    #[test]
    fn settings_need_a_vault_and_the_master() {
        let file: File = toml::from_str(
            "[master.start]\nharness = \"claude\"\n[plugins.personal-hub]\nvault = \"/vault\"\n[plugins.other]\nx = 1\n",
        )
        .unwrap();
        validate(&file.plugins.hub, &file.master).unwrap();
        let mut settings = file.plugins.hub;
        settings.poll_seconds = 0;
        assert!(validate(&settings, &file.master).is_err());
        let file: File = toml::from_str("[plugins.personal-hub]\nvault = \"/vault\"\n").unwrap();
        assert!(validate(&file.plugins.hub, &file.master).is_err());
        // A mistyped key is refused, not ignored.
        assert!(
            toml::from_str::<File>("[plugins.personal-hub]\nvault = \"/vault\"\npoll = 3\n")
                .is_err()
        );
        let declared: Vec<vendetta_protocol::ServiceDeclaration> =
            serde_json::from_value(declaration()).unwrap();
        assert_eq!(declared[0].name, PLUGIN);
        assert_eq!(declared[1].name, tasks::SERVICE);
        assert_eq!(declared[1].events, [tasks::EVENT]);
    }
}
