//! Moving every sandbox onto this install's image (`vendetta sandbox
//! update-all`, docs/sandboxes.md "Updates"): the image got first, stopped
//! sandboxes made again at once, running ones one at a time once none of
//! their agents is mid-turn, those agents resumed after, and images nothing
//! uses removed here and on hosts. The worker runs it as a job when it starts
//! on an install whose image or sandboxes are behind, and again while one is.

use super::{
    cli::Sandboxes,
    provisioner::{Container, Status},
};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

/// The job's steps, as its `== all: STEP` lines name them.
pub const STEPS: [&str; 3] = ["image", "sandboxes", "cleanup"];

/// How long one run waits for busy sandboxes before leaving them to the next.
const BUSY_WAIT: Duration = Duration::from_secs(100 * 60);
/// How long a sandbox whose link is down is waited for, as what runs in it is
/// not known, before it is updated all the same, an agent with a login of its
/// own perhaps in the middle of a turn: a link that comes back does so within
/// seconds, and one that does not needs the new image.
const SILENT_WAIT: Duration = Duration::from_secs(10 * 60);
/// How often a busy sandbox's agents are looked at again.
fn busy_poll() -> Duration {
    test_ms("VENDETTA_TEST_SANDBOX_BUSY_MS").unwrap_or(Duration::from_secs(10))
}

fn test_ms(name: &str) -> Option<Duration> {
    vendetta_instance::var(name)
        .ok()
        .and_then(|ms| ms.parse().ok())
        .map(Duration::from_millis)
}

/// `vendetta sandbox update-all`: started in the worker, as a job the apps
/// show; run here when no worker answers, where running sandboxes' agents
/// cannot be asked and wait for the next run.
pub fn command(config: Option<std::path::PathBuf>, wait: bool) -> Result<()> {
    let Ok(client) = worker() else {
        return run(config, None);
    };
    let started = client.call("sandboxes_update_all", json!({}))?;
    let job = &started["job"];
    let id = job["id"].as_str().context("No job")?.to_owned();
    println!("Updating sandboxes in the worker: job {id}");
    if !wait {
        return Ok(());
    }
    loop {
        std::thread::sleep(Duration::from_secs(2));
        let jobs = client.call("jobs", json!({}))?;
        let Some(job) = jobs["jobs"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|job| job["id"] == id.as_str())
        else {
            anyhow::bail!("The job {id} is gone");
        };
        match job["state"].as_str() {
            Some("done") => return Ok(()),
            Some("failed") => anyhow::bail!(
                "{}",
                job["error"]
                    .as_str()
                    .unwrap_or("Updating the sandboxes failed")
            ),
            _ => {}
        }
    }
}

pub fn worker() -> Result<vendetta_protocol_rt::Client> {
    let socket = vendetta_protocol_rt::socket_path()?;
    vendetta_protocol_rt::Client::connect(&socket, "cli")
}

/// A sandbox's live agents, as the worker lists them.
fn agents(client: &vendetta_protocol_rt::Client, sandbox: &str) -> Result<Vec<Value>> {
    let listing = client.call("list_agents", json!({}))?;
    Ok(listing["agents"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|agent| agent["sandbox"]["name"] == sandbox)
        .cloned()
        .collect())
}

/// The agents that run in `sandbox` now; none known while its link is down,
/// when a listing is empty or old, never a sign of rest.
fn running_now(client: &vendetta_protocol_rt::Client, sandbox: &str) -> Result<Option<Vec<Value>>> {
    let listing = client.call("list_sandboxes", json!({}))?;
    let state = listing["sandboxes"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|listed| listed["name"] == sandbox)
        .and_then(|listed| listed["state"].as_str());
    match state {
        Some("running") => agents(client, sandbox).map(Some),
        Some("stopped") => Ok(Some(Vec::new())),
        _ => Ok(None),
    }
}

