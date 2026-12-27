//! The Resources page (docs/dev/plugin-ui-resources.md): this host's CPU,
//! memory, disks, network, agents, and processes, its sandboxes, and every
//! linked worker's host through the coordinator. Samples every 2 s and
//! publishes the page, its nav entry, and the `resources` service: `snapshot`
//! (this host, for the fleet) and `summary` (every host, for the Overview).
use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use vendetta_plugin_rt::plugin_table;
use vendetta_protocol::{Event, ServiceCall, Topic};
use vendetta_protocol_rt::{Client, Heartbeat};

mod format;
mod host;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(not(target_os = "macos"))]
mod macos {
    //! Never called here; `cfg!(target_os = "macos")` guards each use.
    pub fn figures() -> crate::sample::Figures {
        unreachable!("macOS only")
    }
    pub fn processes() -> Vec<crate::sample::Process> {
        unreachable!("macOS only")
    }
}
mod page;
mod sample;
mod snapshot;

use page::{HostView, State};
use snapshot::{Reserve, SandboxUsage, Snapshot};

/// The fast sample and the page's publication.
const SAMPLE: Duration = Duration::from_secs(2);
/// Disks, agents, processes, a history point; sandboxes and the fleet. An
/// owned test worker shortens it with `VENDETTA_TEST_RESOURCES_SLOW_MS`.
fn slow_pass() -> Duration {
    std::env::var("VENDETTA_TEST_RESOURCES_SLOW_MS")
        .ok()
        .and_then(|ms| ms.parse().ok())
        .map_or(Duration::from_secs(10), Duration::from_millis)
}
/// A sandbox's disk, which the runtime is slow to size.
const SANDBOX_DISK: Duration = Duration::from_secs(600);
const CALL_TIME: Duration = Duration::from_secs(8);

/// The apps' Resources page: CPU, memory, disks, and network of every linked host.
#[derive(Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Settings {
    #[serde(rename = "enabled", default)]
    #[schemars(skip)]
    _enabled: Option<bool>,
}

fn main() {
    vendetta_protocol_rt::run_main("vendetta-resources", run);
}

use vendetta_protocol::now_ms_i64 as now_ms;

/// This host's name, as the page titles its host.
fn hostname() -> String {
    let mut buffer = [0u8; 256];
    // SAFETY: the buffer is writable for its length.
    let ok = unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len()) } == 0;
    let end = buffer.iter().position(|b| *b == 0).unwrap_or(buffer.len());
    let name = String::from_utf8_lossy(&buffer[..end]).into_owned();
    let name = name.split('.').next().unwrap_or_default().to_owned();
    if ok && !name.is_empty() {
        name
    } else {
        "This host".into()
    }
}

/// What the background thread reads from the worker.
#[derive(Default)]
struct Remote {
    agents: Option<Vec<host::Agent>>,
    sandboxes: Vec<SandboxUsage>,
    reserve: Option<Reserve>,
    /// Other workers by id: their name and what they last said.
    fleet: BTreeMap<String, Fleet>,
}

struct Fleet {
    name: String,
    /// The last snapshot, or none when the plugin is off there.
    snapshot: Option<Snapshot>,
    /// When it last answered.
    heard_ms: i64,
    /// When it first missed an answer; set until the next one.
    gone_since: Option<i64>,
}

impl Fleet {
    /// It has figures to hold.
    fn measured(&self) -> bool {
        self.snapshot.as_ref().is_some_and(|s| s.cpu.is_some())
    }
}

