//! The admin's git login for every machine and instance, without a copy:
//! one `git.sock` per target, which the worker names (`git_targets`), and
//! the `gitconfig` beside it that sends the target's git there. Only git's
//! smart-HTTP requests to a host of `[plugins.git-proxy.hosts]` go on, with
//! the admin's token from that host's `TokenSource`, held in memory only
//! (`vendetta_git_proxy::git`).
use anyhow::{Context, Result};
use clap::Parser;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, atomic::Ordering},
    thread,
    time::{Duration, Instant},
};
use vendetta_git_proxy::{
    git,
    listen::{
        Handler, Limits, Listener, REFUSED_FOR, Slots, Spot, listen, quiet_error, raise_open_files,
        remove_stale, stop_listener, write_gitconfig,
    },
};
use vendetta_protocol::{Client, Event, Heartbeat, Topic};
use vendetta_ui_common::plugin::{load_config, terminating, watch_termination};

const LIMITS: Limits = Limits {
    per_target: 8,
    per_person: 24,
    in_all: 64,
};
/// Targets are read again on the worker's events (`proxy`, a machine's or a
/// person's change), and this often besides.
const RESYNC: Duration = Duration::from_secs(10);
const ACTIVE: u64 = 2 * 60 * 1000;

#[derive(Parser)]
#[command(
    name = "vendetta-git-proxy",
    version,
    about = "The admin's git login for machines and instances; started by the notification worker"
)]
struct Cli {
    /// Config file; defaults to $VENDETTA_CONFIG, then the Vendetta config path.
    #[arg(long)]
    config: Option<PathBuf>,
}