/// The agents that ran in `sandbox` when it was last read: its history's that
/// had not exited, of the host's copy while its link is down.
fn last_known(client: &vendetta_protocol_rt::Client, sandbox: &str) -> Result<Vec<Value>> {
    let history = client.call("list_history", json!({"limit": 2000}))?;
    Ok(history["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| entry["sandbox"]["name"] == sandbox && entry["exited"] != true)
        .cloned()
        .collect())
}

/// Mid-turn: working, asking for approval, or waiting on its question; a
/// turn it ended in `input` asks nothing.
fn busy(agent: &Value) -> bool {
    match agent["state"].as_str() {
        Some("running" | "approval") => true,
        Some("input") => vendetta_protocol::history::asks(
            agent["question_pending"] == true,
            agent["detail"].as_str().unwrap_or_default(),
        ),
        _ => false,
    }
}

/// What comes back after a recreate: every conversation that was running,
/// declared ones too (a file the host does not trust starts nothing), never a
/// Master (`start_master` starts it again).
fn resumable(agent: &Value) -> Option<String> {
    if agent["master"] == true {
        return None;
    }
    agent["conversation_key"]
        .as_str()
        .filter(|key| !key.is_empty())
        .map(str::to_owned)
}

/// Which of `live`'s conversations the worker's history names a transcript
/// of: only those can be resumed. A live agent's listing names none; its
/// history entry does once it has taken a turn. Each is asked for by its key,
/// as a whole listing holds only the newest journals of the week, which an
/// agent quiet for longer has left. A sandbox that does not answer is read
/// from the host's copy of its history instead, so recreating it still
/// restores what that copy names.
fn transcribed(client: &vendetta_protocol_rt::Client, live: &[Value]) -> Result<HashSet<String>> {
    let keys: Vec<String> = live.iter().filter_map(resumable).collect();
    let mut transcribed = HashSet::new();
    for keys in keys.chunks(256) {
        let history = match client.call("list_history", json!({"conversation_keys": keys})) {
            Ok(history) => history,
            Err(error) => {
                println!("Reading history by key: {error:#}; using the host's copy");
                client.call("list_history", json!({"limit": 2000}))?
            }
        };
        transcribed.extend(
            history["entries"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|entry| {
                    !entry["session_file"]
                        .as_str()
                        .unwrap_or_default()
                        .is_empty()
                })
                .filter_map(|entry| entry["conversation_key"].as_str().map(str::to_owned))
                .filter(|key| keys.contains(key)),
        );
    }
    Ok(transcribed)
}

/// What a recreate brings back of a sandbox's running agents.
#[derive(Default)]
pub(super) struct Restore {
    /// Conversations resumed on the same conversation after.
    keys: Vec<String>,
    /// Agents that had no turn yet, named as not restored.
    lost: Vec<String>,
    /// A Master ran: its worker's `start_master` starts it again, turn or
    /// not, as nothing else does on a person's worker.
    master: bool,
}

impl Restore {
    fn of(live: &[Value], transcribed: &HashSet<String>) -> Self {
        let mut restore = Self {
            master: live.iter().any(|agent| agent["master"] == true),
            ..Self::default()
        };
        for agent in live {
            let Some(key) = resumable(agent) else {
                continue;
            };
            if !transcribed.contains(&key) {
                let title = agent["title"].as_str().unwrap_or_default();
                restore.lost.push(format!("{title} ({key})"));
            } else {
                restore.keys.push(key);
            }
        }
        restore
    }
}

/// The agents running in `sandbox` now, to restore once it is made again;
/// none when no worker answers.
pub(super) fn running_conversations(sandbox: &str) -> Restore {
    let listed = worker().and_then(|client| {
        let live = match running_now(&client, sandbox)? {
            Some(live) => live,
            None => last_known(&client, sandbox)?,
        };
        let transcribed = transcribed(&client, &live)?;
        Ok((live, transcribed))
    });
    match listed {
        Ok((live, transcribed)) => Restore::of(&live, &transcribed),
        Err(error) => {
            println!(
                "{sandbox}: its agents are not resumed, the worker did not list them: {error:#}"
            );
            Restore::default()
        }
    }
}

/// Resumes each conversation inside the sandbox, as `vendetta agent resume`
/// there does: its worker reads its own history, which the host's copy
/// trails until the link is back. One whose history does not list it exited
/// yet is tried again for a while, then named. One already running (its
/// project file's reconciler got there first) is back.
pub(super) fn resume(context: &Sandboxes, sandbox: &super::Sandbox, restore: &Restore) {
    for agent in &restore.lost {
        println!("Not restored {agent}: it had no turn yet, so no conversation to resume");
    }
    if restore.master {
        start_master(&sandbox.name);
    }
    let keys = &restore.keys;
    let runtime = match context.on(sandbox) {
        Ok(runtime) => runtime,
        Err(error) => {
            println!("{}: its agents are not resumed: {error:#}", sandbox.name);
            return;
        }
    };
    for key in keys {
        // The host names each with the sandbox's prefix; inside it is bare.
        let inner = match vendetta_protocol::sandbox_identity(key) {
            Some((name, inner)) if name == sandbox.name => inner,
            _ => {
                println!("Not resumed {key}: not a key of {}", sandbox.name);
                continue;
            }
        };
        let deadline = Instant::now() + Duration::from_secs(90);
        loop {
            let ran = runtime.exec(
                &sandbox.container,
                None,
                &[super::provisioner::VENDETTA, "agent", "resume", inner],
            );
            match ran {
                Ok(output) if output.success() || already_running(&output.stderr) => break,
                Ok(_) | Err(_) if Instant::now() < deadline => {
                    std::thread::sleep(vendetta_protocol::timer("RESUME_AGAIN", RESUME_AGAIN));
                }
                Ok(output) => {
                    println!("Not resumed {key}: {}", output.stderr.trim());
                    break;
                }
                Err(error) => {
                    println!("Not resumed {key}: {error:#}");
                    break;
                }
            }
        }
    }
}

/// The Master that ran in `sandbox` before its recreate, started again by
/// the worker, which waits for the sandbox's link; tried for a while, then named.
fn start_master(sandbox: &str) {
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        let started = worker().and_then(|client| client.call("start_master", json!({})));
        match started {
            Ok(_) => return,
            Err(_) if Instant::now() < deadline => {
                std::thread::sleep(vendetta_protocol::timer("RESUME_AGAIN", RESUME_AGAIN));
            }
            Err(error) => {
                println!("{sandbox}: its Master did not start again: {error:#}");
                return;
            }
        }
    }
}

