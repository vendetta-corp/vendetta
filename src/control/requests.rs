//! Retried commands (docs/protocol.md, "Retried commands"): the worker's
//! state-changing methods ([`vendetta_protocol_rt::RETRIED`]) by the
//! `request_id` their caller made, so the same command asked again (after a
//! lost connection) is answered with its first result and runs nothing.
//! Each is saved, `Running`, before it runs; a refusal is forgotten, as it
//! ran nothing; a `Running` left by a restart answers uncertain. A sandbox's
//! host asks each under an ID it uses once, and over a new link when one was
//! cut, while the first ask may still sit in the old one: for it a refusal is
//! kept too, so a first ask that arrives after the second runs nothing. IDs
//! and results only: never a prompt's text. At most 1024 are kept, those of
//! an earlier run for a day: this one's never go by age, as a clock set
//! forward, or a host asleep in the middle of a command, would pass for a day.
use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    path::PathBuf,
    sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock},
    time::{Duration, Instant},
};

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
#[serde(deny_unknown_fields)]
struct Request {
    method: String,
    id: String,
    at_ms: i64,
    outcome: Outcome,
    /// Asked in this run of the worker.
    #[serde(skip)]
    here: bool,
}

impl Request {
    fn kept(&self, now_ms: i64) -> bool {
        self.here || now_ms - self.at_ms < KEPT_MS
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Outcome {
    Running,
    /// It ran, and answered this.
    Done {
        result: Value,
    },
    /// Its outcome is uncertain, as this says.
    Uncertain {
        error: String,
    },
    /// Refused, having run nothing: kept only for a sandbox's host.
    Refused {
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
    method: String,
    id: String,
    /// Asked by a sandbox's host: a refusal stays its ID's answer.
    host: bool,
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
/// outside the worker, where it just runs. `host`: in a sandbox, its host asks.
pub(crate) fn begin(method: &str, params: &mut Value, host: bool) -> Result<Option<Begin>> {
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
    ledger.begin(method, id, host).map(Some)
}

use vendetta_protocol::now_ms_i64 as now_ms;

/// An error that leaves the outcome unknown: a lost link's, or one that says so.
fn uncertain(error: &anyhow::Error) -> bool {
    vendetta_protocol_rt::uncertain(error)
        || format!("{error:#}").to_lowercase().contains("uncertain")
}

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
        requests.retain(|request| request.kept(now));
        for request in &mut requests {
            if request.outcome == Outcome::Running {
                request.outcome = Outcome::Uncertain {
                    error: format!(
                        "Vendetta restarted while {} ran; its outcome is uncertain, check before trying again",
                        request.method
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

    pub(crate) fn begin(self: &Arc<Self>, method: &str, id: &str, host: bool) -> Result<Begin> {
        let deadline = Instant::now() + WAIT;
        let mut requests = self.lock();
        loop {
            let found = requests
                .iter()
                .find(|request| request.method == method && request.id == id)
                .map(|request| request.outcome.clone());
            match found {
                None => break,
                Some(Outcome::Done { result }) => return Ok(Begin::Answer(Ok(result))),
                Some(Outcome::Uncertain { error } | Outcome::Refused { error }) => {
                    return Ok(Begin::Answer(Err(anyhow!("{error}"))));
                }
                Some(Outcome::Running) => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Ok(Begin::Answer(Err(anyhow!(
                            "{method} under request_id {id} {}",
                            vendetta_protocol_rt::STILL_RUNNING
                        ))));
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
        // Not asked before, or refused having run nothing: it runs now.
        let before = requests.clone();
        let now = now_ms();
        requests.retain(|request| request.kept(now));
        requests.push(Request {
            method: method.to_owned(),
            id: id.to_owned(),
            at_ms: now,
            outcome: Outcome::Running,
            here: true,
        });
        let excess = requests.len().saturating_sub(MAX_REQUESTS);
        requests.drain(..excess);
        if let Err(error) = self.save(&requests, true) {
            *requests = before;
            return Err(error.context(format!("{method} could not be recorded, so it did not run")));
        }
        Ok(Begin::Run(Ticket {
            ledger: self.clone(),
            method: method.to_owned(),
            id: id.to_owned(),
            host,
            finished: false,
        }))
    }

    fn end(&self, method: &str, id: &str, outcome: Option<Outcome>) {
        let mut requests = self.lock();
        match outcome {
            Some(outcome) => {
                if let Some(request) = requests
                    .iter_mut()
                    .find(|request| request.method == method && request.id == id)
                {
                    request.outcome = outcome;
                }
            }
            None => requests.retain(|request| !(request.method == method && request.id == id)),
        }
        // Best effort: its effect is done either way.
        if let Err(error) = self.save(&requests, false) {
            eprintln!("A retried command's result was not saved: {error:#}");
        }
        drop(requests);
        self.ended.notify_all();
    }
}

impl Ticket {
    /// Records how the command ended: a result is kept, as is an uncertain
    /// error; a refusal (`rejected`) or any other error ran nothing, and is
    /// forgotten so the same command may run again, but for a sandbox's host.
    pub(crate) fn finish(mut self, result: &Result<Value>) {
        self.finished = true;
        let outcome = match result {
            Ok(value) if value["rejected"] == true && !self.host => None,
            Ok(value) => Some(Outcome::Done {
                result: value.clone(),
            }),
            Err(error) if uncertain(error) => Some(Outcome::Uncertain {
                error: bounded(format!(
                    "{} is uncertain: {error:#}; it ran at most once, check before trying again",
                    self.method
                )),
            }),
            Err(error) if self.host => Some(Outcome::Refused {
                error: bounded(format!("{error:#}")),
            }),
            Err(_) => None,
        };
        self.ledger.end(&self.method, &self.id, outcome);
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        if !self.finished {
            self.ledger.end(
                &self.method,
                &self.id,
                Some(Outcome::Uncertain {
                    error: format!(
                        "{} ended without a result; its outcome is uncertain, check before trying again",
                        self.method
                    ),
                }),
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

    fn run(ledger: &Arc<Ledger>, id: &str) -> Ticket {
        match ledger.begin("send_message", id, false).unwrap() {
            Begin::Run(ticket) => ticket,
            Begin::Answer(answer) => panic!("asked before: {answer:?}"),
        }
    }

    fn answer(ledger: &Arc<Ledger>, id: &str) -> Result<Value> {
        match ledger.begin("send_message", id, false).unwrap() {
            Begin::Run(_) => panic!("ran again"),
            Begin::Answer(answer) => answer,
        }
    }

    #[test]
    fn the_same_id_again_answers_the_first_result_and_runs_once() {
        let directory = tempfile::tempdir().unwrap();
        let ledger = ledger(&directory);
        run(&ledger, "a").finish(&Ok(json!({"id":"x","submitted":true})));
        assert_eq!(
            answer(&ledger, "a").unwrap(),
            json!({"id":"x","submitted":true})
        );
        // Keyed by method too, and another ID runs.
        assert!(matches!(
            ledger.begin("interrupt_agent", "a", false).unwrap(),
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
        ticket.finish(&Ok(json!({"interrupt_sent":true})));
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
        assert!(
            !vendetta_protocol_rt::uncertain(&error),
            "answered, not dropped"
        );
    }

    #[test]
    fn a_refusal_or_error_is_forgotten_and_an_uncertain_one_kept() {
        let directory = tempfile::tempdir().unwrap();
        let ledger = ledger(&directory);
        run(&ledger, "a").finish(&Err(anyhow!("Unknown agent")));
        run(&ledger, "a").finish(&Ok(json!({"submitted":false,"rejected":true})));
        run(&ledger, "a").finish(&Err(vendetta_protocol_rt::Uncertain(
            "The sandbox's link ended".into(),
        )
        .into()));
        let error = answer(&ledger, "a").unwrap_err();
        assert!(format!("{error:#}").contains("link ended"), "{error:#}");
        assert!(uncertain(&error));
        run(&ledger, "b").finish(&Err(anyhow!(
            "Agent exit could not be observed; outcome is uncertain, do not retry"
        )));
        assert!(answer(&ledger, "b").is_err());
    }

    #[test]
    fn a_sandboxs_hosts_refused_command_stays_refused_when_its_first_ask_arrives_late() {
        let directory = tempfile::tempdir().unwrap();
        let ledger = ledger(&directory);
        let host = |id: &str| match ledger.begin("send_message", id, true).unwrap() {
            Begin::Run(ticket) => ticket,
            Begin::Answer(answer) => panic!("asked before: {answer:?}"),
        };
        host("a").finish(&Err(anyhow!("Unknown agent")));
        host("b").finish(&Ok(json!({"submitted":false,"rejected":true})));
        for ledger in [ledger.clone(), self::ledger(&directory)] {
            let error = answer(&ledger, "a").unwrap_err();
            assert_eq!(format!("{error:#}"), "Unknown agent");
            assert_eq!(answer(&ledger, "b").unwrap()["rejected"], true);
        }
    }

    /// A clock set forward by days between a command and the same asked again,
    /// with another in between.
    #[test]
    fn a_command_of_this_run_is_known_whatever_the_clock_says_and_an_earlier_ones_for_a_day() {
        let directory = tempfile::tempdir().unwrap();
        let ledger = ledger(&directory);
        run(&ledger, "a").finish(&Ok(json!({"submitted":true})));
        let running = run(&ledger, "b");
        for request in ledger.lock().iter_mut() {
            request.at_ms -= 2 * KEPT_MS;
        }
        run(&ledger, "c").finish(&Ok(json!({})));
        assert_eq!(answer(&ledger, "a").unwrap(), json!({"submitted":true}));
        running.finish(&Ok(json!({"submitted":"late"})));
        assert_eq!(answer(&ledger, "b").unwrap(), json!({"submitted":"late"}));
        let reopened = self::ledger(&directory);
        run(&reopened, "a").finish(&Ok(json!({})));
        answer(&reopened, "c").unwrap();
    }

    #[test]
    fn request_ids_are_checked_and_taken_out() {
        let mut params = json!({"id":"x","request_id":"a\nb"});
        assert!(begin("send_message", &mut params, false).is_err());
        let mut params = json!({"id":"x","request_id":"r"});
        // Outside the worker it just runs, without the field.
        assert!(begin("send_message", &mut params, false).unwrap().is_none());
        assert_eq!(params, json!({"id":"x"}));
        let mut params = json!({"request_id":"r"});
        assert!(begin("list_agents", &mut params, false).unwrap().is_none());
        assert_eq!(params, json!({"request_id":"r"}));
    }
}
