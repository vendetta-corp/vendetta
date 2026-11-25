//! Each platform's router on a thread of its own: connecting, subscribing,
//! the event pump, ticks under a heartbeat, and reconnecting with a fresh router.

use crate::{
    IdleTimeoutSettings, Transport, VoiceSettings, backend::Backend, diagnostic, inbox::Inbox,
    router,
};
use anyhow::Result;
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use vendetta_protocol::Topic;

/// The routers of one plugin's platforms, each on its own thread.
pub struct Runtime {
    stop: Arc<AtomicBool>,
    workers: Vec<Worker>,
}

struct Worker {
    health: Arc<AtomicU8>,
    thread: JoinHandle<()>,
}

/// Connects a platform's transport, given the runtime's stop flag.
pub(crate) type Connect = Box<dyn Fn(Arc<AtomicBool>) -> Result<Box<dyn Transport>> + Send>;

/// A platform a runtime routes: its name, what its running-turn progress
/// shows, and how it connects, again after each lost connection.
pub struct Platform {
    pub name: &'static str,
    pub progress: vendetta_protocol::ProgressContent,
    /// Whether secret requests' approval cards show here (`secret_approvals`).
    pub secret_approvals: bool,
    pub connect: Connect,
}

/// What every platform's router shares.
pub struct Shared {
    /// The plugin name its control connections give.
    pub plugin: &'static str,
    pub master: vendetta_protocol::Master,
    /// The notification state directory holding router checkpoints.
    pub directory: PathBuf,
    /// The core's control socket.
    pub control: PathBuf,
    pub idle_timeout: IdleTimeoutSettings,
    pub voice: VoiceSettings,
    /// The app's address, which references that open nowhere else link to.
    pub public_url: Option<String>,
}

impl Runtime {
    pub fn start(platforms: Vec<Platform>, shared: Shared) -> Result<Self> {
        let Shared {
            plugin,
            master,
            directory,
            control,
            idle_timeout,
            voice,
            public_url,
        } = shared;
        let mut runtime = Self {
            stop: Arc::new(AtomicBool::new(false)),
            workers: Vec::new(),
        };
        for platform in platforms {
            let health = Arc::new(AtomicU8::new(0));
            let shutdown = runtime.stop.clone();
            let status = health.clone();
            let directory = directory.clone();
            let control = control.clone();
            let progress = platform.progress;
            let secret_approvals = platform.secret_approvals;
            let master = master.clone();
            let public_url = public_url.clone();
            let name = platform.name;
            let thread = thread::Builder::new()
                .name(format!("messaging-{name}"))
                .spawn(move || {
                    // Voice and speech run on their own threads. The router beats
                    // before each bounded operation, the longest a 60 s download.
                    let heartbeat = Arc::new(vendetta_protocol::Heartbeat::new(
                        format!("{name} messaging"),
                        ROUTER_WATCH,
                    ));
                    while !shutdown.load(Ordering::Acquire) {
                        heartbeat.beat();
                        let connected = (|| -> Result<(router::Router, Backend, Arc<vendetta_protocol::Client>)> {
                            let transport = (platform.connect)(shutdown.clone())?;
                            let holds_alerts = transport.holds_alerts();
                            let path = directory.join(format!(
                                "messaging-{}-{}-{}.json",
                                transport.platform(), transport.account(), transport.owner()
                            ));
                            let client = Arc::new(
                                vendetta_protocol::Client::connect(&control, plugin)?
                            );
                            // Subscribe before the first full read so no change is missed.
                            let mut topics = vec![Topic::Agents, Topic::Transcripts,
                                Topic::History, Topic::Deletions, Topic::Alerts, Topic::Live, Topic::Prompts,
                                Topic::Shares, Topic::Notes, Topic::People, Topic::Harnesses];
                            if secret_approvals {
                                topics.push(Topic::Secrets);
                            }
                            client.subscribe(&topics)?;
                            let backend = Backend::Client(client.clone());
                            let transcriber = vendetta_transcription::Worker::offered(&client, control.clone(), plugin)?
                                .map(|worker| Box::new(worker) as Box<dyn vendetta_transcription::Transcriber>);
                            let mut router = router::Router::open(path, backend.clone(), transport,
                                if master.on() { vendetta_protocol::CHATS.to_owned() } else { String::new() }, shutdown.clone(), transcriber)?;
                            router.configure_harnesses(client.harnesses()?);
                            let options = client.call("launch_options", serde_json::json!({}))?;
                            router.configure_default_provider(default_provider(&options));
                            router.configure_heartbeat(heartbeat.clone());
                            router.configure_master_start(options["master_start"] == true);
                            router.configure_launch_providers(launch_providers(&options));
                            router.configure_progress(progress);
                            router.configure_secret_approvals(secret_approvals);
                            router.configure_sessions(master.sessions.clone());
                            router.configure_idle_timeout(idle_timeout);
                            router.configure_voice(voice);
                            router.configure_web_links(public_url.clone());
                            // Without the hold, alerts go out on their own time.
                            router.configure_alert_hold(holds_alerts
                                && client.call("hold_alerts", serde_json::json!({})).is_ok());
                            Ok((router, backend, client))
                        })();
                        match connected {
                            Ok((mut router, backend, client)) => {
                                let inbox = Arc::new(Inbox::default());
                                // Without its pump the router would never see a change.
                                let Ok(pump) = spawn_pump(client, inbox.clone(), shutdown.clone()) else {
                                    status.store(2, Ordering::Release);
                                    thread::park_timeout(Duration::from_secs(5));
                                    continue;
                                };
                                router.set_inbox(inbox.clone());
                                // When ticks began failing, to say how long once they pass.
                                let mut blocked: Option<Instant> = None;
                                let mut said: Option<String> = None;
                                // The worker's transcription is asked again now and then: a
                                // person's comes with their link to the admin, and goes.
                                let mut voice_checked = Instant::now();
                                let voice_recheck = crate::voice_recheck();
                                // A lost control connection cannot recover: reconnect with
                                // a fresh router, which reloads its durable checkpoint.
                                while !shutdown.load(Ordering::Acquire) && !backend.closed() {
                                    heartbeat.beat();
                                    // Read before the tick: a change that arrives during it
                                    // may be taken after the step that acts on it, and must
                                    // still start the next tick at once.
                                    let seen = inbox.generation();
                                    if voice_checked.elapsed() >= voice_recheck {
                                        voice_checked = Instant::now();
                                        if let Ok(client) = vendetta_protocol::Client::connect(&control, plugin) {
                                            if let Ok(offered) = vendetta_transcription::Worker::offered(&client, control.clone(), plugin) {
                                                router.offer_worker_transcription(offered.map(|worker| {
                                                    Box::new(worker) as Box<dyn vendetta_transcription::Transcriber>
                                                }));
                                            }
                                            client.close();
                                        }
                                    }
                                    let ticked = router.tick();
                                    let next = if ticked.is_ok() { 1 } else { 2 };
                                    let previous = status.swap(next, Ordering::Release);
                                    // Said when it starts and whenever its reason changes, never each tick.
                                    let reason = ticked.as_ref().err().map(diagnostic);
                                    if let Some(reason) = reason.filter(|reason| said.as_ref() != Some(reason)) {
                                        if previous != next {
                                            blocked = Some(Instant::now());
                                        }
                                        eprintln!("{name} messaging unavailable or blocked ({reason}); preserving delivery checkpoints");
                                        said = Some(reason);
                                    } else if ticked.is_ok() {
                                        said = None;
                                    }
                                    if previous == 2
                                        && next == 1
                                        && let Some(since) = blocked.take()
                                    {
                                        eprintln!("{name} messaging available again after {}s", since.elapsed().as_secs());
                                    }
                                    // Core changes wake at once; local deadlines use the bound.
                                    if !inbox.has_events() {
                                        inbox.wait(seen, TICK);
                                    }
                                }
                                drop(router);
                                let _ = pump.join();
                                if status.swap(2, Ordering::Release) != 2 {
                                    eprintln!("{name} messaging lost its control connection; preserving delivery checkpoints");
                                }
                                thread::park_timeout(Duration::from_secs(5));
                            }
                            Err(error) => {
                                if status.swap(2, Ordering::Release) != 2 {
                                    eprintln!("{name} messaging connection or state unavailable ({}); check credentials and private messaging state", diagnostic(&error));
                                }
                                thread::park_timeout(Duration::from_secs(5));
                            }
                        }
                    }
                })?;
            runtime.workers.push(Worker { health, thread });
        }
        Ok(runtime)
    }