/// How soon a resume its sandbox's worker refused is asked again.
const RESUME_AGAIN: Duration = Duration::from_secs(3);

fn already_running(stderr: &str) -> bool {
    stderr.contains("Conversation is already running")
}

/// Whether sandbox `name` is left for the next run, saying why: a paused one is
/// its owner's to wake, and one that is gone has nothing to update.
fn left_alone(name: &str, container: Option<&Container>) -> bool {
    let why = match container {
        None => "is gone",
        Some(container) if container.status == Status::Busy => {
            "is paused, restarting, or being removed"
        }
        Some(_) => return false,
    };
    println!("{name} {why}: left for the next run");
    true
}

/// The work itself: `update-all` in the worker's job, or in a terminal
/// with no worker.
pub fn run(
    config: Option<std::path::PathBuf>,
    client: Option<&vendetta_protocol_rt::Client>,
) -> Result<()> {
    println!("== all: image");
    // No sandboxes need no runtime: a host without one updates as well.
    if super::settings(config.clone())?.projects.is_empty() {
        println!("No sandboxes");
        return Ok(());
    }
    let context = Sandboxes::load(config)?;
    let images = super::cli::current_images(&context)?;
    println!("== all: sandboxes");
    let mut failed = Vec::new();
    let mut running = Vec::new();
    for name in context.settings.projects.keys() {
        let sandbox = context.sandbox(name)?;
        // Its host's Vendetta keeps it on its own image.
        if sandbox.attached {
            continue;
        }
        let container = match context.owned(&sandbox) {
            Ok(Some(container)) => container,
            Ok(None) => continue,
            Err(error) => {
                println!("{name}: {error:#}");
                failed.push(name.clone());
                continue;
            }
        };
        let Some((_, built)) = images.get(&super::cli::image_runtime(&context.settings, &sandbox))
        else {
            continue;
        };
        if super::cli::updating(&sandbox) {
            continue;
        }
        match context.runs_built(&sandbox, &container, built) {
            Ok(true) => continue,
            Ok(false) => {}
            Err(error) => {
                println!("{name}: {error:#}");
                failed.push(name.clone());
                continue;
            }
        }
        if left_alone(name, Some(&container)) {
            continue;
        }
        if container.status == Status::Stopped {
            if let Err(error) = super::cli::recreate(&context, &sandbox, false) {
                println!("{name}: {error:#}");
                failed.push(name.clone());
            }
        } else {
            running.push(sandbox);
        }
    }
    let silent_wait = test_ms("VENDETTA_TEST_SANDBOX_SILENT_WAIT_MS").unwrap_or(SILENT_WAIT);
    let mut silent: HashMap<String, Instant> = HashMap::new();
    // Running ones, one at a time, as each is idle.
    let deadline =
        Instant::now() + test_ms("VENDETTA_TEST_SANDBOX_BUSY_WAIT_MS").unwrap_or(BUSY_WAIT);
    while !running.is_empty() {
        let Some(client) = client else {
            for sandbox in &running {
                println!(
                    "{} runs: the worker is not running to say when its agents are idle",
                    sandbox.name
                );
            }
            break;
        };
        let mut index = 0;
        while index < running.len() {
            let sandbox = &running[index];
            let live = running_now(client, &sandbox.name).and_then(|live| match live {
                Some(live) => {
                    silent.remove(&sandbox.name);
                    Ok((!live.iter().any(busy)).then_some(live))
                }
                None => {
                    let since = silent.entry(sandbox.name.clone());
                    if since.or_insert_with(Instant::now).elapsed() < silent_wait {
                        return Ok(None);
                    }
                    println!("{}: its link did not come back", sandbox.name);
                    last_known(client, &sandbox.name).map(Some)
                }
            });
            let live = match live {
                Ok(Some(live)) => live,
                Ok(None) => {
                    index += 1;
                    continue;
                }
                Err(error) => {
                    println!("{}: listing its agents: {error:#}", sandbox.name);
                    index += 1;
                    continue;
                }
            };
            let restore = match transcribed(client, &live) {
                Ok(transcribed) => Restore::of(&live, &transcribed),
                Err(error) => {
                    println!("{}: reading its history: {error:#}", sandbox.name);
                    index += 1;
                    continue;
                }
            };
            let sandbox = running.remove(index);
            // It may have been paused or removed while it was waited for.
            if let Ok(container) = context.owned(&sandbox)
                && left_alone(&sandbox.name, container.as_ref())
            {
                continue;
            }
            println!("Updating {}", sandbox.name);
            match super::cli::recreate(&context, &sandbox, true) {
                Ok(()) => resume(&context, &sandbox, &restore),
                Err(error) => {
                    println!("{}: {error:#}", sandbox.name);
                    failed.push(sandbox.name.clone());
                }
            }
            // No other was looked at meanwhile: a link down before it and now
            // may have been up in between.
            silent.clear();
        }
        if running.is_empty() || Instant::now() > deadline {
            break;
        }
        std::thread::sleep(busy_poll());
    }
    for sandbox in &running {
        println!(
            "{} is still busy, or its link is down: it moves onto the new image once its agents are done",
            sandbox.name
        );
    }
    println!("== all: cleanup");
    prune(&context);
    anyhow::ensure!(failed.is_empty(), "Not updated: {}", failed.join(", "));
    Ok(())
}

