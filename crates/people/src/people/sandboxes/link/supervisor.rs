//! Sandbox link registry, supervisor polling loop, runtime describe, and
//! default provider selection.

use super::{Known, Link, POLL};
use crate::people::sandboxes::provisioner::{Runtime, Status};
use crate::people::sandboxes::{Sandbox, Settings, chats, cli, configured, instance, settings};
use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock, atomic::Ordering},
    thread,
    time::{Duration, Instant},
};
use vendetta_protocol::{Event, SandboxState};

pub(super) type Publish = Box<dyn Fn(&Event) + Send + Sync>;

pub struct Links {
    pub(super) links: Mutex<HashMap<String, Arc<Link>>>,
    pub(super) publish: Publish,
    pub(super) config: Option<PathBuf>,
    /// What the copier of their chats is woken by.
    pub(in crate::people::sandboxes) chats: chats::Heard,
}

vendetta_instance::instance_local! {
    static LINKS: OnceLock<Arc<Links>> = OnceLock::new();
}

vendetta_instance::instance_local! {
    /// What the tools plugin last reported per ready target.
    pub(super) static HEARD_TOOLS: Mutex<HashMap<String, HeardTools>> = Mutex::new(HashMap::new());
}

/// A target's revision, skills digest and gateway, as the tools plugin reported them.
#[derive(Clone, Debug, Default)]
pub(super) struct HeardTools {
    pub(super) revision: Option<u64>,
    pub(super) skills: Option<String>,
    pub(super) gateway: Option<bool>,
}

/// The one target a sandbox's worker is told, as it sees its folder.
pub(super) fn tools_target(
    id: &str,
    kind: &str,
    revision: u64,
    skills: Value,
    gateway: Value,
) -> Value {
    json!({"targets": [{
        "id": id,
        "kind": kind,
        "state": "ready",
        "dir": format!("{}/shared", crate::claude_proxy::TOOLS_MOUNT),
        "revision": revision,
        "skills": skills,
        "gateway": gateway,
    }]})
}

/// A person's sandbox's report, from what the admin's plugin delivered to
/// its folder (`claude_dir`): none before a first delivery.
pub(super) fn delivered_report(claude_dir: &std::path::Path, sandbox: &str) -> Option<Value> {
    let state = std::fs::read(
        claude_dir
            .join(crate::claude_proxy::TOOLS_TOP)
            .join("shared/state.json"),
    )
    .ok()?;
    let state = serde_json::from_slice::<Value>(&state).ok()?;
    Some(tools_target(
        &format!("person:{sandbox}"),
        "person",
        state["revision"].as_u64()?,
        state["skills"].clone(),
        state["gateway"].clone(),
    ))
}

/// The tools plugin's report, kept for the sandboxes' links to pass on.
pub fn heard_tools(targets: &[vendetta_protocol::rpc::ui::ToolsTargetState]) {
    *HEARD_TOOLS.lock().unwrap() = targets
        .iter()
        .filter(|target| target.state == "ready")
        .map(|target| {
            (
                target.id.clone(),
                HeardTools {
                    revision: target.revision,
                    skills: target.skills.clone(),
                    gateway: target.gateway,
                },
            )
        })
        .collect();
}

pub fn links() -> Option<Arc<Links>> {
    LINKS.get().cloned()
}

/// Links a test made stand for the worker's.
#[cfg(test)]
pub(super) fn install(links: Arc<Links>) {
    assert!(LINKS.set(links).is_ok());
}

/// Starts linking sandboxes; the worker calls this once.
pub fn start(config: Option<PathBuf>, publish: Publish) -> Arc<Links> {
    let links = Arc::new(Links {
        links: Mutex::default(),
        publish,
        config,
        chats: Default::default(),
    });
    if LINKS.set(links.clone()).is_err() {
        return LINKS.get().cloned().unwrap();
    }
    vendetta_agents::agents::message_log::sandboxes::ends_by(
        crate::people::sandboxes::route::saved::has_ended,
    );
    // Linked before plugins start, so a call to every sandbox finds each.
    if let Ok(settings) = links.settings() {
        links.table(&settings);
    }
    let supervisor = links.clone();
    vendetta_instance::Builder::new()
        .name("sandboxes".into())
        .spawn(move || supervisor.supervise())
        .expect("sandbox supervisor thread");
    chats::start(links.clone());
    links
}

