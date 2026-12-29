//! `vendetta coordinator`: the mode that holds what one owner's workers share
//! and links them (docs/coordinator.md, docs/dev/coordinator.md). It is the
//! same binary with its own config (`coordinator.toml`) and state
//! (`vendetta-coordinator`), hence its own control socket; it runs no host,
//! harness, scheduler, or agent. Workers dial its `/v1/worker` WebSocket,
//! which carries `crates/link`'s envelope; the worker's side is
//! `src/worker/coordinator.rs`.

mod agents;
pub(crate) mod app;
pub mod auto;
pub mod client;
mod clients;
pub mod credentials;
pub mod deleted_chats;
pub mod enroll;
pub mod installs;
pub mod joined;
pub mod joins;
pub mod leases;
pub mod message_logs;
use vendetta_base::link;
pub mod homes;
pub mod master;
pub mod plugin_secrets;
pub mod plugins;
pub mod policy;
pub mod projects;
pub mod proxies;
pub mod registry;
pub mod rollout;
pub mod route;
pub mod schedules;
pub mod serve;
mod served;
mod session;
pub mod settings;
pub mod setup;
pub mod shared;
pub mod status;
pub mod tools;
pub mod waiting_deletions;

use anyhow::{Context, Result};
use std::{net::SocketAddr, path::PathBuf};
use vendetta_base::link::wire::{Line, Own};
use vendetta_base::settings::coordinator::endpoint;