/// A local image's name as either runtime writes it: Podman prefixes one it
/// built `localhost/`, and one loaded from Docker's save `docker.io/library/`.
fn plain(tag: &str) -> &str {
    tag.trim_start_matches("localhost/")
        .trim_start_matches("docker.io/library/")
}

/// An image reference's repository, as either runtime writes it.
fn repository(tag: &str) -> &str {
    let tag = plain(tag);
    match tag.rsplit_once(':') {
        Some((repository, version)) if !version.contains('/') => repository,
        _ => tag,
    }
}

/// The tags of sandbox images to remove: this install's repository's, but
/// for those kept.
fn stale_tags(
    images: &[vendetta_provision::ImageEntry],
    name: &str,
    keep: &HashSet<String>,
) -> Vec<String> {
    let keep: HashSet<&str> = keep.iter().map(|tag| plain(tag)).collect();
    images
        .iter()
        .flat_map(|image| &image.tags)
        .filter(|tag| repository(tag) == repository(name))
        .filter(|tag| !keep.contains(plain(tag)))
        .cloned()
        .collect()
}

/// The image's name before sandboxes.
const RENAMED: &str = "vendetta-machine";

/// The tags of images of the old name, local or pulled, which nothing
/// current runs once update-all recreated every sandbox.
fn renamed_tags(images: &[vendetta_provision::ImageEntry]) -> Vec<String> {
    images
        .iter()
        .flat_map(|image| &image.tags)
        .filter(|tag| repository(tag).rsplit('/').next() == Some(RENAMED))
        .cloned()
        .collect()
}