/// This worker's own agents: running here, not in a sandbox or elsewhere.
fn agents(client: &Client) -> Result<Vec<host::Agent>> {
    let listed = client.call_timeout("list_agents", json!({"local": true}), CALL_TIME)?;
    Ok(listed["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|a| a["sandbox"].is_null() && a["worker"].is_null() && a["shared"].is_null())
        .filter_map(|a| {
            let pid = a["pid"].as_u64().filter(|pid| *pid > 0)? as u32;
            let title =
                vendetta_app_wire::clean_title(a["title"].as_str().unwrap_or_default(), None);
            let project = a["project_name"]
                .as_str()
                .filter(|p| !p.is_empty())
                .or_else(|| a["project"].as_str())
                .unwrap_or_default()
                .to_owned();
            let title = if title.is_empty() {
                a["provider"].as_str().unwrap_or("Agent").to_owned()
            } else {
                title
            };
            Some(host::Agent {
                pid,
                title,
                project,
            })
        })
        .collect())
}

/// Reads agents, sandboxes, and the fleet every [`slow_pass`], on its own
/// connection, so a slow answer never holds up the page or a service call.
fn remote_loop(client: Client, remote: Arc<Mutex<Remote>>) {
    let heartbeat = Heartbeat::new("resources: worker reads", Duration::from_secs(120));
    let mut disk_at: Option<Instant> = None;
    let mut disks: BTreeMap<String, u64> = BTreeMap::new();
    loop {
        heartbeat.beat();
        let started = Instant::now();
        match agents(&client) {
            Ok(list) => remote.lock().unwrap().agents = Some(list),
            Err(error) => eprintln!("vendetta-resources: agents: {error:#}"),
        }
        let with_disk = disk_at.is_none_or(|at| at.elapsed() >= SANDBOX_DISK);
        match client.call_timeout(
            "sandbox_stats",
            json!({"disk": with_disk}),
            Duration::from_secs(30),
        ) {
            Ok(answer) => {
                let mut sandboxes: Vec<SandboxUsage> =
                    serde_json::from_value(answer["sandboxes"].clone()).unwrap_or_default();
                if with_disk {
                    disk_at = Some(Instant::now());
                    disks = sandboxes
                        .iter()
                        .filter_map(|m| Some((m.name.clone(), m.disk?)))
                        .collect();
                }
                for sandbox in &mut sandboxes {
                    sandbox.disk = sandbox.disk.or_else(|| disks.get(&sandbox.name).copied());
                }
                remote.lock().unwrap().sandboxes = sandboxes;
            }
            Err(error) => eprintln!("vendetta-resources: sandboxes: {error:#}"),
        }
        match client.call_timeout("claude_login", json!({}), CALL_TIME) {
            Ok(answer) => {
                remote.lock().unwrap().reserve =
                    serde_json::from_value(answer["reserve"].clone()).unwrap_or_default();
            }
            Err(error) => eprintln!("vendetta-resources: Claude login: {error:#}"),
        }
        match client.call_timeout("fleet_resources", json!({}), Duration::from_secs(30)) {
            Ok(answer) => fleet_answer(&mut remote.lock().unwrap().fleet, &answer, now_ms()),
            Err(error) => {
                eprintln!("vendetta-resources: fleet: {error:#}");
                fleet_missed(&mut remote.lock().unwrap().fleet, now_ms());
            }
        }
        if client.closed() {
            return;
        }
        std::thread::sleep(slow_pass().saturating_sub(started.elapsed()));
    }
}

/// No answer from the fleet at all: the figures held are late from now on; a
/// host without any stays as it was.
fn fleet_missed(fleet: &mut BTreeMap<String, Fleet>, now: i64) {
    for entry in fleet.values_mut().filter(|entry| entry.measured()) {
        entry.gone_since.get_or_insert(now);
    }
}

/// Takes the fleet's answer: each linked worker's snapshot, or off; one the
/// fleet names `unreachable` is late since then, its figures held; one it no
/// longer names has left, and its figures go.
fn fleet_answer(fleet: &mut BTreeMap<String, Fleet>, answer: &Value, now: i64) {
    let mut linked = Vec::new();
    for worker in answer["workers"].as_array().into_iter().flatten() {
        let Some(id) = worker["id"].as_str() else {
            continue;
        };
        let name = worker["name"]
            .as_str()
            .filter(|n| !n.is_empty())
            .unwrap_or(id);
        if worker["unreachable"] == true {
            let entry = fleet.entry(id.to_owned()).or_insert_with(|| Fleet {
                name: name.to_owned(),
                snapshot: None,
                heard_ms: 0,
                gone_since: None,
            });
            entry.name = name.to_owned();
            entry.gone_since.get_or_insert(now);
            linked.push(id.to_owned());
            continue;
        }
        let snapshot = serde_json::from_value::<Snapshot>(worker["result"].clone())
            .ok()
            .filter(|_| worker["result"].is_object() && worker["result"]["off"] != true)
            .map(|mut s| {
                s.name = name.to_owned();
                s
            });
        linked.push(id.to_owned());
        fleet.insert(
            id.to_owned(),
            Fleet {
                name: name.to_owned(),
                snapshot,
                heard_ms: now,
                gone_since: None,
            },
        );
    }
    for (id, entry) in fleet.iter_mut() {
        if !linked.contains(id) {
            entry.gone_since.get_or_insert(now);
            entry.snapshot = None;
        }
    }
}

/// How long a host that stopped answering keeps its last figures on the page: a busy one
/// often answers too late, and is back within a pass or two. An owned test worker
/// shortens it with `VENDETTA_TEST_RESOURCES_HOLD_MS`.
const HOLD_MS: i64 = 10 * 60_000;

fn hold_ms() -> i64 {
    static HOLD: std::sync::LazyLock<i64> = std::sync::LazyLock::new(|| {
        std::env::var("VENDETTA_TEST_RESOURCES_HOLD_MS")
            .ok()
            .and_then(|ms| ms.parse().ok())
            .unwrap_or(HOLD_MS)
    });
    *HOLD
}

/// Every host as the page shows it: this one first, then the others by name.
fn views(this: &Snapshot, remote: &Remote, now: i64) -> Vec<HostView> {
    let mut own = this.clone();
    own.sandboxes = remote.sandboxes.clone();
    own.reserve = remote.reserve.clone();
    let mut others: Vec<HostView> = remote
        .fleet
        .values()
        .map(|entry| match (&entry.snapshot, entry.gone_since) {
            (Some(snapshot), Some(_)) if entry.measured() && now - entry.heard_ms < hold_ms() => {
                HostView {
                    snapshot: snapshot.clone(),
                    state: State::Late {
                        heard_ms: entry.heard_ms,
                    },
                }
            }
            (_, Some(since_ms)) => HostView {
                snapshot: Snapshot {
                    name: entry.name.clone(),
                    ..Snapshot::default()
                },
                state: State::Unreachable { since_ms },
            },
            (Some(snapshot), None) => HostView {
                snapshot: snapshot.clone(),
                state: State::Live,
            },
            (None, None) => HostView {
                snapshot: Snapshot {
                    name: entry.name.clone(),
                    ..Snapshot::default()
                },
                state: State::Off,
            },
        })
        .collect();
    others.sort_by(|a, b| a.snapshot.name.cmp(&b.snapshot.name));
    std::iter::once(HostView {
        snapshot: own,
        state: State::Live,
    })
    .chain(others)
    .collect()
}

/// The `resources` service: `snapshot` for the worker (the fleet's calls),
/// `summary` for plugins (the Overview).
fn declaration() -> Value {
    json!([{"name": "resources", "methods": [
        {"name": "snapshot", "deadline_ms": 5000, "max_calls": 4, "max_result": 262_144},
        {"name": "summary", "callers": ["plugin", "owner"], "deadline_ms": 5000, "max_calls": 4},
    ]}])
}

fn answer(call: &ServiceCall, this: &Snapshot, remote: &Remote) -> Result<Value> {
    match call.method.as_str() {
        "snapshot" => {
            let mut own = this.clone();
            own.sandboxes = remote.sandboxes.clone();
            own.reserve = remote.reserve.clone();
            Ok(serde_json::to_value(own)?)
        }
        "summary" => Ok(
            json!({"hosts": views(this, remote, now_ms()).iter().map(|v| v.summary(now_ms())).collect::<Vec<_>>()}),
        ),
        other => anyhow::bail!("resources has no method {other}"),
    }
}

fn serve(client: &Client, call: u64, this: &Snapshot, remote: &Mutex<Remote>) {
    let Ok(taken) = client
        .call("service_take", json!({"call": call}))
        .and_then(|taken| Ok(serde_json::from_value::<ServiceCall>(taken)?))
    else {
        return;
    };
    let result = answer(&taken, this, &remote.lock().unwrap());
    let reply = match result {
        Ok(result) => json!({"call": call, "result": result}),
        Err(error) => json!({"call": call, "error": format!("{error:#}")}),
    };
    // A caller gone by now is no fault of this plugin's.
    let _ = client.call("service_reply", reply);
}

fn run() -> Result<()> {
    let explicit = vendetta_plugin_rt::config_flag(
        "vendetta-resources",
        env!("CARGO_PKG_VERSION"),
        "The Vendetta apps' Resources page; started by the notification worker",
    );
    vendetta_protocol_rt::supervise()?;
    let config = plugin_table::<Settings>(explicit.as_deref(), "resources")?;
    config.settings.context("Configure [plugins.resources]")?;
    let client = Client::from_env("resources")?;
    client.subscribe(&[Topic::ServiceCalls, Topic::Resync])?;
    client.call("set_services", json!({"services": declaration()}))?;
    let remote = Arc::new(Mutex::new(Remote::default()));
    {
        let reads = Client::from_env("resources")?;
        let remote = remote.clone();
        std::thread::Builder::new()
            .name("worker reads".into())
            .spawn(move || remote_loop(reads, remote))?;
    }
    let mut host = host::Host::new(hostname());
    host.sample();
    host.slow(None);
    let mut nav = page::Nav::default();
    publish(&client, &host, &remote, &mut nav)?;
    client.call("report_health", json!({"state": "running"}))?;
    let heartbeat = Heartbeat::new("resources", Duration::from_secs(120));
    let (mut sampled, mut slow) = (Instant::now(), Instant::now());
    while heartbeat.running(&client)? {
        if let Some(Event::ServiceCall { call, .. }) =
            client.next_event(Duration::from_millis(250))?
        {
            serve(&client, call, &host.snapshot, &remote);
        }
        if sampled.elapsed() >= SAMPLE {
            sampled = Instant::now();
            host.sample();
            if slow.elapsed() >= slow_pass() {
                slow = Instant::now();
                let agents = remote.lock().unwrap().agents.clone();
                host.slow(agents.as_deref());
            }
            publish(&client, &host, &remote, &mut nav)?;
        }
    }
    Ok(())
}

/// Publishes the page, and the nav entry when its status changed enough
/// ([`page::Nav`]).
fn publish(
    client: &Client,
    host: &host::Host,
    remote: &Mutex<Remote>,
    nav: &mut page::Nav,
) -> Result<()> {
    let hosts = views(&host.snapshot, &remote.lock().unwrap(), now_ms());
    client.call_timeout("ui_set_page", page::build(&hosts, now_ms()), CALL_TIME)?;
    if let Some(entry) = nav.next(&hosts, Instant::now()) {
        client.call_timeout(
            "ui_set_contributions",
            json!({"contributions": [entry]}),
            CALL_TIME,
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_schema_is_current() {
        vendetta_protocol::plugin_settings::check_settings_schema::<Settings>("resources");
    }

    #[test]
    fn a_worker_that_leaves_the_fleet_is_unreachable_since_then_and_off_says_so() {
        let mut fleet = BTreeMap::new();
        let snapshot = json!({"name": "ignored", "cores": 4, "cpu": 0.1});
        fleet_answer(
            &mut fleet,
            &json!({"workers": [{"id": "w1", "name": "edge", "result": snapshot},
                {"id": "w2", "name": "studio", "result": {"off": true}}]}),
            1000,
        );
        let remote = Remote {
            fleet,
            ..Remote::default()
        };
        let this = Snapshot {
            name: "arch".into(),
            ..Snapshot::default()
        };
        let names: Vec<(String, State)> = views(&this, &remote, 1000)
            .into_iter()
            .map(|v| (v.snapshot.name, v.state))
            .collect();
        assert_eq!(
            names,
            [
                ("arch".into(), State::Live),
                ("edge".into(), State::Live),
                ("studio".into(), State::Off)
            ]
        );
        let mut fleet = remote.fleet;
        fleet_answer(&mut fleet, &json!({"workers": []}), 2000);
        fleet_answer(&mut fleet, &json!({"workers": []}), 3000);
        assert_eq!(fleet["w1"].gone_since, Some(2000));
        // It left, so its figures are not held as a late host's are.
        let remote = Remote {
            fleet,
            ..Remote::default()
        };
        assert_eq!(
            views(&this, &remote, 3000)[1].state,
            State::Unreachable { since_ms: 2000 }
        );
    }

    #[test]
    fn a_host_that_misses_an_answer_keeps_its_figures_with_their_time_for_a_while() {
        let mut remote = Remote::default();
        let heard =
            json!({"workers": [{"id": "w1", "name": "mac", "result": {"cores": 8, "cpu": 0.9}}]});
        let missed = json!({"workers": [{"id": "w1", "name": "mac", "unreachable": true}]});
        let mac = |remote: &Remote, now: i64| {
            let view = views(&Snapshot::default(), remote, now).remove(1);
            (view.snapshot.cpu, view.state)
        };
        fleet_answer(&mut remote.fleet, &heard, 1000);
        fleet_answer(&mut remote.fleet, &missed, 11_000);
        let late = State::Late { heard_ms: 1000 };
        assert_eq!(mac(&remote, 11_000), (Some(0.9), late.clone()));
        assert_eq!(mac(&remote, 1000 + HOLD_MS - 1), (Some(0.9), late));
        assert_eq!(
            mac(&remote, 1000 + HOLD_MS),
            (None, State::Unreachable { since_ms: 11_000 })
        );
        fleet_answer(&mut remote.fleet, &heard, 700_000);
        assert_eq!(mac(&remote, 700_000), (Some(0.9), State::Live));
    }

    #[test]
    fn a_failed_fleet_call_holds_figures_and_leaves_a_host_without_any_as_it_was() {
        let mut remote = Remote::default();
        let heard = json!({"workers": [
            {"id": "w1", "name": "mac", "result": {"cores": 8, "cpu": 0.9}},
            {"id": "w2", "name": "new", "result": {"cores": 8}},
            {"id": "w3", "name": "studio", "result": {"off": true}}]});
        fleet_answer(&mut remote.fleet, &heard, 1000);
        fleet_missed(&mut remote.fleet, 11_000);
        let states: Vec<State> = views(&Snapshot::default(), &remote, 11_000)
            .into_iter()
            .skip(1)
            .map(|v| v.state)
            .collect();
        assert_eq!(
            states,
            [State::Late { heard_ms: 1000 }, State::Live, State::Off]
        );
    }

    #[test]
    fn an_enrolled_worker_never_heard_is_listed_unreachable_until_it_answers() {
        let mut fleet = BTreeMap::new();
        let unheard = json!({"workers": [{"id": "w3", "name": "mac", "unreachable": true}]});
        fleet_answer(&mut fleet, &unheard, 1000);
        fleet_answer(&mut fleet, &unheard, 2000);
        assert_eq!(
            (fleet["w3"].name.as_str(), fleet["w3"].gone_since),
            ("mac", Some(1000))
        );
        let remote = Remote {
            fleet,
            ..Remote::default()
        };
        let state = views(&Snapshot::default(), &remote, 2000)
            .into_iter()
            .find(|v| v.snapshot.name == "mac")
            .map(|v| v.state);
        assert_eq!(state, Some(State::Unreachable { since_ms: 1000 }));
        let mut fleet = remote.fleet;
        let snapshot = json!({"cores": 8});
        fleet_answer(
            &mut fleet,
            &json!({"workers": [{"id": "w3", "name": "mac", "result": snapshot}]}),
            3000,
        );
        assert_eq!(fleet["w3"].gone_since, None);
    }
}
