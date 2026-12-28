//! What the error of a whole call to another worker (`fleet_call`) says of it:
//! whether that worker answered, and whether the call may have run. The worker
//! that asks and the coordinator that keeps a call to ask it again both read it.

use super::Unsent;
use anyhow::Result;
use serde_json::Value;
use std::time::{Duration, Instant};
use vendetta_protocol::{
    WORKER_STARTING,
    rpc::coordinator::{COORDINATOR_UNREACHABLE, STILL_RUNS, WORKER_REMOVED, WORKER_UNCERTAIN},
};
use vendetta_protocol_rt::uncertain;

/// Whether a call that ended with `error` may have run: the asking end's link
/// was cut, or the other worker's, as the coordinator says.
pub fn cut_off(error: &anyhow::Error) -> bool {
    uncertain(error) || format!("{error:#}").starts_with(WORKER_UNCERTAIN)
}

/// Whether `error`, of a call asked again, is the answer of the worker that
/// runs it, or that there is no such worker any more: not another from the way
/// there, nor that the first ask still runs.
pub fn settles(error: &anyhow::Error) -> bool {
    let said = format!("{error:#}");
    if said.starts_with(WORKER_REMOVED) {
        return true;
    }
    let on_the_way = [
        COORDINATOR_UNREACHABLE,
        "coordinator_busy",
        "worker_unreachable",
        WORKER_STARTING,
    ];
    !cut_off(error)
        && !error.is::<Unsent>()
        && !on_the_way.iter().any(|code| said.starts_with(code))
        && !still_runs(error)
}

/// Whether the worker asked again says that the first ask runs there.
pub fn still_runs(error: &anyhow::Error) -> bool {
    format!("{error:#}").contains(STILL_RUNS)
}

/// How long a call that was cut off is asked again, past the last word that it
/// still runs: a link comes back within it. `VENDETTA_TEST_FLEET_REASK_MS` in a test.
const REASK: Duration = Duration::from_secs(10);
const AGAIN: Duration = Duration::from_millis(200);

/// The answer of a call under a request id that ended with `error`, which may
/// have run: `ask` asks it again until `end`, its time left given, or says that
/// there is no way to ask now.
pub fn ask_again(
    error: anyhow::Error,
    end: Instant,
    mut ask: impl FnMut(Duration) -> Option<Result<Value>>,
) -> Result<Value> {
    let reask = vendetta_protocol::deadline("FLEET_REASK", REASK);
    let mut until = Instant::now() + reask;
    loop {
        std::thread::sleep(AGAIN);
        let now = Instant::now();
        if now >= end.min(until) {
            return Err(error);
        }
        match ask(end - now) {
            None => {}
            Some(Err(again)) if !settles(&again) => {
                // Its first ask is there: the answer is worth the whole time.
                if still_runs(&again) {
                    until = Instant::now() + reask;
                }
            }
            Some(answer) => return answer,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_answer_of_the_worker_that_ran_it_settles_a_call_asked_again() {
        let said = |text: &str| anyhow::anyhow!("{text}");
        for on_the_way in [
            "worker_uncertain: the link ended; it may have run",
            "worker_unreachable: b is not linked to the coordinator now",
            "coordinator_unreachable: the link is down",
            "close_agent under request_id 1 is still running; ask again under the same ID for its result",
        ] {
            assert!(!settles(&said(on_the_way)), "{on_the_way}");
        }
        assert!(settles(&said(WORKER_REMOVED)));
        assert!(settles(&said(
            "Agent closed or restarted; refresh list_agents"
        )));
        assert!(settles(&said(
            "close_agent is uncertain: it ran at most once"
        )));
    }
}