/// Removes the sandbox images nothing runs: here, all but the admin's and
/// people's current ones; on each host, all but the one copied last. A
/// runtime refuses an image a container still uses, so those stay.
pub fn prune(context: &Sandboxes) {
    if vendetta_base::settings::person::is_person() {
        return;
    }
    let state = &context.state;
    let mut keep = HashSet::new();
    for file in [
        super::cli::built_file(state),
        state.join("sandboxes").join(super::cli::GUEST_BUILT),
        crate::people::person::people_root(state).join("image.json"),
    ] {
        if let Some(built) = std::fs::read(&file)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<super::cli::Built>(&bytes).ok())
        {
            keep.insert(built.tag);
        }
    }
    if keep.is_empty() {
        return;
    }
    let remove = |runtime: &super::provisioner::Runtime, keep: &HashSet<String>, place: &str| {
        let Ok(images) = runtime.images() else {
            return;
        };
        let guest = format!("{}{}", context.settings.image, super::cli::GUEST_SUFFIX);
        let mut tags = stale_tags(&images, &context.settings.image, keep);
        tags.extend(stale_tags(&images, &guest, keep));
        tags.extend(renamed_tags(&images));
        for tag in tags {
            if runtime.image_remove(&tag, Duration::from_secs(60)).is_ok() {
                println!("Removed the old image {tag}{place}");
            }
        }
    };
    remove(&context.runtime, &keep, "");
    // A VM runtime's images are its image runtime's; their bases go once
    // no disk backs them.
    let vms = context
        .settings
        .projects
        .values()
        .any(|project| project.runtime.as_deref().is_some_and(super::is_vm))
        || super::is_vm(&context.settings.runtime);
    if vms {
        let images = super::cli::container_runtime(&context.settings);
        if images != context.runtime.driver.name
            && let Ok(runtime) = super::provisioner::Runtime::named(&context.settings, &images)
        {
            remove(&runtime, &keep, "");
        }
        match crate::hosts::vms::prune(&context.settings.vms) {
            Ok(0) => {}
            Ok(freed) => println!("Removed VM bases nothing uses ({} MiB)", freed >> 20),
            Err(error) => println!("VM bases: {error:#}"),
        }
    }
    let mut hosts = HashSet::new();
    for name in context.settings.projects.keys() {
        let Ok(sandbox) = context.sandbox(name) else {
            continue;
        };
        let Some((on_host, _)) = sandbox.on_host.clone().filter(|_| !sandbox.attached) else {
            continue;
        };
        if !hosts.insert(on_host.clone()) {
            continue;
        }
        let Ok(runtime) = context.on(&sandbox) else {
            continue;
        };
        let current: HashSet<String> = context
            .built()
            .ok()
            .flatten()
            .map(|built| built.tag)
            .into_iter()
            .collect();
        remove(&runtime, &current, &format!(" on the host {on_host}"));
    }
}

