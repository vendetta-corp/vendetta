//! The resident plugin: it answers shortcuts on the trigger socket and runs
//! one session at a time, each with its own frontend process, transcribing
//! and reaching agents through the worker.
use crate::{
    agent::Target,
    config::{Delivery, Dictation, Frontend, Keys},
    frontend::Process,
    trigger::{self, Reply, Request},
};
use anyhow::{Context, Result, bail, ensure};
use muxscope_dictation::{
    Ended, Message, Paste, Phase, Recipient, Session, Status,
    frontend::{Control, Event, Output},
    recorder::Microphone,
};
use muxscope_protocol::{Client, Shortcut};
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
    /// The keys of `[plugins.dictation.keys]`, as the config says now.
    keys: Mutex<Keys>,
    /// Whether a session records or transcribes, when its cancel key is bound.
    cancelling: AtomicBool,
    /// This program, which the keys run.
    program: String,
}

impl Shared {
    /// Ask the worker for this plugin's desktop-wide keys, which the shortcuts
    /// plugin binds: the cancel key only while a session can be cancelled.
    fn shortcuts(&self) {
        let keys = self.keys.lock().unwrap().clone();
        let cancelling = self.cancelling.load(Ordering::Acquire);
        let run = |arguments: &[&str]| {
            std::iter::once(self.program.clone())
                .chain(arguments.iter().map(|argument| (*argument).to_owned()))
                .collect()
        };
        let wanted = [
            (&keys.toggle, run(&["toggle"]), "Toggle dictation", true),
            (
                &keys.master,
                run(&["toggle", "--master"]),
                "Dictate to Master",
                true,
            ),
            (
                &keys.cancel,
                run(&["cancel"]),
                "Cancel dictation",
                cancelling,
            ),
        ];
        let shortcuts: Vec<Shortcut> = wanted
            .into_iter()
            .filter(|(key, _, _, wanted)| *wanted && !key.is_empty())
            .map(|(key, run, description, _)| Shortcut {
                key: key.clone(),
                run,
                description: description.into(),
            })
            .collect();
        if let Err(error) = self.client.call_timeout(
            "set_shortcuts",
            serde_json::json!({ "shortcuts": shortcuts }),
            REPORT,
        ) {
            eprintln!("Dictation keys: {error:#}");
        }
    }

    fn cancelling(&self, now: bool) {
        if self.cancelling.swap(now, Ordering::AcqRel) != now {
            self.shortcuts();
        }
    }
}

/// When the config file last changed, to read its keys again.
fn stamp(path: &Path) -> Option<(std::time::SystemTime, u64)> {
    let metadata = fs::metadata(path).ok()?;
    Some((metadata.modified().ok()?, metadata.len()))
}

struct Active {
    messages: Sender<Message>,
    status: Arc<Mutex<Status>>,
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
    let watched = muxscope_protocol::config_path(explicit.map(Path::to_owned)).0;
    let mut stamped = stamp(&watched);
    let client = Arc::new(Client::connect(&control, "dictation")?);
    let worker = Worker::offered(&client, control.clone(), "dictation")?;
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
        keys: Mutex::new(config.keys),
        cancelling: AtomicBool::new(false),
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
    shared.shortcuts();
    let mut checked = Instant::now();
    let active: Arc<Mutex<Option<Active>>> = Arc::default();
    let heartbeat = muxscope_protocol::Heartbeat::new("Dictation", Duration::from_secs(120));
    let result = (|| -> Result<()> {
        while !terminating() {
            heartbeat.beat();
            ensure!(!client.closed(), "Control connection closed");
            // Changed keys apply at once.
            if checked.elapsed() >= Duration::from_secs(1) {
                checked = Instant::now();
                if stamp(&watched) != stamped {
                    stamped = stamp(&watched);
                    match Dictation::load(explicit) {
                        Ok(next) if next.keys != *shared.keys.lock().unwrap() => {
                            *shared.keys.lock().unwrap() = next.keys;
                            shared.shortcuts();
                        }
                        Ok(_) => {}
                        Err(error) => eprintln!("Dictation keys: {error:#}"),
                    }
                }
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
    // The worker is stopping: a running recording is discarded, not transcribed.
    if let Some(current) = active.lock().unwrap().as_ref() {
        let _ = current.messages.send(Message::Control(Control::Cancel));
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

fn handle(request: Request, shared: &Arc<Shared>, active: &Arc<Mutex<Option<Active>>>) -> Reply {
    let mut current = active.lock().unwrap();
    let refuse = |error: &str| Reply {
        error: Some(error.into()),
        ..Reply::default()
    };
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
                let recipient: Box<dyn Recipient> = match (master, shared.delivery) {
                    (true, _) => {
                        Box::new(Target::master(shared.client.clone(), shared.master.clone()))
                    }
                    (false, Delivery::Agent) => Box::new(Target::focused(shared.client.clone())),
                    (false, Delivery::Paste) => Box::new(Paste),
                };
                let ended = session(
                    &shared,
                    &environment,
                    recipient,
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
            })
    };
    match started {
        Ok(_) => {
            *current = Some(Active { messages, status });
            ok
        }
        Err(error) => refuse(&format!("Could not start dictation: {error}")),
    }
}

fn session(
    shared: &Shared,
    environment: &BTreeMap<String, String>,
    mut recipient: Box<dyn Recipient>,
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
            return Err(error);
        }
    };
    let mut recorder = Microphone::new(shared.recording.device.clone());
    let mut timing = Timing::default();
    shared.cancelling(true);
    let ended = Session {
        recording: &shared.recording,
        recorder: &mut recorder,
        transcriber: shared.transcriber.clone(),
        recipient: recipient.as_mut(),
        output: &mut |line| {
            if let Output::Event { event } = &line {
                report(&shared.client, event);
                // Nothing cancels a transcript on its way to an agent.
                if event.ended() || matches!(event, Event::Sending { .. }) {
                    shared.cancelling(false);
                }
                if let Some(line) = timing.event(event) {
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
    fn event(&mut self, event: &Event) -> Option<String> {
        match event {
            Event::Transcribing => self.stopped = Some(Instant::now()),
            Event::Sending { .. } => self.sending = Some(Instant::now()),
            Event::Completed { title, .. } => return self.line(title),
            Event::Error { .. } => return self.line("failed"),
            Event::Canceled => return self.line("canceled"),
            Event::Listening { .. } => {}
        }
        None
    }

    fn line(&self, outcome: &str) -> Option<String> {
        let stopped = self.stopped?;
        let seconds = |from: Instant, to: Instant| to.duration_since(from).as_secs_f64();
        let now = Instant::now();
        Some(match self.sending {
            Some(sending) => format!(
                "Dictation {outcome}: transcribed in {:.1} s, then handed over in {:.1} s",
                seconds(stopped, sending),
                seconds(sending, now)
            ),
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
