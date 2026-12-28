//! The router's only way to reach agents: the core's control socket. Every
//! safety rule (identity, guards, uncertainty) is enforced by the core; an
//! error after a mutation was written is uncertain and never replayed, but
//! for one re-ask under its request ID after a lost link, which the core
//! answers with the first result, having run it at most once.
use crate::{line::Line, router::sandboxes::SandboxRefused};
use anyhow::Result;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
#[cfg(any(test, feature = "testing"))]
use std::sync::Mutex;
use std::{
    sync::{Arc, mpsc},
    thread::ThreadId,
    time::{Duration, Instant},
};
use vendetta_media::Image;
use vendetta_protocol::{reach::SHARED, rpc::agents::Gone};
use vendetta_protocol_rt::{Client, Heartbeat, Uncertain, deadline, unanswered};

/// The longest a call holds the thread that makes it. The router's is one for
/// every chat and is watched ([`crate::run::ROUTER_WATCH`]), and a worker that
/// hangs would hold it for good. No step of the router's blocks for longer
/// (`AGENTS.md`), and the worker gives another as long to answer
/// (`vendetta_people::people::remote::FLEET`).
pub(crate) const CALL: Duration = Duration::from_secs(60);
/// How soon a message the worker saves is sent again when no try was answered.
const SEND_AGAIN: Duration = Duration::from_millis(500);
/// How soon a send whose agent could not be looked for looks again.
const LISTED_AGAIN: Duration = Duration::from_millis(500);
/// How long a worker has to say which messages of a conversation it has.
const STANDING: Duration = Duration::from_secs(10);

/// What a worker said of messages asked for by their requests, if it answered.
#[derive(Default)]
pub(crate) struct Standing(Option<Value>);

impl Standing {
    /// Whether it can tell of all of them.
    pub(crate) fn is_answered(&self) -> bool {
        let answer = self.0.as_ref();
        let silent = |answer: &Value| {
            answer["unanswered"]
                .as_array()
                .is_some_and(|it| !it.is_empty())
        };
        answer.is_some_and(|answer| !silent(answer))
    }

    /// Why a message waits while that can't be told.
    pub(crate) fn why(&self) -> &'static str {
        match &self.0 {
            Some(answer) if answer["disk_full"] == true => crate::router::receipts::FULL,
            _ => crate::router::receipts::AWAY,
        }
    }

    /// The message `request` of the conversation `key` as its worker lists it: none while that
    /// can't be told, an inner none when it has no such message there.
    pub(crate) fn of(&self, key: &str, request: &str) -> Option<Option<Value>> {
        let answer = self.0.as_ref()?;
        let unanswered = answer["unanswered"].as_array();
        // Another computer's go by its name too.
        let is_it = |id: &Value| {
            id.as_str().is_some_and(|id| {
                id == request
                    || (id.strip_suffix(request)).is_some_and(|name| name.ends_with(['/', ':']))
            })
        };
        if unanswered.is_some_and(|silent| silent.iter().any(is_it)) {
            return None;
        }
        let mut listed = answer["prompts"].as_array()?.iter();
        let is_there = |listed: &&Value| {
            let of = listed["conversation_key"].as_str();
            is_it(&listed["prompt"]) && of.is_none_or(|of| of == key)
        };
        Some(listed.find(is_there).cloned())
    }
}

/// What starts or ends an agent, which takes as long as a sandbox does to start
/// and its files to be copied.
const LAUNCHES: &[&str] = &[
    "close_agent",
    "close_idle_agent",
    "create_agent",
    "delete_agent",
    "resume_agent",
    "start_master",
];
/// How long those take at most: past what the worker gives another for one
/// (`FLEET`), so none is told as failed though it ran.
const LAUNCH: Duration = Duration::from_secs(190);

/// How often the place of such an agent is asked meanwhile whether it is there,
/// and how long it has to answer. `VENDETTA_TEST_ROUTER_ALIVE_MS` in a test.
fn alive_time() -> Duration {
    crate::timer("ROUTER_ALIVE", Duration::from_secs(10))
}
/// The launch is given up once its place answered none for as long as so many
/// questions take, past the time a sandbox takes to start and answer its first.
/// So is one that nobody can be asked about.
pub(crate) const SILENT: u32 = 4;