/// How long after the worker starts it first looks.
fn first_look() -> Duration {
    test_ms("VENDETTA_TEST_SANDBOX_UPDATE_MS").unwrap_or(Duration::from_secs(60))
}

/// How often it looks again while a sandbox is behind.
fn again() -> Duration {
    test_ms("VENDETTA_TEST_SANDBOX_UPDATE_AGAIN_MS").unwrap_or(Duration::from_secs(15 * 60))
}

/// Whether a sandbox runs, or would run when started, another image than
/// this install's: the listing says so. One whose link is down counts, as only
/// the update may bring it back; a paused one waits for its owner.
fn behind(links: &super::link::Links) -> bool {
    let Ok(listing) = super::route::sandbox_listing(links) else {
        return false;
    };
    listing.sandboxes.iter().any(|sandbox| {
        sandbox.outdated
            && !links
                .get(&sandbox.name)
                .is_some_and(|link| link.known().paused())
    })
}

/// What the image step says when CI has not published this install's image
/// yet, which the watcher tries again for.
pub(crate) const NOT_PUBLISHED: &str = "CI is still building it";

/// Whether the watcher starts another update, given the newest one (`jobs`,
/// newest first): none yet, or one that did not fail, or one that failed only
/// because CI had not published this install's image yet, which it may have
/// since. Any other failure waits for the worker's restart.
fn starts_again(jobs: &[crate::people::admin::jobs::Job]) -> bool {
    use crate::people::admin::jobs::{Kind, State};
    jobs.iter()
        .find(|job| job.kind == Kind::SandboxesUpdate)
        .is_none_or(|job| {
            job.state != State::Failed
                || (job.step.as_deref() == Some("image")
                    && job
                        .error
                        .as_deref()
                        .is_some_and(|error| error.contains(NOT_PUBLISHED)))
        })
}

