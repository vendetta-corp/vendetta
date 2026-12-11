//! The worker's own UI (`vendetta_plugins::ui::WORKER`): what each area
//! contributes, built again every couple of seconds and published when it changed.

use anyhow::Result;
use serde_json::{Value, json};
use std::{sync::Mutex, time::Duration};

const TICK: Duration = Duration::from_secs(2);

/// Builds the worker's own UI again and publishes what changed: whether
/// anything did, for the `ui` event.
pub(crate) fn republish() -> Result<bool> {
    // One at a time: each publishes all of the worker's own UI, so a slower
    // one never puts back what a newer one replaced.
    vendetta_instance::instance_local! {
        static ONE: Mutex<()> = Mutex::new(());
    }
    let _one = ONE.lock().unwrap();
    let (mut contributions, mut pages) = (Vec::new(), Vec::new());
    if let Some((contribution, page)) = vendetta_secrets::page::published() {
        contributions.push(contribution);
        pages.push(page);
    }
    // Logins: where each target's logins come from.
    if let Some((contribution, page)) = vendetta_people::claude_login::published() {
        contributions.push(contribution);
        pages.push(page);
    }
    // Plugins installed from a Git repository, and the public index's.
    if let Some((contribution, page)) = crate::plugins::install::page::published() {
        contributions.push(contribution);
        pages.push(page);
    }
    // Workflows: installed, waiting for the owner, what applies, the index's.
    if let Some((contribution, page)) = vendetta_projects::workflows::page::published() {
        contributions.push(contribution);
        pages.push(page);
    }
    // The MCP gateway's pages, while the tools plugin has reported.
    let tools = crate::tools::page::contributions();
    let on_demand = if tools.is_empty() {
        Value::Null
    } else {
        json!([crate::tools::page::PREFIX])
    };
    contributions.extend(tools);
    pages.extend(crate::tools::page::pages());
    vendetta_plugins::ui::publish_worker(&Value::Array(contributions), &on_demand, &pages)
}

/// Keeps the worker's own UI current: built again every couple of seconds,
/// and a `ui` event only when it changed.
pub(crate) fn start(publish: Box<dyn Fn(&vendetta_protocol::Event) + Send + Sync>) {
    let _ = vendetta_instance::Builder::new()
        .name("connections".into())
        .spawn(move || {
            loop {
                // Plugins the config turns on and this worker lacks.
                crate::plugins::install::auto::reconcile();
                republished(&publish);
                std::thread::sleep(TICK);
            }
        });
}

/// Builds the worker's own UI again and, when it changed, tells `publish`.
pub(crate) fn republished(publish: &(dyn Fn(&vendetta_protocol::Event) + Send + Sync)) {
    match republish() {
        Ok(true) => publish(&vendetta_protocol::Event::Ui {
            plugin: vendetta_plugins::ui::WORKER.to_owned(),
        }),
        Ok(false) => {}
        Err(error) => eprintln!("The worker's own UI: {error:#}"),
    }
}
