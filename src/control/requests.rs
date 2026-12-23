//! Retried commands (docs/protocol.md, "Retried commands"): the worker's
//! state-changing methods ([`vendetta_protocol_rt::RETRIED`]) by the
//! `request_id` their caller made, so the same command asked again (after a
//! lost connection) is answered with its first result and runs nothing.
//! Each is saved, `Running`, before it runs; a refusal is a result too, so an
//! ask still on its way runs nothing after another of the same ID was refused;
//! a `Running` left by a restart answers uncertain. One passed on to another
//! worker names it, which keeps the result under the same ID: while this one's
//! is unknown, asking again asks there. IDs, keys and results only: never a
//! prompt's text. Kept a day, at most 1024, and as many of each person's.
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    path::PathBuf,
    sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock},
    time::{Duration, Instant},
};
use vendetta_people::people::remote::PassedOn;
use vendetta_protocol::{Uncertain, sandbox_identity, uncertain};

const FILE: &str = "requests.json";
const MAX_BYTES: u64 = 16 * 1024 * 1024;
const MAX_REQUESTS: usize = 1024;
const KEPT_MS: i64 = 24 * 60 * 60 * 1000;
/// How long the same command asked again waits for its first ask to end.
/// A connection's thread, watched by no heartbeat; within the protocol
/// client's re-ask timeout.
const WAIT: Duration = Duration::from_secs(30);
/// The longest error text kept.
const MAX_ERROR: usize = 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Request {
    #[serde(flatten)]
    key: Key,
    at_ms: i64,
    outcome: Outcome,
    /// The worker it was passed on to run on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    passed_on: Option<PassedOn>,
}

/// What makes two asks the same command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Key {
    /// The person who asked across a share: their IDs are their own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    person: Option<String>,
    method: String,
    id: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Outcome {
    Running,
    /// It ran, and answered this.
    Done {
        result: Value,
    },
    /// It ran nothing, as this said. The words may quote an argument, so they
    /// are never saved.
    Refused {
        #[serde(skip)]
        error: String,
    },
    /// Its outcome is uncertain, as this says.
    Uncertain {
        error: String,
    },
}

/// The worker's retried commands, saved in `path` (none in tests).
pub(crate) struct Ledger {
    path: Option<PathBuf>,
    requests: Mutex<Vec<Request>>,
    ended: Condvar,
    /// How many asks wait on a running one: a test waits for one to.
    #[cfg(test)]
    waiting: std::sync::atomic::AtomicUsize,
}

/// What a command asked under a request ID does now.
pub(crate) enum Begin {
    /// Runs, and gives its result to the ticket.
    Run(Ticket),
    /// Asked before: this is its answer.
    Answer(Result<Value>),
}

/// A command running under its request ID; [`Ticket::finish`] records its
/// result. Dropped unfinished, it is uncertain.
pub(crate) struct Ticket {
    ledger: Arc<Ledger>,
    key: Key,
    /// Asked before, its outcome unknown: where it went then.
    before: Option<PassedOn>,
    /// This ask went there too.
    passed: bool,
    finished: bool,
}

vendetta_instance::instance_local! {
    static INSTALLED: OnceLock<Arc<Ledger>> = OnceLock::new();
}

/// Makes `ledger` the worker's; once per process.
pub(crate) fn install(ledger: Arc<Ledger>) {
    let _ = INSTALLED.set(ledger);
}

/// The worker's ledger, opened in the state directory: a restart's
/// `Running` commands become uncertain. Unreadable, it starts empty and says so.
pub(crate) fn open_worker() -> Arc<Ledger> {
    let path = vendetta_protocol_rt::state_directory().join(FILE);
    Arc::new(Ledger::open(Some(path)).unwrap_or_else(|error| {
        eprintln!("Retried commands unreadable, starting afresh: {error:#}");
        Ledger::open(None).expect("an unsaved ledger opens")
    }))
}

/// Takes `request_id` out of a retried method's `params`, checked: what the
/// call does under it. `None` for other methods, a call without one, or
/// outside the worker, where it just runs. `person` asks across a share.
pub(crate) fn begin(
    person: Option<&str>,
    method: &str,
    params: &mut Value,
) -> Result<Option<Begin>> {
    if !vendetta_protocol_rt::RETRIED.contains(&method) {
        return Ok(None);
    }
    let Some(id) = params
        .as_object_mut()
        .and_then(|object| object.remove("request_id"))
    else {
        return Ok(None);
    };
    let Some(id) = id
        .as_str()
        .filter(|id| vendetta_protocol_rt::valid_request_id(id))
    else {
        bail!("request_id is 1 to 64 bytes with no control characters");
    };
    let Some(ledger) = INSTALLED.get() else {
        return Ok(None);
    };
    let key = Key {
        person: person.map(str::to_owned),
        method: method.to_owned(),
        id: id.to_owned(),
    };
    ledger.begin(key).map(Some)
}

