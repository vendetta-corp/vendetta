//! The machines' half of an update (docs/dev/coordinator-updates.md): once
//! this worker runs a release healthy, its machines move onto the new image
//! through the core's one entry point for that, the worker's
//! `machines_update_all` job (`vendetta machine update-all`: the image got,
//! layers a box lacks, recreates, old images removed, people's too), never
//! through code here. Its outcome is the machines' own: it never rolls the
//! worker's update back.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::time::{Duration, Instant};

/// How long an update waits for the machines' job, which waits up to 100
/// minutes for a busy machine.
const WAIT: Duration = Duration::from_secs(2 * 60 * 60);

/// What the machines' job did after an update.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Machines {
    /// `started`, `running` (still, when the wait ended), `done`, `failed`,
    /// or `unreachable` (no worker answered to start it; it starts the job
    /// itself once it runs).
    pub(crate) state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) job: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) error: Option<String>,
}

/// Starts the worker's `machines_update_all`, and with `wait` follows it to
/// its end.
pub(super) fn update_machines(wait: bool) -> Machines {
    match follow(wait) {
        Ok(machines) => machines,
        Err(error) => Machines {
            state: "unreachable".into(),
            job: None,
            error: Some(format!("{error:#}")),
        },
    }
}

fn follow(wait: bool) -> Result<Machines> {
    let client = crate::people::machines::updates::worker()?;
    let started = client.call("machines_update_all", json!({}))?;
    let id = started["job"]["id"]
        .as_str()
        .context("The worker started no job")?
        .to_owned();
    let mut machines = Machines {
        state: "started".into(),
        job: Some(id.clone()),
        error: None,
    };
    if !wait {
        return Ok(machines);
    }
    let deadline = Instant::now() + crate::worker::timer("UPDATE_MACHINES", WAIT);
    loop {
        let jobs = client.call("jobs", json!({}))?;
        let Some(job) = jobs["jobs"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|job| job["id"] == id.as_str())
        else {
            bail!("The machines' job {id} is gone");
        };
        match job["state"].as_str() {
            Some("done") => {
                machines.state = "done".into();
                return Ok(machines);
            }
            Some("failed") => {
                machines.state = "failed".into();
                machines.error = job["error"].as_str().map(str::to_owned);
                return Ok(machines);
            }
            _ if Instant::now() >= deadline => {
                machines.state = "running".into();
                return Ok(machines);
            }
            _ => std::thread::sleep(Duration::from_secs(1)),
        }
    }
}
