//! The admin's skills and MCP gateway for every sandbox and person: each
//! target the worker names gets its picked skills copied into its folder and
//! one MCP server, the gateway, on its own socket, listing the tools picked
//! for it and calling each on its server, run as the admin here. Nothing of
//! the Claude login: that is the Claude proxy's.
use anyhow::{Context, Result};
use clap::Parser;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use vendetta_protocol::{Client, Event, Heartbeat, Topic};
use vendetta_tools::{
    listen::{Spot, raise_open_files},
    share::{self, Picked, Sharing},
};
use vendetta_ui_common::plugin::{plugin_table, terminating};

/// Targets are read again on the worker's events, and this often besides.
const RESYNC: Duration = Duration::from_secs(10);
/// How often the targets' states go to the worker, when they changed;
/// `VENDETTA_TEST_TOOLS_REPORT_MS` in a test.
const REPORT: Duration = Duration::from_secs(2);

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

/// `[plugins.tools]`.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    #[serde(rename = "enabled")]
    _enabled: Option<bool>,
    #[serde(rename = "command")]
    _command: Option<Vec<String>>,
    /// Claude's credentials file: the admin's own sign-ins to HTTP servers.
    credentials: Option<PathBuf>,
    claude_dir: Option<PathBuf>,
    agents_dir: Option<PathBuf>,
    claude_json: Option<PathBuf>,
    /// Files the admin cleared after the scan flagged them.
    reviewed: Vec<String>,
    /// Servers added by hand: `[plugins.tools.upstreams.NAME]`.
    upstreams: BTreeMap<String, share::added::Added>,
    /// Whether this gateway's own servers and skills are offered to the
    /// fleet's other gateways (nothing reaches a target there until picked).
    offer: Option<bool>,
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

fn expand(path: &Path, home: &Path) -> PathBuf {
    match path.strip_prefix("~") {
        Ok(rest) => home.join(rest),
        Err(_) => path.to_path_buf(),
    }
}

fn report(targets: &BTreeMap<String, Live>) -> Value {
    json!({
        "targets": targets.values().map(|live| json!({
            "id": live.target.id,
            "kind": live.target.kind,
            "instance": live.target.instance,
            "sandbox": live.target.sandbox,
            "state": if live.share.error.is_some() { "error" } else { "ready" },
            "error": live.share.error,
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
    vendetta_protocol::run_main("vendetta-tools", run);
}

/// How long the worker has to check a session's caller token.
const CALLER_CHECK: Duration = Duration::from_secs(10);

fn run() -> Result<()> {
    let cli = Cli::parse();
    vendetta_protocol::supervise()?;
    raise_open_files();
    let config = plugin_table::<Settings>(cli.config.as_deref(), "tools")?;
    let person = config.person;
    let settings = config.settings.unwrap_or_default();
    let home = PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?);
    let client = Arc::new(Client::from_env("tools")?);
    let heartbeat = Heartbeat::new("Tools", Duration::from_secs(120));
    if person {
        return vendetta_protocol::idle(
            &client,
            &heartbeat,
            "vendetta-tools: people use the admin's tools; idle",
        );
    }
    let credentials = expand(
        settings
            .credentials
            .as_deref()
            .unwrap_or(Path::new("~/.claude/.credentials.json")),
        &home,
    );
    let paths = share::Settings {
        claude_dir: settings.claude_dir,
        agents_dir: settings.agents_dir,
        claude_json: settings.claude_json,
        reviewed: settings.reviewed,
    };
    let mut sharing = Sharing::new(
        &paths,
        &home,
        &vendetta_protocol::state_directory(),
        &credentials,
    );
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    sharing.add(settings.upstreams, stop.clone());
    {
        let client = client.clone();
        *sharing.gateway.callers.write().unwrap() =
            Some(Arc::new(move |target: &str, token: &str| {
                client
                    .call_timeout(
                        "tools_caller",
                        json!({"target": target, "token": token}),
                        CALLER_CHECK,
                    )
                    .is_ok()
            }));
    }
    if let Some(name) = admin_name(&client) {
        *sharing.gateway.admin.write().unwrap() = name;
    }
    if settings.offer != Some(false)
        && let Err(error) = sharing.provide(&vendetta_protocol::state_directory())
    {
        eprintln!("vendetta-tools: offering to the fleet: {error:#}");
    }
    client.subscribe(&[Topic::Proxy, Topic::Sandboxes, Topic::People])?;
    client.call("report_health", json!({"state": "running"}))?;
    let reloads = share::reload::Reloads::start(client.clone())?;
    let mut targets: BTreeMap<String, Live> = BTreeMap::new();
    // While a picker is open: the other gateways to show, everything listed.
    let mut browse: Option<Vec<String>> = None;
    let offered = settings.offer != Some(false);
    let mut synced = Instant::now() - RESYNC;
    let mut reported = String::new();
    let report_every = vendetta_tools::timer("TOOLS_REPORT", REPORT);
    let mut report_at = Instant::now() - report_every;
    while !terminating() {
        heartbeat.beat();
        anyhow::ensure!(!client.closed(), "Control connection closed");
        let event = client.next_event(Duration::from_millis(500))?;
        if let Some(Event::UiCall { .. } | Event::UiWanted { .. }) = &event {
            continue;
        }
        if event.is_some() || synced.elapsed() >= RESYNC {
            synced = Instant::now();
            let answer = client.call("tools_targets", json!({}))?;
            browse = (answer["browse"] == true).then(|| {
                answer["providers"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|provider| provider.as_str().map(str::to_owned))
                    .filter(|provider| vendetta_tools::gateway::fleet::valid_provider(provider))
                    .collect()
            });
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
        if let Some(items) = sharing.refresh() {
            client.call("share_items_report", items)?;
        }
        let picks: Vec<&Picked> = targets.values().map(|live| &live.target.shared).collect();
        sharing.upkeep(&picks, browse.as_deref());
        let mut reload = BTreeSet::new();
        for live in targets.values_mut() {
            let before = live.share.error.clone();
            if sharing.sync(
                &mut live.share,
                &live.target.spot(),
                &live.target.shared,
                &live.target.bridge,
            ) {
                reload.insert(live.target.instance.clone());
            }
            if live.share.error != before {
                report_at = Instant::now() - report_every;
            }
        }
        reloads.ask(reload);
        if report_at.elapsed() >= report_every {
            report_at = Instant::now();
            let mut value = report(&targets);
            value["offered"] = json!(offered);
            let text = value.to_string();
            if text != reported {
                client.call("tools_report", value)?;
                reported = text;
            }
        }
    }
    for (_, live) in std::mem::take(&mut targets) {
        Sharing::stop(live.share);
    }
    sharing.stop_providing();
    stop.store(true, std::sync::atomic::Ordering::Release);
    sharing.gateway.stop();
    Ok(())
}
