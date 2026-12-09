//! `vendetta coordinator`: the mode that holds what one owner's workers share
//! and links them (docs/coordinator.md, docs/dev/coordinator.md). It is the
//! same binary with its own config (`coordinator.toml`) and state
//! (`vendetta-coordinator`), hence its own control socket; it runs no host,
//! harness, scheduler, or agent. Workers dial its `/v1/worker` WebSocket,
//! which carries `crates/link`'s envelope; the worker's side is
//! `src/worker/coordinator.rs`.

pub mod credentials;
pub mod enroll;
pub mod leases;
pub mod link;
pub mod master;
pub mod places;
pub mod plugins;
pub mod projects;
pub mod proxies;
pub mod registry;
pub mod rollout;
pub mod route;
pub mod schedules;
pub mod serve;
pub mod setup;
pub mod shared;
pub mod status;
pub mod tools;

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    time::Duration,
};
use vendetta_protocol::{
    BuildInfo,
    rpc::coordinator::{Join, Joined, Lease, LinkHello, Release},
};

/// The coordinator's commands, and the worker's `join` and `leave`.
#[derive(clap::Subcommand, Debug)]
pub enum Command {
    /// Run the coordinator: its control socket, and the workers' link on `listen`.
    Run,
    /// Write a minimal coordinator.toml, then enable and start the coordinator's
    /// service (systemd user unit, or launchd agent).
    Setup {
        /// Where workers dial: a loopback address.
        #[arg(long, default_value = "127.0.0.1:8760")]
        listen: SocketAddr,
        /// The URL workers join with, as they reach it.
        #[arg(long)]
        public_url: Option<String>,
        /// The worker that runs the Master; the first enrolled when absent.
        #[arg(long)]
        master_worker: Option<String>,
        /// Replace an existing coordinator.toml.
        #[arg(long)]
        force: bool,
    },
    /// Make a single-use code a worker joins with: 10 minutes, 5 tries.
    Invite {
        /// The joining worker's name; else the name it gives.
        name: Option<String>,
    },
    /// Join this worker to the coordinator at URL with an invite's CODE;
    /// `-` reads it from stdin, so it is in no process's argv.
    Join {
        url: String,
        code: String,
        /// This worker's name; its host name when absent.
        #[arg(long)]
        name: Option<String>,
        /// A tag for placing work on this worker; repeat for more.
        #[arg(long = "tag")]
        tags: Vec<String>,
    },
    /// Leave this worker's coordinator: its token is revoked, and it works alone.
    Leave,
    /// Pair a device with the coordinator's app: a one-time code, as `vendetta app pair`.
    Pair {
        #[arg(long)]
        json: bool,
    },
    /// This worker's link: off, linking, linked, or unreachable, with its url,
    /// id, the Master's worker, and the leases it holds.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// The devices paired with the coordinator's app, as JSON, as `vendetta app devices`.
    Devices,
    /// Revoke a device paired with the coordinator's app, by its ID as `devices` lists it,
    /// here and on every worker it was copied to.
    Revoke { id: String },
    /// Unenroll a worker, by name or id: its token is refused from now on.
    Remove { name: String },
    /// The enrolled workers, linked or not.
    Workers {
        #[arg(long)]
        json: bool,
    },
    /// The releases workers uploaded (`vendetta release publish`), newest first.
    Releases,
    /// Update the coordinator, then every enrolled worker together, to REVISION,
    /// all rolled back if any is not healthy; without REVISION, the last rollout.
    Rollout {
        revision: Option<String>,
        #[arg(long)]
        json: bool,
    },
}

pub fn command(config: Option<PathBuf>, command: Command) -> Result<()> {
    match command {
        Command::Run => serve::run(),
        Command::Setup {
            listen,
            public_url,
            master_worker,
            force,
        } => setup::command(setup::Setup {
            listen,
            public_url,
            master_worker,
            force,
        }),
        Command::Invite { name } => enroll::invite_command(name),
        Command::Remove { name } => enroll::remove_command(&name),
        Command::Workers { json } => enroll::workers_command(json),
        Command::Releases => rollout::releases_command(),
        Command::Rollout { revision, json } => rollout::rollout_command(revision, json),
        Command::Join {
            url,
            code,
            name,
            tags,
        } => {
            let code = invite_code(code, std::io::stdin().lock())?;
            crate::worker::coordinator::join(config, &url, &code, name, tags)
        }
        Command::Leave => crate::worker::coordinator::leave(config),
        Command::Pair { json } => plugins::pair(json),
        Command::Status { json } => status::command(json),
        Command::Devices => plugins::devices(),
        Command::Revoke { id } => plugins::revoke(&id),
    }
}

