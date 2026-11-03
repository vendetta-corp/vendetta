//! The resident plugin: it answers shortcuts on the trigger socket and runs
//! one session at a time, each with its own frontend process, transcribing
//! and reaching agents through the worker. A recording whose text was not
//! delivered stays in the store; `retry` sends it again, never on its own.
use crate::{
    agent::{Handover, Target},
    config::{Delivery, Dictation, Frontend},
    frontend::Process,
    trigger::{self, Reply, Request},
};
use anyhow::{Context, Result, bail, ensure};
use muxscope_dictation::{
    Ended, Message, Paste, Phase, Recipient, Session, Source, Status,
    frontend::{Control, Event, Output},
    kept::{Destination, Item, Store},
    recorder::Microphone,
};
use muxscope_protocol::{Action, Client};
use muxscope_transcription::{Audio, Transcriber, Worker};
use muxscope_ui_common::plugin::{control_socket, terminating, watch_termination};
use std::{
    collections::BTreeMap,
    fs,
    io::ErrorKind,
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Sender},
    },
    thread,
    time::{Duration, Instant},
};

const TICK: Duration = Duration::from_millis(50);
/// A display's report never holds up the session for longer.
const REPORT: Duration = Duration::from_millis(250);
/// How often the store is read again, for recordings kept or let go elsewhere.
const RESCAN: Duration = Duration::from_secs(2);
/// A second retry within this sends a recording that may have arrived.
const CONFIRM: Duration = Duration::from_secs(10);
/// How long a stopping plugin lets a running session keep its recording.
const STOPPING: Duration = Duration::from_secs(3);

struct Shared {
    recording: muxscope_dictation::Recording,
    frontend: Frontend,
    delivery: Delivery,
    master: String,
    /// Lists agents and submits to them; an agent's ID is valid only on the
    /// connection that listed it.
    client: Arc<Client>,
    transcriber: Arc<dyn Transcriber>,
    configured: bool,
    /// Recordings kept until their text is delivered, or why there are none.
    store: Result<Store, String>,
    /// Whether a session records or transcribes, when it can be cancelled.
    cancelling: AtomicBool,
    /// Whether a kept recording waits to be sent again.
    retrying: AtomicBool,
    /// One offer of actions at a time, so the last reflects both flags.
    offering: Mutex<()>,
    /// A recording that may have arrived, and when a retry first asked for it.
    confirming: Mutex<Option<(String, Instant)>>,
    /// This program, which the actions run.
    program: String,
}

impl Shared {
    /// Offer this plugin's actions, which the shortcuts plugin gives the keys
    /// its config names: `dictation:cancel` only while a session can be
    /// cancelled, and `dictation:retry` only while a recording is kept.
    fn actions(&self) {
        let _offering = self.offering.lock().unwrap();
        let action = |name: &str, arguments: &[&str], description: &str| Action {
            name: format!("dictation:{name}"),
            run: std::iter::once(self.program.clone())
                .chain(arguments.iter().map(|argument| (*argument).to_owned()))
                .collect(),
            description: description.into(),
        };
        let mut actions = vec![
            action("toggle", &["toggle"], "Toggle dictation"),
            action("master", &["toggle", "--master"], "Dictate to Master"),
        ];
        if self.cancelling.load(Ordering::Acquire) {
            actions.push(action("cancel", &["cancel"], "Cancel dictation"));
        }
        if self.retrying.load(Ordering::Acquire) {
            actions.push(action(
                "retry",
                &["retry"],
                "Send the last dictation that failed again",
            ));
        }
        if let Err(error) = self.client.call_timeout(
            "set_actions",
            serde_json::json!({ "actions": actions }),
            REPORT,
        ) {
            eprintln!("Dictation actions: {error:#}");
        }
    }

    fn cancelling(&self, now: bool) {
        if self.cancelling.swap(now, Ordering::AcqRel) != now {
            self.actions();
        }
    }

    /// Read the store again: `dictation:retry` follows whether a recording waits.
    fn rescan(&self) {
        let Ok(store) = &self.store else {
            return;
        };
        let waiting = match store.list() {
            Ok(kept) => kept.iter().any(|kept| !kept.busy),
            Err(error) => {
                eprintln!("Kept dictations: {error:#}");
                return;
            }
        };
        if self.retrying.swap(waiting, Ordering::AcqRel) != waiting {
            self.actions();
        }
    }
}

struct Active {
    messages: Sender<Message>,
    status: Arc<Mutex<Status>>,
}

/// What a session starts from.
enum Start {
    /// Record, for Master or where focus is.
    Record { master: bool },
    /// Send a kept recording again.
    Replay(Box<Item>),
}

/// Sessions fail with this when `[transcription]` is missing.
struct Unconfigured;

