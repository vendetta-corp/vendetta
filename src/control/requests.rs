//! Retried commands (docs/protocol.md, "Retried commands"): the worker's
//! state-changing methods ([`vendetta_protocol_rt::RETRIED`]) by the
//! `request_id` their caller made, so the same command asked again (after a
//! lost connection) is answered with its first result and runs nothing.
//! Each is saved, `Running`, before it runs; a refusal is forgotten, as it
//! ran nothing; a `Running` left by a restart answers uncertain. IDs and
//! results only: never a prompt's text. Kept a day, at most 1024. A call of
//! another worker's (`fleet_call`) is remembered whatever its method, and its
//! refusal too; what a method not among those answers, and why one was
//! refused, is kept in memory alone.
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
pub(crate) const KEPT_MS: i64 = 24 * 60 * 60 * 1000;
/// How long the same command asked again waits for its first ask to end.
/// A connection's thread, watched by no heartbeat; within the protocol
/// client's re-ask timeout.
const WAIT: Duration = Duration::from_secs(30);
/// Its answer is saved too, as it is only what became of the deletion: the
/// coordinator that keeps one for an agent here may ask again after a restart.
const DELETE_AGENT: &str = "delete_agent";
/// So is why a manager did not take an update: the worker that keeps one for a
/// manager here may ask again likewise.
const TEAM_UPDATE: &str = "team_update";
/// The longest error text kept.
const MAX_ERROR: usize = 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    method: String,
    id: String,
    at_ms: i64,
    outcome: Outcome,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Outcome {
    Running,
    /// It ran, and answered this.
    Done {
        result: Value,
    },
    /// Another worker's whole call that failed so: never saved.
    Failed {
        error: String,
    },
    /// Its outcome is uncertain, as this says.
    Uncertain {
        error: String,
    },
}