/// Where `person`'s `method` under `id` was passed on, however it ended.
pub(crate) fn went(person: &str, method: &str, id: &str) -> Option<PassedOn> {
    let requests = INSTALLED.get()?.lock();
    let request = requests.iter().find(|request| {
        request.key.person.as_deref() == Some(person)
            && request.key.method == method
            && request.key.id == id
    });
    request?.passed_on.clone()
}

use vendetta_protocol::now_ms_i64 as now_ms;

fn bounded(mut text: String) -> String {
    if text.len() > MAX_ERROR {
        let mut end = MAX_ERROR;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    text
}

impl Ledger {
    pub(crate) fn open(path: Option<PathBuf>) -> Result<Self> {
        let mut requests: Vec<Request> = match &path {
            Some(path) => vendetta_protocol_rt::load_json(path, MAX_BYTES)?,
            None => Vec::new(),
        };
        let now = now_ms();
        requests.retain(|request| now - request.at_ms < KEPT_MS);
        for request in &mut requests {
            if request.outcome == Outcome::Running {
                request.outcome = Outcome::Uncertain {
                    error: format!(
                        "Vendetta restarted while {} ran; its outcome is uncertain, check before trying again",
                        request.key.method
                    ),
                };
            }
        }
        let ledger = Self {
            path,
            requests: Mutex::new(requests),
            ended: Condvar::new(),
            #[cfg(test)]
            waiting: Default::default(),
        };
        ledger.save(&ledger.lock(), true)?;
        Ok(ledger)
    }

    fn lock(&self) -> MutexGuard<'_, Vec<Request>> {
        self.requests
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// A command's start is synced before it runs. Its end is written unsynced: a
    /// crash of the machine that loses it leaves the start, which answers uncertain.
    fn save(&self, requests: &[Request], sync: bool) -> Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let raw = serde_json::to_vec(requests)?;
        if sync {
            return vendetta_protocol_rt::write_private(path, &raw);
        }
        vendetta_protocol_rt::write_atomic(
            &path.with_extension("tmp"),
            path,
            &raw,
            vendetta_protocol_rt::Atomic::UNSYNCED,
        )
        .with_context(|| format!("Write {}", path.display()))
    }

    fn begin(self: &Arc<Self>, key: Key) -> Result<Begin> {
        let deadline = Instant::now() + WAIT;
        let mut requests = self.lock();
        while let Some(found) = requests.iter_mut().find(|request| request.key == key) {
            match (&found.outcome, &found.passed_on) {
                (Outcome::Done { result }, _) => return Ok(Begin::Answer(Ok(result.clone()))),
                (Outcome::Refused { error }, _) => {
                    let error = match error.as_str() {
                        "" => format!("{} was refused before; nothing was done", key.method),
                        error => error.to_owned(),
                    };
                    return Ok(Begin::Answer(Err(anyhow::anyhow!(error))));
                }
                // The worker it went to knows, and runs it only if it never
                // came there. Its age stays the first ask's, so it is
                // forgotten here before it is there. On disk it is uncertain
                // already, as a restart would make it.
                (Outcome::Uncertain { .. }, Some(before)) => {
                    let before = before.clone();
                    found.outcome = Outcome::Running;
                    return Ok(Begin::Run(self.ticket(key, Some(before))));
                }
                (Outcome::Uncertain { error }, None) => {
                    return Ok(Begin::Answer(Err(Uncertain(error.clone()).into())));
                }
                (Outcome::Running, _) => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Ok(Begin::Answer(Err(Uncertain(format!(
                            "{} under request_id {} is still running; ask again under the same ID for its result",
                            key.method, key.id
                        ))
                        .into())));
                    }
                    #[cfg(test)]
                    self.waiting
                        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    requests = self
                        .ended
                        .wait_timeout(requests, left)
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .0;
                }
            }
        }
        // Not asked before: it runs now.
        let before = requests.clone();
        let now = now_ms();
        requests.retain(|request| now - request.at_ms < KEPT_MS);
        // A person's asks push out their own only.
        let theirs = |request: &Request| request.key.person == key.person;
        let mut excess =
            (requests.iter().filter(|r| theirs(r)).count() + 1).saturating_sub(MAX_REQUESTS);
        requests.retain(|request| {
            let dropped = excess > 0 && theirs(request);
            excess -= usize::from(dropped);
            !dropped
        });
        requests.push(Request {
            key: key.clone(),
            at_ms: now,
            outcome: Outcome::Running,
            passed_on: None,
        });
        if let Err(error) = self.save(&requests, true) {
            *requests = before;
            return Err(error.context(format!(
                "{} could not be recorded, so it did not run",
                key.method
            )));
        }
        Ok(Begin::Run(self.ticket(key, None)))
    }

    fn ticket(self: &Arc<Self>, key: Key, before: Option<PassedOn>) -> Ticket {
        Ticket {
            ledger: self.clone(),
            key,
            before,
            passed: false,
            finished: false,
        }
    }

    /// `key`'s command, changed by `change`.
    fn update(&self, key: &Key, change: impl FnOnce(&mut Request)) {
        let mut requests = self.lock();
        if let Some(request) = requests.iter_mut().find(|request| request.key == *key) {
            change(request);
        }
        // Best effort: without it, the start on disk answers uncertain.
        if let Err(error) = self.save(&requests, false) {
            eprintln!("A retried command's progress was not saved: {error:#}");
        }
        drop(requests);
        self.ended.notify_all();
    }

    fn end(&self, key: &Key, outcome: Outcome) {
        self.update(key, |request| request.outcome = outcome);
    }
}