impl Transcriber for Unconfigured {
    fn transcribe(&self, _audio: Audio, _stop: &AtomicBool) -> Result<String> {
        bail!("Speech to text is not configured; set [transcription] in the Muxscope config")
    }
}

pub fn serve(explicit: Option<&Path>) -> Result<()> {
    muxscope_protocol::exit_on_panic();
    watch_termination()?;
    let config = Dictation::load(explicit)?;
    let frontend = config.frontend.context(
        "Set [plugins.dictation.frontend] command, such as [\"muxscope-dictation-hyprland\"]",
    )?;
    let control = control_socket()?;
    let client = Arc::new(Client::connect(&control, "dictation")?);
    let worker = Worker::offered(&client, control.clone(), "dictation")?;
    let store = Store::open_default().map_err(|error| format!("{error:#}"));
    if let Err(error) = &store {
        eprintln!("Dictations that fail cannot be kept: {error}");
    }
    let shared = Arc::new(Shared {
        recording: config.recording,
        frontend,
        delivery: config.delivery,
        master: config.master,
        client: client.clone(),
        configured: worker.is_some(),
        transcriber: match worker {
            Some(worker) => Arc::new(worker),
            None => Arc::new(Unconfigured),
        },
        store,
        cancelling: AtomicBool::new(false),
        retrying: AtomicBool::new(false),
        offering: Mutex::default(),
        confirming: Mutex::default(),
        program: {
            let program = std::env::current_exe()?.to_string_lossy().into_owned();
            // A replaced binary's /proc link names the file that was there.
            program
                .strip_suffix(" (deleted)")
                .map_or(program.clone(), str::to_owned)
        },
    });
    let path = trigger::socket(control);
    let listener = bind(&path)?;
    client.call("report_health", serde_json::json!({"state":"running"}))?;
    shared.actions();
    // Recordings an earlier plugin left behind are kept, and offered.
    shared.rescan();
    let active: Arc<Mutex<Option<Active>>> = Arc::default();
    let heartbeat = muxscope_protocol::Heartbeat::new("Dictation", Duration::from_secs(120));
    let mut scanned = Instant::now();
    let result = (|| -> Result<()> {
        while !terminating() {
            heartbeat.beat();
            ensure!(!client.closed(), "Control connection closed");
            if scanned.elapsed() >= RESCAN {
                shared.rescan();
                scanned = Instant::now();
            }
            match listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false)?;
                    if let Err(error) =
                        trigger::serve(stream, |request| handle(request, &shared, &active))
                    {
                        eprintln!("Dictation request failed: {error:#}");
                    }
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => thread::sleep(TICK),
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    })();
    let _ = fs::remove_file(&path);
    // The worker is stopping: a running dictation is kept, not transcribed or
    // sent, and the store keeps it until the owner sends it again.
    let running = active.lock().unwrap().as_ref().map(|current| {
        current.messages.send(Message::Keep(
            "The dictation plugin stopped while it ran".into(),
        ))
    });
    if let Some(Ok(())) = running {
        let deadline = Instant::now() + STOPPING;
        while active.lock().unwrap().is_some() && Instant::now() < deadline {
            thread::sleep(TICK);
        }
    }
    result
}