/// The coordinator's state: `$XDG_STATE_HOME/vendetta-coordinator`.
pub fn state_directory() -> PathBuf {
    vendetta_protocol::state_directory().with_file_name("vendetta-coordinator")
}

/// Its control socket, named for its state as a worker's is.
pub fn socket_path() -> Result<PathBuf> {
    let runtime = vendetta_protocol::runtime_directory()
        .context("XDG_RUNTIME_DIR is required for the control socket")?;
    Ok(vendetta_protocol::socket_path_in(
        &runtime,
        &state_directory(),
    ))
}

/// `$XDG_CONFIG_HOME/vendetta/coordinator.toml`.
pub fn config_path() -> PathBuf {
    crate::config::default_path().with_file_name("coordinator.toml")
}

/// The plugins a coordinator may run.
const PLUGINS: &[&str] = &[
    "app",
    "ntfy",
    "claude-proxy",
    "git-proxy",
    "tools",
    "webhooks",
];

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// Where workers dial, loopback only: TLS comes from `tailscale serve` or a reverse proxy.
    pub listen: SocketAddr,
    /// The URL workers join with, as they reach it.
    pub public_url: Option<String>,
    /// The worker that runs the Master.
    pub master_worker: Option<String>,
    /// `notify` or `auto`.
    pub updates: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            listen: SocketAddr::from(([127, 0, 0, 1], 8760)),
            public_url: None,
            master_worker: None,
            updates: "notify".into(),
        }
    }
}

/// `coordinator.toml`, read whole: `[coordinator]`, and `[plugins.*]` for
/// [`PLUGINS`] only. Any other section is refused.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    pub coordinator: Settings,
    pub plugins: toml::Table,
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(raw) => Self::parse(&raw).with_context(|| format!("Read {}", path.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error).with_context(|| format!("Read {}", path.display())),
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        let mut table: toml::Table = toml::from_str(raw)?;
        let coordinator: Settings = match table.remove("coordinator") {
            Some(value) => value.try_into().context("[coordinator]")?,
            None => Settings::default(),
        };
        let plugins = match table.remove("plugins") {
            Some(toml::Value::Table(plugins)) => plugins,
            Some(_) => bail!("plugins must be a table"),
            None => toml::Table::new(),
        };
        if let Some(other) = table.keys().next() {
            bail!("A coordinator's config takes [coordinator] and [plugins] only, not {other}");
        }
        for name in plugins.keys() {
            ensure!(
                PLUGINS.contains(&name.as_str()),
                "A coordinator runs the {} plugins only, not {name}",
                PLUGINS.join(", ")
            );
        }
        webhook_secrets(&plugins)?;
        ensure!(
            coordinator.listen.ip().is_loopback(),
            "[coordinator] listen must be a loopback address; TLS comes from `tailscale serve` or a reverse proxy"
        );
        ensure!(
            matches!(coordinator.updates.as_str(), "notify" | "auto"),
            "[coordinator] updates must be notify or auto"
        );
        if let Some(url) = &coordinator.public_url {
            endpoint(url).context("[coordinator] public_url")?;
        }
        Ok(Self {
            coordinator,
            plugins,
        })
    }
}