/// Watches for sandboxes behind this install's image, in the worker: the
/// first look a minute after it starts, then every 15 minutes while one is.
/// A job that failed is not started again until the worker is, unless it
/// failed waiting for CI's image (`starts_again`).
pub fn watch() {
    let _ = vendetta_instance::Builder::new()
        .name("sandbox-updates".into())
        .spawn(|| {
            std::thread::sleep(first_look());
            loop {
                if let Some(links) = super::link::links()
                    && behind(&links)
                    && starts_again(&crate::people::admin::jobs::list())
                    && let Err(error) = crate::people::admin::update_all()
                {
                    eprintln!("Updating the sandboxes: {error:#}");
                }
                std::thread::sleep(again());
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(state: &str, step: &str, error: &str) -> crate::people::admin::jobs::Job {
        serde_json::from_value(serde_json::json!({
            "id": "j", "kind": "sandboxes_update", "person": null, "target": "all",
            "step": step, "steps": STEPS, "state": state,
            "error": (!error.is_empty()).then_some(error), "started_ms": 1,
        }))
        .unwrap()
    }

    #[test]
    fn a_failed_update_starts_again_only_when_it_waited_for_cis_image() {
        assert!(starts_again(&[]));
        assert!(starts_again(&[job("done", "cleanup", "")]));
        let waited = format!("ghcr.io/x:latest is commit abc, ... or {NOT_PUBLISHED}. Run ...");
        assert!(starts_again(&[job("failed", "image", &waited)]));
        assert!(!starts_again(&[job("failed", "image", "Pulling failed")]));
        assert!(!starts_again(&[job("failed", "sandboxes", &waited)]));
        // Only the newest counts: an older failure under a newer success
        // does not hold it back, nor an older wait a newer failure.
        assert!(starts_again(&[
            job("done", "cleanup", ""),
            job("failed", "sandboxes", "x")
        ]));
        assert!(!starts_again(&[
            job("failed", "sandboxes", "x"),
            job("failed", "image", &waited)
        ]));
    }

    #[test]
    fn only_this_repositorys_other_tags_go() {
        let images = vec![
            vendetta_provision::ImageEntry {
                id: "1".into(),
                tags: vec!["localhost/vendetta-sandbox:new".into()],
                layers: Vec::new(),
            },
            vendetta_provision::ImageEntry {
                id: "2".into(),
                tags: vec![
                    "localhost/vendetta-sandbox:old".into(),
                    "docker.io/library/vendetta-sandbox:older".into(),
                ],
                layers: Vec::new(),
            },
            vendetta_provision::ImageEntry {
                id: "3".into(),
                tags: vec![
                    "localhost/vendetta-sandbox-other:x".into(),
                    "registry:5000/vendetta-sandbox:latest".into(),
                ],
                layers: Vec::new(),
            },
        ];
        let keep: HashSet<String> = ["vendetta-sandbox:new".to_owned()].into();
        assert_eq!(
            stale_tags(&images, "vendetta-sandbox", &keep),
            [
                "localhost/vendetta-sandbox:old",
                "docker.io/library/vendetta-sandbox:older"
            ]
        );
    }

    #[test]
    fn the_old_names_images_go_local_or_pulled() {
        let images = vec![vendetta_provision::ImageEntry {
            id: "1".into(),
            tags: vec![
                "localhost/vendetta-machine:abc".into(),
                "git.example.dev/o/vendetta-machine:latest".into(),
                "localhost/vendetta-machines:x".into(),
                "localhost/vendetta-sandbox:new".into(),
            ],
            layers: Vec::new(),
        }];
        assert_eq!(
            renamed_tags(&images),
            [
                "localhost/vendetta-machine:abc",
                "git.example.dev/o/vendetta-machine:latest"
            ]
        );
    }

    #[test]
    fn an_agent_with_no_turn_yet_is_named_not_resumed() {
        let restore = Restore::of(
            &[
                json!({"conversation_key": "a"}),
                json!({"conversation_key": "b", "title": "Fresh"}),
                json!({"conversation_key": "c", "master": true}),
            ],
            &["a".to_owned(), "c".to_owned()].into(),
        );
        assert_eq!(restore.keys, ["a"]);
        assert_eq!(restore.lost, ["Fresh (b)"]);
        assert!(restore.master);
    }

    /// A Master with no turn yet comes back after a recreate too (#529).
    #[test]
    fn a_master_with_no_turn_yet_is_started_again() {
        let live = [json!({"conversation_key": "m", "master": true})];
        let restore = Restore::of(&live, &HashSet::new());
        assert!(restore.master);
        assert!(restore.keys.is_empty() && restore.lost.is_empty());
        assert!(!Restore::of(&[json!({"conversation_key": "a"})], &HashSet::new()).master);
    }

    #[test]
    fn mid_turn_agents_hold_the_update_and_idle_ones_come_back() {
        assert!(busy(&json!({"state": "running"})));
        assert!(busy(&json!({"state": "input"})));
        let done = json!({"state": "input", "detail": "Turn complete · ready for you"});
        assert!(!busy(&done), "a turn ended in input asks nothing");
        assert!(!busy(&json!({"state": "idle"})));
        assert_eq!(
            resumable(&json!({"conversation_key": "k"})),
            Some("k".into())
        );
        assert_eq!(
            resumable(&json!({"conversation_key": "k", "declared": {"id": "a"}})),
            Some("k".into())
        );
        assert_eq!(
            resumable(&json!({"conversation_key": "k", "master": true})),
            None
        );
    }
}