/// The trigger socket, private like the control socket beside it.
fn bind(path: &Path) -> Result<UnixListener> {
    ensure!(
        UnixStream::connect(path).is_err(),
        "Another dictation plugin already serves this worker"
    );
    match fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error.into()),
        _ => {}
    }
    let listener = UnixListener::bind(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

fn refuse(error: &str) -> Reply {
    Reply {
        error: Some(error.into()),
        ..Reply::default()
    }
}

fn handle(request: Request, shared: &Arc<Shared>, active: &Arc<Mutex<Option<Active>>>) -> Reply {
    let mut current = active.lock().unwrap();
    let ok = Reply {
        ok: true,
        ..Reply::default()
    };
    let (control, environment, master) = match request {
        Request::Status => {
            return Reply {
                ok: true,
                status: Some(
                    current
                        .as_ref()
                        .map(|current| current.status.lock().unwrap().clone())
                        .unwrap_or_default(),
                ),
                transcription: Some(shared.configured),
                ..Reply::default()
            };
        }
        Request::Retry { id, environment } => {
            if current.is_some() {
                return refuse("A dictation is running; send the kept one again once it ends");
            }
            return match replay(shared, id.as_deref()) {
                Ok(item) => start(
                    shared,
                    active,
                    &mut current,
                    environment,
                    Start::Replay(Box::new(item)),
                ),
                Err(error) => refuse(&error),
            };
        }
        Request::Control {
            control,
            environment,
            master,
        } => (control, environment, master),
    };
    if let Some(running) = current.as_ref() {
        // Past recording, a session only finishes.
        let busy = match running.status.lock().unwrap().phase {
            Phase::Transcribing => Some("Still transcribing the last recording"),
            Phase::Sending => Some("Still sending the last transcript"),
            Phase::Idle | Phase::Listening => None,
        };
        match (control, busy) {
            (Control::Start | Control::Toggle, Some(busy)) => return refuse(busy),
            (Control::Stop, Some(_)) => return ok,
            // A session that just ended no longer receives; it is leaving.
            _ if running.messages.send(Message::Control(control)).is_ok() => return ok,
            _ => {}
        }
    }
    if matches!(control, Control::Stop | Control::Cancel) {
        return refuse("No dictation is running");
    }
    start(
        shared,
        active,
        &mut current,
        environment,
        Start::Record { master },
    )
}

/// The kept recording a retry sends: `id`, or the newest. One whose last
/// delivery may have arrived is sent only on a second retry soon after the
/// first, which says so.
fn replay(shared: &Shared, id: Option<&str>) -> Result<Item, String> {
    let store = shared
        .store
        .as_ref()
        .map_err(|error| format!("Dictations cannot be kept: {error}"))?;
    let kept = store.list().map_err(|error| format!("{error:#}"))?;
    let wanted = match id {
        Some(id) => kept.iter().find(|kept| kept.id == id),
        None => kept.iter().find(|kept| !kept.busy),
    };
    let Some(wanted) = wanted else {
        return Err(match id {
            Some(id) => format!("No dictation {id} is kept"),
            None => "No dictation is kept".into(),
        });
    };
    if wanted.uncertain && !confirmed(&mut shared.confirming.lock().unwrap(), &wanted.id) {
        let message = format!(
            "{} may already have the dictation of {}; retry again within {} s to send it anyway",
            wanted.destination.describe(),
            clock(wanted.created_ms),
            CONFIRM.as_secs()
        );
        report(
            &shared.client,
            &Event::Error {
                message: message.clone(),
                kept: Some(wanted.id.clone()),
            },
        );
        return Err(message);
    }
    store
        .claim(Some(&wanted.id))
        .map_err(|error| format!("{error:#}"))
}

/// Whether this retry of `id` follows one that asked to confirm it, soon
/// enough; otherwise it asks, and the next one confirms.
fn confirmed(confirming: &mut Option<(String, Instant)>, id: &str) -> bool {
    let confirmed = confirming
        .as_ref()
        .is_some_and(|(asked, at)| asked == id && at.elapsed() < CONFIRM);
    *confirming = (!confirmed).then(|| (id.to_owned(), Instant::now()));
    confirmed
}

/// The local time of day a recording began.
pub fn clock(created_ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(created_ms)
        .map(|time| {
            time.with_timezone(&chrono::Local)
                .format("%H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

fn start(
    shared: &Arc<Shared>,
    active: &Arc<Mutex<Option<Active>>>,
    current: &mut Option<Active>,
    environment: BTreeMap<String, String>,
    start: Start,
) -> Reply {
    let (messages, inputs) = mpsc::channel();
    let status = Arc::new(Mutex::new(Status::default()));
    let started = {
        let (shared, active, messages, status) = (
            shared.clone(),
            active.clone(),
            messages.clone(),
            status.clone(),
        );
        thread::Builder::new()
            .name("dictation-session".into())
            .spawn(move || {
                // Free the slot as soon as the session ends, while its
                // frontend closes, unless a newer session took it already.
                let release = || {
                    let mut active = active.lock().unwrap();
                    if active
                        .as_ref()
                        .is_some_and(|current| Arc::ptr_eq(&current.status, &status))
                    {
                        *active = None;
                    }
                };
                let master =
                    |shared: &Shared| Target::master(shared.client.clone(), shared.master.clone());
                let target = match &start {
                    Start::Record { master: true } => Some(master(&shared)),
                    Start::Record { master: false } => match shared.delivery {
                        Delivery::Agent => Some(Target::focused(shared.client.clone())),
                        Delivery::Paste => None,
                    },
                    Start::Replay(item) => match item.destination() {
                        Destination::Paste => None,
                        Destination::Master => Some(master(&shared)),
                        meant @ Destination::Agent { .. } => {
                            Some(Target::agent(shared.client.clone(), meant.clone()))
                        }
                    },
                };
                let handover = target.as_ref().map(Target::handover);
                let recipient: Box<dyn Recipient> = match target {
                    Some(target) => Box::new(target),
                    None => Box::new(Paste),
                };
                let ended = session(
                    &shared,
                    &environment,
                    start,
                    recipient,
                    handover,
                    messages,
                    inputs,
                    &status,
                    release,
                );
                match ended {
                    Ok(Ended::Failed(message)) => eprintln!("Dictation failed: {message}"),
                    Err(error) => eprintln!("Dictation stopped: {error:#}"),
                    Ok(_) => {}
                }
                shared.rescan();
            })
    };
    match started {
        Ok(_) => {
            *current = Some(Active { messages, status });
            Reply {
                ok: true,
                ..Reply::default()
            }
        }
        Err(error) => refuse(&format!("Could not start dictation: {error}")),
    }
}

#[allow(clippy::too_many_arguments)]
fn session(
    shared: &Shared,
    environment: &BTreeMap<String, String>,
    start: Start,
    mut recipient: Box<dyn Recipient>,
    handover: Option<Arc<Mutex<Option<Handover>>>>,
    messages: Sender<Message>,
    inputs: mpsc::Receiver<Message>,
    status: &Mutex<Status>,
    release: impl FnOnce(),
) -> Result<Ended> {
    let process = Process::spawn(
        &shared.frontend.command,
        &shared.frontend.settings,
        environment,
        messages,
    );
    let mut process = match process {
        Ok(process) => process,
        Err(error) => {
            release();
            // A replay that could not start stays kept, as it was.
            drop(start);
            return Err(error);
        }
    };
    let mut recorder = Microphone::new(shared.recording.device.clone());
    let source = match start {
        Start::Record { .. } => Source::Microphone {
            recording: &shared.recording,
            recorder: &mut recorder,
            store: shared.store.as_ref().ok(),
        },
        Start::Replay(item) => Source::Kept(item),
    };
    let mut timing = Timing::default();
    shared.cancelling(true);
    let ended = Session {
        source,
        transcriber: shared.transcriber.clone(),
        recipient: recipient.as_mut(),
        output: &mut |line| {
            if let Output::Event { event } = &line {
                report(&shared.client, event);
                // Nothing cancels a transcript on its way to an agent.
                if event.ended() || matches!(event, Event::Sending { .. }) {
                    shared.cancelling(false);
                }
                let handover = handover
                    .as_ref()
                    .and_then(|handover| *handover.lock().unwrap());
                if let Some(line) = timing.event(event, handover) {
                    eprintln!("{line}");
                }
            }
            process.send(line)
        },
        inputs: &inputs,
        status,
    }
    .run();
    shared.cancelling(false);
    drop(inputs);
    release();
    process.finish();
    ended
}

/// When a session stopped recording and began sending, for one line in the
/// log as it ends, so a slow dictation shows where its time went.
#[derive(Default)]
struct Timing {
    stopped: Option<Instant>,
    sending: Option<Instant>,
}

impl Timing {
    fn event(&mut self, event: &Event, handover: Option<Handover>) -> Option<String> {
        match event {
            Event::Transcribing => self.stopped = Some(Instant::now()),
            Event::Sending { .. } => self.sending = Some(Instant::now()),
            Event::Completed { title, .. } => return self.line(title, handover),
            Event::Error { .. } => return self.line("failed", handover),
            Event::Canceled => return self.line("canceled", handover),
            Event::Listening { .. } => {}
        }
        None
    }

    fn line(&self, outcome: &str, handover: Option<Handover>) -> Option<String> {
        let stopped = self.stopped?;
        let seconds = |from: Instant, to: Instant| to.duration_since(from).as_secs_f64();
        let now = Instant::now();
        Some(match self.sending {
            Some(sending) => {
                let parts = handover.map_or(String::new(), |handover| {
                    format!(
                        " (agent state {:.2} s, send_message {:.2} s)",
                        handover.checked.as_secs_f64(),
                        handover.sent.as_secs_f64()
                    )
                });
                format!(
                    "Dictation {outcome}: transcribed in {:.1} s, then handed over in {:.2} s{parts}",
                    seconds(stopped, sending),
                    seconds(sending, now)
                )
            }
            None => format!(
                "Dictation {outcome}: {:.1} s after the recording stopped",
                seconds(stopped, now)
            ),
        })
    }
}

/// Tell the worker what the session shows, for displays such as the HUD; the
/// ending stays, and a display shows it as long as it likes. Only a display
/// depends on it, so a failed report is let go.
fn report(client: &Client, event: &Event) {
    let _ = client.call_timeout(
        "report_dictation",
        serde_json::json!({ "state": event }),
        REPORT,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recording_that_may_have_arrived_is_sent_on_a_second_retry_soon_after() {
        let mut confirming = None;
        assert!(!confirmed(&mut confirming, "20261103-212805"));
        // Another recording asks again; then the second retry of it confirms.
        assert!(!confirmed(&mut confirming, "20261103-212900"));
        assert!(confirmed(&mut confirming, "20261103-212900"));
        // Confirmed once, the next retry asks again.
        assert!(!confirmed(&mut confirming, "20261103-212900"));
        // Too late to confirm.
        confirming = Some(("20261103-212900".into(), Instant::now() - CONFIRM));
        assert!(!confirmed(&mut confirming, "20261103-212900"));
    }
}