/// The coordinator's commands, and the worker's `join` and `leave`.
#[derive(clap::Subcommand, Debug)]
pub enum Command {
    /// Run the coordinator: its control socket, and the workers' link on `listen`.
    Run,
    /// Write a minimal coordinator.toml, enable and start the coordinator's
    /// service (systemd user unit, or launchd agent), and join and start this
    /// computer's worker unless `--no-worker` is given.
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
        /// Leave this computer's worker unconfigured and unjoined.
        #[arg(long)]
        no_worker: bool,
    },
    /// Set up, join over loopback, and start this computer's worker with this
    /// coordinator, with no invite code to type. Safe to run twice.
    Worker,
    /// Make a single-use code a worker joins with, for 10 minutes.
    Invite {
        /// The joining worker's name; else the name it gives.
        name: Option<String>,
    },
    /// Join this worker to the coordinator at URL with an invite's CODE;
    /// `-` reads it from stdin, so it is in no process's argv.
    Join {
        /// The coordinator's address, as `coordinator invite` prints it.
        url: String,
        /// The invite's code, or `-` to read it from stdin.
        code: String,
        /// This worker's name; its host name when absent.
        #[arg(long)]
        name: Option<String>,
        /// A tag for placing work on this worker; repeat for more.
        #[arg(long = "tag")]
        tags: Vec<String>,
    },
    /// Leave this worker's coordinator: its token is revoked, its shared settings go with it,
    /// and it works alone. Pass `--keep-settings` to copy the shared settings in force into
    /// config.toml first.
    Leave {
        /// Copy the shared settings in force into config.toml before removing shared.toml.
        #[arg(long)]
        keep_settings: bool,
    },
    /// Pair a device with the coordinator's app: a one-time code, as `vendetta app pair`.
    Pair {
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// This worker's link: off, linking, linked, or unreachable, with its url,
    /// id, the Master's worker, and the leases it holds.
    Status {
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// The devices paired with the coordinator's app, as JSON, as `vendetta app devices`.
    Devices,
    /// Revoke a device paired with the coordinator's app, by its ID as `devices` lists it,
    /// here and on every worker it was copied to.
    Revoke {
        /// The device's ID.
        id: String,
    },
    /// Unenroll a worker, by name or id: its token is refused from now on.
    Remove {
        /// The worker's name or id.
        name: String,
    },
    /// The enrolled workers, linked or not.
    Workers {
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// The releases workers uploaded (`vendetta release publish`), newest first.
    Releases,
    /// Update the coordinator, then every worker but made hosts together, to
    /// REVISION, all rolled back if any is not healthy; without REVISION, the
    /// last rollout.
    Rollout {
        /// The release, as `coordinator releases` lists it.
        revision: Option<String>,
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
}

pub fn command(command: Command) -> Result<()> {
    match command {
        Command::Run => serve::run(),
        Command::Setup { .. } | Command::Worker => {
            unreachable!("main runs setup and worker")
        }
        Command::Invite { name } => enroll::invite_command(name),
        Command::Remove { name } => enroll::remove_command(&name),
        Command::Workers { json } => enroll::workers_command(json),
        Command::Releases => rollout::releases_command(),
        Command::Rollout { revision, json } => rollout::rollout_command(revision, json),
        // The worker's own: `main` runs them.
        Command::Join { .. } | Command::Leave { .. } => unreachable!("main runs join and leave"),
        Command::Pair { json } => plugins::pair(json),
        Command::Status { json } => status::command(json),
        Command::Devices => plugins::devices(),
        Command::Revoke { id } => plugins::revoke(&id),
    }
}

/// The id of the worker enrolled on the coordinator's own computer, if any.
/// Reads this computer's `enrollment.json` only when its stamp changes, and
/// matches its id and token digest against `registry`.
pub fn local_worker(registry: &registry::Registry) -> Option<String> {
    type Stamp = (u64, u64, i64, i64);
    struct Cached {
        path: PathBuf,
        stamp: Option<Stamp>,
        enrollment: Option<(String, String)>,
    }
    vendetta_instance::instance_local! {
        static CACHE: std::sync::Mutex<Option<Cached>> = std::sync::Mutex::new(None);
    }
    let path = vendetta_base::enrollment::directory().join("enrollment.json");
    let stamp = {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            std::fs::metadata(&path)
                .ok()
                .map(|m| (m.ino(), m.len(), m.mtime(), m.mtime_nsec()))
        }
        #[cfg(not(unix))]
        {
            std::fs::metadata(&path).ok().and_then(|m| {
                let t = m
                    .modified()
                    .ok()?
                    .duration_since(std::time::UNIX_EPOCH)
                    .ok()?;
                Some((0, m.len(), t.as_secs() as i64, t.subsec_nanos() as i64))
            })
        }
    };
    let pair = {
        let mut cache = CACHE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(cached) = cache.as_ref()
            && cached.path == path
            && cached.stamp == stamp
        {
            cached.enrollment.clone()
        } else {
            let enrollment = stamp.and_then(|_| {
                let bytes = std::fs::read(&path).ok()?;
                let enrolled: vendetta_base::enrollment::Enrollment =
                    serde_json::from_slice(&bytes).ok()?;
                let token_sha256 = digest(&enrolled.token);
                Some((enrolled.worker_id, token_sha256))
            });
            *cache = Some(Cached {
                path,
                stamp,
                enrollment: enrollment.clone(),
            });
            enrollment
        }
    };
    let (id, token_sha256) = pair?;
    registry.has_active_token(&id, &token_sha256).then_some(id)
}

/// The coordinator's state: `$XDG_STATE_HOME/vendetta-coordinator`.
pub fn state_directory() -> PathBuf {
    vendetta_protocol_rt::state_directory().with_file_name("vendetta-coordinator")
}

/// Its control socket, named for its state as a worker's is.
pub fn socket_path() -> Result<PathBuf> {
    let runtime = vendetta_protocol_rt::runtime_directory()
        .context("XDG_RUNTIME_DIR is required for the control socket")?;
    Ok(vendetta_protocol::socket_path_in(
        &runtime,
        &state_directory(),
    ))
}

use vendetta_base::settings::coordinator_file::{Config, Settings, config_path};

pub use vendetta_protocol::rpc::coordinator::{MasterWorker, Proxies};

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

/// The web app's address these `[plugins]` tables name, where links to that endpoint open.
pub fn web_address(plugins: &toml::Table) -> Option<String> {
    app_url(plugins)?;
    let app = plugins.get(vendetta_plugins::APP)?;
    Some(app.get("web_address")?.as_str()?.to_owned())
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
        let web = |raw: &str| web_address(&plugins(raw));
        let address = "web_address = 'https://web.example'\n";
        assert_eq!(
            web(&format!(
                "[plugins.app]\npublic_url = 'wss://fleet.example/v1'\n{address}"
            ))
            .as_deref(),
            Some("https://web.example")
        );
        // Without the endpoint there is no server for its links to name.
        assert_eq!(web(&format!("[plugins.app]\n{address}")), None);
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
        // A password manager's reference: read through the relay worker (#346).
        Config::parse(
            "[plugins.webhooks.hooks.pr]\nschedule = \"s\"\nsecret = { secret = \"pass://V/I\" }\n",
        )
        .unwrap();
        // The owner's own program picks for Auto: Vendetta ships none.
        for good in ["command = [\"/x\"]", "enabled = false"] {
            let config = Config::parse(&format!("[plugins.places]\n{good}\n")).unwrap();
            assert!(plugins::plugins(&config).is_ok(), "{good}");
        }
        // Any other plugin is accepted for the worker on the coordinator's
        // computer, and left out of the coordinator's own plugins.
        for worker_plugin in [
            "[plugins.telegram]\nenabled = true\n",
            "[plugins.tailscale]\nenabled = true\n",
            "[plugins.speech]\n",
        ] {
            let config = Config::parse(worker_plugin).unwrap();
            assert!(config.coordinator_plugins().is_empty(), "{worker_plugin}");
            assert_eq!(config.worker_plugins().len(), 1, "{worker_plugin}");
            assert!(plugins::plugins(&config).is_ok(), "{worker_plugin}");
        }
        for bad in [
            "[master]\nenabled = true\n",
            "[coordinator]\nlisten = \"0.0.0.0:8760\"\n",
            "[coordinator]\nupdates = \"never\"\n",
            "[coordinator]\nother = 1\n",
            "[plugins.places]\n",
            "[plugins.places]\nenabled = true\n",
            "[coordinator]\npublic_url = \"ftp://x\"\n",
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
pub fn invite_code(code: String, mut input: impl std::io::BufRead) -> Result<String> {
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
