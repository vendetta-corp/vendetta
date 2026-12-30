//! Each platform's router on a thread of its own: connecting, subscribing,
//! the event pump, ticks under a heartbeat, and reconnecting with a fresh router.

use crate::{
    IdleTimeoutSettings, Transport, VoiceSettings, backend::Backend, diagnostic, inbox::Inbox,
    router,
};
use anyhow::Result;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use vendetta_protocol::Topic;
use vendetta_protocol_rt::{QUIET, Waker, deadline};

/// A chat plugin's router, on a thread of its own.
pub struct Runtime {
    stop: Arc<AtomicBool>,
    workers: Vec<Worker>,
}

/// 0 as it starts, 1 while it runs, 2 while unavailable.
struct Health {
    state: AtomicU8,
    /// The plugin's thread that reports it.
    told: Waker,
}

impl Health {
    /// Sets it; what it was.
    fn set(&self, state: u8) -> u8 {
        let before = self.state.swap(state, Ordering::AcqRel);
        if before != state {
            self.told.wake();
        }
        before
    }
}

struct Worker {
    health: Arc<Health>,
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

impl Runtime {
    /// Starts a chat plugin's router under the worker, on a thread of its
    /// own, its control connections named for its platform.
    pub fn start(
        serving: &crate::plugin::Serving,
        platform: Platform,
        master: vendetta_protocol::Master,
        idle_timeout: IdleTimeoutSettings,
        voice: VoiceSettings,
        web: Option<vendetta_protocol::WebClient>,
    ) -> Result<Self> {
        let directory = serving.directory.clone();
        let control = serving.control.clone();
        let mut runtime = Self {
            stop: Arc::new(AtomicBool::new(false)),
            workers: Vec::new(),
        };
        let health = Arc::new(Health {
            state: AtomicU8::new(0),
            told: serving.status.clone(),
        });
        let shutdown = runtime.stop.clone();
        let status = health.clone();
        let progress = platform.progress;
        let secret_approvals = platform.secret_approvals;
        let name = platform.name;
        let thread = vendetta_instance::Builder::new()
            .name(format!("messaging-{name}"))
            .spawn(move || {
                // Voice and speech run on their own threads. The router beats
                // before each bounded operation, the longest a 60 s download.
                let heartbeat = Arc::new(vendetta_protocol_rt::Heartbeat::new(
                    format!("{name} messaging"),
                    ROUTER_WATCH,
                ));
                while !shutdown.load(Ordering::Acquire) {
                    heartbeat.beat();
                    // Whether the saved state is what failed: the owner hears of that.
                    let mut unreadable = false;
                    let by = Instant::now() + crate::backend::CALL;
                    let connected = deadline::by(by, || -> Result<(router::Router, Backend, Arc<vendetta_protocol_rt::Client>)> {
                        let transport = (platform.connect)(shutdown.clone())?;
                        let holds_alerts = transport.capabilities().holds_alerts;
                        let path = directory.join(format!(
                            "messaging-{}-{}-{}.json",
                            transport.platform(), transport.account(), transport.owner()
                        ));
                        let client = Arc::new(
                            vendetta_protocol_rt::Client::connect(&control, name)?
                        );
                        // Subscribe before the first full read so no change is missed.
                        client.subscribe(&topics(secret_approvals))?;
                        let backend = Backend::client(client.clone());
                        let transcriber = vendetta_transcription::Worker::offered(&client, control.clone(), name)?
                            .map(|worker| Box::new(worker) as Box<dyn vendetta_transcription::Transcriber>);
                        let mut router = router::Router::open(path, backend.clone(), transport,
                            master.on(), shutdown.clone(), transcriber)
                            .inspect_err(|_| unreadable = true)?;
                        let harnesses = vendetta_protocol::rpc::harnesses::ListHarnesses { fleet: true };
                        router.configure_harnesses(client.request(&harnesses)?.harnesses);
                        let options = client.call("launch_options", serde_json::json!({}))?;
                        router.configure_default_provider(default_provider(&options));
                        router.configure_heartbeat(heartbeat.clone());
                        router.configure_master_start(options["master_start"] == true);
                        router.configure_launch_providers(launch_providers(&options));
                        router.configure_progress(progress);
                        router.configure_secret_approvals(secret_approvals);
                        router.configure_service(crate::service::name(name));
                        router.configure_sessions(master.sessions.clone());
                        router.configure_idle_timeout(idle_timeout);
                        router.configure_voice(voice);
                        router.configure_web_links(web.clone());
                        // Without the hold, alerts go out on their own time.
                        router.configure_alert_hold(holds_alerts
                            && client.call("hold_alerts", serde_json::json!({})).is_ok());
                        Ok((router, backend, client))
                    });
                    match connected {
                        Ok((mut router, backend, client)) => {
                            let inbox = Arc::new(Inbox::default());
                            // Without its pump the router would never see a change.
                            let Ok(pump) = spawn_pump(client.clone(), inbox.clone(), shutdown.clone()) else {
                                status.set(2);
                                rest(&shutdown);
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
                                    deadline::by(Instant::now() + OFFER, || {
                                        let Ok(client) = vendetta_protocol_rt::Client::connect(&control, name) else {
                                            return;
                                        };
                                        if let Ok(offered) = vendetta_transcription::Worker::offered(&client, control.clone(), name) {
                                            router.offer_worker_transcription(offered.map(|worker| {
                                                Box::new(worker) as Box<dyn vendetta_transcription::Transcriber>
                                            }));
                                        }
                                        client.close();
                                    });
                                }
                                let ticked = router.tick();
                                let next = if ticked.is_ok() { 1 } else { 2 };
                                let previous = status.set(next);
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
                                if router.leaves_input() {
                                    // Its transport gives it again at once.
                                    pause(&shutdown, TICK);
                                } else if !inbox.has_events() {
                                    inbox.wait(seen, TICK);
                                }
                            }
                            drop(router);
                            // Ends the pump's wait.
                            client.close();
                            let _ = pump.join();
                            if status.set(2) != 2 {
                                eprintln!("{name} messaging lost its control connection; preserving delivery checkpoints");
                            }
                            rest(&shutdown);
                        }
                        Err(error) => {
                            if status.set(2) != 2 {
                                eprintln!("{name} messaging connection or state unavailable ({}); check credentials and private messaging state", diagnostic(&error));
                                if unreadable {
                                    tell_owner_unreadable(&control, name, &diagnostic(&error));
                                }
                            }
                            rest(&shutdown);
                        }
                    }
                }
            })?;
        runtime.workers.push(Worker { health, thread });
        Ok(runtime)
    }