/// `[plugins.git-proxy]`.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    #[serde(rename = "enabled")]
    _enabled: Option<bool>,
    #[serde(rename = "command")]
    _command: Option<Vec<String>>,
    /// `[plugins.git-proxy.hosts."HOST"]`.
    hosts: BTreeMap<String, git::HostSettings>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Config {
    plugins: Plugins,
    /// A person's worker: they use the admin's proxy and serve none.
    person: Option<toml::Value>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Plugins {
    #[serde(rename = "git-proxy")]
    proxy: Settings,
    #[serde(flatten)]
    _others: toml::Table,
}

/// One target as the worker names it.
#[derive(Clone, Debug, Deserialize, PartialEq)]
struct Target {
    id: String,
    kind: String,
    instance: Option<String>,
    machine: Option<String>,
    dir: PathBuf,
    /// `dir` as the target's own processes see it: the mount in a machine.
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

/// Serves a target: its socket, then its `gitconfig`, so a gitconfig always
/// names a socket that is there. With no hosts, nothing.
fn start(target: Target, hosts: &Arc<Vec<git::Host>>, slots: &Arc<Slots>) -> Live {
    let mut live = Live {
        target: target.clone(),
        listener: None,
        stats: Arc::default(),
        error: None,
    };
    let names: Vec<String> = hosts.iter().map(|host| host.name.clone()).collect();
    if names.is_empty() {
        remove_stale(&target.dir, git::SOCKET);
        remove_stale(&target.dir, git::CONFIG);
        return live;
    }
    let (hosts, stats, id) = (hosts.clone(), live.stats.clone(), target.id.clone());
    let handler: Handler = Arc::new(move |stream| {
        let context = git::Connection {
            id: id.clone(),
            hosts: hosts.clone(),
            stats: stats.clone(),
        };
        if let Err(error) = git::serve(stream, &context) {
            quiet_error(&context.id, &error);
        }
    });
    let served = listen(&target.spot(), git::SOCKET, slots, None, handler).and_then(|listener| {
        write_gitconfig(&target.spot(), &names)?;
        Ok(listener)
    });
    match served {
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
        remove_stale(&live.target.dir, git::CONFIG);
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
    let now = vendetta_git_proxy::now_ms();
    json!({
        // The hosts it serves: what people may take.
        "source": {"hosts": hosts.iter().map(|host| host.name.clone()).collect::<Vec<_>>()},
        "targets": targets.values().map(|live| {
            let used = live.stats.last_used_ms.load(Ordering::Relaxed);
            json!({
                "id": live.target.id,
                "kind": live.target.kind,
                "instance": live.target.instance,
                "machine": live.target.machine,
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
    if let Err(error) = run() {
        eprintln!("vendetta-git-proxy: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    vendetta_protocol::exit_on_panic();
    watch_termination()?;
    raise_open_files();
    let config: Config = load_config(cli.config.as_deref())?;
    let client = Client::from_env("git-proxy")?;
    let heartbeat = Heartbeat::new("Git proxy", Duration::from_secs(120));
    if config.person.is_some() {
        client.call("report_health", json!({"state": "unavailable"}))?;
        eprintln!("vendetta-git-proxy: people use the admin's proxy; idle");
        while !terminating() && !client.closed() {
            heartbeat.beat();
            thread::sleep(Duration::from_secs(1));
        }
        return Ok(());
    }
    let hosts = Arc::new(git::hosts(git::Settings {
        hosts: config.plugins.proxy.hosts,
    })?);
    if hosts.is_empty() {
        eprintln!("vendetta-git-proxy: no [plugins.git-proxy.hosts]; serving none");
    }
    let slots = Slots::new(LIMITS);
    client.subscribe(&[Topic::Proxy, Topic::Machines, Topic::People])?;
    client.call("report_health", json!({"state": "running"}))?;
    let mut targets: BTreeMap<String, Live> = BTreeMap::new();
    let mut synced = Instant::now() - RESYNC;
    let mut reported = String::new();
    // The first report goes at once, and again whenever the targets change.
    let mut report_at = Instant::now() - Duration::from_secs(2);
    while !terminating() {
        heartbeat.beat();
        anyhow::ensure!(!client.closed(), "Control connection closed");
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
                    wanted.get(*id) != Some(&live.target)
                        || (live.listener.is_none() && !hosts.is_empty())
                })
                .map(|(id, _)| id.clone())
                .collect();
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
    fn the_config_takes_hosts_and_nothing_of_claude() {
        let config: Config = toml::from_str(
            "[plugins.git-proxy.hosts.\"git.example.dev\"]\nusername = \"o\"\ntoken = { env = \"T\" }\npush = false\n",
        )
        .unwrap();
        assert_eq!(
            config.plugins.proxy.hosts.keys().collect::<Vec<_>>(),
            ["git.example.dev"]
        );
        assert!(
            toml::from_str::<Config>("[plugins.git-proxy]\ncredentials = \"x\"\n").is_err(),
            "a Claude setting was taken"
        );
    }

    #[test]
    fn a_target_gets_its_socket_then_its_gitconfig_and_loses_them_when_gone() {
        let directory = tempfile::tempdir().unwrap();
        let target = Target {
            id: "machine:m".into(),
            kind: "machine".into(),
            instance: None,
            machine: Some("m".into()),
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
        assert_eq!(state_of(&live, vendetta_git_proxy::now_ms()), "ready");
        // A restart keeps the gitconfig; a target that is gone loses it.
        stop(live, false);
        assert!(target.dir.join(git::CONFIG).exists());
        let live = start(target.clone(), &with_hosts, &slots);
        stop(live, true);
        assert!(!target.dir.join(git::SOCKET).exists() && !target.dir.join(git::CONFIG).exists());
        // No hosts configured: nothing served, nothing left.
        let live = start(target.clone(), &hosts(""), &slots);
        assert!(live.listener.is_none() && live.error.is_none());
        assert!(!target.dir.join(git::SOCKET).exists() && !target.dir.join(git::CONFIG).exists());
        assert_eq!(state_of(&live, 0), "waiting");
        stop(live, true);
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