/// Whom a call is about, by its keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Whom {
    pub(crate) conversation: String,
    pub(crate) process: String,
}

impl Whom {
    /// Where it is, unless on this worker.
    pub(crate) fn place(&self) -> Option<String> {
        place(&self.process)
    }

    /// What its place answers as long as it is there, whatever it says of it.
    pub(crate) fn there(&self) -> (&'static str, Value) {
        if persons(&self.process) {
            // This worker answers `process_gone` of a person's by itself.
            ("agent_info", json!({"conversation_key": self.conversation}))
        } else {
            ("process_gone", json!({"process_key": self.process}))
        }
    }
}

impl From<(&str, &str)> for Whom {
    fn from((conversation, process): (&str, &str)) -> Self {
        Self {
            conversation: conversation.to_owned(),
            process: process.to_owned(),
        }
    }
}

/// Whether `key` is of an agent another person shares.
pub(crate) fn persons(key: &str) -> bool {
    vendetta_protocol::peer_identity(vendetta_protocol::on_its_worker(key)).is_some()
}

/// Whether the place of `process` answers `name`, not this worker for it.
pub(crate) fn asks(process: &str, name: &str) -> bool {
    !persons(process) || SHARED.contains(&name)
}

/// Where `key`, a process's or a conversation's, is, unless on this worker.
pub(crate) fn place(key: &str) -> Option<String> {
    let (worker, own) = vendetta_protocol::worker_identity(key)
        .map_or((None, key), |(worker, own)| (Some(worker), own));
    let (person, own) = vendetta_protocol::peer_identity(own)
        .map_or((None, own), |(person, inner)| (Some(person), inner));
    let sandbox = vendetta_protocol::sandbox_identity(own).map(|(sandbox, _)| sandbox);
    let at: Vec<String> = [("worker", worker), ("person", person), ("sandbox", sandbox)]
        .into_iter()
        .filter_map(|(kind, name)| Some(format!("{kind} {}", name?)))
        .collect();
    (!at.is_empty()).then(|| at.join(", "))
}

#[cfg(any(test, feature = "testing"))]
pub(crate) type ControlScript = dyn FnMut(&str, Value) -> Result<Value> + Send;

#[derive(Clone)]
pub struct Backend {
    worker: Worker,
    /// The router's thread and its watch, beaten before each call it makes.
    watch: Option<(ThreadId, Arc<Heartbeat>)>,
}

#[derive(Clone)]
enum Worker {
    Client(Line),
    #[cfg(any(test, feature = "testing"))]
    Script(Arc<Mutex<Box<ControlScript>>>),
}

#[cfg(any(test, feature = "testing"))]
fn play(script: &Mutex<Box<ControlScript>>, name: &str, args: Value) -> Result<Value> {
    if vendetta_protocol_rt::RETRIED.contains(&name) {
        vendetta_protocol_rt::ask_once(args, |args, _| (script.lock().unwrap())(name, args))
    } else {
        (script.lock().unwrap())(name, args)
    }
}

/// A message as it goes to a worker.
#[derive(Clone, Default)]
pub(crate) struct Prompt {
    pub(crate) text: String,
    /// The id it is saved under there.
    pub(crate) request: Option<String>,
    /// The files its text names, by their paths there.
    pub(crate) files: Vec<String>,
    /// The recordings whose words it lacks yet, by their places.
    pub(crate) recordings: Vec<vendetta_protocol::rpc::conversation::Recording>,
    /// It was sent once its agent had ended or was being stopped: its worker starts that again for
    /// it, or gives it to the one that runs its conversation by then.
    pub(crate) ended: bool,
}

impl Backend {
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn script(
        script: impl FnMut(&str, Value) -> Result<Value> + Send + 'static,
    ) -> Self {
        Self {
            worker: Worker::Script(Arc::new(Mutex::new(Box::new(script)))),
            watch: None,
        }
    }

    pub fn client(client: Arc<Client>) -> Self {
        Self {
            worker: Worker::Client(Line::new(client)),
            watch: None,
        }
    }

    /// The router's own connection, for what is read beside it on another; none where a script
    /// answers.
    pub(crate) fn connection(&self) -> Option<Arc<Client>> {
        match &self.worker {
            Worker::Client(line) => Some(line.first().clone()),
            #[cfg(any(test, feature = "testing"))]
            Worker::Script(_) => None,
        }
    }

