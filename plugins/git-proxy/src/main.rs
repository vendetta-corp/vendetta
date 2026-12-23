//! The admin's git login for every sandbox and instance, without a copy:
//! one `git.sock` per target, which the worker names (`git_targets`), and
//! the `gitconfig` beside it that sends the target's git there. Only git's
//! smart-HTTP requests to a host of `[plugins.git-proxy.hosts]` go on, with
//! the admin's token from that host's `TokenSource`, held in memory only
//! (`vendetta_git_proxy::git`).
mod status;

use anyhow::{Context, Result};
use clap::Parser;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};
use vendetta_git_proxy::git;
use vendetta_plugin_rt::plugin_table;
use vendetta_protocol::{Event, Topic};
use vendetta_protocol_rt::{Client, Heartbeat, SocketFile};
use vendetta_socket_proxy::listen::{
    Handler, Limits, Listener, REFUSED_FOR, Slots, Spot, quiet_error, stop_listener,
};

const LIMITS: Limits = Limits {
    per_target: 8,
    per_person: 24,
    in_all: 64,
};
/// Targets are read again on the worker's events (`proxy`, a sandbox's or a
/// person's change), and this often besides.
const RESYNC: Duration = Duration::from_secs(10);
const ACTIVE: u64 = 2 * 60 * 1000;
/// On a coordinator, each target is a whole worker (docs/dev/coordinator-proxies.md).
const COORDINATOR_LIMITS: Limits = Limits {
    per_target: 32,
    per_person: 32,
    in_all: 128,
};

#[derive(Parser)]
#[command(
    name = "vendetta-git-proxy",
    bin_name = "vendetta git-proxy",
    version,
    about = "The admin's git login for sandboxes and instances; started by the notification worker"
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
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(clap::Subcommand)]
enum Command {
    /// The hosts it serves, and each target's state and use; never a token.
    Status {
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
}

/// Your git login for your sandboxes and people's: clone, fetch, and push to the hosts you name, the token kept on your side.
#[derive(Default, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    #[serde(rename = "enabled")]
    #[schemars(skip)]
    _enabled: Option<bool>,
    /// The git hosts served, each under its lowercase host name
    /// (`[plugins.git-proxy.hosts."github.com"]`); none by default.
    hosts: BTreeMap<String, git::HostSettings>,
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
}

struct Live {
    target: Target,
    listener: Option<Listener>,
    stats: Arc<git::Stats>,
    error: Option<String>,
}

impl Live {
    /// Whether its socket is served and still there: one its folder lost,
    /// as a sandbox project removed and remade by its name, is served again.
    fn serving(&self) -> bool {
        self.listener.as_ref().is_some_and(Listener::present)
    }
}

/// Serves a target: its socket, then its `gitconfig`, so a gitconfig always
/// names a socket that is there. With no hosts, nothing.
fn start(target: Target, hosts: &Arc<Vec<git::Host>>, slots: &Arc<Slots>) -> Live {
    let mut live = Live {
        target: target.clone(),
        listener: None,
        stats: Arc::default(),
        error: None,
    };
    if hosts.is_empty() {
        SocketFile::remove_dead(&target.dir.join(git::SOCKET));
        git::remove_gitconfig(&target.dir);
        return live;
    }
    let (served, stats, id) = (hosts.clone(), live.stats.clone(), target.id.clone());
    let handler: Handler = Arc::new(move |stream| {
        let context = git::Connection {
            id: id.clone(),
            hosts: served.clone(),
            stats: stats.clone(),
        };
        if let Err(error) = git::serve(stream, &context) {
            quiet_error(&context.id, &error);
        }
    });
    match git::serve_target(&target.spot(), hosts, slots, handler) {
        Ok(listener) => live.listener = Some(listener),
        Err(error) => {
            let text = format!("{error:#}");
            eprintln!("vendetta-git-proxy: {}: {text}", target.id);
            live.error = Some(text);
        }
    }
    live
}

/// Stops a target's socket; `forget` also removes its `gitconfig`, when the
/// target is gone (a restart keeps it, so git keeps its remotes' rewrite).
fn stop(live: Live, forget: bool) {
    if let Some(listener) = live.listener {
        stop_listener(listener);
    }
    if forget {
        git::remove_gitconfig(&live.target.dir);
    }
}

fn state_of(live: &Live, now: u64) -> &'static str {
    let refused = live
        .listener
        .as_ref()
        .map_or(0, |listener| listener.refused_ms.load(Ordering::Relaxed));
    if live.error.is_some() {
        "error"
    } else if live.listener.is_none() {
        "waiting"
    } else if refused > 0 && refused + REFUSED_FOR > now {
        "refused"
    } else if live.stats.last_used_ms.load(Ordering::Relaxed) + ACTIVE > now {
        "active"
    } else {
        "ready"
    }
}