impl Links {
    pub(super) fn publish_all(&self, events: &[Event]) {
        for event in events {
            (self.publish)(event);
        }
        self.chats.events(events);
    }

    pub fn get(&self, name: &str) -> Option<Arc<Link>> {
        self.links.lock().unwrap().get(name).cloned()
    }

    /// The sandbox a page named `SANDBOX--PAGE` is of, and its name there. A
    /// name that fits two sandboxes is refused: `a--b--plan` is `b--plan` of
    /// `a` as well as `plan` of `a--b`.
    pub(crate) fn page(&self, name: &str) -> Result<Option<(Arc<Link>, String)>> {
        let mut fits = name
            .match_indices("--")
            .filter(|(at, _)| at + 2 < name.len())
            .filter_map(|(at, _)| Some((self.get(&name[..at])?, name[at + 2..].to_owned())));
        let first = fits.next();
        if let (Some((one, _)), Some((other, _))) = (&first, fits.next()) {
            bail!(
                "Two sandboxes can have a page {name}: {} and {}",
                one.sandbox.name,
                other.sandbox.name
            );
        }
        Ok(first)
    }

    /// The link of `name`, reading the projects again first when it has
    /// none yet: a project just added is linked before its first launch.
    pub(crate) fn get_fresh(self: &Arc<Self>, name: &str) -> Option<Arc<Link>> {
        if let Some(link) = self.get(name) {
            return Some(link);
        }
        if let Ok(settings) = self.settings()
            && settings.projects.contains_key(name)
        {
            self.poll(&settings);
        }
        self.get(name)
    }

    pub fn all(&self) -> Vec<Arc<Link>> {
        let mut links: Vec<_> = self.links.lock().unwrap().values().cloned().collect();
        links.sort_by(|a, b| a.sandbox.name.cmp(&b.sandbox.name));
        links
    }

    pub fn settings(&self) -> Result<Settings> {
        settings(self.config.clone())
    }

    /// Links each configured sandbox, and lets go of the rest: the
    /// configured sandboxes.
    fn table(&self, settings: &Settings) -> Vec<Sandbox> {
        let configured = configured(settings, &vendetta_protocol_rt::state_directory());
        let mut links = self.links.lock().unwrap();
        links.retain(|name, link| {
            let keep = configured
                .iter()
                .any(|sandbox| sandbox.name == *name && *sandbox == link.sandbox);
            if !keep {
                link.drop_conn();
            }
            keep
        });
        for sandbox in &configured {
            links
                .entry(sandbox.name.clone())
                .or_insert_with(|| Arc::new(Link::new(sandbox.clone())));
        }
        configured
    }

    fn supervise(self: Arc<Self>) {
        let heartbeat =
            vendetta_protocol_rt::Heartbeat::new("Sandbox supervisor", Duration::from_secs(300));
        let mut settings: Option<Settings> = None;
        loop {
            heartbeat.beat();
            if let Ok(current) = self.settings() {
                settings = Some(current);
            }
            if let Some(settings) = &settings {
                self.poll(settings);
            }
            thread::sleep(vendetta_protocol::timer("SANDBOX_POLL", POLL));
        }
    }