    /// Beats `heartbeat` before each call this thread makes from now on.
    pub(crate) fn watch(&mut self, heartbeat: Arc<Heartbeat>) {
        self.watch = Some((std::thread::current().id(), heartbeat));
    }

    fn beat(&self) {
        if let Some((thread, heartbeat)) = &self.watch
            && *thread == std::thread::current().id()
        {
            heartbeat.beat();
        }
    }

    /// Asks the worker, for [`CALL`] at most: uncertain if no answer comes by then.
    pub(crate) fn call(&self, name: &str, args: Value) -> Result<Value> {
        self.call_within(name, args, CALL)
    }

    /// As [`Backend::call`], for `timeout` at most.
    pub(crate) fn call_within(&self, name: &str, args: Value, timeout: Duration) -> Result<Value> {
        self.call_about(name, args, timeout, None)
    }

    /// Starts the Master, where `last` ran if one did.
    pub(crate) fn start_master(&self, last: Option<Whom>) -> Result<Value> {
        self.call_about("start_master", json!({}), LAUNCH, last)
    }

    fn call_about(
        &self,
        name: &str,
        args: Value,
        timeout: Duration,
        about: Option<Whom>,
    ) -> Result<Value> {
        // Sent now, it would only keep the connection busy.
        anyhow::ensure!(
            deadline::left().is_none_or(|left| !left.is_zero()),
            "No time is left to ask for {name}"
        );
        self.beat();
        crate::trace::timed(name, || {
            let launch = LAUNCHES.contains(&name);
            let most = if launch { LAUNCH } else { timeout.min(CALL) };
            let within = |work: &dyn Fn(Value) -> Result<Value>| {
                deadline::by(Instant::now() + most, || work(args))
            };
            match &self.worker {
                Worker::Client(line) if launch => {
                    within(&|args| self.launch(line, name, args, about.clone()))
                }
                Worker::Client(line) => {
                    let client = line.free()?;
                    self.beat();
                    within(&|args| line.call(&client, name, args))
                }
                #[cfg(any(test, feature = "testing"))]
                Worker::Script(script) => within(&|args| play(script, name, args)),
            }
        })
    }

