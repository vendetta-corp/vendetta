//! The admin's skills and MCP servers for every sandbox and person on this
//! computer: each target the worker names gets its picked skills copied into
//! its folder and one MCP server, the gateway, on its own socket, relayed to
//! the library's computer (`vendetta-library`), which lists the tools picked
//! for it and calls each on its server. Nothing of the Claude login: that is
//! the Claude proxy's.
use anyhow::{Context, Result};
use clap::Parser;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use vendetta_plugin_rt::plugin_table;
use vendetta_protocol::{Event, Topic};
use vendetta_protocol_rt::{Client, Heartbeat};
use vendetta_tools::{
    gateway::relay::Target as Relay,
    library::{self, consume::Consumer},
    listen::Spot,
    settings::Settings,
    share::{self, Picked, Sharing},
};

/// Targets are read again on the worker's events, and this often besides.
const RESYNC: Duration = Duration::from_secs(10);
/// How often the targets' states go to the worker, when they changed;
/// `VENDETTA_TEST_TOOLS_REPORT_MS` in a test.
const REPORT: Duration = Duration::from_secs(2);
/// The longest a call to the worker may wait: under the heartbeat.
const CALL: Duration = Duration::from_secs(15);

#[derive(Parser)]
#[command(
    name = "vendetta-tools",
    bin_name = "vendetta tools",
    version,
    about = "The admin's skills and MCP servers for sandboxes and people; started by the notification worker"
)]
struct Cli {
    /// Config file; defaults to $VENDETTA_CONFIG, then the Vendetta config path.
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    /// The tmux socket `vendetta` was given; unused.
    #[arg(long, global = true, hide = true)]
    socket: Option<String>,
    /// The tmux client `vendetta` was given; unused.
    #[arg(long, global = true, hide = true)]
    client: Option<String>,
}

/// One target as the worker names it.
#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Target {
    id: String,
    kind: String,
    instance: Option<String>,
    sandbox: Option<String>,
    dir: PathBuf,
    /// `dir` as the target's own processes see it: the mount in a sandbox.
    inside: PathBuf,
    #[serde(default)]
    shared: Picked,
    /// The `vendetta` executable as its processes see it, which runs the
    /// MCP bridge there.
    bridge: PathBuf,
}

impl Target {
    fn spot(&self) -> Spot {
        Spot {
            id: self.id.clone(),
            dir: self.dir.clone(),
            inside: self.inside.clone(),
            // SAFETY: getuid has no failure mode.
            uid: unsafe { libc::getuid() },
            owner: self.instance.clone().unwrap_or_default(),
            handed: false,
        }
    }

    fn place(&self) -> share::deliver::Place<'_> {
        share::deliver::Place {
            dir: &self.dir,
            inside: &self.inside,
            bridge: &self.bridge,
        }
    }

    /// The same folder and socket: picks change without restarting it.
    fn same_place(&self, other: &Target) -> bool {
        Target {
            shared: Picked::default(),
            ..self.clone()
        } == Target {
            shared: Picked::default(),
            ..other.clone()
        }
    }
}

struct Live {
    target: Target,
    share: share::Served,
}

/// The library's servers a target may use: the owner's own agents get all
/// but what they skip, the others what was picked for them.
fn relay_of(target: &Target, manifest: &vendetta_library::entries::Manifest) -> (Relay, bool) {
    let host = target.kind == "host";
    let mut allow: Vec<String> = target
        .shared
        .mcp
        .iter()
        .map(|name| format!("mcp:{name}"))
        .collect();
    allow.extend(
        target
            .shared
            .tools
            .iter()
            .map(|pick| format!("tool:{pick}")),
    );
    let has = if host {
        manifest
            .mcp
            .iter()
            .any(|name| !manifest.skip.contains(&format!("mcp:{name}")))
    } else {
        target
            .shared
            .servers()
            .iter()
            .any(|name| manifest.mcp.contains(name))
    };
    (
        Relay {
            id: target.id.clone(),
            allow,
            all: host,
            skip: vendetta_tools::gateway::relay::skips_for(host, &manifest.skip),
        },
        has,
    )
}

