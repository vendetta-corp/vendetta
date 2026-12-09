//! The sandboxes' half of an update (docs/dev/coordinator-updates.md): once
//! this worker runs a release healthy, its sandboxes move onto the new image
//! through the core's one entry point for that, the worker's
//! `sandboxes_update_all` job (`vendetta sandbox update-all`: the image got,
//! layers a host lacks, recreates, old images removed, people's too), never
//! through code here. Its outcome is the sandboxes' own: it never rolls the
//! worker's update back.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::time::{Duration, Instant};

/// How long an update waits for the sandboxes' job, which waits up to 100
/// minutes for a busy sandbox.
const WAIT: Duration = Duration::from_secs(2 * 60 * 60);

/// What the sandboxes' job did after an update.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Sandboxes {
    /// `started`, `running` (still, when the wait ended), `done`, `failed`,
    /// or `unreachable` (no worker answered to start it; it starts the job
    /// itself once it runs).
    pub(crate) state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) job: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) error: Option<String>,
}

/// Starts the worker's `sandboxes_update_all`, and with `wait` follows it to
/// its end.
pub(super) fn update_sandboxes(wait: bool) -> Sandboxes {
    match follow(wait) {
        Ok(sandboxes) => sandboxes,
        Err(error) => Sandboxes {
            state: "unreachable".into(),
            job: None,
            error: Some(format!("{error:#}")),
        },
    }
}

fn follow(wait: bool) -> Result<Sandboxes> {
    let client = crate::people::sandboxes::updates::worker()?;
    let started = client.call("sandboxes_update_all", json!({}))?;
    let id = started["job"]["id"]
        .as_str()
        .context("The worker started no job")?
        .to_owned();
    let mut sandboxes = Sandboxes {
        state: "started".into(),
        job: Some(id.clone()),
        error: None,
    };
    if !wait {
        return Ok(sandboxes);
    }
    let deadline = Instant::now() + vendetta_protocol::timer("UPDATE_SANDBOXES", WAIT);
    loop {
        let jobs = client.call("jobs", json!({}))?;
        let Some(job) = jobs["jobs"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|job| job["id"] == id.as_str())
        else {
            bail!("The sandboxes' job {id} is gone");
        };
        match job["state"].as_str() {
            Some("done") => {
                sandboxes.state = "done".into();
                return Ok(sandboxes);
            }
            Some("failed") => {
                sandboxes.state = "failed".into();
                sandboxes.error = job["error"].as_str().map(str::to_owned);
                return Ok(sandboxes);
            }
            _ if Instant::now() >= deadline => {
                sandboxes.state = "running".into();
                return Ok(sandboxes);
            }
            _ => std::thread::sleep(Duration::from_secs(1)),
        }
    }
}