impl Ticket {
    pub(crate) fn method(&self) -> &str {
        &self.key.method
    }

    /// The ID the command goes to `to` under, which keeps all it is passed
    /// under one caller, this worker: a person's IDs are made theirs, and a
    /// sandbox's host's never meet the ones used inside.
    pub(crate) fn id_for(&self, to: &PassedOn) -> String {
        let scoped = |from: &str| vendetta_protocol_rt::scoped_request_id(from, &self.key.id);
        let sandbox = to.to.starts_with("sandbox:") || sandbox_identity(&to.to).is_some();
        match &self.key.person {
            Some(person) => scoped(&format!("person:{person}")),
            None if sandbox => scoped("host"),
            None => self.key.id.clone(),
        }
    }

    /// Where the command went when first asked, its outcome unknown since.
    pub(crate) fn before(&self) -> Option<&PassedOn> {
        self.before.as_ref()
    }

    /// The command goes to another worker, `to`, which keeps its result
    /// under this ID. Asked again, only where it first went.
    pub(crate) fn pass_on(&mut self, to: PassedOn) -> Result<()> {
        if let Some(before) = &self.before {
            ensure!(
                *before == to,
                "it first went to {}, and would now go to {}",
                before.to,
                to.to
            );
        }
        self.passed = true;
        self.ledger
            .update(&self.key, |request| request.passed_on = Some(to));
        Ok(())
    }

    /// That worker keeps no results: this ask goes there without the ID, so
    /// only this ledger answers for it.
    pub(crate) fn keep_here(&mut self) {
        self.passed = false;
        self.ledger
            .update(&self.key, |request| request.passed_on = None);
    }