/// The link's own lines, beside the envelope's channels and pipes. A
/// worker's first line is `hello`, `join`, or `leave`; the coordinator
/// answers `welcome`, `joined`, `left`, or `refused`. `ping` and `pong` keep
/// a link alive both ways. `leases` tells a linked worker every grant, at
/// welcome and whenever they change.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Own {
    Hello(LinkHello),
    Join(Join),
    Leave {
        worker_id: String,
        token: String,
    },
    Welcome {
        worker_id: String,
        build: BuildInfo,
        /// The worker that runs the Master; none while no worker can.
        #[serde(default)]
        master: Option<MasterWorker>,
        /// The proxies this coordinator runs for its workers (`proxies.rs`).
        #[serde(default)]
        proxies: Proxies,
    },
    /// Worker to coordinator: pipe `s` of the worker's, joined to `socket`
    /// (`claude.sock`, `git.sock`, or `shared/mcp/NAME.sock`) in the folder
    /// of its proxy target `target` (`proxies.rs`).
    Connect {
        s: u32,
        target: String,
        socket: String,
    },
    /// Coordinator to worker: the sockets and files the coordinator's
    /// proxies keep in each of its targets' folders, every one, whenever any
    /// changed; a folder's files only when they changed.
    ProxyFolders {
        folders: Vec<proxies::Folder>,
    },
    Joined(Joined),
    Left,
    Refused {
        error: String,
    },
    Leases {
        grants: Vec<Lease>,
    },
    /// The coordinator's app's paired devices, merged into a worker's own,
    /// and the token digests of those revoked through it, which go.
    Devices {
        devices: serde_json::Value,
        #[serde(default)]
        revoked: Vec<String>,
        /// The public web push key the coordinator's app pushes with.
        #[serde(default)]
        web_push_key: Option<String>,
    },
    /// A worker's own paired devices and its app's web push key, at link and
    /// whenever they change: the coordinator adopts them.
    Paired {
        devices: Vec<serde_json::Value>,
        #[serde(default)]
        web_push: Option<serde_json::Value>,
    },
    /// A linked worker's app's read markers by `fleet_key`, whole, at link and
    /// whenever they change: the coordinator's app reads its chats up to them.
    Reads {
        reads: vendetta_protocol::app_reads::Reads,
    },
    /// On a worker's link: every synced credential's version, when any changed.
    Credentials {
        versions: Vec<(String, u64)>,
    },
    Ping,
    Pong,
    /// A release, a worker's own, uploaded: its archive follows as binary
    /// messages, then `upload_end`. Answered `uploaded` or `refused`.
    Upload {
        worker_id: String,
        token: String,
        release: Release,
    },
    UploadEnd,
    Uploaded {
        name: String,
    },
    /// A worker asks for `revision` for its platform: `release`, then the
    /// archive as binary messages, then `fetch_end`; or `refused`.
    Fetch {
        worker_id: String,
        token: String,
        revision: String,
    },
    Release(Release),
    FetchEnd,
    /// What a worker's apply or rollback did, for the rollout: `applied`,
    /// `rolled_back`, or `rollback_failed`. Answered `noted`.
    UpdateReport {
        worker_id: String,
        token: String,
        revision: String,
        state: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    Noted,
    /// On a worker's link, from the coordinator: install `revision`.
    Update {
        revision: String,
    },
    /// On a worker's link: return to what the last update replaced.
    Rollback {
        revision: String,
    },
    /// The worker that runs the Master, told again whenever it changes.
    Master(Option<MasterWorker>),
    /// A store the coordinator holds for every worker, whole: `teams` or
    /// `mutes`, at its welcome and whenever it changes.
    Shared {
        store: String,
        version: u64,
        value: serde_json::Value,
    },
    /// Every schedule the coordinator keeps, each with its target: at
    /// welcome and whenever they change.
    Schedules {
        version: u64,
        records: Vec<vendetta_scheduler::Record>,
    },
}

pub use vendetta_protocol::rpc::coordinator::{MasterWorker, Proxies};

pub type Line = vendetta_link::Line<Own>;

/// How long a link may be silent, pings included, before it ends.
pub fn silence() -> Duration {
    vendetta_protocol::timer("LINK_SILENCE", vendetta_link::SILENCE)
}

/// How often a linked worker pings.
pub fn ping_every() -> Duration {
    silence() / 3
}

/// The `/v1/worker` endpoint of a coordinator `url`: `http`, `https`,
/// `ws`, or `wss`, with no path but `/`.
pub fn endpoint(url: &str) -> Result<String> {
    let url = url.trim_end_matches('/');
    let (scheme, rest) = url
        .split_once("://")
        .context("A coordinator URL starts with https://, http://, wss://, or ws://")?;
    let scheme = match scheme {
        "https" | "wss" => "wss",
        "http" | "ws" => "ws",
        _ => bail!("A coordinator URL starts with https://, http://, wss://, or ws://"),
    };
    ensure!(
        !rest.is_empty()
            && !rest.contains(['/', '?', '#', '@'])
            && !rest.chars().any(|c| c.is_whitespace() || c.is_control()),
        "A coordinator URL is its scheme and host, with an optional port"
    );
    Ok(format!("{scheme}://{rest}/v1/worker"))
}

/// The app endpoint these `[plugins]` tables run, as devices reach it:
/// `[plugins.app] public_url` as `wss://HOST[:PORT]/v1`; none while it is off
/// or has none.
pub fn app_url(plugins: &toml::Table) -> Option<String> {
    let app = plugins.get(vendetta_plugins::APP)?;
    if app.get("enabled").and_then(toml::Value::as_bool) == Some(false) {
        return None;
    }
    app_endpoint(app.get("public_url")?.as_str()?)
}

/// `https://host:port/` as `wss://host:port/v1`; `http` as `ws`.
pub fn app_endpoint(url: &str) -> Option<String> {
    let (scheme, rest) = url.trim_end_matches('/').split_once("://")?;
    let scheme = match scheme {
        "https" | "wss" => "wss",
        "http" | "ws" => "ws",
        _ => return None,
    };
    let rest = rest.strip_suffix("/v1").unwrap_or(rest);
    (!rest.is_empty()).then(|| format!("{scheme}://{rest}/v1"))
}

pub use vendetta_protocol::now_ms_i64 as now_ms;
pub use vendetta_secrets::sealed::random;