    pub fn status(&self) -> &'static str {
        if self
            .workers
            .iter()
            .any(|worker| worker.health.load(Ordering::Acquire) == 2)
        {
            "unavailable"
        } else if self
            .workers
            .iter()
            .any(|worker| worker.health.load(Ordering::Acquire) == 0)
        {
            "starting"
        } else {
            "running"
        }
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        for worker in &self.workers {
            worker.thread.thread().unpark();
        }
        for worker in self.workers.drain(..) {
            let _ = worker.thread.join();
        }
    }
}

/// The longest a router waits for core events before handling local deadlines.
/// How long the router thread may go without a beat: past its longest
/// bounded operation, a Telegram download (60 s).
const ROUTER_WATCH: Duration = Duration::from_secs(90);
const TICK: Duration = Duration::from_millis(500);

/// Move core events into the router's inbox until the connection or the
/// runtime ends. A closed connection still wakes the router to notice it.
/// The harness new sessions start with, as the worker's `launch_options` says.
pub(crate) fn default_provider(
    options: &serde_json::Value,
) -> Option<vendetta_protocol::ProviderId> {
    options["default_provider"]
        .as_str()
        .and_then(|id| vendetta_protocol::ProviderId::new(id).ok())
}

/// The harnesses the worker launches, as its `launch_options` lists them.
pub(crate) fn launch_providers(options: &serde_json::Value) -> Vec<vendetta_protocol::ProviderId> {
    options["providers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| entry["provider"].as_str())
        .filter_map(|id| vendetta_protocol::ProviderId::new(id).ok())
        .collect()
}

fn spawn_pump(
    client: Arc<vendetta_protocol::Client>,
    inbox: Arc<Inbox>,
    shutdown: Arc<AtomicBool>,
) -> std::io::Result<thread::JoinHandle<()>> {
    thread::Builder::new()
        .name("messaging-events".into())
        .spawn(move || {
            while !shutdown.load(Ordering::Acquire) {
                match client.next_event(Duration::from_millis(250)) {
                    Ok(Some(event)) => inbox.push(event),
                    Ok(None) => {}
                    Err(_) => break,
                }
            }
            inbox.notify();
        })
}
