//! The coordinator's proxies (docs/dev/coordinator-proxies.md): the
//! `claude-proxy` and `git-proxy` plugins of `coordinator.toml`, which hold
//! the owner's logins on the coordinator's computer, with one target per
//! enrolled worker. A worker's connection to one arrives as a pipe on its
//! link (`Own::Connect`), joined here to that worker's own socket only.
//!
//! The plugins speak the worker's control protocol; the coordinator answers
//! what they ask itself ([`serve`]): each worker's target, no people, no
//! synced login (the coordinator's proxy refreshes its own), and their
//! reports and pages taken and dropped.

use super::serve::Coordinator;
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    io::BufReader,
    os::unix::net::UnixStream,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::Duration,
};
use vendetta_protocol::{Event, Frame, Welcome, rpc::coordinator::Proxies};

pub const CLAUDE: &str = "claude-proxy";
pub const GIT: &str = "git-proxy";

/// How often a proxy plugin hears that the enrolled workers changed.
const WATCH: Duration = Duration::from_millis(500);

/// What `coordinator.toml` runs: the Claude proxy, and the git proxy's hosts.
pub fn offered(plugins: &toml::Table) -> Proxies {
    let on = |name: &str| {
        plugins
            .get(name)
            .is_some_and(|table| table.get("enabled").and_then(toml::Value::as_bool) != Some(false))
    };
    Proxies {
        claude: on(CLAUDE),
        git: if on(GIT) {
            plugins[GIT]
                .get("hosts")
                .and_then(toml::Value::as_table)
                .map(|hosts| hosts.keys().cloned().collect())
                .unwrap_or_default()
        } else {
            Vec::new()
        },
    }
}

/// Whether `plugin` is one of the coordinator's proxies.
pub fn is_proxy(plugin: &str) -> bool {
    plugin == CLAUDE || plugin == GIT
}

/// A worker's target folder, both proxies': `claude.sock` and `git.sock`
/// beside each other, short enough for a socket's path.
fn target_dir(worker: &str) -> PathBuf {
    super::state_directory().join("proxies").join(worker)
}

/// The socket a worker's pipe named `socket` joins: its own target's only.
pub fn socket(worker: &str, socket: &str) -> Option<PathBuf> {
    let file = match socket {
        "claude" => "claude.sock",
        "git" => "git.sock",
        _ => return None,
    };
    vendetta_protocol::rpc::coordinator::valid_worker_id(worker)
        .then(|| target_dir(worker).join(file))
}

fn targets(coordinator: &Coordinator, plugin: &str) -> Value {
    let kind = if plugin == CLAUDE { "claude" } else { "git" };
    let targets: Vec<Value> = coordinator
        .registry
        .list()
        .into_iter()
        .map(|worker| {
            let mut target = json!({
                "id": format!("worker:{}", worker.id),
                "kind": "worker",
                "instance": null,
                "machine": worker.name,
                "dir": target_dir(&worker.id),
                // Where a worker's machines reach it; the worker writes its
                // own gitconfig for where it serves the socket.
                "inside": format!("/run/vendetta-link/{kind}"),
            });
            if plugin == CLAUDE {
                target["claude"] = json!(true);
                target["bridge"] = Value::Null;
            }
            target
        })
        .collect();
    json!({ "targets": targets })
}

fn answer(coordinator: &Coordinator, plugin: &str, method: &str) -> Result<Value> {
    Ok(match method {
        "hello" => serde_json::to_value(Welcome {
            protocol: vendetta_protocol::PROTOCOL,
            tmux_socket: Default::default(),
            build: coordinator.registry.build().clone(),
        })?,
        "proxy_targets" if plugin == CLAUDE => targets(coordinator, plugin),
        "git_targets" if plugin == GIT => targets(coordinator, plugin),
        // The coordinator's proxy refreshes its own login; nothing is synced to it.
        "claude_sync" if plugin == CLAUDE => json!({"synced": false}),
        "people" => json!({"people": []}),
        // No people and no machines here: nothing shared, no names to clash.
        "share_clash_names" => json!({"people": {}, "machines": {}}),
        "subscribe"
        | "report_health"
        | "proxy_report"
        | "git_report"
        | "share_items_report"
        | "share_clashes_report"
        | "ui_set_page"
        | "ui_set_contributions" => json!({}),
        _ => anyhow::bail!("{method} is not served to a coordinator's {plugin}"),
    })
}