/// The skills a target gets: for the owner's own agents on this host, the
/// whole library but what they skip; for others, what was picked for them.
fn given(target: &Target, manifest: &vendetta_library::entries::Manifest) -> Vec<(String, String)> {
    manifest
        .skills
        .iter()
        .filter(|skill| {
            if target.kind == "host" {
                !manifest.skip.contains(&format!("skill:{}", skill.name))
            } else {
                target.shared.skills.contains(&skill.name)
            }
        })
        .map(|skill| (skill.name.clone(), skill.hash.clone()))
        .collect()
}

fn report(targets: &BTreeMap<String, Live>, held: &library::consume::Held) -> Value {
    let revision = held.manifest.as_ref().map(|manifest| manifest.revision);
    json!({
        "library": {"revision": revision, "connected": held.connected},
        "targets": targets.values().map(|live| json!({
            "id": live.target.id,
            "kind": live.target.kind,
            "instance": live.target.instance,
            "sandbox": live.target.sandbox,
            "state": if live.share.error.is_some() { "error" } else { "ready" },
            "error": live.share.error,
            "dir": live.target.place().root(),
            "inside": live.target.place().inside_root(),
            "revision": live.share.revision,
            "skills": live.share.skills,
            "gateway": live.share.gateway,
            // Each upstream's sessions using it now; counts only.
            "mcp_in_use": live.share.in_use(),
            // Synced each turn: what `vendetta share` waits for.
            "served": live.target.shared,
        })).collect::<Vec<_>>(),
    })
}

fn main() {
    vendetta_protocol_rt::run_main("vendetta-tools", run);
}

/// How long the worker has to check a session's caller token.
const CALLER_CHECK: Duration = Duration::from_secs(10);