    /// Starts or starts the sandbox named `name` now, for a launch or resume,
    /// and waits for its link.
    pub(crate) fn start_sandbox(self: &Arc<Self>, name: &str) -> Result<Arc<Link>> {
        let settings = self.settings()?;
        let link = self
            .get(name)
            .with_context(|| format!("No sandbox {name}"))?;
        Runtime::for_sandbox(&settings, &link.sandbox)
            .map_err(|error| anyhow!("sandbox_unavailable: {error:#}"))?;
        let runtime = Runtime::new(&settings).unwrap_or_else(|_| Runtime::absent(&settings));
        let known = link.known();
        if known.paused() {
            bail!("sandbox_unreachable: {}", known.error.unwrap_or_default());
        }
        if known.state == Some(SandboxState::Updating) || cli::updating(&link.sandbox) {
            bail!(
                "sandbox_updating: {name} is being updated onto Vendetta's new image; \
                 try again once it runs"
            );
        }
        // Nothing starts a sandbox whose runtime cannot be used.
        if known.state == Some(SandboxState::Unavailable) {
            bail!(
                "sandbox_unavailable: {}",
                known
                    .error
                    .unwrap_or_else(|| "The container runtime cannot be used.".into())
            );
        }
        // Relink at once, whatever the backoff says.
        link.retry.lock().unwrap().reset();
        if known.state != Some(SandboxState::Running) {
            let state = vendetta_protocol_rt::state_directory();
            let context = cli::Sandboxes {
                instance: instance(&state),
                built: cli::built_file_for(&state, &settings.runtime),
                state,
                runtime: runtime.clone(),
                settings: settings.clone(),
            };
            cli::start(&context, &link.sandbox)?;
            self.poll(&settings);
        }
        link.ready(Duration::from_secs(20))?;
        // A host's sandbox has its files before anything starts in it.
        if let Ok(runtime) = Runtime::for_sandbox(&settings, &link.sandbox) {
            link.copy_in(&runtime);
        }
        Ok(link)
    }

    fn poll(self: &Arc<Self>, settings: &Settings) {
        let configured = self.table(settings);
        if configured.is_empty() {
            return;
        }
        let instance = instance(&vendetta_protocol_rt::state_directory());
        // Instructions changed in the config reach each made sandbox's next sessions.
        for sandbox in configured
            .iter()
            .filter(|sandbox| sandbox.directory.is_dir())
        {
            if let Err(error) = sandbox.write_instructions(&settings.instructions) {
                eprintln!("Sandbox {}: instructions: {error:#}", sandbox.name);
            }
        }
        // Sandboxes by the runtime they run on: this host's, or each host's.
        let mut groups: Vec<(Runtime, Vec<Arc<Link>>)> = Vec::new();
        for link in self.all() {
            match Runtime::for_sandbox(settings, &link.sandbox) {
                Ok(runtime) => match groups.iter_mut().find(|(known, _)| known.same(&runtime)) {
                    Some((_, links)) => links.push(link),
                    None => groups.push((runtime, vec![link])),
                },
                Err(error) => self.mark_unavailable(&[link], format!("{error:#}")),
            }
        }
        for (runtime, links) in groups {
            self.poll_on(&runtime, &links, &instance);
        }
    }