/// Serves one of a proxy plugin's control connections until it ends. Each
/// change in the enrolled workers is told as `proxy_targets`, so a worker
/// joining has its target within a moment.
pub fn serve(stream: UnixStream, plugin: &str, coordinator: &Arc<Coordinator>) -> Result<()> {
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let writer = Arc::new(Mutex::new(stream.try_clone()?));
    let done = Arc::new(AtomicBool::new(false));
    let seq = Arc::new(AtomicU64::new(0));
    let write = {
        let writer = writer.clone();
        move |frame: &Frame| {
            let mut writer = writer.lock().unwrap();
            if vendetta_protocol::write_frame(&mut *writer, frame).is_err() {
                let _ = writer.shutdown(std::net::Shutdown::Both);
            }
        }
    };
    let mut reader = BufReader::new(stream);
    let mut watching = false;
    let result = (|| -> Result<()> {
        while let Some(frame) = vendetta_protocol::read_frame(&mut reader)? {
            let Frame::Request { id, method, .. } = frame else {
                continue;
            };
            let result = answer(coordinator, plugin, &method);
            write(&Frame::response(id, result, "The answer is too large"));
            if method == "subscribe" && !watching {
                watching = true;
                let ids = enrolled(coordinator);
                let (write, done, seq) = (write.clone(), done.clone(), seq.clone());
                let coordinator = Arc::downgrade(coordinator);
                thread::Builder::new()
                    .name("proxy targets".into())
                    .spawn(move || {
                        let mut told = ids;
                        while !done.load(Ordering::Acquire) {
                            thread::sleep(WATCH);
                            let Some(coordinator) = coordinator.upgrade() else {
                                return;
                            };
                            let now = enrolled(&coordinator);
                            if now != told {
                                told = now;
                                let seq = seq.fetch_add(1, Ordering::Relaxed) + 1;
                                write(&Frame::Event {
                                    seq,
                                    event: Event::ProxyTargets,
                                });
                            }
                        }
                    })
                    .context("Start the proxy's watch")?;
            }
        }
        Ok(())
    })();
    done.store(true, Ordering::Release);
    result
}

fn enrolled(coordinator: &Coordinator) -> BTreeSet<String> {
    coordinator
        .registry
        .list()
        .into_iter()
        .map(|worker| worker.id)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_config_says_which_proxies_run_and_the_git_hosts() {
        let plugins: toml::Table = toml::from_str(
            "[claude-proxy]\n[git-proxy.hosts.\"git.example.dev\"]\ntoken = [\"true\"]\n[app]\n",
        )
        .unwrap();
        assert_eq!(
            offered(&plugins),
            Proxies {
                claude: true,
                git: vec!["git.example.dev".into()]
            }
        );
        let off: toml::Table =
            toml::from_str("[claude-proxy]\nenabled = false\n[git-proxy]\n").unwrap();
        assert!(!offered(&off).any());
        assert!(!offered(&toml::Table::new()).any());
    }

    #[test]
    fn a_pipe_joins_its_own_workers_socket_only() {
        let id = "00112233aabbccdd";
        assert!(
            socket(id, "claude")
                .unwrap()
                .ends_with(format!("proxies/{id}/claude.sock"))
        );
        assert!(
            socket(id, "git")
                .unwrap()
                .ends_with(format!("proxies/{id}/git.sock"))
        );
        assert!(socket(id, "providers/github/git.sock").is_none());
        assert!(socket("../x", "claude").is_none());
        assert!(socket(id, "../claude").is_none());
    }
}
