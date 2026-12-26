//! The admin's skills and MCP gateway for every sandbox and person: each
//! target the worker names gets its picked skills copied into its folder and
//! one MCP server, the gateway, on its own socket, listing the tools picked
//! for it and calling each on its server, run as the admin here. Nothing of
//! the Claude login: that is the Claude proxy's.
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
    gateway::{
        Gateway,
        oauth::Tokens,
        relay::Target as Relay,
        vault::{Hosted, Vault},
    },
    library::{self, Service, consume::Consumer, serve},
    listen::Spot,
    settings::Settings,
    share::{self, Picked, Sharing},
};

/// Targets are read again on the worker's events, and this often besides.
const RESYNC: Duration = Duration::from_secs(10);
/// How often the targets' states go to the worker, when they changed;
/// `VENDETTA_TEST_TOOLS_REPORT_MS` in a test.
const REPORT: Duration = Duration::from_secs(2);
/// How long before declaring the servers' references is tried again after it failed.
/// The longest a call to the worker may wait: under the heartbeat.
const CALL: Duration = Duration::from_secs(15);
const RETRY_DECLARE: Duration = Duration::from_secs(5);

#[derive(Parser)]
#[command(
    name = "vendetta-tools",
    bin_name = "vendetta tools",
    version,
    about = "The admin's skills and MCP gateway for sandboxes and people; started by the notification worker"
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

/// The admin's display name, which a target is told when a server would not start.
fn admin_name(client: &Client) -> Option<String> {
    client
        .call_timeout("people", json!({}), Duration::from_secs(10))
        .ok()
        .and_then(|people| people["me"]["display_name"].as_str().map(str::to_owned))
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
    let person = config.person;
    let settings = config.settings.unwrap_or_default();
    let client = Arc::new(Client::from_env("tools")?);
    let heartbeat = Heartbeat::new("Tools", Duration::from_secs(120));
    let on_coordinator = vendetta_tools::on_coordinator();
    let joined = vendetta_base::enrollment::enrolled();
    if person {
        return vendetta_protocol_rt::idle(
            &client,
            &heartbeat,
            "vendetta-tools: people use the admin's tools; idle",
        );
    }
    let state = vendetta_protocol_rt::state_directory();
    let dir = library::dir();
    let tokens_root = settings.tokens.unwrap_or_else(|| "local://MCP".into());
    Tokens::check_root(&tokens_root)?;
    let vault: Arc<dyn Vault> = Arc::new(Hosted::from_env()?);
    let tokens = Arc::new(Tokens::new(vault.clone(), &tokens_root));
    struct LibrarySetup {
        consumer: Consumer,
        served: Option<serve::Served>,
        gateway: Option<Arc<Gateway>>,
        service: Option<Arc<Service>>,
    }

    // The library and the gateway are this plugin's on the coordinator and on
    // a worker with none; a joined worker takes the coordinator's.
    let LibrarySetup {
        consumer,
        served,
        gateway,
        service,
    } = if joined && !on_coordinator {
        let store = Arc::new(vendetta_library::store::Store::new(dir.join("store")));
        std::fs::create_dir_all(&dir)?;
        LibrarySetup {
            consumer: Consumer::remote(
                library::consume::socket(&state),
                store,
                dir.join("manifest.json"),
            ),
            served: None,
            gateway: None,
            service: None,
        }
    } else {
        let service = Service::open(&dir)?;
        let gateway = Gateway::new(vault.clone(), tokens, &state);
        if let Some(name) = admin_name(&client) {
            *gateway.admin.write().unwrap() = name;
        }
        let served = serve::start(&service, &gateway, &dir, true, serve::supervisor())?;
        LibrarySetup {
            consumer: Consumer::local(service.clone()),
            served: Some(served),
            gateway: Some(gateway),
            service: Some(service),
        }
    };
    let connect: share::Connect = if joined {
        let socket = library::consume::socket(&state);
        Arc::new(move || library::consume::connect(&socket))
    } else {
        let socket = dir.join(serve::PROVIDE);
        Arc::new(move || {
            let mut stream = std::os::unix::net::UnixStream::connect(&socket)
                .context("The library is not reachable")?;
            vendetta_library::wire::write_frame(&mut stream, &json!({"from": "local"}), &[])?;
            Ok(stream)
        })
    };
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
    let mut served_library = (0u64, None::<String>);
    let mut declare_again = Instant::now();
    let mut declared_revision = None::<u64>;
    client.subscribe(&[Topic::Proxy, Topic::Sandboxes, Topic::People])?;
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
                while !stop.load(Ordering::Acquire) {
                    for (name, error) in
                        watch.tick(&live, &|name, files| consumer.put_live(name, files))
                    {
                        eprintln!("vendetta-tools: live skill {name}: {error:#}");
                    }
                    let until = Instant::now() + vendetta_tools::share::REREAD;
                    while Instant::now() < until && !stop.load(Ordering::Acquire) {
                        std::thread::sleep(Duration::from_millis(100));
                    }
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
            // Joining or leaving a coordinator changes whose library this is.
            anyhow::ensure!(
                on_coordinator || vendetta_base::enrollment::enrolled() == joined,
                "enrollment changed: the library moves, so the plugin starts again"
            );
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
        if let (Some(gateway), Some(service)) = (&gateway, &service) {
            let library = service.view();
            let declared = library::references(&library);
            if library.revision != served_library.0 || served_library.1.is_none() {
                gateway.set_servers(&library.mcp);
                served_library = (library.revision, Some(format!("{declared:?}")));
            }
            // The references the servers read wait for the owner's word; a
            // declaration that failed is made again, the servers left as they are.
            if declared_revision != Some(library.revision) && Instant::now() >= declare_again {
                match vault.declare(&declared) {
                    Ok(_) => declared_revision = Some(library.revision),
                    Err(error) => {
                        eprintln!("vendetta-tools: declaring the servers' references: {error}");
                        declare_again = Instant::now() + RETRY_DECLARE;
                    }
                }
            }
            gateway.tick();
        }
        if let Some(items) = sharing.refresh(&skills, &servers, gateway.as_deref()) {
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
    if let Some(served) = served {
        served.stop();
    }
    if let Some(gateway) = &gateway {
        gateway.stop();
    }
    Ok(())
}