fn run() -> Result<()> {
    let cli = Cli::parse();
    vendetta_protocol_rt::supervise()?;
    vendetta_protocol_rt::raise_open_files();
    let config = plugin_table::<Settings>(cli.config.as_deref(), "tools")?;
    let client = Arc::new(Client::from_env("tools")?);
    let heartbeat = Heartbeat::new("Tools", Duration::from_secs(120));
    if config.person {
        return vendetta_protocol_rt::idle(
            &client,
            &heartbeat,
            "vendetta-tools: people use the admin's tools; idle",
        );
    }
    let state = vendetta_protocol_rt::state_directory();
    // The library's own folder, here or on another computer; what is held of
    // it is kept apart, for the library forgets what it does not list.
    let dir = library::dir();
    let held = dir.join("held");
    std::fs::create_dir_all(&held)?;
    let socket = library::consume::socket(&state);
    let store = Arc::new(vendetta_library::store::Store::new(held.join("store")));
    let consumer = Consumer::new(socket.clone(), store, held.join("manifest.json"));
    let connect: share::Connect = Arc::new(move || library::consume::connect(&socket));
    let callers: share::Callers = {
        let client = client.clone();
        Arc::new(move |target: &str, token: &str| {
            client
                .call_timeout(
                    "tools_caller",
                    json!({"target": target, "token": token}),
                    CALLER_CHECK,
                )
                .is_ok()
        })
    };
    let mut sharing = Sharing::new(connect, callers);
    client.subscribe(&[Topic::Proxy, Topic::Sandboxes])?;
    client.call("report_health", json!({"state": "running"}))?;
    let mut targets: BTreeMap<String, Live> = BTreeMap::new();
    // Live skills are read and sent on their own thread: a send may wait on the
    // coordinator for a minute, never on the heartbeat's loop.
    let consumer = Arc::new(consumer);
    let live_stop = Arc::new(AtomicBool::new(false));
    {
        let (consumer, stop, live) = (consumer.clone(), live_stop.clone(), dir.join("live.json"));
        std::thread::Builder::new()
            .name("live-skills".into())
            .spawn(move || {
                let mut watch = library::live::Watch::default();
                while !stop.load(Ordering::Acquire) && !vendetta_protocol_rt::terminating() {
                    for (name, error) in
                        watch.tick(&live, &|name, files| consumer.put_live(name, files))
                    {
                        eprintln!("vendetta-tools: live skill {name}: {error:#}");
                    }
                    vendetta_protocol_rt::rest(vendetta_tools::share::REREAD);
                }
            })
            .context("Starting the live skills' thread")?;
    }
    let mut synced = Instant::now() - RESYNC;
    let mut reported = String::new();
    let report_every = vendetta_tools::timer("TOOLS_REPORT", REPORT);
    let mut report_at = Instant::now() - report_every;
    while heartbeat.running(&client)? {
        let event = client.next_event(Duration::from_millis(500))?;
        if let Some(Event::UiCall { .. } | Event::UiWanted { .. }) = &event {
            continue;
        }
        if event.is_some() || synced.elapsed() >= RESYNC {
            synced = Instant::now();
            let answer = client.call_timeout("tools_targets", json!({}), CALL)?;
            let wanted: Vec<Target> = serde_json::from_value(answer["targets"].clone())
                .context("The worker's targets")?;
            let wanted: BTreeMap<String, Target> = wanted
                .into_iter()
                .map(|target| (target.id.clone(), target))
                .collect();
            let gone: Vec<String> = targets
                .iter()
                .filter(|(id, live)| {
                    wanted
                        .get(*id)
                        .is_none_or(|target| !target.same_place(&live.target))
                })
                .map(|(id, _)| id.clone())
                .collect();
            for id in gone {
                if let Some(live) = targets.remove(&id) {
                    Sharing::stop(live.share);
                }
            }
            if targets.keys().ne(wanted.keys()) {
                report_at = Instant::now() - report_every;
            }
            if wanted.iter().any(|(id, target)| {
                targets
                    .get(id)
                    .is_some_and(|live| live.target.shared != target.shared)
            }) {
                report_at = Instant::now() - report_every;
            }
            for (id, target) in wanted {
                targets
                    .entry(id)
                    .and_modify(|live| live.target = target.clone())
                    .or_insert_with(|| Live {
                        target,
                        share: share::Served::default(),
                    });
            }
        }
        let held = consumer.snapshot();
        let skills = held
            .manifest
            .as_ref()
            .map(|manifest| manifest.skills.clone())
            .unwrap_or_default();
        let servers = held
            .manifest
            .as_ref()
            .map(|manifest| manifest.mcp.clone())
            .unwrap_or_default();
        if let Some(items) = sharing.refresh(&skills, &servers, &held.servers) {
            client.call_timeout("share_items_report", items, CALL)?;
        }
        for live in targets.values_mut() {
            let before = (live.share.error.clone(), live.share.revision);
            // Before any manifest was heard, what is delivered stays.
            let Some(manifest) = &held.manifest else {
                continue;
            };
            let given = given(&live.target, manifest);
            let (relay, has_servers) = relay_of(&live.target, manifest);
            sharing.sync(
                &mut live.share,
                &live.target.spot(),
                &relay,
                has_servers,
                share::DesiredShare {
                    given: &given,
                    store: &consumer.store,
                    bridge_path: &live.target.bridge,
                    revision: manifest.revision,
                },
            );
            if (live.share.error.clone(), live.share.revision) != before {
                report_at = Instant::now() - report_every;
            }
        }
        if report_at.elapsed() >= report_every {
            report_at = Instant::now();
            let value = report(&targets, &held);
            let text = value.to_string();
            if text != reported {
                client.call_timeout("tools_report", value, CALL)?;
                reported = text;
            }
        }
    }
    for (_, live) in std::mem::take(&mut targets) {
        Sharing::stop(live.share);
    }
    live_stop.store(true, Ordering::Release);
    consumer.stop();
    Ok(())
}