    /// Makes the call `name` for as long as its worker lets it take; given up
    /// once the place it is about, else known from `args`, answers nothing. It
    /// keeps the connection, where its handle is known, and the calls after one
    /// given up go on another.
    fn launch(&self, line: &Line, name: &str, args: Value, about: Option<Whom>) -> Result<Value> {
        let own = line.free()?;
        let about = about.or_else(|| line.about(&args));
        let about = about.filter(|whom| whom.place().is_some());
        let (tell, told) = mpsc::channel();
        let (method, most) = (name.to_owned(), deadline::within(LAUNCH));
        let (caller, called) = (line.clone(), own.clone());
        vendetta_instance::Builder::new()
            .name("agent-launch".into())
            .spawn(move || {
                let answer = deadline::by(Instant::now() + most, || {
                    caller.call(&called, &method, args)
                });
                let _ = tell.send(answer);
            })?;
        let mut there = Instant::now();
        loop {
            self.beat();
            match told.recv_timeout(alive_time()) {
                Ok(answer) => return answer,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(Uncertain(format!("{name} ended without an answer")).into());
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            self.beat();
            if let Some((name, args)) = about.as_ref().map(Whom::there)
                && self.answers(name, args, alive_time()) == Some(true)
            {
                there = Instant::now();
            }
            if there.elapsed() >= alive_time() * 2 * SILENT {
                line.leave(&own);
                return Err(Uncertain(format!("No answer to {name} came in time")).into());
            }
        }
    }

    /// Whether the read `name` is answered within `within`, asked on a
    /// connection of its own; none where it could not be asked.
    pub(crate) fn answers(&self, name: &str, args: Value, within: Duration) -> Option<bool> {
        let asked = deadline::by(Instant::now() + within, || match &self.worker {
            Worker::Client(line) => {
                let own = line.beside().ok().flatten()?;
                Some(line.on(&own, name, args))
            }
            #[cfg(any(test, feature = "testing"))]
            Worker::Script(script) => Some(play(script, name, args)),
        })?;
        Some(asked.map_or_else(|error| !unanswered(&error), |_| true))
    }

    /// The read or change `name`, on a connection of its own: a slow one holds
    /// up no other call.
    fn beside(&self, name: &str, args: Value) -> Result<Value> {
        deadline::by(Instant::now() + STANDING, || match &self.worker {
            Worker::Client(line) => match line.beside()? {
                Some(own) => line.on(&own, name, args),
                None => line.on(line.first(), name, args),
            },
            #[cfg(any(test, feature = "testing"))]
            Worker::Script(script) => play(script, name, args),
        })
    }

    /// How the messages sent as `requests` stand, all of them with the worker
    /// of the conversation `key`.
    pub(crate) fn standing(&self, key: &str, requests: &[String]) -> Standing {
        let mut args = json!({"prompts": requests});
        // Its worker says that it is away; an unknown name's worker is left out.
        if vendetta_protocol::worker_identity(key).is_some() {
            args["conversation_key"] = json!(key);
        }
        Standing(self.beside("prompts", args).ok())
    }

    /// Takes the message sent as `request` back from the worker of the
    /// conversation `key`: whether it never goes, else why not: `unknown` from an
    /// older one, which may have given it. None while that worker does not answer.
    pub(crate) fn take_back(&self, key: &str, request: &str) -> Option<Result<(), String>> {
        let prompt = match vendetta_protocol::worker_identity(key) {
            Some((worker, _)) => vendetta_protocol::worker_prompt(worker, request),
            None => request.to_owned(),
        };
        let reply = self.beside("cancel_prompt", json!({"prompt": prompt}));
        let reply = reply.ok()?;
        let why = reply["reason"].as_str().unwrap_or_default();
        Some(match reply["cancelled"] == true || why == "never" {
            true => Ok(()),
            false => Err(why.to_owned()),
        })
    }

    pub(crate) fn send_image(
        &self,
        id: &str,
        images: &[Image],
        text: &str,
        request: &str,
    ) -> Result<Value> {
        self.call(
            "send_image",
            json!({
                "id":id,"text":text,"request":request,"images":images.iter().map(|image|
                    json!({"mime_type":image.mime(),"data":STANDARD.encode(image.bytes())})
                ).collect::<Vec<_>>(),
            }),
        )
    }

    /// Runs `send_message` on a fresh control connection within `timeout`, so
    /// slow screen confirmation or a pane typing lock never blocks the router's
    /// main control connection, and a hung worker settles as uncertain.
    /// `tried` is whether it was sent before under its request: its worker may
    /// have saved it, so only that can say it is not taken.
    pub(crate) fn send_message(
        &self,
        expected_id: &str,
        conversation_key: &str,
        process_key: &str,
        prompt: &Prompt,
        (timeout, mut tried): (Duration, bool),
    ) -> Result<Value> {
        let end = Instant::now() + timeout;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            let sent = self.send_message_once(
                (expected_id, conversation_key, process_key),
                prompt,
                (left, tried),
            );
            let before = std::mem::replace(&mut tried, true);
            let error = match sent {
                Err(error) if prompt.request.is_some() => error,
                sent => return sent,
            };
            // A computer that is away refuses this try, and may have saved an earlier one.
            let refused = SandboxRefused::from_error(&error).is_some();
            if refused && !(before && unanswered(&error)) {
                return Err(error);
            }
            // One the worker saves under its request is asked for again: it
            // is taken once, however often it is sent.
            if Instant::now() + SEND_AGAIN < end {
                std::thread::sleep(SEND_AGAIN);
            } else if refused {
                return Err(error.context("An earlier try may have reached the agent"));
            } else {
                return Err(error);
            }
        }
    }