fn report(targets: &BTreeMap<String, Live>, hosts: &[git::Host]) -> Value {
    let now = vendetta_socket_proxy::now_ms();
    json!({
        // The hosts it serves: what people may take.
        "source": {"hosts": hosts.iter().map(|host| host.name.clone()).collect::<Vec<_>>()},
        "targets": targets.values().map(|live| {
            let used = live.stats.last_used_ms.load(Ordering::Relaxed);
            json!({
                "id": live.target.id,
                "kind": live.target.kind,
                "instance": live.target.instance,
                "sandbox": live.target.sandbox,
                "state": state_of(live, now),
                "last_used_ms": (used > 0).then_some(used),
                "requests": live.stats.requests.load(Ordering::Relaxed),
                "refused": live.stats.refused.load(Ordering::Relaxed),
                "error": live.error,
            })
        }).collect::<Vec<_>>(),
    })
}

fn main() {
    vendetta_protocol_rt::run_main("vendetta-git-proxy", run);
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    if let Some(Command::Status { json }) = cli.command {
        return status::command(json);
    }
    vendetta_protocol_rt::supervise()?;
    vendetta_protocol_rt::raise_open_files();
    let config = plugin_table::<Settings>(cli.config.as_deref(), "git-proxy")?;
    let client = Client::from_env("git-proxy")?;
    let heartbeat = Heartbeat::new("Git proxy", Duration::from_secs(120));
    if config.person {
        return vendetta_protocol_rt::idle(
            &client,
            &heartbeat,
            "vendetta-git-proxy: people use the admin's proxy; idle",
        );
    }
    let hosts = Arc::new(git::hosts(git::Settings {
        hosts: config.settings.unwrap_or_default().hosts,
    })?);
    if hosts.is_empty() {
        eprintln!("vendetta-git-proxy: no [plugins.git-proxy.hosts]; serving none");
    }
    let slots = Slots::new(if vendetta_socket_proxy::on_coordinator() {
        COORDINATOR_LIMITS
    } else {
        LIMITS
    });
    client.subscribe(&[Topic::Proxy, Topic::Sandboxes, Topic::People])?;
    client.call("report_health", json!({"state": "running"}))?;
    let mut targets: BTreeMap<String, Live> = BTreeMap::new();
    let mut lost = std::collections::BTreeSet::new();
    let mut synced = Instant::now() - RESYNC;
    let mut reported = String::new();
    // The first report goes at once, and again whenever the targets change.
    let mut report_at = Instant::now() - Duration::from_secs(2);
    while heartbeat.running(&client)? {
        let event = client.next_event(Duration::from_millis(500))?;
        if matches!(event, Some(Event::UiCall { .. } | Event::UiWanted { .. })) {
            continue;
        }
        if event.is_some() || synced.elapsed() >= RESYNC {
            synced = Instant::now();
            let listed = client.call("git_targets", json!({}))?;
            let wanted: Vec<Target> = serde_json::from_value(listed["targets"].clone())
                .context("The worker's targets")?;
            let wanted: BTreeMap<String, Target> = wanted
                .into_iter()
                .map(|target| (target.id.clone(), target))
                .collect();
            let gone: Vec<String> = targets
                .iter()
                .filter(|(id, live)| {
                    wanted.get(*id) != Some(&live.target) || (!hosts.is_empty() && !live.serving())
                })
                .map(|(id, _)| id.clone())
                .collect();
            // A target whose socket vanished is served again only once the folder
            // holding its own is there (a sandbox being removed has none).
            lost.retain(|id| wanted.contains_key(id));
            lost.extend(gone.iter().filter(|id| wanted.contains_key(*id)).cloned());
            for id in gone {
                if let Some(live) = targets.remove(&id) {
                    let forget = !wanted.contains_key(&id);
                    stop(live, forget);
                }
            }
            if targets.keys().ne(wanted.keys()) {
                report_at = Instant::now() - Duration::from_secs(2);
            }
            for (id, target) in wanted {
                if lost.contains(&id) && !vendetta_socket_proxy::listen::serve_again(&target.dir) {
                    continue;
                }
                lost.remove(&id);
                targets
                    .entry(id)
                    .or_insert_with(|| start(target, &hosts, &slots));
            }
        }
        if report_at.elapsed() >= Duration::from_secs(2) {
            report_at = Instant::now();
            let value = report(&targets, &hosts);
            let text = value.to_string();
            if text != reported {
                client.call("git_report", value)?;
                reported = text;
            }
        }
    }
    for (_, live) in std::mem::take(&mut targets) {
        stop(live, false);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn hosts(git: &str) -> Arc<Vec<git::Host>> {
        let settings: git::Settings = toml::from_str(git).unwrap();
        Arc::new(git::hosts(settings).unwrap())
    }

    #[test]
    fn settings_schema_is_current() {
        vendetta_protocol::plugin_settings::check_settings_schema::<Settings>("git-proxy");
    }

    #[test]
    fn the_config_takes_hosts_and_nothing_of_claude() {
        let config = vendetta_plugin_rt::parse_plugin_table::<Settings>(
            "[plugins.git-proxy.hosts.\"git.example.dev\"]\nusername = \"o\"\ntoken = { env = \"T\" }\npush = false\n", "git-proxy")
        .unwrap();
        assert_eq!(
            config
                .settings
                .unwrap_or_default()
                .hosts
                .keys()
                .collect::<Vec<_>>(),
            ["git.example.dev"]
        );
        assert!(
            vendetta_plugin_rt::parse_plugin_table::<Settings>(
                "[plugins.git-proxy]\ncredentials = \"x\"\n",
                "git-proxy"
            )
            .is_err(),
            "a Claude setting was taken"
        );
    }

    #[test]
    fn a_target_gets_its_socket_then_its_gitconfig_and_loses_them_when_gone() {
        let directory = tempfile::tempdir().unwrap();
        let target = Target {
            id: "sandbox:m".into(),
            kind: "sandbox".into(),
            instance: None,
            sandbox: Some("m".into()),
            dir: directory.path().join("m/git"),
            inside: "/run/vendetta-git".into(),
        };
        let with_hosts =
            hosts("[hosts.\"git.example.dev\"]\nusername = \"o\"\ntoken = { env = \"T\" }\n");
        let slots = Slots::new(LIMITS);
        let live = start(target.clone(), &with_hosts, &slots);
        assert!(live.error.is_none(), "{:?}", live.error);
        let config = std::fs::read_to_string(target.dir.join(git::CONFIG)).unwrap();
        assert!(
            config.contains("socks5h://localhost/run/vendetta-git/git.sock"),
            "{config}"
        );
        let mode =
            |path: &std::path::Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            (
                mode(&target.dir),
                mode(&target.dir.join(git::SOCKET)),
                mode(&target.dir.join(git::CONFIG))
            ),
            (0o700, 0o600, 0o600)
        );
        assert_eq!(state_of(&live, vendetta_socket_proxy::now_ms()), "ready");
        // A restart keeps the gitconfig; a target that is gone loses it.
        stop(live, false);
        assert!(target.dir.join(git::CONFIG).exists());
        let live = start(target.clone(), &with_hosts, &slots);
        stop(live, true);
        assert!(!target.dir.join(git::SOCKET).exists() && !target.dir.join(git::CONFIG).exists());
        // Its folder removed and made again, as a sandbox project removed and remade by its
        // name: no longer served, so the next sync serves it again.
        let live = start(target.clone(), &with_hosts, &slots);
        assert!(live.serving());
        std::fs::remove_dir_all(&target.dir).unwrap();
        std::fs::create_dir(&target.dir).unwrap();
        assert!(!live.serving());
        stop(live, true);
        // No hosts configured: nothing served, nothing left.
        let live = start(target.clone(), &hosts(""), &slots);
        assert!(live.listener.is_none() && live.error.is_none());
        assert!(!target.dir.join(git::SOCKET).exists() && !target.dir.join(git::CONFIG).exists());
        assert_eq!(state_of(&live, 0), "waiting");
        stop(live, true);
    }

    #[test]
    fn a_target_another_proxy_took_over_keeps_its_socket_and_gitconfig() {
        let directory = tempfile::tempdir().unwrap();
        let target = Target {
            id: "sandbox:m".into(),
            kind: "sandbox".into(),
            instance: None,
            sandbox: Some("m".into()),
            dir: directory.path().join("m/git"),
            inside: "/run/vendetta-git".into(),
        };
        let with_hosts =
            hosts("[hosts.\"git.example.dev\"]\nusername = \"o\"\ntoken = { env = \"T\" }\n");
        let slots = Slots::new(LIMITS);
        let live = start(target.clone(), &with_hosts, &slots);
        let (socket, config) = (target.dir.join(git::SOCKET), target.dir.join(git::CONFIG));
        let (_listener, file) = SocketFile::bind(&socket).unwrap();
        std::fs::write(&config, "theirs").unwrap();
        assert!(!live.serving());
        stop(live, true);
        assert!(file.present());
        // Nor does one with no hosts to serve take what another serves.
        stop(start(target, &hosts(""), &slots), true);
        assert!(file.present());
        assert_eq!(std::fs::read_to_string(&config).unwrap(), "theirs");
    }

    #[test]
    fn a_gitconfig_that_cannot_be_written_leaves_no_socket() {
        let directory = tempfile::tempdir().unwrap();
        let target = Target {
            id: "sandbox:m".into(),
            kind: "sandbox".into(),
            instance: None,
            sandbox: Some("m".into()),
            dir: directory.path().join("m/git"),
            inside: "/run/vendetta-git".into(),
        };
        std::fs::create_dir_all(target.dir.join(git::CONFIG)).unwrap();
        let with_hosts =
            hosts("[hosts.\"git.example.dev\"]\nusername = \"o\"\ntoken = { env = \"T\" }\n");
        let live = start(target.clone(), &with_hosts, &Slots::new(LIMITS));
        assert!(live.error.is_some() && live.listener.is_none());
        assert!(!target.dir.join(git::SOCKET).exists());
    }

    #[test]
    fn the_report_names_hosts_and_counts_never_a_token() {
        let with_hosts =
            hosts("[hosts.\"git.example.dev\"]\nusername = \"o\"\ntoken = { env = \"T\" }\n");
        let value = report(&BTreeMap::new(), &with_hosts);
        assert_eq!(
            value,
            json!({"source": {"hosts": ["git.example.dev"]}, "targets": []})
        );
    }
}