/// Lowercase hex SHA-256.
pub fn digest(value: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(value.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The most a coordinator's state file holds.
pub const MAX_STATE: u64 = 64 * 1024 * 1024;

/// The coordinator's hooks read their secrets on its host, from an
/// environment variable or a command: a password manager's reference is
/// read through a worker's own config, which names no hook of the
/// coordinator's.
fn webhook_secrets(plugins: &toml::Table) -> Result<()> {
    let hooks = plugins
        .get("webhooks")
        .and_then(|webhooks| webhooks.get("hooks"))
        .and_then(toml::Value::as_table);
    for (name, hook) in hooks.into_iter().flatten() {
        ensure!(
            hook.get("secret")
                .and_then(|secret| secret.get("secret"))
                .is_none(),
            "[plugins.webhooks.hooks.{name}] secret: a coordinator's hook reads its secret from `env` or `command`, not `secret`"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn its_app_url_is_the_app_tables_public_url_while_on() {
        let plugins = |raw: &str| Config::parse(raw).unwrap().plugins;
        assert_eq!(
            app_url(&plugins(
                "[plugins.app]\npublic_url = 'https://fleet.example:8743/'\n"
            ))
            .as_deref(),
            Some("wss://fleet.example:8743/v1")
        );
        assert_eq!(
            app_url(&plugins(
                "[plugins.app]\nenabled = false\npublic_url = 'wss://fleet.example/v1'\n"
            )),
            None
        );
        assert_eq!(app_url(&plugins("")), None);
    }

    #[test]
    fn a_coordinators_config_takes_its_own_sections_only() {
        let config = Config::parse(
            "[coordinator]\nlisten = \"127.0.0.1:9000\"\nmaster_worker = \"arch\"\n[plugins.app]\nenabled = true\n",
        )
        .unwrap();
        assert_eq!(config.coordinator.listen.port(), 9000);
        assert_eq!(config.coordinator.master_worker.as_deref(), Some("arch"));
        assert_eq!(Config::parse("").unwrap(), Config::default());
        Config::parse(
            "[plugins.webhooks.hooks.pr]\nschedule = \"s\"\nsecret = { env = \"PR_SECRET\" }\n",
        )
        .unwrap();
        for bad in [
            "[master]\nenabled = true\n",
            "[plugins.telegram]\nenabled = true\n",
            "[plugins.tailscale]\nenabled = true\n",
            "[coordinator]\nlisten = \"0.0.0.0:8760\"\n",
            "[coordinator]\nupdates = \"never\"\n",
            "[coordinator]\nother = 1\n",
            "[coordinator]\npublic_url = \"ftp://x\"\n",
            "[plugins.webhooks.hooks.pr]\nschedule = \"s\"\nsecret = { secret = \"pass://V/I\" }\n",
        ] {
            assert!(Config::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn urls_name_the_worker_endpoint() {
        assert_eq!(
            endpoint("https://coordinator.example.ts.net/").unwrap(),
            "wss://coordinator.example.ts.net/v1/worker"
        );
        assert_eq!(
            endpoint("http://127.0.0.1:8760").unwrap(),
            "ws://127.0.0.1:8760/v1/worker"
        );
        for bad in [
            "127.0.0.1:8760",
            "ftp://x",
            "https://",
            "https://x/y",
            "https://u@x",
        ] {
            assert!(endpoint(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_links_own_lines_have_their_shape() {
        let line = Line::Other(Own::Ping);
        assert_eq!(line.to_vec().unwrap(), b"\"ping\"");
        assert!(matches!(
            Line::parse(br#"{"refused":{"error":"no"}}"#).unwrap(),
            Line::Other(Own::Refused { .. })
        ));
        assert!(matches!(
            Line::parse(br#"{"open":{"c":1}}"#).unwrap(),
            Line::Open { c: 1 }
        ));
        assert!(Line::parse(br#"{"exec":{}}"#).is_err());
    }
}

/// An invite's code as `join` was given it: `-` is the first line of `input`.
fn invite_code(code: String, mut input: impl std::io::BufRead) -> Result<String> {
    if code != "-" {
        return Ok(code);
    }
    let mut line = String::new();
    input.read_line(&mut line)?;
    let line = line.trim();
    anyhow::ensure!(!line.is_empty(), "No code on stdin");
    Ok(line.to_owned())
}

#[cfg(test)]
mod invite_code_tests {
    #[test]
    fn a_dash_reads_the_code_from_stdin() {
        assert_eq!(super::invite_code("ABC".into(), &b""[..]).unwrap(), "ABC");
        assert_eq!(
            super::invite_code("-".into(), &b"XYZ\nrest"[..]).unwrap(),
            "XYZ"
        );
        assert!(super::invite_code("-".into(), &b"\n"[..]).is_err());
    }
}