    fn send_message_once(
        &self,
        (expected_id, conversation_key, process_key): (&str, &str, &str),
        prompt: &Prompt,
        (timeout, tried): (Duration, bool),
    ) -> Result<Value> {
        let params = |id: &str| {
            let mut params = json!({"id": id, "text": prompt.text});
            if let Some(request) = &prompt.request {
                params["request"] = json!(request);
                if !prompt.files.is_empty() {
                    params["files"] = json!(prompt.files);
                }
                if !prompt.recordings.is_empty() {
                    params["recordings"] = json!(prompt.recordings);
                }
            }
            params
        };
        crate::trace::timed("send_message", || match &self.worker {
            Worker::Client(line) => {
                let client = line.first();
                let by = Instant::now() + timeout;
                let listed_here = |listed: &Value| {
                    let agents = listed["agents"].as_array()?;
                    let agent = agents.iter().find(|agent| {
                        agent["conversation_key"] == conversation_key
                            && (prompt.ended || agent["process_key"] == process_key)
                    })?;
                    agent["id"].as_str().map(str::to_owned)
                };
                let (fresh, id) = loop {
                    let asked = client.open_sibling().and_then(|fresh| {
                        let Some(fresh) = fresh else { return Ok(None) };
                        let left = by.saturating_duration_since(Instant::now());
                        let listed = fresh.call_timeout("list_agents", json!({}), left)?;
                        let mut id = listed_here(&listed);
                        anyhow::ensure!(
                            listed["partial"] != true || id.is_some(),
                            "The worker's agents are not all listed yet"
                        );
                        if id.is_none() && prompt.ended {
                            let args = json!({"conversation_key": conversation_key});
                            let left = by.saturating_duration_since(Instant::now());
                            let past = fresh.call_timeout("list_history", args, left)?;
                            let mut entries = past["entries"].as_array().into_iter().flatten();
                            let entry = entries.find(|entry| {
                                entry["conversation_key"] == conversation_key
                                    && entry["saves_messages"] == true
                            });
                            id = entry.and_then(|entry| entry["id"].as_str().map(str::to_owned));
                        }
                        Ok(Some((fresh, id)))
                    });
                    match asked {
                        Ok(Some(asked)) => break asked,
                        Ok(None) => {
                            let params =
                                vendetta_protocol_rt::with_request_id(params(expected_id))?;
                            return client.call_timeout("send_message", params, timeout);
                        }
                        // Nothing was sent yet, and it passes: looked for again meanwhile.
                        Err(_) if Instant::now() + LISTED_AGAIN < by => {
                            std::thread::sleep(LISTED_AGAIN);
                        }
                        // The worker may have saved an earlier try.
                        Err(error) if tried => return Err(error),
                        Err(_) => {
                            return Ok(json!({
                                "id": expected_id,
                                "submitted": false,
                                "rejected": true,
                                "reason": "unavailable",
                            }));
                        }
                    }
                };
                let fresh_id = id
                    // Its agent may be gone since a try nobody answered, which
                    // the worker may have saved: it says.
                    .or_else(|| tried.then(|| expected_id.to_owned()));
                let Some(fresh_id) = fresh_id else {
                    return Ok(json!({
                        "id": expected_id,
                        "submitted": false,
                        "rejected": true,
                        "reason": "unavailable",
                    }));
                };
                let params = vendetta_protocol_rt::with_request_id(params(&fresh_id))?;
                let mut receipt = fresh.call_timeout("send_message", params, timeout)?;
                if receipt["id"] == fresh_id {
                    receipt["id"] = json!(expected_id);
                }
                Ok(receipt)
            }
            #[cfg(any(test, feature = "testing"))]
            Worker::Script(_) => {
                let _ = tried;
                self.call("send_message", params(expected_id))
            }
        })
    }

    /// The control connection is gone; nothing more can be sent on it.
    pub(crate) fn closed(&self) -> bool {
        match &self.worker {
            Worker::Client(line) => line.first().closed(),
            #[cfg(any(test, feature = "testing"))]
            Worker::Script(_) => false,
        }
    }

    /// Whether the core proves this exact process exited, and whether because
    /// its project was removed, and how its worker ended it. Any failure is
    /// "no proof".
    pub(crate) fn process_gone(&self, process_key: &str) -> Gone {
        self.call("process_gone", json!({"process_key": process_key}))
            .and_then(|reply| Ok(serde_json::from_value(reply)?))
            .unwrap_or_default()
    }