    /// One runtime call for every sandbox on `runtime`, so a slow runtime
    /// costs one deadline.
    fn poll_on(self: &Arc<Self>, runtime: &Runtime, links: &[Arc<Link>], instance: &str) {
        describe(runtime, links);
        let names: Vec<String> = links
            .iter()
            .map(|link| link.sandbox.container.clone())
            .collect();
        let containers = match runtime.inspect_all(&names) {
            Ok(containers) => containers,
            Err(error) => {
                self.mark_unavailable(links, format!("{error:#}"));
                return;
            }
        };
        for link in links {
            if link.mark_updating(self) {
                continue;
            }
            let known = match containers.get(&link.sandbox.container) {
                None => {
                    // No container to link: the one made next links at once.
                    link.retry.lock().unwrap().reset();
                    Known {
                        state: None,
                        error: None,
                        image: String::new(),
                    }
                }
                // An attached sandbox's host answers for its own only.
                Some(container)
                    if !link.sandbox.attached
                        && (container.instance != instance
                            || container.sandbox != link.sandbox.name) =>
                {
                    Known {
                        state: Some(SandboxState::Unavailable),
                        error: Some(format!(
                            "{} belongs to another Vendetta",
                            link.sandbox.container
                        )),
                        image: container.image.clone(),
                    }
                }
                Some(container) => match container.status {
                    Status::Running => {
                        let live = link.conn.lock().unwrap().clone();
                        if let Some(conn) = &live {
                            if conn.stalled() {
                                // It stopped reading or answering: relink.
                                conn.close();
                            } else {
                                conn.ping();
                            }
                        }
                        link.ensure_conn(self, runtime);
                        let conn = link.conn.lock().unwrap().clone();
                        let up = conn.is_some_and(|conn| {
                            !conn.closed.load(Ordering::Acquire)
                                && conn.hello.lock().unwrap().is_some()
                                && conn.fresh.load(Ordering::Acquire)
                        });
                        if up {
                            link.copy_in(runtime);
                        }
                        let current = link.known();
                        Known {
                            state: Some(if up {
                                SandboxState::Running
                            } else {
                                SandboxState::Unreachable
                            }),
                            error: if up { None } else { current.error },
                            image: container.image.clone(),
                        }
                    }
                    Status::Stopped => {
                        link.drop_conn();
                        // A link that ended with its container is no failure:
                        // it links at once when the container runs again.
                        link.retry.lock().unwrap().reset();
                        Known {
                            state: Some(SandboxState::Stopped),
                            error: None,
                            image: container.image.clone(),
                        }
                    }
                    Status::Busy => Known {
                        state: Some(SandboxState::Unreachable),
                        error: Some(format!(
                            "{} is paused, restarting, or being removed",
                            link.sandbox.container
                        )),
                        image: container.image.clone(),
                    },
                },
            };
            link.set(self, known);
        }
    }

    /// The runtime's status call failed. A sandbox whose link answers runs,
    /// whatever the call said; while another sandbox of this runtime is
    /// being made again (a host's Podman busy with it), the rest keep their
    /// last state. Only then is the runtime called unavailable.
    fn mark_unavailable(&self, links: &[Arc<Link>], error: String) {
        let busy = links.iter().any(|link| cli::updating(&link.sandbox));
        for link in links {
            if link.mark_updating(self) || link.live() {
                continue;
            }
            if busy && link.known().state.is_some() {
                continue;
            }
            link.drop_conn();
            link.set(
                self,
                Known {
                    state: Some(SandboxState::Unavailable),
                    error: Some(error.clone()),
                    image: String::new(),
                },
            );
        }
    }
}

/// Asks `runtime` once what its sandboxes run, for those that do not know
/// yet: again after a minute when it could not say.
pub(super) fn describe(runtime: &Runtime, links: &[Arc<Link>]) {
    let unknown: Vec<&Arc<Link>> = links
        .iter()
        .filter(|link| {
            let platform = link.platform.lock().unwrap();
            platform.0.is_none()
                && platform
                    .1
                    .is_none_or(|asked| asked.elapsed() > Duration::from_secs(60))
        })
        .collect();
    if unknown.is_empty() {
        return;
    }
    let described = runtime.describe().ok();
    for link in unknown {
        *link.platform.lock().unwrap() = (described.clone(), Some(Instant::now()));
    }
}

/// Of `providers`, `preferred` when `sandboxed` says it is made for
/// sandboxes, else Claude, the image's own (its Mod, its socket mode), else
/// the first that is.
pub(super) fn sandbox_provider(
    providers: Vec<String>,
    preferred: &str,
    sandboxed: impl Fn(&str) -> bool,
) -> Option<String> {
    let made: Vec<String> = providers.into_iter().filter(|id| sandboxed(id)).collect();
    made.iter()
        .find(|id| *id == preferred)
        .or_else(|| made.iter().find(|id| *id == "claude"))
        .or(made.first())
        .cloned()
}