impl Request {
    /// As the file has it: the answer of a method not in
    /// [`vendetta_protocol_rt::RETRIED`], [`DELETE_AGENT`] and [`TEAM_UPDATE`]
    /// aside, may hold what is never saved, and so may any error, so after a
    /// restart that command is one whose outcome is unknown.
    fn saved(&self) -> Self {
        let mut saved = self.clone();
        let method = self.method.as_str();
        let retried = vendetta_protocol_rt::RETRIED.contains(&method)
            || [DELETE_AGENT, TEAM_UPDATE].contains(&method);
        match self.outcome {
            Outcome::Done { .. } if !retried => saved.outcome = Outcome::Running,
            Outcome::Failed { .. } => saved.outcome = Outcome::Running,
            _ => {}
        }
        saved
    }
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
    /// Another worker's whole call: asked again only after a cut, so its first
    /// answer is its answer, a refusal too.
    whole: bool,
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
/// call does under it, or under `whole`, another worker's for its whole call.
/// `None` for other methods, a call without one, or outside the worker, where
/// it just runs.
pub(crate) fn begin(
    method: &str,
    params: &mut Value,
    whole: Option<String>,
) -> Result<Option<Begin>> {
    let own = params
        .as_object_mut()
        .filter(|_| vendetta_protocol_rt::RETRIED.contains(&method))
        .and_then(|object| object.remove("request_id"));
    let of_whole = whole.is_some();
    let Some(id) = whole.map(Value::String).or(own) else {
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
    let mut begun = ledger.begin(method, id)?;
    if let Begin::Run(ticket) = &mut begun {
        ticket.whole = of_whole;
    }
    Ok(Some(begun))
}

use vendetta_protocol::{
    WORKER_STARTING, now_ms_i64 as now_ms, rpc::coordinator::STILL_RUNS, sandbox_not_ready,
};

/// An error that leaves the outcome unknown: a lost link's, one that says so, or
/// that of a service call whose caller went, as the service may have begun.
fn uncertain(error: &anyhow::Error) -> bool {
    let said = format!("{error:#}").to_lowercase();
    vendetta_protocol_rt::uncertain(error)
        || said.contains("uncertain")
        || said.contains("service_cancelled")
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
        requests.retain(|request| now - request.at_ms < KEPT_MS);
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
        let saved: Vec<Request> = requests.iter().map(Request::saved).collect();
        let raw = serde_json::to_vec(&saved)?;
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

    pub(crate) fn begin(self: &Arc<Self>, method: &str, id: &str) -> Result<Begin> {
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
                Some(Outcome::Failed { error } | Outcome::Uncertain { error }) => {
                    return Ok(Begin::Answer(Err(anyhow!("{error}"))));
                }
                Some(Outcome::Running) => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Ok(Begin::Answer(Err(anyhow!(
                            "{method} under request_id {id} {STILL_RUNS}"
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
        requests.retain(|request| now - request.at_ms < KEPT_MS);
        requests.push(Request {
            method: method.to_owned(),
            id: id.to_owned(),
            at_ms: now,
            outcome: Outcome::Running,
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
            whole: false,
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
    /// forgotten so the same command may run again. Of a whole call these are
    /// kept too, but for a worker's that was only starting, or its sandbox not ready.
    pub(crate) fn finish(mut self, result: &Result<Value>) {
        self.finished = true;
        let outcome = match result {
            Ok(value) if value["rejected"] == true && !self.whole => None,
            Ok(value) => Some(Outcome::Done {
                result: value.clone(),
            }),
            Err(error) if uncertain(error) => Some(Outcome::Uncertain {
                error: bounded(format!(
                    "{} is uncertain: {error:#}; it ran at most once, check before trying again",
                    self.method
                )),
            }),
            Err(error) => Some(format!("{error:#}"))
                .filter(|said| {
                    self.whole && !said.starts_with(WORKER_STARTING) && !sandbox_not_ready(said)
                })
                .map(|said| Outcome::Failed {
                    error: bounded(said),
                }),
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

    /// What a method outside `RETRIED` answers may be a file's words or a
    /// prompt's: its caller hears it again, and the file never holds it.
    #[test]
    fn another_workers_call_is_remembered_and_its_answer_never_saved() {
        let directory = tempfile::tempdir().unwrap();
        let first = ledger(&directory);
        let Begin::Run(ticket) = first.begin("cancel_prompt", "a").unwrap() else {
            panic!("asked before");
        };
        ticket.finish(&Ok(json!({"text": "private words"})));
        let Begin::Answer(again) = first.begin("cancel_prompt", "a").unwrap() else {
            panic!("ran again");
        };
        assert_eq!(again.unwrap()["text"], "private words");
        let saved = std::fs::read_to_string(directory.path().join(FILE)).unwrap();
        assert!(
            saved.contains("cancel_prompt") && !saved.contains("private"),
            "{saved}"
        );
        // After a restart it ran, and how it went is unknown: never run again.
        let Begin::Answer(after) = ledger(&directory).begin("cancel_prompt", "a").unwrap() else {
            panic!("ran again");
        };
        let after = after.unwrap_err().to_string();
        assert!(after.contains("uncertain"), "{after}");
    }

    /// The coordinator may ask again after a restart: no conversation used since
    /// is deleted by one deletion twice.
    #[test]
    fn a_deletions_answer_is_known_after_a_restart() {
        let directory = tempfile::tempdir().unwrap();
        let first = ledger(&directory);
        let Begin::Run(ticket) = first.begin(DELETE_AGENT, "a").unwrap() else {
            panic!("asked before");
        };
        let answer = json!({"agent": "a", "deleted": true});
        ticket.finish(&Ok(answer.clone()));
        let Begin::Answer(again) = ledger(&directory).begin(DELETE_AGENT, "a").unwrap() else {
            panic!("it ran twice");
        };
        assert_eq!(again.unwrap(), answer);
    }

    /// Its sender may ask again after a restart, and no manager is told twice.
    #[test]
    fn a_team_updates_answer_is_known_after_a_restart() {
        let directory = tempfile::tempdir().unwrap();
        let first = ledger(&directory);
        let Begin::Run(ticket) = first.begin(TEAM_UPDATE, "a").unwrap() else {
            panic!("asked before");
        };
        ticket.finish(&Ok(json!({"refused": null})));
        let Begin::Answer(again) = ledger(&directory).begin(TEAM_UPDATE, "a").unwrap() else {
            panic!("told twice");
        };
        assert_eq!(again.unwrap(), json!({"refused": null}));
    }

    /// The link went, not who asked, and the service may have begun: asked again,
    /// it is not told that nothing happened.
    #[test]
    fn a_service_call_cut_off_is_uncertain() {
        let directory = tempfile::tempdir().unwrap();
        let ledger = ledger(&directory);
        let Begin::Run(mut ticket) = ledger.begin("service_call", "a").unwrap() else {
            panic!("asked before");
        };
        ticket.whole = true;
        ticket.finish(&Err(anyhow!(
            "service_cancelled: the caller went; nothing was resent"
        )));
        let Begin::Answer(again) = ledger.begin("service_call", "a").unwrap() else {
            panic!("ran again");
        };
        let again = again.unwrap_err().to_string();
        assert!(again.contains("service_call is uncertain"), "{again}");
    }

    fn run(ledger: &Arc<Ledger>, id: &str) -> Ticket {
        match ledger.begin("send_message", id).unwrap() {
            Begin::Run(ticket) => ticket,
            Begin::Answer(answer) => panic!("asked before: {answer:?}"),
        }
    }

    fn answer(ledger: &Arc<Ledger>, id: &str) -> Result<Value> {
        match ledger.begin("send_message", id).unwrap() {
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
            ledger.begin("interrupt_agent", "a").unwrap(),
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
    fn a_whole_calls_refusal_is_its_answer_and_is_never_saved() {
        let directory = tempfile::tempdir().unwrap();
        let ledger = ledger(&directory);
        let whole = |id| {
            let mut ticket = run(&ledger, id);
            ticket.whole = true;
            ticket
        };
        whole("a").finish(&Err(anyhow!("No file private.txt")));
        let again = answer(&ledger, "a").unwrap_err().to_string();
        assert_eq!(again, "No file private.txt");
        let saved = std::fs::read_to_string(directory.path().join(FILE)).unwrap();
        assert!(!saved.contains("private"), "{saved}");
        // One that only started, or whose sandbox did, ran nothing, and runs when asked again.
        for code in [WORKER_STARTING, "sandbox_unreachable", "sandbox_updating"] {
            whole("b").finish(&Err(anyhow!("{code}: not yet")));
        }
        run(&ledger, "b");
    }

    #[test]
    fn request_ids_are_checked_and_taken_out() {
        let mut params = json!({"id":"x","request_id":"a\nb"});
        assert!(begin("send_message", &mut params, None).is_err());
        let mut params = json!({"id":"x","request_id":"r"});
        // Outside the worker it just runs, without the field.
        assert!(begin("send_message", &mut params, None).unwrap().is_none());
        assert_eq!(params, json!({"id":"x"}));
        let mut params = json!({"request_id":"r"});
        assert!(begin("list_agents", &mut params, None).unwrap().is_none());
        assert_eq!(params, json!({"request_id":"r"}));
    }
}