    /// Whether worker `id`'s conversations are in this side's listings now:
    /// the coordinator says, where it answers (its own app); else this
    /// worker's link does.
    pub(crate) fn reach(&self, id: &str) -> Reach {
        if let Ok(listed) = self.call("list_workers", json!({})) {
            let worker = listed["workers"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|worker| worker["id"] == id);
            return match worker {
                Some(worker) if worker["state"] == "linked" => Reach::Linked,
                Some(worker) => Reach::Down(worker["name"].as_str().unwrap_or(id).to_owned()),
                None => Reach::Linked,
            };
        }
        match self.call("coordinator_status", json!({})) {
            Ok(reply) if reply["state"] == "linked" => Reach::Unknown,
            _ => Reach::CoordinatorDown,
        }
    }

    /// Whether the core proves nothing was ever saved of this conversation;
    /// none where it could not be asked.
    pub(crate) fn conversation_unsaved(&self, key: &str, process: &str) -> Option<bool> {
        self.call(
            "conversation_unsaved",
            json!({"conversation_key": key, "process_key": process}),
        )
        .ok()
        .and_then(|reply| reply["unsaved"].as_bool())
    }

    /// Whether the core proves the earlier process exited and the later one is
    /// its live replacement. Any failure is "no proof".
    pub(crate) fn process_replaced(&self, previous: &str, current: &str) -> bool {
        self.call(
            "process_replaced",
            json!({"previous":previous,"current":current}),
        )
        .ok()
        .and_then(|reply| reply["replaced"].as_bool())
        .unwrap_or(false)
    }
}

/// A call to the `tasks` service.
pub fn tasks_call(method: &str, args: Value) -> Value {
    json!({"service": vendetta_protocol::tasks::SERVICE, "method": method, "args": args})
}

/// Whether another worker's conversations reach this side now.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Reach {
    /// They do: what its listings lack is gone.
    Linked,
    /// That worker, by name, is not linked to the coordinator.
    Down(String),
    /// This worker is not linked: no other worker's reach it.
    CoordinatorDown,
    /// This worker is linked, but can't tell whether that one is.
    Unknown,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// However long the worker would take: the router's thread is watched, and
    /// several calls in a row each begin its watch anew.
    #[test]
    fn each_call_beats_the_routers_watch_and_ends_well_within_it() {
        let heartbeat = Arc::new(Heartbeat::new("router", Duration::from_secs(3600)));
        let watch = heartbeat.clone();
        let quiet = Duration::from_millis(20);
        let waited = move || {
            while watch.quiet() < quiet {
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        let heard = Arc::new(Mutex::new(Vec::new()));
        let (told, beaten) = (heard.clone(), heartbeat.clone());
        let mut backend = Backend::script(move |name, _| {
            let left = deadline::left().expect("no limit");
            told.lock()
                .unwrap()
                .push((name.to_owned(), left, beaten.quiet() < quiet));
            Ok(json!({}))
        });
        backend.watch(heartbeat);
        waited();
        let _ = backend.call("read_agent_messages", json!({}));
        waited();
        let _ = backend.call("create_agent", json!({}));
        waited();
        let _ = backend.process_gone("process");
        waited();
        let _ = backend.call_within("agent_info", json!({}), Duration::from_secs(5));
        let _ = backend.call_within("close_agent", json!({}), Duration::from_secs(5));
        // With no time left, nothing is asked.
        let late = deadline::by(Instant::now(), || backend.call("overview", json!({})));
        assert!(late.is_err());
        // Another thread's call says nothing of the router's.
        waited();
        let elsewhere = backend.clone();
        std::thread::spawn(move || elsewhere.call("prompts", json!({})).map(drop))
            .join()
            .unwrap()
            .unwrap();
        let heard = heard.lock().unwrap();
        let limits = [
            ("read_agent_messages", CALL, true),
            ("create_agent", LAUNCH, true),
            ("process_gone", CALL, true),
            ("agent_info", Duration::from_secs(5), true),
            ("close_agent", LAUNCH, true),
            ("prompts", CALL, false),
        ];
        assert_eq!(heard.len(), limits.len());
        for ((name, left, beat), (called, limit, beats)) in heard.iter().zip(limits) {
            assert_eq!((name.as_str(), *beat), (called, beats));
            assert!(
                *left <= limit && *left + quiet * 50 > limit,
                "{name}: {left:?}"
            );
        }
        // The router's rule (`AGENTS.md`), and well within its watch.
        assert!(CALL <= Duration::from_secs(60));
        assert!(CALL + Duration::from_secs(15) <= crate::run::ROUTER_WATCH);
    }
}
