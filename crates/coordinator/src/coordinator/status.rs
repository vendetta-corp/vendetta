//! `vendetta coordinator status`: this worker's own link, as its
//! `coordinator_status` says, in plain text or JSON.

use anyhow::Result;
use std::time::Duration;
use vendetta_protocol::rpc::coordinator::{CoordinatorStatusReply, LinkState};

pub fn command(json: bool) -> Result<()> {
    let needs_worker = coordinator_needs_local_worker();
    let client = vendetta_protocol_rt::worker("coordinator-status").map_err(|error| {
        // On the coordinator's own host, its view is the fleet's.
        if super::socket_path().is_ok_and(|coordinator| coordinator.exists()) {
            if needs_worker {
                anyhow::anyhow!(
                    "{error:#}. This host runs the coordinator and coordinator.toml has plugins for this computer's worker: run `vendetta coordinator worker` (`vendetta coordinator workers` lists its workers)"
                )
            } else {
                anyhow::anyhow!(
                    "{error:#}. This host runs the coordinator: `vendetta coordinator workers` lists its workers"
                )
            }
        } else {
            error
        }
    })?;
    let status: CoordinatorStatusReply = serde_json::from_value(client.call_timeout(
        "coordinator_status",
        serde_json::json!({}),
        Duration::from_secs(10),
    )?)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&status)?);
    } else {
        print!("{}", text(&status, super::now_ms()));
        if needs_worker {
            println!(
                "Note: coordinator.toml has plugins for this computer's worker, but no worker here is joined to this coordinator: run `vendetta coordinator worker`."
            );
        }
    }
    Ok(())
}

/// Whether `coordinator.toml` has enabled plugin tables for this computer's
/// worker while no local worker is enrolled with this coordinator.
fn coordinator_needs_local_worker() -> bool {
    let path = super::config_path();
    path.exists()
        && super::Config::load(&path).is_ok_and(|config| config.has_enabled_worker_plugins())
        && !vendetta_protocol_rt::config::same_host_coordinator()
}

fn text(status: &CoordinatorStatusReply, now_ms: i64) -> String {
    let state = match status.state {
        LinkState::Off => {
            return "off: this worker has joined no coordinator (`vendetta coordinator join URL CODE`).\n"
                .into();
        }
        LinkState::Linking => "linking",
        LinkState::Linked => "linked",
        LinkState::Unreachable => "unreachable",
    };
    let mut lines = vec![format!(
        "{state}{}{}",
        status
            .url
            .as_deref()
            .map(|url| format!(" to {url}"))
            .unwrap_or_default(),
        status
            .since_ms
            .map(|since| format!(" for {}", ago(now_ms - since)))
            .unwrap_or_default()
    )];
    if let Some(name) = &status.worker_name {
        lines.push(format!("worker     {name}"));
    }
    if let Some(id) = &status.worker_id {
        lines.push(format!("worker id  {id}"));
    }
    match &status.master {
        Some(master) if status.worker_id.as_deref() == Some(master.id.as_str()) => {
            lines.push(format!("master     {} (this worker)", master.name));
        }
        Some(master) => lines.push(format!("master     {}", master.name)),
        None => lines.push("master     not said yet".into()),
    }
    if let Some(proxies) = &status.proxies {
        let mut served = Vec::new();
        if proxies.claude {
            served.push("Claude".to_owned());
        }
        if !proxies.git.is_empty() {
            served.push(format!("git ({})", proxies.git.join(", ")));
        }
        lines.push(format!(
            "proxies    {} from the coordinator",
            served.join(", ")
        ));
    }
    if let Some(url) = &status.app_url {
        lines.push(format!("app        {url}"));
    }
    if status.leases.is_empty() {
        lines.push("leases     none held".into());
    }
    for (index, lease) in status.leases.iter().enumerate() {
        lines.push(format!(
            "{}{} (epoch {}, {} left)",
            if index == 0 {
                "leases     "
            } else {
                "           "
            },
            lease.job,
            lease.epoch,
            ago(lease.expires_ms - now_ms)
        ));
    }
    lines.iter().map(|line| format!("{line}\n")).collect()
}

/// A span in the largest whole unit: `40 s`, `3 min`, `2 h`, `5 d`.
fn ago(ms: i64) -> String {
    let seconds = ms.max(0) / 1000;
    match seconds {
        0..60 => format!("{seconds} s"),
        60..3600 => format!("{} min", seconds / 60),
        3600..86_400 => format!("{} h", seconds / 3600),
        _ => format!("{} d", seconds / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_protocol::rpc::coordinator::{Lease, MasterWorker, Proxies};

    #[test]
    fn the_text_names_the_link_the_master_and_each_lease() {
        assert!(text(&CoordinatorStatusReply::default(), 0).starts_with("off: "));
        let status = CoordinatorStatusReply {
            state: LinkState::Linked,
            url: Some("https://fleet.example".into()),
            worker_id: Some("aa".into()),
            worker_name: Some("desk".into()),
            since_ms: Some(1_000),
            leases: vec![Lease {
                job: "telegram".into(),
                holder: "aa".into(),
                epoch: 3,
                expires_ms: 241_000,
            }],
            master: Some(MasterWorker {
                id: "aa".into(),
                name: "desk".into(),
            }),
            proxies: Some(Proxies {
                claude: true,
                git: vec!["git.example.dev".into()],
                tools: false,
            }),
            app_url: Some("wss://fleet-app.example/v1".into()),
            web_address: None,
            awaits_homes_ms: None,
        };
        assert_eq!(
            text(&status, 181_000),
            "linked to https://fleet.example for 3 min\n\
             worker     desk\n\
             worker id  aa\n\
             master     desk (this worker)\n\
             proxies    Claude, git (git.example.dev) from the coordinator\n\
             app        wss://fleet-app.example/v1\n\
             leases     telegram (epoch 3, 1 min left)\n"
        );
    }
}