    pub fn status(&self) -> &'static str {
        if self
            .workers
            .iter()
            .any(|worker| worker.health.state.load(Ordering::Acquire) == 2)
        {
            "unavailable"
        } else if self
            .workers
            .iter()
            .any(|worker| worker.health.state.load(Ordering::Acquire) == 0)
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

/// Waits before connecting again, unless the runtime is stopping: its drop
/// unparks this thread, but a wait in between may have taken that wakeup.
/// Tells the owner, once a down spell, that the platform's messaging stopped
/// because its saved state could not be read: its chats stop updating while
/// the platform still shows what it last had. An alert from the supervised
/// plugin, which the worker sounds on the owner's other platforms; a failure
/// to set it is logged.
fn tell_owner_unreadable(control: &std::path::Path, name: &str, reason: &str) {
    let text: String = format!(
        "{name} messaging stopped: its saved state could not be read, so its chats won't update. {reason}"
    )
    .chars()
    .take(300)
    .collect();
    let alerted = vendetta_protocol_rt::Client::connect(control, name).and_then(|client| {
        let alerted = client.call_timeout(
            "alert",
            serde_json::json!({"text": text}),
            Duration::from_secs(10),
        );
        client.close();
        alerted
    });
    if let Err(error) = alerted {
        eprintln!(
            "{name} messaging could not alert the owner: {}",
            diagnostic(&error)
        );
    }
}

fn rest(shutdown: &AtomicBool) {
    pause(shutdown, crate::timer("ROUTER_REST", REST));
}

fn pause(shutdown: &AtomicBool, time: Duration) {
    if !shutdown.load(Ordering::Acquire) {
        thread::park_timeout(time);
    }
}

/// How long a router waits to connect again. `VENDETTA_TEST_ROUTER_REST_MS` in a test.
const REST: Duration = Duration::from_secs(5);
/// How long the router thread may go without a beat: past its longest
/// bounded operation, a Telegram download or a call to the worker (60 s).
pub(crate) const ROUTER_WATCH: Duration = Duration::from_secs(90);
/// The longest a router waits for core events before handling local deadlines.
const TICK: Duration = Duration::from_millis(500);
/// How long the worker has to say whether it transcribes.
const OFFER: Duration = Duration::from_secs(10);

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
    client: Arc<vendetta_protocol_rt::Client>,
    inbox: Arc<Inbox>,
    shutdown: Arc<AtomicBool>,
) -> std::io::Result<thread::JoinHandle<()>> {
    vendetta_instance::Builder::new()
        .name("messaging-events".into())
        .spawn(move || {
            while !shutdown.load(Ordering::Acquire) {
                match client.next_event(QUIET) {
                    Ok(Some(event)) => inbox.push(event),
                    Ok(None) => {}
                    Err(_) => break,
                }
            }
            inbox.notify();
        })
}

/// What the router hears of: each topic whose events change what it shows.
fn topics(secret_approvals: bool) -> Vec<Topic> {
    let mut topics = vec![
        Topic::Agents,
        Topic::Transcripts,
        Topic::History,
        Topic::Deletions,
        Topic::Alerts,
        Topic::Live,
        Topic::Prompts,
        Topic::Shares,
        Topic::Notes,
        Topic::People,
        Topic::Harnesses,
    ];
    if secret_approvals {
        // A card is hidden while its workers are not linked.
        topics.extend([Topic::Secrets, Topic::Workers]);
    }
    topics
}

#[cfg(test)]
mod tests {
    use super::*;
    use vendetta_protocol::{Event, secrets::Changed};

    #[test]
    fn a_router_that_shows_secret_cards_hears_what_changes_them() {
        let changed = vec![Changed::Requests];
        for event in [Event::Secrets { changed }, Event::Workers] {
            assert!(topics(true).contains(&event.topic()));
            assert!(!topics(false).contains(&event.topic()));
        }
    }
}