    /// Records how the command ended, and gives what to answer: a result, a
    /// refusal and an uncertain error alike are kept, so no ask of this ID
    /// still on its way runs after this one answered. One asked again is
    /// settled only by an answer of the worker it first went to.
    pub(crate) fn finish(mut self, result: Result<Value>) -> Result<Value> {
        self.finished = true;
        let result = match result {
            result if self.before.is_none() => result,
            Ok(value) if self.passed => Ok(value),
            result => Err(crate::control::methods::still_unknown(
                &self.key.method,
                result,
            )),
        };
        let outcome = match &result {
            Ok(value) => Outcome::Done {
                result: value.clone(),
            },
            Err(error) if uncertain(error) => Outcome::Uncertain {
                error: bounded(format!("{error:#}")),
            },
            Err(error) => Outcome::Refused {
                error: bounded(format!("{error:#}")),
            },
        };
        self.ledger.end(&self.key, outcome);
        result
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        if !self.finished {
            self.ledger.end(
                &self.key,
                Outcome::Uncertain {
                    error: format!(
                        "{} ended without a result; its outcome is uncertain, check before trying again",
                        self.key.method
                    ),
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ledger(directory: &tempfile::TempDir) -> Arc<Ledger> {
        Arc::new(Ledger::open(Some(directory.path().join(FILE))).unwrap())
    }

    fn key(method: &str, id: &str) -> Key {
        Key {
            person: None,
            method: method.into(),
            id: id.into(),
        }
    }

    fn run(ledger: &Arc<Ledger>, id: &str) -> Ticket {
        match ledger.begin(key("send_message", id)).unwrap() {
            Begin::Run(ticket) => ticket,
            Begin::Answer(answer) => panic!("asked before: {answer:?}"),
        }
    }

    fn answer(ledger: &Arc<Ledger>, id: &str) -> Result<Value> {
        match ledger.begin(key("send_message", id)).unwrap() {
            Begin::Run(_) => panic!("ran again"),
            Begin::Answer(answer) => answer,
        }
    }

    #[test]
    fn the_same_id_again_answers_the_first_result_and_runs_once() {
        let directory = tempfile::tempdir().unwrap();
        let ledger = ledger(&directory);
        run(&ledger, "a")
            .finish(Ok(json!({"id":"x","submitted":true})))
            .unwrap();
        assert_eq!(
            answer(&ledger, "a").unwrap(),
            json!({"id":"x","submitted":true})
        );
        // Keyed by method too, and another ID runs.
        assert!(matches!(
            ledger.begin(key("interrupt_agent", "a")).unwrap(),
            Begin::Run(_)
        ));
        drop(run(&ledger, "b"));
        // Kept across a restart, results only.
        let reopened = self::ledger(&directory);
        assert_eq!(
            answer(&reopened, "a").unwrap(),
            json!({"id":"x","submitted":true})
        );
    }

    #[test]
    fn the_same_id_while_it_runs_waits_for_its_result() {
        let directory = tempfile::tempdir().unwrap();
        let ledger = ledger(&directory);
        let ticket = run(&ledger, "a");
        let waiter = {
            let ledger = ledger.clone();
            vendetta_instance::spawn(move || answer(&ledger, "a").unwrap())
        };
        // Once the ask waits, the finish below ends its wait.
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        while ledger.waiting.load(std::sync::atomic::Ordering::SeqCst) == 0 {
            assert!(std::time::Instant::now() < deadline, "the ask never waited");
            std::thread::sleep(Duration::from_millis(1));
        }
        ticket.finish(Ok(json!({"interrupt_sent":true}))).unwrap();
        assert_eq!(waiter.join().unwrap(), json!({"interrupt_sent":true}));
    }

    #[test]
    fn a_restart_turns_a_running_command_uncertain() {
        let directory = tempfile::tempdir().unwrap();
        let ledger = ledger(&directory);
        // The worker stops while it runs: never finished, never dropped.
        std::mem::forget(run(&ledger, "a"));
        let reopened = self::ledger(&directory);
        let error = answer(&reopened, "a").unwrap_err();
        assert!(uncertain(&error), "{error:#}");
    }

    /// A link's end after the command was written.
    fn lost() -> anyhow::Error {
        Uncertain("The sandbox's link ended".into()).into()
    }

    fn sandbox() -> PassedOn {
        PassedOn::to("sandbox:groceries:k", false)
    }

    #[test]
    fn a_refusal_and_an_unknown_outcome_are_kept_each_by_its_type_alone() {
        let directory = tempfile::tempdir().unwrap();
        let ledger = ledger(&directory);
        let end = |id: &str, result| run(&ledger, id).finish(result);
        // Refused: an ask still on its way runs nothing any more.
        let rejected = json!({"submitted":false,"rejected":true});
        end("r", Ok(rejected.clone())).unwrap();
        assert_eq!(answer(&ledger, "r").unwrap(), rejected);
        // Words say nothing: only what cannot know its outcome is uncertain.
        end("e", Err(anyhow::anyhow!("uncertain what you mean"))).unwrap_err();
        let error = answer(&ledger, "e").unwrap_err();
        assert!(!uncertain(&error));
        assert_eq!(error.to_string(), "uncertain what you mean");
        // Its words, which may quote an argument, stay out of the file.
        let saved = std::fs::read_to_string(directory.path().join(FILE)).unwrap();
        assert!(!saved.contains("what you mean"), "{saved}");
        let error = answer(&self::ledger(&directory), "e").unwrap_err();
        assert!(!uncertain(&error) && error.to_string().contains("refused before"));
        end("a", Err(lost())).unwrap_err();
        let error = answer(&ledger, "a").unwrap_err();
        assert!(format!("{error:#}").contains("link ended"), "{error:#}");
        assert!(uncertain(&error));
        let plain = anyhow::anyhow!("Native text outcome is unknown");
        end("b", Err(vendetta_protocol::unknown(plain))).unwrap_err();
        assert!(uncertain(&answer(&ledger, "b").unwrap_err()));
    }

    #[test]
    fn one_passed_on_is_asked_there_again_until_that_worker_answers() {
        let directory = tempfile::tempdir().unwrap();
        let ledger = ledger(&directory);
        let mut ticket = run(&ledger, "a");
        ticket.pass_on(sandbox()).unwrap();
        ticket.finish(Err(lost())).unwrap_err();
        // Kept across a restart, and one that ends while it runs too.
        let ledger = self::ledger(&directory);
        let ticket = run(&ledger, "a");
        assert_eq!(ticket.before(), Some(&sandbox()));
        // Refused before it went there again: still unknown, for the first.
        let error = ticket
            .finish(Err(anyhow::anyhow!("sandbox_unreachable: x")))
            .unwrap_err();
        assert!(uncertain(&error), "{error:#}");
        // So is a refusal made here, or by the way there.
        let error = run(&ledger, "a")
            .finish(Ok(json!({"rejected":true,"reason":"kept"})))
            .unwrap_err();
        assert!(uncertain(&error), "{error:#}");
        let mut ticket = run(&ledger, "a");
        ticket.pass_on(sandbox()).unwrap();
        let error = ticket.finish(Err(anyhow::anyhow!("busy"))).unwrap_err();
        assert!(uncertain(&error), "{error:#}");
        // Never elsewhere.
        let mut ticket = run(&ledger, "a");
        let elsewhere = ticket.pass_on(PassedOn::to("sandbox:other:k", false));
        ticket.finish(elsewhere.map(|()| json!({}))).unwrap_err();
        let mut ticket = run(&ledger, "a");
        ticket.pass_on(sandbox()).unwrap();
        ticket.finish(Ok(json!({"submitted":true}))).unwrap();
        assert_eq!(answer(&ledger, "a").unwrap(), json!({"submitted":true}));
    }

    #[test]
    fn a_persons_ids_are_their_own_and_push_out_no_one_elses() {
        let directory = tempfile::tempdir().unwrap();
        let ledger = ledger(&directory);
        let theirs = |id: &str| Key {
            person: Some("ana".into()),
            ..key("send_message", id)
        };
        run(&ledger, "a").finish(Ok(json!({"mine":true}))).unwrap();
        let Begin::Run(ticket) = ledger.begin(theirs("a")).unwrap() else {
            panic!("answered with another's result");
        };
        ticket.finish(Ok(json!({"mine":false}))).unwrap();
        ledger.lock().extend((0..MAX_REQUESTS).map(|n| Request {
            key: theirs(&format!("n{n}")),
            at_ms: now_ms(),
            outcome: Outcome::Done { result: json!({}) },
            passed_on: None,
        }));
        drop(ledger.begin(theirs("last")).unwrap());
        assert_eq!(ledger.lock().len(), MAX_REQUESTS + 1);
        assert_eq!(answer(&ledger, "a").unwrap(), json!({"mine":true}));
    }

    /// One ID of the owner's, of two people's, and of a caller inside the
    /// sandbox are four commands there.
    #[test]
    fn an_id_is_passed_on_as_its_callers_alone() {
        let directory = tempfile::tempdir().unwrap();
        let ledger = ledger(&directory);
        let inner = "vendetta:conversation:v1/7:fixture/3:one";
        let agent = vendetta_protocol::sandbox_key("demo", inner).unwrap();
        for to in [agent, "sandbox:demo".into()] {
            let to = PassedOn::to(to, false);
            let mut ids = std::collections::BTreeSet::from(["a".to_owned()]);
            for person in [None, Some("ana"), Some("ben")] {
                let key = Key {
                    person: person.map(str::to_owned),
                    ..key("send_message", "a")
                };
                ids.insert(ledger.ticket(key, None).id_for(&to));
            }
            assert_eq!(ids.len(), 4, "{ids:?}");
        }
        // The coordinator scopes another worker's.
        let to = PassedOn::to("worker:b/demo", false);
        assert_eq!(run(&ledger, "a").id_for(&to), "a");
    }

    #[test]
    fn request_ids_are_checked_and_taken_out() {
        let mut params = json!({"id":"x","request_id":"a\nb"});
        assert!(begin(None, "send_message", &mut params).is_err());
        let mut params = json!({"id":"x","request_id":"r"});
        // Outside the worker it just runs, without the field.
        assert!(begin(None, "send_message", &mut params).unwrap().is_none());
        assert_eq!(params, json!({"id":"x"}));
        let mut params = json!({"request_id":"r"});
        assert!(begin(None, "list_agents", &mut params).unwrap().is_none());
        assert_eq!(params, json!({"request_id":"r"}));
    }
}
